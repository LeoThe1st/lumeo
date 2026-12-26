//! Star ratings and pick/reject flags, kept in XMP where Lightroom, Bridge and
//! Camera Raw look for them: inside JPEG and PNG files, and in a sidecar next
//! to everything else (`photo.xmp` for a RAW file, `photo.tif.xmp` for other
//! formats).

use super::folder::Entry;
use super::{MediaKind, ext_of, kind_of};
use std::collections::HashMap;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
/// Lightroom Classic 13.2 and later keep flags here: `pick` is 1, 0 or -1.
const NS_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
/// What this program adds itself: the corrections of RAW files.
const NS_OWN: &str = "https://github.com/LeoThe1st/lumeo/xmp/1.0/";
const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    /// Stars, 0 to 5.
    pub rating: u8,
    /// 1 = picked, -1 = rejected.
    pub pick: i8,
    /// A RAW file with corrections kept next to it, see [`super::develop`].
    pub edits: bool,
}

impl Mark {
    /// No stars and no flag.
    pub fn is_none(&self) -> bool {
        self.rating == 0 && self.pick == 0
    }
}

/// What a key or a button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Rating(u8),
    Pick(i8),
}

impl Change {
    /// Clicking the star or flag that is already set takes it off. Keys only
    /// set: pressing P twice must not lose a pick.
    pub fn clicked(self, m: Mark) -> Change {
        match self {
            Change::Rating(r) if m.rating == r => Change::Rating(0),
            Change::Pick(p) if m.pick == p => Change::Pick(0),
            c => c,
        }
    }
    pub fn apply(self, m: Mark) -> Mark {
        match self {
            Change::Rating(rating) => Mark { rating, ..m },
            Change::Pick(pick) => Mark { pick, ..m },
        }
    }
}

/// Which photos are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// At least this many stars.
    pub rating: u8,
    pub pick: Option<i8>,
}

impl Filter {
    pub fn is_none(&self) -> bool {
        *self == Filter::default()
    }
    pub fn matches(&self, m: Mark) -> bool {
        m.rating >= self.rating && self.pick.is_none_or(|p| p == m.pick)
    }
}

/// Marks known to the UI. They are read in the background after a folder is
/// listed and arrive in portions.
#[derive(Default)]
pub struct Marks {
    map: HashMap<PathBuf, Mark>,
    /// When the user last changed a mark: a file read earlier must not undo it.
    edited: HashMap<PathBuf, u64>,
    serial: u64,
}

impl Marks {
    pub fn get(&self, path: &Path) -> Mark {
        self.map.get(path).copied().unwrap_or_default()
    }

    /// The mark of a photo in a list. Other programs may have marked only one
    /// file of a RAW+JPEG pair (Lightroom writes just the RAW's sidecar).
    pub fn of(&self, path: &Path, pair: Option<&Path>) -> Mark {
        let m = self.get(path);
        match pair {
            // corrections belong to the file that is shown
            Some(p) if m.is_none() => Mark { edits: m.edits, ..self.get(p) },
            _ => m,
        }
    }

    /// Pass this to [`Marks::merge`] with whatever is read from now on.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn set(&mut self, path: &Path, m: Mark) {
        self.serial += 1;
        self.edited.insert(path.to_path_buf(), self.serial);
        // the mark may come from the other file of a pair
        let m = Mark { edits: self.get(path).edits, ..m };
        self.map.insert(path.to_path_buf(), m);
    }

    /// Returns whether this is news.
    pub fn set_edits(&mut self, path: &Path, edits: bool) -> bool {
        self.serial += 1;
        self.edited.insert(path.to_path_buf(), self.serial);
        let old = self.get(path);
        self.map.insert(path.to_path_buf(), Mark { edits, ..old });
        old.edits != edits
    }

    /// Files have new names, or copies.
    pub fn follow(&mut self, gone: &[(PathBuf, Option<PathBuf>)], copies: &[(PathBuf, PathBuf)]) {
        self.serial += 1;
        let moved = gone.iter().filter_map(|(a, b)| Some((a, b.as_ref()?))).chain(copies.iter().map(|(a, b)| (a, b)));
        let new: Vec<(PathBuf, Mark)> = moved.map(|(a, b)| (b.clone(), self.get(a))).collect();
        for (p, _) in gone {
            self.map.remove(p);
            self.edited.remove(p);
        }
        let mut cache = CACHE.lock().unwrap();
        for p in gone.iter().map(|g| &g.0).chain(new.iter().map(|n| &n.0)) {
            cache.remove(p);
        }
        for (p, m) in new {
            self.edited.insert(p.clone(), self.serial);
            self.map.insert(p, m);
        }
    }

    /// Take over marks read from disk. Returns whether anything changed.
    pub fn merge(&mut self, read: Vec<(PathBuf, Mark)>, serial: u64) -> bool {
        let mut changed = false;
        for (p, m) in read {
            if self.edited.get(&p).is_some_and(|s| *s > serial) || self.get(&p) == m {
                continue;
            }
            changed = true;
            self.map.insert(p, m);
        }
        changed
    }
}

// ---------------------------------------------------------------- files

pub fn supported(path: &Path) -> bool {
    kind_of(path).is_some_and(|k| k.is_image())
}

