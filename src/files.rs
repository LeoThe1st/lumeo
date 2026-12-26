//! Work on photo files as a whole: the trash, copying, moving, renaming and
//! export to JPEG. A photo is its file, the other file of a RAW+JPEG pair and
//! the `.xmp` next to them; these always go together. Nothing is overwritten.

use crate::edit::{EditOp, SaveJob};
use crate::gfx::Adjust;
use crate::media::decode::Stage;
use crate::media::develop;
use crate::media::marks::{self, Mark, sidecar};
use crate::media::{MediaKind, ext_of, kind_of};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photo {
    pub path: PathBuf,
    /// The other file of a RAW+JPEG pair.
    pub pair: Option<PathBuf>,
}

impl Photo {
    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.path).chain(&self.pair)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Trash,
    Copy,
    Move,
    Rename,
    Export,
    /// Tone and colour written into files.
    Adjust,
}

/// How a job went.
#[derive(Debug, Default)]
pub struct Report {
    /// Photos dealt with.
    pub photos: usize,
    /// Media files that are gone from where they were, with their new place.
    pub gone: Vec<(PathBuf, Option<PathBuf>)>,
    /// Media files that appeared next to the old ones.
    pub copies: Vec<(PathBuf, PathBuf)>,
    /// Media files with new contents.
    pub changed: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    /// How many got a number because the name was taken.
    pub numbered: usize,
}

/// Called before each photo with how many are done; `false` stops the job.
pub type Step<'a> = &'a mut (dyn FnMut(usize) -> bool + Send);

/// Paths that name the same file compare equal.
pub fn key(p: &Path) -> OsString {
    if cfg!(windows) { p.to_string_lossy().to_lowercase().into() } else { p.as_os_str().to_os_string() }
}

fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `dir/stem.ext` with the extension of `file`.
fn named(dir: &Path, stem: &str, file: &Path) -> PathBuf {
    match file.extension() {
        Some(e) => {
            let mut n = OsString::from(stem);
            n.push(".");
            n.push(e);
            dir.join(n)
        }
        None => dir.join(stem),
    }
}

/// Other RAW files that use the same `.xmp` (`a.arw` and `a.dng`).
fn sharers(file: &Path) -> Vec<PathBuf> {
    if kind_of(file) != Some(MediaKind::Raw) {
        return Vec::new();
    }
    let own = ext_of(file);
    let other = crate::media::RAW_EXTS.iter().filter(|e| **e != own);
    other.flat_map(|e| [file.with_extension(e), file.with_extension(e.to_uppercase())]).filter(|p| exists(p)).collect()
}

struct Part {
    from: PathBuf,
    /// The media file a sidecar belongs to.
    of: Option<PathBuf>,
}

fn parts(p: &Photo) -> Vec<Part> {
    let mut out: Vec<Part> = p.files().map(|f| Part { from: f.clone(), of: None }).collect();
    for f in p.files() {
        let s = sidecar(f);
        if s.is_file() {
            out.push(Part { from: s, of: Some(f.clone()) });
        }
    }
    out
}

/// An antivirus or a player may hold a file for a moment.
fn patient<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 0..if cfg!(windows) { 8 } else { 0 } {
        match f() {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32) => {
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            r => return r,
        }
    }
    f()
}

fn taken_error() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::AlreadyExists, crate::i18n::t("files.exists"))
}

/// `fs::rename` replaces an existing file; this doesn't.
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    if key(from) != key(to) && exists(to) {
        return Err(taken_error());
    }
    patient(|| std::fs::rename(from, to))
}

/// A copy appears under its name only when it is complete.
fn copy_new(from: &Path, to: &Path, sync: bool) -> std::io::Result<()> {
    if exists(to) {
        return Err(taken_error());
    }
    let mut tmp = OsString::from(".");
    tmp.push(to.file_name().unwrap_or_default());
    tmp.push(".lumeo-tmp");
    let tmp = to.with_file_name(tmp);
    let copy = || {
        let n = std::fs::copy(from, &tmp)?;
        let md = std::fs::metadata(from)?;
        if n != md.len() {
            return Err(std::io::Error::other("incomplete copy"));
        }
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&tmp) {
            if let Ok(t) = md.modified() {
                let _ = f.set_modified(t);
            }
            if sync {
                f.sync_all()?;
            }
        }
        rename_new(&tmp, to)
    };
    copy().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