fn is_embedded(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "jpe" | "jfif" | "png")
}

/// Where the XMP of a file that can't carry it inside is kept.
pub fn sidecar(path: &Path) -> PathBuf {
    if kind_of(path) == Some(MediaKind::Raw) {
        path.with_extension("xmp")
    } else {
        let mut n = path.as_os_str().to_os_string();
        n.push(".xmp");
        n.into()
    }
}

pub fn read(path: &Path) -> Mark {
    let packet = match ext_of(path).as_str() {
        "png" => png_packet(path),
        e if is_embedded(e) => jpeg_packet(path),
        _ => std::fs::read(sidecar(path)).ok(),
    };
    let m = packet.and_then(|p| String::from_utf8(p).ok()).and_then(|x| parse(&x)).unwrap_or_default();
    Mark { edits: m.edits && kind_of(path) == Some(MediaKind::Raw), ..m }
}

/// The corrections kept next to a RAW file.
pub fn read_edits(path: &Path) -> Option<String> {
    let x = String::from_utf8(std::fs::read(sidecar(path)).ok()?).ok()?;
    let s = scan(&x)?;
    s.found.iter().find(|f| f.ns == NS_OWN).map(|f| x[f.value.clone()].trim().to_string()).filter(|v| !v.is_empty())
}

pub fn write_edits(path: &Path, edits: Option<&str>) -> Result<(), String> {
    change_sidecar(path, edits.is_some(), |x| set_props(x, &[(NS_OWN, "Edits", edits.map(str::to_string))]))
}

/// The XMP data inside a JPEG or PNG file.
pub fn packet(path: &Path) -> Option<String> {
    let p = match ext_of(path).as_str() {
        "png" => png_packet(path),
        e if is_embedded(e) => jpeg_packet(path),
        _ => None,
    };
    String::from_utf8(p?).ok()
}

/// Give a file that was written anew the XMP data it had before.
pub fn put_packet(path: &Path, packet: &str) -> Result<(), String> {
    // its pixels are upright now
    let mut x = packet.to_string();
    if let Some(at) = x.find("tiff:Orientation=\"").map(|i| i + 18) {
        if x.as_bytes().get(at + 1) == Some(&b'"') {
            x.replace_range(at..at + 1, "1");
        }
    }
    match ext_of(path).as_str() {
        "png" => change_png(path, |_| Ok(Some(x))),
        e if is_embedded(e) => change_jpeg(path, |_| Ok(Some(x))),
        _ => Ok(()),
    }
}

pub fn write(path: &Path, m: Mark) -> Result<(), String> {
    let embedded = |old: Option<&str>| match old {
        Some(x) => update_padded(x, m).map(Some),
        None if m.is_none() => Ok(None),
        None => Ok(Some(wrap(&new_packet(m)))),
    };
    match ext_of(path).as_str() {
        "png" => change_png(path, embedded),
        e if is_embedded(e) => change_jpeg(path, embedded),
        _ => change_sidecar(path, !m.is_none(), |x| update(x, m)),
    }
}

/// Change the sidecar of a file; `create` it if there is none.
fn change_sidecar(path: &Path, create: bool, change: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let side = sidecar(path);
    let new = match std::fs::read(&side) {
        Ok(b) => change(&String::from_utf8(b).map_err(|_| format!("{} is not a UTF-8 XMP file", side.display()))?)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let x = tidy(change(&bare())?);
            // Camera Raw checks which file the sidecar belongs to
            let raw = kind_of(path) == Some(MediaKind::Raw);
            if raw { x.replacen(" rdf:about=\"\"", &sidecar_for(&ext_of(path)), 1) } else { x }
        }
        Err(e) => return Err(e.to_string()),
    };
    crate::edit::write_atomic(&side, new.as_bytes())
}

fn sidecar_for(ext: &str) -> String {
    format!(
        " rdf:about=\"\"\n    xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n    photoshop:SidecarForExtension=\"{}\"",
        ext.to_uppercase()
    )
}

/// Date, size and sidecar date of a file when its mark was read.
type Stamp = (Option<SystemTime>, u64, Option<SystemTime>);

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (Stamp, Mark)>>> = LazyLock::new(Default::default);

/// Read the marks of a listing, handing them over in portions. Files that
/// haven't changed since the last time are not opened.
pub fn read_all(entries: &[Entry], mut deliver: impl FnMut(Vec<(PathBuf, Mark)>)) {
    // one directory listing instead of looking for every sidecar
    let mut sidecars: HashMap<PathBuf, Option<SystemTime>> = HashMap::new();
    let mut dirs: Vec<&Path> = entries.iter().filter_map(|e| e.path.parent()).collect();
    dirs.dedup();
    for f in dirs.into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
        let p = f.path();
        if ext_of(&p) == "xmp" {
            sidecars.insert(p, f.metadata().ok().and_then(|m| m.modified().ok()));
        }
    }
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.kind.is_image()) {
        let embedded = is_embedded(&ext_of(&e.path));
        let side = if embedded { None } else { sidecars.get(&sidecar(&e.path)).copied() };
        let stamp = (e.modified, e.size, side.flatten());
        let known = CACHE.lock().unwrap().get(&e.path).filter(|c| c.0 == stamp).map(|c| c.1);
        let mark = known.unwrap_or_else(|| {
            let m = if embedded || side.is_some() { read(&e.path) } else { Mark::default() };
            CACHE.lock().unwrap().insert(e.path.clone(), (stamp, m));
            m
        });
        out.push((e.path.clone(), mark));
        if out.len() == 200 {
            deliver(std::mem::take(&mut out));
        }
    }
    if !out.is_empty() {
        deliver(out);
    }
}

// ---------------------------------------------------------------- write queue

enum Queued {
    Mark(Mark),
    Edits(Option<String>),
}

/// What waits to be written. A newer mark replaces an older one.
static QUEUE: Mutex<Vec<(PathBuf, Queued)>> = Mutex::new(Vec::new());
static WRITER: Mutex<()> = Mutex::new(());
/// Corrections that are not in their files yet: they count, not the files.
static UNWRITTEN: LazyLock<Mutex<HashMap<PathBuf, Option<String>>>> = LazyLock::new(Default::default);

pub fn enqueue(path: &Path, m: Mark) {
    let mut q = QUEUE.lock().unwrap();
    q.retain(|(p, w)| p != path || !matches!(w, Queued::Mark(_)));
    q.push((path.to_path_buf(), Queued::Mark(m)));
}

pub fn enqueue_edits(path: &Path, edits: Option<String>) {
    let mut q = QUEUE.lock().unwrap();
    q.retain(|(p, w)| p != path || !matches!(w, Queued::Edits(_)));
    UNWRITTEN.lock().unwrap().insert(path.to_path_buf(), edits.clone());
    q.push((path.to_path_buf(), Queued::Edits(edits)));
}

/// The corrections of a RAW file, also when they are still being written.
pub fn current_edits(path: &Path) -> Option<String> {
    if let Some(e) = UNWRITTEN.lock().unwrap().get(path) {
        return e.clone();
    }
    read_edits(path)
}

/// Write what is queued, one file at a time, telling `done` how each went and
/// whether it was about corrections. Also called on exit, so nothing is lost.
pub fn flush(mut done: impl FnMut(PathBuf, bool, Result<(), String>)) {
    let _one = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let next = {
            let mut q = QUEUE.lock().unwrap();
            if q.is_empty() { None } else { Some(q.remove(0)) }
        };
        let Some((p, w)) = next else { return };
        let r = match &w {
            Queued::Mark(m) => write(&p, *m),
            Queued::Edits(e) => {
                let r = write_edits(&p, e.as_deref());
                let mut left = UNWRITTEN.lock().unwrap();
                // newer ones may have come meanwhile
                if left.get(&p) == Some(e) {
                    left.remove(&p);
                }
                r
            }
        };
        let edits = matches!(w, Queued::Edits(_));
        if let Err(e) = &r {
            log::warn!("{} {}: {e}", if edits { "corrections" } else { "rating" }, p.display());
        }
        CACHE.lock().unwrap().remove(&p);
        done(p, edits, r);
    }
}

// ---------------------------------------------------------------- XMP

struct Tag<'a> {
    start: usize,
    end: usize,
    name: &'a str,
    close: bool,
    empty: bool,
    /// Name, start of the attribute with the space before it, value.
    attrs: Vec<(&'a str, usize, std::ops::Range<usize>)>,
}

/// The next element tag at or after `at`, skipping text, comments,
/// declarations and CDATA. `None` at the end or when the markup is broken.
fn next_tag(x: &str, mut at: usize) -> Option<Tag<'_>> {
    let b = x.as_bytes();
    loop {
        let start = at + x.get(at..)?.find('<')?;
        let rest = &x[start..];
        let skip = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>"), ("<!", ">")].into_iter().find(|(a, _)| rest.starts_with(a));
        if let Some((_, end)) = skip {
            at = start + rest.find(end)? + end.len();
            continue;
        }
        let close = rest.starts_with("</");
        let mut i = start + 1 + close as usize;
        let name_at = i;
        while !matches!(b.get(i)?, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
            i += 1;
        }
        let mut tag = Tag { start, end: 0, name: &x[name_at..i], close, empty: false, attrs: Vec::new() };
        loop {
            let space = i;
            while b.get(i)?.is_ascii_whitespace() {
                i += 1;
            }
            match b[i] {
                b'>' => {
                    tag.end = i + 1;
                    return Some(tag);
                }
                b'/' => {
                    tag.empty = true;
                    i += 1;
                }
                _ => {
                    let n = i;
                    while !(b.get(i)?.is_ascii_whitespace() || b[i] == b'=') {
                        i += 1;
                    }
                    let name = &x[n..i];
                    while b.get(i)?.is_ascii_whitespace() || b[i] == b'=' {
                        i += 1;
                    }
                    let quote = b[i];
                    if quote != b'"' && quote != b'\'' {
                        return None;
                    }
                    let v = i + 1;
                    i = v + x[v..].find(quote as char)?;
                    tag.attrs.push((name, space, v..i));
                    i += 1;
                }
            }
        }
    }
}

/// A property found in a packet: what to cut to remove it, and its value.
struct Found {
    ns: &'static str,
    name: &'static str,
    whole: std::ops::Range<usize>,
    value: std::ops::Range<usize>,
}