enum Op {
    Move(PathBuf, PathBuf),
    Copy(PathBuf, PathBuf),
}

/// Do everything or nothing.
fn all_or_none(ops: &[Op]) -> std::io::Result<()> {
    for (i, op) in ops.iter().enumerate() {
        let r = match op {
            Op::Move(a, b) => rename_new(a, b),
            Op::Copy(a, b) => copy_new(a, b, false),
        };
        if let Err(e) = r {
            for op in ops[..i].iter().rev() {
                let undone = match op {
                    Op::Move(a, b) => rename_new(b, a),
                    Op::Copy(_, b) => std::fs::remove_file(b),
                };
                if let Err(e) = undone {
                    log::error!("undoing a file operation: {e}");
                }
            }
            return Err(e);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- trash

pub fn trash(photos: &[Photo], step: Step) -> Report {
    trash_with(photos, step, &|p| {
        // a player that was just closed may not have let go of the file yet
        for _ in 0..if cfg!(windows) && kind_of(p).is_some_and(|k| k.is_av()) { 8 } else { 0 } {
            if crate::platform::move_to_trash(p).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        crate::platform::move_to_trash(p)
    })
}

fn trash_with(photos: &[Photo], step: Step, bin: &dyn Fn(&Path) -> Result<(), String>) -> Report {
    let mut out = Report::default();
    for (i, p) in photos.iter().enumerate() {
        if !step(i) {
            break;
        }
        let mut ok = true;
        for f in p.files() {
            let side = Some(sidecar(f)).filter(|s| s.is_file() && sharers(f).is_empty());
            if let Err(e) = bin(f) {
                out.failed.push((f.clone(), e));
                ok = false;
                break;
            }
            out.gone.push((f.clone(), None));
            if let Some(s) = side {
                if let Err(e) = bin(&s) {
                    out.failed.push((s, e));
                }
            }
        }
        out.photos += ok as usize;
    }
    out
}

// ---------------------------------------------------------------- copy, move

/// Copy or move photos into `dir`. When a name is taken there, all files of
/// the photo get the same number: `IMG_1 (2).arw`, `IMG_1 (2).jpg`.
pub fn transfer(photos: &[Photo], dir: &Path, mv: bool, step: Step) -> Report {
    let mut out = Report::default();
    if let Err(e) = std::fs::create_dir_all(dir) {
        out.failed.push((dir.to_path_buf(), e.to_string()));
        return out;
    }
    let same = std::fs::canonicalize(dir).ok();
    // sidecars that are there already: two RAW files may share one
    let mut placed: HashMap<PathBuf, PathBuf> = HashMap::new();
    for (i, p) in photos.iter().enumerate() {
        if !step(i) {
            break;
        }
        if mv && p.path.parent().and_then(|d| std::fs::canonicalize(d).ok()) == same {
            out.photos += 1; // it is where it should be
            continue;
        }
        let parts = parts(p);
        let done_before = |to: &Path, from: &Path| placed.get(to).is_some_and(|f| f == from);
        let mut n = 1;
        let plan: Vec<(PathBuf, PathBuf)> = loop {
            let place = |f: &Path| {
                let stem = stem_of(f);
                named(dir, &if n == 1 { stem } else { format!("{stem} ({n})") }, f)
            };
            let target = |x: &Part| x.of.as_ref().map_or_else(|| place(&x.from), |f| sidecar(&place(f)));
            let plan: Vec<_> = parts.iter().map(|x| (x.from.clone(), target(x))).collect();
            if plan.iter().all(|(from, to)| !exists(to) || done_before(to, from)) {
                break plan;
            }
            n += 1;
        };
        let mut ops = Vec::new();
        let mut leave = Vec::new();
        for ((from, to), x) in plan.iter().zip(&parts) {
            let shared = x.of.as_ref().is_some_and(|f| !sharers(f).is_empty());
            if done_before(to, from) {
                if mv && !shared {
                    leave.push(from.clone());
                }
            } else if mv && !shared {
                ops.push(Op::Move(from.clone(), to.clone()));
            } else {
                ops.push(Op::Copy(from.clone(), to.clone()));
            }
        }
        let r = match all_or_none(&ops) {
            // another drive
            Err(e) if mv && e.kind() == std::io::ErrorKind::CrossesDevices => across(&ops),
            r => r,
        };
        match r {
            Ok(()) => {
                for s in leave {
                    let _ = std::fs::remove_file(s);
                }
                out.photos += 1;
                out.numbered += (n > 1) as usize;
                for ((from, to), x) in plan.into_iter().zip(&parts) {
                    if x.of.is_some() {
                        placed.insert(to, from);
                    } else if mv {
                        out.gone.push((from, Some(to)));
                    } else {
                        out.copies.push((from, to));
                    }
                }
            }
            Err(e) => out.failed.push((p.path.clone(), e.to_string())),
        }
    }
    out
}

/// Move to another drive: the originals go only after all copies are safe.
fn across(ops: &[Op]) -> std::io::Result<()> {
    let mut made: Vec<&PathBuf> = Vec::new();
    for op in ops {
        let (Op::Move(a, b) | Op::Copy(a, b)) = op;
        if let Err(e) = copy_new(a, b, true) {
            for b in made {
                let _ = std::fs::remove_file(b);
            }
            return Err(e);
        }
        made.push(b);
    }
    for op in ops {
        if let Op::Move(a, _) = op {
            // the copy stays: one photo too many is better than none
            patient(|| std::fs::remove_file(a))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- rename

/// What is wrong with a name, as a key for the translation table.
pub fn check_name(stem: &str) -> Option<&'static str> {
    if stem.trim().is_empty() {
        return Some("rename.empty");
    }
    if stem.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
        return Some("rename.badChar");
    }
    let base = stem.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let port = |p: &str| base.strip_prefix(p).is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || port("COM") || port("LPT") {
        return Some("rename.reserved");
    }
    None
}

/// Names from a pattern: `#` is the number (`###` = three digits), `*` the old
/// name. Without a number there would be only one name, so it is added.
pub fn pattern_names(pattern: &str, start: u32, old: &[String]) -> Vec<String> {
    let numbered = if pattern.contains('#') || pattern.contains('*') { pattern.to_string() } else { format!("{pattern}_###") };
    let numbered = numbered.trim();
    let (from, len) = match numbered.find('#') {
        Some(i) => (i, numbered[i..].bytes().take_while(|b| *b == b'#').count()),
        None => (numbered.len(), 0),
    };
    let one = |(i, old): (usize, &String)| {
        let n = if len == 0 { String::new() } else { format!("{:0len$}", start as u64 + i as u64) };
        let part = |s: &str| s.replace('*', old);
        format!("{}{n}{}", part(&numbered[..from]), part(&numbered[from + len..]))
    };
    old.iter().enumerate().map(one).collect()
}

/// The new path of each media file, as `(from, to)`.
pub fn rename_targets(photos: &[Photo], stems: &[String]) -> Vec<(PathBuf, PathBuf)> {
    let one = |(p, s): (&Photo, &String)| p.files().map(|f| (f.clone(), named(f.parent().unwrap_or(Path::new("")), s, f))).collect::<Vec<_>>();
    photos.iter().zip(stems).flat_map(one).collect()
}

/// The first name that two files would get, or that another file already has.
pub fn rename_conflict(targets: &[(PathBuf, PathBuf)], taken: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let from: HashSet<OsString> = targets.iter().map(|t| key(&t.0)).collect();
    let mut seen = HashSet::new();
    targets.iter().map(|t| &t.1).find(|to| !seen.insert(key(to)) || !from.contains(&key(to)) && taken(to)).cloned()
}

/// Rename photos, each to its name in `stems`. All or none.
pub fn rename(photos: &[Photo], stems: &[String]) -> Result<Report, String> {
    if let Some(e) = stems.iter().find_map(|s| check_name(s)) {
        return Err(crate::i18n::t(e).to_string());
    }
    let targets = rename_targets(photos, stems);
    if let Some(p) = rename_conflict(&targets, exists) {
        return Err(crate::i18n::tf("rename.taken", &[&crate::media::folder::file_name(&p)]));
    }
    let media: HashSet<OsString> = targets.iter().map(|t| key(&t.0)).collect();
    let mut moves: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    // shared sidecars that are left without an owner
    let mut orphans: Vec<PathBuf> = Vec::new();
    for (from, to) in &targets {
        if from == to {
            continue;
        }
        moves.push((from.clone(), to.clone(), false));
        let s = sidecar(from);
        if s.is_file() {
            let shared = sharers(from);
            moves.push((s.clone(), sidecar(to), !shared.is_empty()));
            if !shared.is_empty() && shared.iter().all(|p| media.contains(&key(p))) && !orphans.contains(&s) {
                orphans.push(s);
            }
        }
    }
    let leaving: HashSet<OsString> = moves.iter().filter(|m| !m.2).map(|m| key(&m.0)).chain(orphans.iter().map(|o| key(o))).collect();
    if let Some(m) = moves.iter().find(|m| !leaving.contains(&key(&m.1)) && exists(&m.1)) {
        return Err(crate::i18n::tf("rename.taken", &[&crate::media::folder::file_name(&m.1)]));
    }
    // a new name may still belong to another file of the set: go through
    // temporary names then
    let chained = moves.iter().any(|m| key(&m.0) != key(&m.1) && leaving.contains(&key(&m.1)));
    let temp = |i: usize, p: &Path| p.with_file_name(format!(".{i}-{}.lumeo-tmp", crate::media::folder::file_name(p)));
    let op = |from: &Path, to: PathBuf, copy: bool| if copy { Op::Copy(from.into(), to) } else { Op::Move(from.into(), to) };
    let mut ops: Vec<Op> = Vec::new();
    for (i, (from, to, copy)) in moves.iter().enumerate() {
        ops.push(op(from, if chained { temp(i, from) } else { to.clone() }, *copy));
    }
    let bin: Vec<PathBuf> = orphans.iter().enumerate().map(|(i, o)| temp(moves.len() + i, o)).collect();
    ops.extend(orphans.iter().zip(&bin).map(|(o, b)| op(o, b.clone(), false)));
    if chained {
        ops.extend(moves.iter().enumerate().map(|(i, (from, to, _))| op(&temp(i, from), to.clone(), false)));
    }
    all_or_none(&ops).map_err(|e| e.to_string())?;
    for b in bin {
        let _ = std::fs::remove_file(b);
    }
    let gone = targets.into_iter().filter(|(a, b)| a != b).map(|(a, b)| (a, Some(b))).collect();
    Ok(Report { photos: photos.len(), gone, ..Default::default() })
}

// ---------------------------------------------------------------- export

pub struct JpegSet {
    pub photos: Vec<(PathBuf, Mark)>,
    pub dir: PathBuf,
    pub quality: u8,
    /// Longest side in pixels; never enlarged.
    pub side: Option<u32>,
}

pub fn fit_side(w: u32, h: u32, side: Option<u32>) -> Option<(u32, u32)> {
    let long = w.max(h);
    let side = side.filter(|s| *s > 0 && *s < long)?;
    let f = |v: u32| ((v as u64 * side as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    Some((f(w), f(h)))
}

/// Save photos as JPEG files with their EXIF data, colour profile and rating.
pub fn export_jpeg(set: &JpegSet, step: &(dyn Fn(usize) -> bool + Sync)) -> Report {
    let mut out = Report::default();
    if let Err(e) = std::fs::create_dir_all(&set.dir) {
        out.failed.push((set.dir.clone(), e.to_string()));
        return out;
    }
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let names: Mutex<HashSet<OsString>> = Default::default();
    let report = Mutex::new(out);
    let work = || {
        while step(done.load(Ordering::Relaxed)) {
            let Some((src, mark)) = set.photos.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
            let stem = stem_of(src);
            let mut n = 1;
            let dst = {
                let mut names = names.lock().unwrap();
                loop {
                    let p = set.dir.join(if n == 1 { format!("{stem}.jpg") } else { format!("{stem} ({n}).jpg") });
                    if !exists(&p) && names.insert(key(&p)) {
                        break p;
                    }
                    n += 1;
                }
            };
            // a damaged file must not end the whole export
            let one = std::panic::AssertUnwindSafe(|| export_one(src, &dst, *mark, set));
            let r = std::panic::catch_unwind(one).unwrap_or_else(|_| Err("damaged file".into()));
            let mut out = report.lock().unwrap();
            match r {
                Ok(()) => {
                    out.photos += 1;
                    out.numbered += (n > 1) as usize;
                }
                Err(e) => out.failed.push((src.clone(), e)),
            }
            done.fetch_add(1, Ordering::Relaxed);
        }
    };
    // a developed RAW file takes a lot of memory: two at a time at most
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        if cores >= 4 && set.photos.len() > 1 {
            s.spawn(work);
        }
        work();
    });
    report.into_inner().unwrap()
}

fn export_one(src: &Path, dst: &Path, mark: Mark, set: &JpegSet) -> Result<(), String> {
    let mut img = crate::media::decode::decode(src, Stage::Full)?;
    img.frames.truncate(1);
    let look = develop::read(src).unwrap_or_default();
    let ops = look.ops_for((img.width, img.height));
    if !ops.is_empty() {
        img = crate::edit::apply_ops(&img, &ops)?;
    }
    let mut adjust = look.adjust;
    if let Some((w, h)) = fit_side(img.width, img.height, set.side) {
        // made for the pixels of the full size
        if adjust.has_detail() {
            let only = Adjust { sharpness: adjust.sharpness, noise: adjust.noise, ..Default::default() };
            for f in &mut img.frames {
                f.px = crate::edit::corrected(&f.px, img.width, &only, &[]);
            }
            adjust = adjust.without_detail();
        }
        img = crate::edit::apply_ops(&img, &[EditOp::Resize { w, h }])?;
    }
    let info = img.info.clone();
    crate::edit::save_image(SaveJob { image: img.into(), adjust, curve: look.curve, info, quality: set.quality, path: dst.into() })?;
    if !mark.is_none() {
        if let Err(e) = marks::write(dst, mark) {
            log::warn!("rating {}: {e}", dst.display());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- tone and colour

/// Write tone and colour into photos that can't keep them aside. The files as
/// they were go to the trash.
pub fn adjust(photos: &[Photo], a: &Adjust, curve: &[(f32, f32)], quality: u8, step: Step) -> Report {
    adjust_with(photos, a, curve, quality, step, &crate::platform::move_to_trash)
}

fn adjust_with(photos: &[Photo], a: &Adjust, curve: &[(f32, f32)], quality: u8, step: Step, bin: &dyn Fn(&Path) -> Result<(), String>) -> Report {
    let mut out = Report::default();
    for (i, p) in photos.iter().enumerate() {
        if !step(i) {
            break;
        }
        let one = std::panic::AssertUnwindSafe(|| adjust_one(&p.path, a, curve, quality, bin));
        match std::panic::catch_unwind(one).unwrap_or_else(|_| Err("damaged file".into())) {
            Ok(()) => {
                out.photos += 1;
                out.changed.push(p.path.clone());
            }
            Err(e) => out.failed.push((p.path.clone(), e)),
        }
    }
    out
}

fn adjust_one(path: &Path, a: &Adjust, curve: &[(f32, f32)], quality: u8, bin: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), String> {
    let ext = ext_of(path);
    // an icon would lose its larger sizes
    if !crate::edit::can_write(&ext) || ext == "ico" {
        return Err(crate::i18n::tf("adjust.format", &[&ext]));
    }
    let img = crate::media::decode::decode(path, Stage::Full)?;
    let info = img.info.clone();
    let xmp = marks::packet(path);
    let data = crate::edit::encode_image(SaveJob { image: img.into(), adjust: *a, curve: curve.to_vec(), info, quality, path: path.into() })?;
    let tmp = path.with_file_name(format!(".{}.lumeo-tmp", crate::media::folder::file_name(path)));
    let put = || -> Result<(), String> {
        std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
        bin(path)?;
        rename_new(&tmp, path).map_err(|e| e.to_string())
    };
    if let Err(e) = put() {
        // with the old file in the trash the new one is all there is
        if exists(path) {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(e);
    }
    if let Some(Err(e)) = xmp.map(|x| marks::put_packet(path, &x)) {
        log::warn!("XMP of {}: {e}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("lumeo-files-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn put(&self, names: &[&str]) {
            for n in names {
                let p = self.0.join(n);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, n).unwrap();
            }
        }
        fn list(&self, sub: &str) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(self.0.join(sub)).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().into_string().unwrap()).collect();
            v.sort();
            v
        }
        fn text(&self, n: &str) -> String {
            std::fs::read_to_string(self.0.join(n)).unwrap()
        }
        fn photo(&self, path: &str, pair: Option<&str>) -> Photo {
            Photo { path: self.0.join(path), pair: pair.map(|p| self.0.join(p)) }
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn go(_: usize) -> bool {
        true
    }
    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn deleting_takes_pairs_and_sidecars() {
        let d = Dir::new("trash");
        d.put(&["a.jpg", "a.arw", "a.xmp", "b.arw", "b.dng", "b.xmp", "c.jpg", "d.jpg"]);
        let bin = |p: &Path| if p.ends_with("c.jpg") { Err("locked".to_string()) } else { std::fs::remove_file(p).map_err(|e| e.to_string()) };
        let list = [d.photo("a.jpg", Some("a.arw")), d.photo("b.arw", None), d.photo("c.jpg", None)];
        let r = trash_with(&list, &mut go, &bin);
        assert_eq!((r.photos, r.gone.len(), r.failed.len()), (2, 3, 1));
        // b.dng still needs b.xmp
        assert_eq!(d.list(""), ["b.dng", "b.xmp", "c.jpg", "d.jpg"]);
        let r = trash_with(&[d.photo("b.dng", None), d.photo("d.jpg", None)], &mut |i| i < 1, &bin);
        assert_eq!((r.photos, d.list("")), (1, names(&["c.jpg", "d.jpg"])), "stopped after the first");
    }

    /// The real recycle bin, from a background thread as in the program.
    #[test]
    #[cfg(windows)]
    fn recycle_bin() {
        let d = Dir::new("bin");
        d.put(&["a.jpg", "a.arw", "a.xmp", "b.jpg"]);
        let list = [d.photo("a.jpg", Some("a.arw"))];
        let r = std::thread::spawn(move || trash(&list, &mut go)).join().unwrap();
        assert_eq!((r.photos, r.failed.len()), (1, 0), "{:?}", r.failed);
        assert_eq!(d.list(""), ["b.jpg"]);
    }

    #[test]
    fn adjusting_keeps_the_old_file_in_the_trash() {
        let d = Dir::new("adjust");
        d.put(&["b.heic", "bin/x"]);
        image::RgbImage::from_pixel(32, 32, image::Rgb([60, 60, 60])).save(d.0.join("a.jpg")).unwrap();
        marks::write(&d.0.join("a.jpg"), Mark { rating: 4, pick: 1, edits: false }).unwrap();
        let old = std::fs::read(d.0.join("a.jpg")).unwrap();
        let bin = |p: &Path| std::fs::rename(p, d.0.join("bin").join(p.file_name().unwrap())).map_err(|e| e.to_string());
        let (a, curve) = (Adjust { exposure: 1.0, ..Default::default() }, crate::edit::IDENTITY_CURVE);
        let list = [d.photo("a.jpg", None), d.photo("b.heic", None)];
        let r = adjust_with(&list, &a, &curve, 90, &mut go, &bin);
        assert_eq!((r.photos, r.failed.len(), &r.changed[..]), (1, 1, &[d.0.join("a.jpg")][..]));
        assert_eq!(std::fs::read(d.0.join("bin/a.jpg")).unwrap(), old);
        assert!(image::open(d.0.join("a.jpg")).unwrap().to_rgb8().get_pixel(9, 9).0[0] > 75);
        assert_eq!(marks::read(&d.0.join("a.jpg")).rating, 4);
        // no trash, no change
        let r = adjust_with(&list[..1], &a, &curve, 90, &mut go, &|_| Err("no".into()));
        assert_eq!((r.photos, r.failed.len()), (0, 1));
        assert_eq!(d.list(""), ["a.jpg", "b.heic"]);
    }

    #[test]
    fn copying_numbers_the_whole_photo() {
        let d = Dir::new("copy");
        d.put(&["a.JPG", "a.ARW", "a.xmp", "b.tif", "b.tif.xmp", "to/a.ARW"]);
        let list = [d.photo("a.JPG", Some("a.ARW")), d.photo("b.tif", None)];
        let r = transfer(&list, &d.0.join("to"), false, &mut go);
        assert_eq!((r.photos, r.numbered, r.copies.len(), r.gone.len(), r.failed.len()), (2, 1, 3, 0, 0));
        assert_eq!(d.list("to"), ["a (2).ARW", "a (2).JPG", "a (2).xmp", "a.ARW", "b.tif", "b.tif.xmp"]);
        assert_eq!((d.text("to/a.ARW"), d.text("to/a (2).ARW")), ("to/a.ARW".into(), "a.ARW".into()));
        assert_eq!(d.list(""), ["a.ARW", "a.JPG", "a.xmp", "b.tif", "b.tif.xmp"]);
        let time = |p: &str| std::fs::metadata(d.0.join(p)).unwrap().modified().unwrap();
        assert_eq!(time("b.tif"), time("to/b.tif"));
        // into its own folder: a second copy
        transfer(&list[1..], &d.0, false, &mut go);
        assert!(d.list("").contains(&"b (2).tif.xmp".to_string()));
    }

    #[test]
    fn moving() {
        let d = Dir::new("move");
        d.put(&["a.jpg", "a.arw", "a.xmp", "b.arw", "b.dng", "b.xmp", "c.jpg"]);
        let to = d.0.join("new/deep");
        let r = transfer(&[d.photo("a.jpg", Some("a.arw")), d.photo("b.arw", None)], &to, true, &mut go);
        assert_eq!((r.photos, r.gone.len()), (2, 3));
        assert_eq!(r.gone[0], (d.0.join("a.jpg"), Some(to.join("a.jpg"))));
        assert_eq!(d.list(""), ["b.dng", "b.xmp", "c.jpg"]);
        let r = transfer(&[d.photo("b.dng", None)], &to, true, &mut go);
        assert_eq!(r.numbered, 1, "that b.xmp may differ by now");
        assert_eq!(d.list(""), ["c.jpg"]);
        assert_eq!(d.list("new/deep"), ["a.arw", "a.jpg", "a.xmp", "b (2).dng", "b (2).xmp", "b.arw", "b.xmp"]);
        // both at once share it there too
        d.put(&["e.arw", "e.dng", "e.xmp"]);
        transfer(&[d.photo("e.arw", None), d.photo("e.dng", None)], &d.0.join("e"), true, &mut go);
        assert_eq!((d.list("e"), d.list("")), (names(&["e.arw", "e.dng", "e.xmp"]), names(&["c.jpg"])));
        // nowhere to go
        let r = transfer(&[d.photo("c.jpg", None)], &d.0, true, &mut go);
        assert_eq!((r.photos, r.gone.len(), d.list("")), (1, 0, names(&["c.jpg"])));
        let r = transfer(&[d.photo("nothing.jpg", None)], &to, true, &mut go);
        assert_eq!(r.failed.len(), 1);
    }

    #[test]
    fn moving_to_another_drive() {
        let d = Dir::new("across");
        d.put(&["a.jpg", "a.xmp", "b.jpg", "to/b.jpg"]);
        let m = |a: &str, b: &str| Op::Move(d.0.join(a), d.0.join(b));
        across(&[m("a.jpg", "to/a.jpg"), Op::Copy(d.0.join("a.xmp"), d.0.join("to/a.xmp"))]).unwrap();
        assert_eq!((d.list(""), d.list("to")), (names(&["a.xmp", "b.jpg"]), names(&["a.jpg", "a.xmp", "b.jpg"])));
        assert!(across(&[m("a.xmp", "to/c.xmp"), m("b.jpg", "to/b.jpg")]).is_err());
        assert_eq!((d.list(""), d.list("to")), (names(&["a.xmp", "b.jpg"]), names(&["a.jpg", "a.xmp", "b.jpg"])));
    }

    #[test]
    fn renaming() {
        let d = Dir::new("rename");
        d.put(&["a.jpg", "a.arw", "a.xmp", "b.jpg", "c.jpg", "e.arw", "e.dng", "e.xmp"]);
        let a = d.photo("a.jpg", Some("a.arw"));
        let b = d.photo("b.jpg", None);
        rename(&[a.clone()], &names(&["Море"])).unwrap();
        assert_eq!(d.list(""), ["b.jpg", "c.jpg", "e.arw", "e.dng", "e.xmp", "Море.arw", "Море.jpg", "Море.xmp"]);
        rename(&[d.photo("Море.jpg", Some("Море.arw"))], &names(&["a"])).unwrap();
        assert!(rename(&[b.clone()], &names(&["c"])).is_err(), "taken");
        assert!(rename(&[a.clone(), b.clone()], &names(&["x", "x"])).is_err(), "twice the same");
        assert_eq!(d.list("").len(), 8);
        // names go round
        let c = d.photo("c.jpg", None);
        let r = rename(&[a, b, c], &names(&["b", "c", "a"])).unwrap();
        assert_eq!(r.gone.len(), 4);
        assert_eq!(d.list(""), ["a.jpg", "b.arw", "b.jpg", "b.xmp", "c.jpg", "e.arw", "e.dng", "e.xmp"]);
        assert_eq!((d.text("a.jpg"), d.text("b.jpg"), d.text("b.xmp"), d.text("c.jpg")), ("c.jpg".into(), "a.jpg".into(), "a.xmp".into(), "b.jpg".into()));
        // a shared sidecar follows both
        rename(&[d.photo("e.arw", None)], &names(&["f"])).unwrap();
        assert_eq!(d.list("")[5..], ["e.dng", "e.xmp", "f.arw", "f.xmp"]);
        d.put(&["g.arw", "g.dng", "g.xmp"]);
        rename(&[d.photo("g.arw", None), d.photo("g.dng", None)], &names(&["h", "i"])).unwrap();
        assert_eq!(d.list("")[9..], ["h.arw", "h.xmp", "i.dng", "i.xmp"]);
    }

    #[test]
    fn a_failed_rename_changes_nothing() {
        let d = Dir::new("undo");
        d.put(&["a.jpg", "b.jpg", "c.jpg"]);
        std::fs::remove_file(d.0.join("c.jpg")).unwrap();
        let list = [d.photo("a.jpg", None), d.photo("b.jpg", None), d.photo("c.jpg", None)];
        assert!(rename(&list, &names(&["b", "a", "x"])).is_err());
        assert!(rename(&list, &names(&["1", "2", "3"])).is_err());
        assert_eq!((d.list(""), d.text("a.jpg")), (names(&["a.jpg", "b.jpg"]), "a.jpg".into()));
    }

    #[test]
    fn patterns() {
        let old = names(&["IMG_7", "IMG_#8"]);
        assert_eq!(pattern_names("Отпуск_###", 1, &old), ["Отпуск_001", "Отпуск_002"]);
        assert_eq!(pattern_names("Отпуск", 9, &old), ["Отпуск_009", "Отпуск_010"]);
        assert_eq!(pattern_names("# *", 9, &old), ["9 IMG_7", "10 IMG_#8"]);
        assert_eq!(pattern_names("Крым *", 1, &old), ["Крым IMG_7", "Крым IMG_#8"]);
        assert_eq!(check_name("Отпуск 1.5"), None);
        for bad in ["", "  ", "a/b", "a:b", "con", "COM1.x", "a\tb"] {
            assert!(check_name(bad).is_some(), "{bad:?}");
        }
        assert_eq!(check_name("COM10"), None);
    }

    #[test]
    fn exporting() {
        let d = Dir::new("jpeg");
        let img = image::RgbaImage::from_fn(300, 200, |x, _| if x < 150 { image::Rgba([200, 30, 30, 255]) } else { image::Rgba([0, 0, 0, 0]) });
        img.save(d.0.join("a.png")).unwrap();
        d.put(&["broken.jpg", "out/a.jpg"]);
        let photos = vec![(d.0.join("a.png"), Mark { rating: 4, pick: 1, edits: false }), (d.0.join("broken.jpg"), Mark::default())];
        let set = JpegSet { photos, dir: d.0.join("out"), quality: 90, side: Some(150) };
        let r = export_jpeg(&set, &|_| true);
        assert_eq!((r.photos, r.numbered, r.failed.len()), (1, 1, 1));
        assert_eq!(d.list("out"), ["a (2).jpg", "a.jpg"]);
        let made = d.0.join("out/a (2).jpg");
        let px = image::open(&made).unwrap().into_rgb8();
        assert_eq!(px.dimensions(), (150, 100));
        assert!(px.get_pixel(140, 50).0.iter().all(|c| *c > 240), "transparent parts turn white");
        assert_eq!(marks::read(&made), Mark { rating: 4, pick: 1, edits: false });
        assert_eq!(fit_side(6000, 4000, Some(2048)), Some((2048, 1365)));
        assert_eq!(fit_side(800, 600, Some(2048)), None);
        assert_eq!(export_jpeg(&set, &|_| false).photos, 0);
    }
}