const PROPS: [(&str, &str); 4] = [(NS_XMP, "Rating"), (NS_DM, "pick"), (NS_DM, "good"), (NS_OWN, "Edits")];

struct Scan {
    found: Vec<Found>,
    /// Where attributes can be added to the first description.
    insert: Option<usize>,
    /// Prefixes declared there.
    scope: HashMap<String, String>,
    /// Where a description can be added when there is none.
    rdf_end: Option<usize>,
}

/// Find our properties among the top-level ones. `None` if this isn't RDF.
fn scan(x: &str) -> Option<Scan> {
    let mut out = Scan { found: Vec::new(), insert: None, scope: HashMap::new(), rdf_end: None };
    // open elements with the namespace prefixes they declare
    let mut stack: Vec<(&str, HashMap<String, String>)> = Vec::new();
    let resolve = |stack: &[(&str, HashMap<String, String>)], name: &str| -> (String, String) {
        let (p, l) = name.split_once(':').unwrap_or(("", name));
        let ns = stack.iter().rev().find_map(|(_, m)| m.get(p)).cloned().unwrap_or_default();
        (ns, l.to_string())
    };
    let known = |(ns, l): &(String, String)| PROPS.into_iter().find(|p| p.0 == ns && p.1 == l);
    let mut rdf_depth = None;
    let mut element: Option<(usize, usize, (&'static str, &'static str))> = None;
    let mut at = 0;
    while let Some(t) = next_tag(x, at) {
        at = t.end;
        if t.close {
            let (name, _) = stack.pop()?;
            if name != t.name {
                return None;
            }
            if rdf_depth == Some(stack.len()) {
                out.rdf_end = Some(t.start);
                return Some(out);
            }
            if let Some((start, inner, (ns, name))) = element.take_if(|_| rdf_depth.is_some_and(|d| stack.len() == d + 2)) {
                out.found.push(Found { ns, name, whole: start..t.end, value: inner..t.start });
            }
            continue;
        }
        let ns = t.attrs.iter().filter_map(|(n, _, v)| {
            let p = n.strip_prefix("xmlns:").or(if *n == "xmlns" { Some("") } else { None })?;
            Some((p.to_string(), x[v.clone()].to_string()))
        });
        stack.push((t.name, ns.collect()));
        let depth = stack.len() - 1;
        let full = resolve(&stack, t.name);
        match rdf_depth {
            None if full.0 == NS_RDF && full.1 == "RDF" => rdf_depth = Some(depth),
            Some(d) if depth == d + 1 && full.0 == NS_RDF && full.1 == "Description" => {
                if out.insert.is_none() {
                    out.insert = Some(t.start + 1 + t.name.len());
                    for (_, m) in &stack {
                        out.scope.extend(m.clone());
                    }
                }
                for (n, from, v) in &t.attrs {
                    if let Some((ns, name)) = known(&resolve(&stack, n)).filter(|_| n.contains(':')) {
                        out.found.push(Found { ns, name, whole: *from..v.end + 1, value: v.clone() });
                    }
                }
            }
            Some(d) if depth == d + 2 => {
                if let Some(p) = known(&full) {
                    if t.empty {
                        out.found.push(Found { ns: p.0, name: p.1, whole: t.start..t.end, value: t.end..t.end });
                    } else {
                        element = Some((t.start, t.end, p));
                    }
                }
            }
            _ => {}
        }
        if t.empty {
            stack.pop();
            if rdf_depth == Some(depth) {
                return None; // <rdf:RDF/>
            }
        }
    }
    None
}

fn parse(x: &str) -> Option<Mark> {
    let s = scan(x)?;
    let get = |n: &str| s.found.iter().find(|f| f.name == n).map(|f| x[f.value.clone()].trim());
    let stars = get("Rating").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let mut pick = get("pick").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0).clamp(-1.0, 1.0) as i8;
    // Bridge writes a rejected photo as a rating of -1
    if stars < 0.0 && pick == 0 {
        pick = -1;
    }
    Some(Mark { rating: stars.clamp(0.0, 5.0) as u8, pick, edits: get("Edits").is_some_and(|v| !v.is_empty()) })
}

/// Change the marks in a packet and leave everything else as it is.
fn update(x: &str, m: Mark) -> Result<String, String> {
    let s = scan(x).ok_or(BAD_XMP)?;
    let good = match m.pick {
        1 => Some("true"),
        -1 => Some("false"),
        _ => None,
    };
    let had = |n: &str| s.found.iter().any(|f| f.name == n);
    let pick = (m.pick != 0 || had("pick")).then(|| m.pick.to_string());
    let values = [
        (NS_XMP, "Rating", Some(m.rating.to_string())),
        (NS_DM, "pick", pick),
        (NS_DM, "good", good.map(str::to_string)),
    ];
    set_props(x, &values)
}

const BAD_XMP: &str = "the XMP data can't be read, so it was left alone";

/// Set properties of a packet, or remove those without a value.
fn set_props(x: &str, values: &[(&'static str, &'static str, Option<String>)]) -> Result<String, String> {
    let s = scan(x).ok_or(BAD_XMP)?;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut add = String::new();
    let mut declared: HashMap<String, String> = s.scope.clone();
    for (ns, name, value) in values {
        let mut placed = false;
        for f in s.found.iter().filter(|f| f.ns == *ns && f.name == *name) {
            match value {
                Some(v) if !placed && !(f.value.is_empty() && f.value.start == f.whole.end) => {
                    edits.push((f.value.clone(), v.clone()));
                    placed = true;
                }
                _ => edits.push((f.whole.clone(), String::new())),
            }
        }
        let Some(v) = value.as_ref().filter(|_| !placed) else { continue };
        let known = declared.iter().find(|(p, n)| n == ns && !p.is_empty()).map(|(p, _)| p.clone());
        let prefix = known.unwrap_or_else(|| {
            let usual = match *ns {
                NS_XMP => "xmp",
                NS_DM => "xmpDM",
                _ => "lumeo",
            };
            let p = if declared.contains_key(usual) { format!("{usual}Lumeo") } else { usual.to_string() };
            add.push_str(&format!("\n    xmlns:{p}=\"{ns}\""));
            declared.insert(p.clone(), ns.to_string());
            p
        });
        add.push_str(&format!("\n    {prefix}:{name}=\"{v}\""));
    }
    if !add.is_empty() {
        match (s.insert, s.rdf_end) {
            (Some(at), _) => edits.push((at..at, add)),
            (None, Some(at)) => edits.push((at..at, format!("<lr:Description xmlns:lr=\"{NS_RDF}\" lr:about=\"\"{add}/>"))),
            _ => return Err(BAD_XMP.into()),
        }
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
    let mut out = x.to_string();
    for (r, v) in edits {
        out.replace_range(r, &v);
    }
    // never write what we couldn't read back
    let s = scan(&out).ok_or(BAD_XMP)?;
    let same = |(ns, name, v): &(&str, &str, Option<String>)| {
        let got = s.found.iter().find(|f| f.ns == *ns && f.name == *name).map(|f| &out[f.value.clone()]);
        got == v.as_deref()
    };
    if values.iter().all(same) { Ok(out) } else { Err(BAD_XMP.into()) }
}

fn bare() -> String {
    format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\n  <rdf:Description rdf:about=\"\"/>\n </rdf:RDF>\n</x:xmpmeta>\n")
}

fn new_packet(m: Mark) -> String {
    tidy(update(&bare(), m).expect("own packet"))
}

/// Attributes go after rdf:about, as Adobe writes them.
fn tidy(body: String) -> String {
    let (about, rest) = (" rdf:about=\"\"", body.replacen(" rdf:about=\"\"", "", 1));
    rest.replacen("<rdf:Description", &format!("<rdf:Description{about}"), 1)
}

/// `<?xpacket?>` wrapper used inside files, with room to grow in place.
fn wrap(body: &str) -> String {
    format!("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n{body}{}\n<?xpacket end=\"w\"?>", padding(2048))
}

fn padding(n: usize) -> String {
    let mut s = String::with_capacity(n);
    while s.len() < n {
        s.push_str(if (s.len() + 1) % 100 == 0 { "\n" } else { " " });
    }
    s
}

/// The updated packet, exactly as long as before when its padding allows it.
fn update_padded(old: &str, m: Mark) -> Result<String, String> {
    let mut new = update(old, m)?;
    let Some(end) = new.rfind("<?xpacket end") else { return Ok(new) };
    if new.len() < old.len() {
        new.insert_str(end, &padding(old.len() - new.len()));
    } else {
        let extra = new.len() - old.len();
        let blank = new[..end].len() - new[..end].trim_end().len();
        if blank >= extra {
            new.replace_range(end - extra..end, "");
        } else {
            new.insert_str(end, &padding(2048));
        }
    }
    Ok(new)
}

// ---------------------------------------------------------------- JPEG

const JPEG_XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

struct Segment {
    marker: u8,
    /// Offset of the 0xFF byte.
    start: u64,
    /// First bytes of the payload (all of it for XMP).
    data: Vec<u8>,
    end: u64,
}

/// Header segments up to the image data.
fn jpeg_segments(r: &mut (impl Read + Seek)) -> Option<Vec<Segment>> {
    let mut b2 = [0u8; 2];
    r.read_exact(&mut b2).ok()?;
    if b2 != [0xff, 0xd8] {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 2u64;
    loop {
        r.read_exact(&mut b2).ok()?;
        if b2[0] != 0xff {
            return None;
        }
        let start = at;
        let marker = b2[1];
        if marker == 0xff {
            // a fill byte before the marker
            at += 1;
            r.seek(SeekFrom::Current(-1)).ok()?;
            continue;
        }
        if marker == 0xda || marker == 0xd9 {
            out.push(Segment { marker, start, data: Vec::new(), end: start });
            return Some(out);
        }
        r.read_exact(&mut b2).ok()?;
        let len = (u16::from_be_bytes(b2) as u64).checked_sub(2)?;
        let head = if marker == 0xe1 { len } else { len.min(16) };
        let mut data = vec![0u8; head as usize];
        r.read_exact(&mut data).ok()?;
        r.seek(SeekFrom::Current((len - head) as i64)).ok()?;
        at = start + 4 + len;
        out.push(Segment { marker, start, data, end: at });
    }
}

fn is_xmp(s: &Segment) -> bool {
    s.marker == 0xe1 && s.data.starts_with(JPEG_XMP)
}

fn jpeg_packet(path: &Path) -> Option<Vec<u8>> {
    let mut r = BufReader::new(std::fs::File::open(path).ok()?);
    let segs = jpeg_segments(&mut r)?;
    segs.into_iter().find(is_xmp).map(|s| s.data[JPEG_XMP.len()..].to_vec())
}

/// What takes the place of the XMP data in a file, given the old; `None`
/// leaves the file alone.
type NewPacket = Result<Option<String>, String>;

fn change_jpeg(path: &Path, change: impl FnOnce(Option<&str>) -> NewPacket) -> Result<(), String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let segs = jpeg_segments(&mut BufReader::new(&mut f)).ok_or("not a JPEG file")?;
    let old = segs.iter().find(|s| is_xmp(s));
    let text = old.map(|s| std::str::from_utf8(&s.data[JPEG_XMP.len()..])).transpose().map_err(|_| "the XMP data is not UTF-8")?;
    let Some(packet) = change(text)? else { return Ok(()) };
    if let Some(s) = old.filter(|_| text.is_some_and(|t| t.len() == packet.len())) {
        drop(f);
        return patch(path, s.start + 4 + JPEG_XMP.len() as u64, packet.as_bytes());
    }
    let len = packet.len() + JPEG_XMP.len() + 2;
    let len = u16::try_from(len).map_err(|_| "no room for XMP data in this file")?;
    // Files with several pictures (APP2 "MPF") hold offsets counted from
    // that segment: whatever follows it must keep its distance.
    let mpf = segs.iter().position(|s| s.marker == 0xe2 && s.data.starts_with(b"MPF\0"));
    let (cut, at) = match old {
        Some(s) => {
            if mpf.is_some_and(|i| segs[i].start < s.start) {
                return Err("no room for XMP data in this file".into());
            }
            (s.end - s.start, s.start)
        }
        // after JFIF and EXIF
        None => {
            let lead = |s: &&Segment| s.marker == 0xe0 || s.marker == 0xe1 && s.data.starts_with(b"Exif\0");
            (0, segs.iter().take_while(lead).last().map_or(2, |s| s.end))
        }
    };
    drop(f);
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(data.len() + packet.len() + 64);
    out.extend_from_slice(&data[..at as usize]);
    out.extend_from_slice(&[0xff, 0xe1]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(JPEG_XMP);
    out.extend_from_slice(packet.as_bytes());
    out.extend_from_slice(&data[(at + cut) as usize..]);
    replace(path, &out)
}

/// Overwrite bytes of a file in place, keeping its date: a rating is not a new
/// version of the photo, and sorting by date must not move it.
fn patch(path: &Path, at: u64, bytes: &[u8]) -> Result<(), String> {
    let go = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        let date = f.metadata()?.modified();
        f.seek(SeekFrom::Start(at))?;
        f.write_all(bytes)?;
        f.flush()?;
        if let Ok(d) = date {
            f.set_modified(d)?;
        }
        Ok(())
    };
    go().map_err(|e| e.to_string())
}

/// Replace a file, keeping its date.
fn replace(path: &Path, data: &[u8]) -> Result<(), String> {
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if md.permissions().readonly() {
        return Err("the file is read-only".into());
    }
    crate::edit::write_atomic(path, data)?;
    if let (Ok(d), Ok(f)) = (md.modified(), std::fs::OpenOptions::new().write(true).open(path)) {
        let _ = f.set_modified(d);
    }
    Ok(())
}

// ---------------------------------------------------------------- PNG

const PNG_SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Keyword, no compression, no language, no translated keyword.
const PNG_XMP: &[u8] = b"XML:com.adobe.xmp\0\0\0\0\0";
const PNG_KEY: &[u8] = b"XML:com.adobe.xmp\0";

fn png_packet(path: &Path) -> Option<Vec<u8>> {
    let mut r = BufReader::new(std::fs::File::open(path).ok()?);
    let mut sig = [0u8; 8];
    r.read_exact(&mut sig).ok()?;
    if sig != PNG_SIG {
        return None;
    }
    loop {
        let mut head = [0u8; 8];
        r.read_exact(&mut head).ok()?;
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        if &head[4..] == b"iTXt" && len < 16 << 20 {
            let mut data = vec![0u8; len];
            r.read_exact(&mut data).ok()?;
            if let Some(x) = data.strip_prefix(PNG_XMP) {
                return Some(x.to_vec());
            }
            r.seek_relative(4).ok()?;
        } else if &head[4..] == b"IEND" {
            return None;
        } else {
            r.seek_relative(len as i64 + 4).ok()?;
        }
    }
}

fn change_png(path: &Path, change: impl FnOnce(Option<&str>) -> NewPacket) -> Result<(), String> {
    const BAD: &str = "not a PNG file";
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if !data.starts_with(PNG_SIG) {
        return Err(BAD.into());
    }
    let (mut at, mut after_header, mut old) = (8usize, 0usize, None);
    while at + 12 <= data.len() {
        let len = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let end = at.checked_add(12 + len).filter(|e| *e <= data.len()).ok_or(BAD)?;
        let body = &data[at + 8..at + 8 + len];
        match &data[at + 4..at + 8] {
            b"IHDR" => after_header = end,
            b"iTXt" if body.starts_with(PNG_KEY) => {
                let x = body.strip_prefix(PNG_XMP).ok_or("compressed XMP data is not supported")?;
                old = Some((at, end, std::str::from_utf8(x).map_err(|_| "the XMP data is not UTF-8")?));
            }
            b"IEND" => break,
            _ => {}
        }
        at = end;
    }
    if after_header == 0 {
        return Err(BAD.into());
    }
    let Some(packet) = change(old.map(|o| o.2))? else { return Ok(()) };
    let (from, to) = old.map_or((after_header, after_header), |o| (o.0, o.1));
    let mut chunk = b"iTXt".to_vec();
    chunk.extend_from_slice(PNG_XMP);
    chunk.extend_from_slice(packet.as_bytes());
    let mut out = Vec::with_capacity(data.len() + chunk.len() + 8);
    out.extend_from_slice(&data[..from]);
    out.extend_from_slice(&(chunk.len() as u32 - 4).to_be_bytes());
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&crc32(&chunk).to_be_bytes());
    out.extend_from_slice(&data[to..]);
    replace(path, &out)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, &b| {
        (0..8).fold(c ^ b as u32, |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARS: Mark = Mark { rating: 4, pick: 1, edits: false };
    const REJECT: Mark = Mark { rating: 2, pick: -1, edits: false };

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumeo-marks-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    /// As Lightroom writes it: attributes, elements, other people's data.
    const LIGHTROOM: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#"
    xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
   xmp:Rating="3"
   xmp:CreatorTool="ILCE-7M4 > v2.00"
   crs:Exposure2012="+0.35">
   <!-- xmp:Rating="1" -->
   <xmpMM:History>
    <rdf:Seq><rdf:li stEvt:action="saved" xmp:Rating="5"/></rdf:Seq>
   </xmpMM:History>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    #[test]
    fn edits_only_the_marks() {
        assert_eq!(parse(LIGHTROOM), Some(Mark { rating: 3, pick: 0, edits: false }));
        let x = update(LIGHTROOM, REJECT).unwrap();
        assert_eq!(parse(&x), Some(REJECT));
        assert!(x.contains("xmpDM:pick=\"-1\"") && x.contains("xmpDM:good=\"false\""));
        for keep in ["crs:Exposure2012=\"+0.35\"", "<!-- xmp:Rating=\"1\" -->", "stEvt:action=\"saved\" xmp:Rating=\"5\"", "ILCE-7M4 > v2.00"] {
            assert!(x.contains(keep), "{keep}\n{x}");
        }
        // removing the flag: Lightroom leaves pick="0" and no "good"
        let x = update(&x, Mark { rating: 2, pick: 0, edits: false }).unwrap();
        assert!(x.contains("xmpDM:pick=\"0\"") && !x.contains(":good"), "{x}");
        // a second change doesn't pile anything up
        let y = update(&update(&x, STARS).unwrap(), Mark { rating: 2, pick: 0, edits: false }).unwrap();
        assert_eq!(x.matches("xmlns:xmpDM").count(), y.matches("xmlns:xmpDM").count());
    }

    #[test]
    fn reads_other_spellings() {
        let doc = |body: &str| {
            format!("<rdf:RDF xmlns:rdf='{NS_RDF}' xmlns:q='{NS_XMP}'><rdf:Description rdf:about=''>{body}</rdf:Description></rdf:RDF>")
        };
        let x = doc("<q:Rating>5</q:Rating>");
        assert_eq!(parse(&x), Some(Mark { rating: 5, pick: 0, edits: false }));
        assert_eq!(parse(&update(&x, STARS).unwrap()), Some(STARS));
        assert_eq!(parse(&doc("<q:Rating>-1</q:Rating>")), Some(Mark { rating: 0, pick: -1, edits: false }), "rejected in Bridge");
        assert_eq!(parse(&update(&doc("<q:Rating/>"), STARS).unwrap()), Some(STARS));
        assert_eq!(parse(&update(&format!("<rdf:RDF xmlns:rdf=\"{NS_RDF}\"></rdf:RDF>"), STARS).unwrap()), Some(STARS));
        assert_eq!(parse(&doc("")), Some(Mark::default()));
        // broken data is refused, not overwritten
        for bad in ["", "<a", "<rdf:RDF", &doc("<q:Rating>"), "<x:xmpmeta xmlns:x='adobe:ns:meta/'></x:xmpmeta>"] {
            assert!(update(bad, STARS).is_err(), "{bad}");
        }
    }

    #[test]
    fn jpeg_and_png_keep_their_pixels() {
        let img = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 4, y as u8 * 5, 90]));
        for name in ["a.jpg", "a.png"] {
            let p = tmp(name);
            img.save(&p).unwrap();
            let old = SystemTime::now() - std::time::Duration::from_secs(86400);
            std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(old).unwrap();
            let date = std::fs::metadata(&p).unwrap().modified().unwrap();
            let pixels = image::open(&p).unwrap();
            assert_eq!(read(&p), Mark::default());
            write(&p, Mark::default()).unwrap();
            let len0 = std::fs::metadata(&p).unwrap().len();
            write(&p, STARS).unwrap();
            assert_eq!(read(&p), STARS, "{name}");
            let len = std::fs::metadata(&p).unwrap().len();
            assert!(len > len0);
            // later changes fit in the padding: the file keeps its size
            for m in [REJECT, Mark::default(), Mark { rating: 5, pick: 0, edits: false }] {
                write(&p, m).unwrap();
                assert_eq!(read(&p), m, "{name}");
                assert_eq!(std::fs::metadata(&p).unwrap().len(), len, "{name}");
            }
            assert_eq!(image::open(&p).unwrap(), pixels, "{name}");
            assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), date, "{name}");
        }
    }

    #[test]
    fn sidecars() {
        let raw = tmp("shot.ARW");
        assert_eq!(sidecar(&raw), tmp("shot.xmp"));
        assert_eq!(sidecar(&tmp("shot.tif")), tmp("shot.tif.xmp"));
        write(&raw, Mark::default()).unwrap();
        assert!(!sidecar(&raw).exists(), "no mark, no sidecar");
        write(&raw, STARS).unwrap();
        let x = std::fs::read_to_string(sidecar(&raw)).unwrap();
        assert!(x.contains("photoshop:SidecarForExtension=\"ARW\"") && x.contains("rdf:about=\"\""), "{x}");
        assert_eq!(read(&raw), STARS);
        std::fs::write(sidecar(&raw), LIGHTROOM).unwrap();
        write(&raw, REJECT).unwrap();
        assert!(std::fs::read_to_string(sidecar(&raw)).unwrap().contains("Exposure2012"));
        // somebody else's file that isn't XMP stays as it is
        std::fs::write(sidecar(&raw), "not xml").unwrap();
        assert!(write(&raw, STARS).is_err());
        assert_eq!(std::fs::read_to_string(sidecar(&raw)).unwrap(), "not xml");
    }

    #[test]
    fn edits_and_marks_share_a_sidecar() {
        let raw = tmp("own.NEF");
        let _ = std::fs::remove_file(sidecar(&raw));
        write_edits(&raw, None).unwrap();
        assert!(!sidecar(&raw).exists());
        write_edits(&raw, Some("1 exposure=0.5")).unwrap();
        assert_eq!(read(&raw), Mark { edits: true, ..Default::default() });
        write(&raw, STARS).unwrap();
        assert_eq!((read(&raw), read_edits(&raw).as_deref()), (Mark { edits: true, ..STARS }, Some("1 exposure=0.5")));
        let x = std::fs::read_to_string(sidecar(&raw)).unwrap();
        assert!(x.contains("SidecarForExtension=\"NEF\"") && x.contains("lumeo:Edits=\"1 exposure=0.5\""), "{x}");
        write_edits(&raw, None).unwrap();
        assert_eq!((read(&raw), read_edits(&raw)), (STARS, None));
        // what Lightroom keeps there stays
        std::fs::write(sidecar(&raw), LIGHTROOM).unwrap();
        write_edits(&raw, Some("1 rotate=1")).unwrap();
        let x = std::fs::read_to_string(sidecar(&raw)).unwrap();
        assert!(x.contains("crs:Exposure2012=\"+0.35\"") && x.contains("xmp:Rating=\"3\""), "{x}");
        // waiting to be written, but already in force
        enqueue_edits(&raw, Some("1 fliph".into()));
        assert_eq!(current_edits(&raw).as_deref(), Some("1 fliph"));
    }

    #[test]
    fn a_new_file_gets_the_old_packet() {
        let (a, b) = (tmp("p1.jpg"), tmp("p2.jpg"));
        let img = image::RgbImage::new(16, 16);
        img.save(&a).unwrap();
        img.save(&b).unwrap();
        change_jpeg(&a, |_| Ok(Some(wrap(&LIGHTROOM.replace("crs:Exposure2012=\"+0.35\"", "tiff:Orientation=\"6\""))))).unwrap();
        put_packet(&b, &packet(&a).unwrap()).unwrap();
        let x = packet(&b).unwrap();
        assert!(x.contains("tiff:Orientation=\"1\"") && x.contains("ILCE-7M4"), "{x}");
        assert_eq!(read(&b).rating, 3);
        assert!(image::open(&b).is_ok());
    }

    #[test]
    fn a_late_read_does_not_undo_a_new_mark() {
        let p = PathBuf::from("a.jpg");
        let mut m = Marks::default();
        let before = m.serial();
        m.set(&p, STARS);
        assert!(!m.merge(vec![(p.clone(), Mark::default())], before));
        assert_eq!(m.get(&p), STARS);
        assert!(m.merge(vec![(p.clone(), REJECT)], m.serial()));
        assert_eq!(m.get(&p), REJECT);
        // the RAW's rating counts for the pair
        assert_eq!(m.of(Path::new("b.jpg"), Some(&p)), REJECT);
        assert!(Filter { rating: 2, pick: Some(-1) }.matches(REJECT) && !Filter { rating: 3, pick: None }.matches(REJECT));
    }
}
