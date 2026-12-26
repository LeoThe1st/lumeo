//! Folder listing, Explorer-compatible natural sorting and in-folder navigation.

use super::marks::{Filter, Marks};
use super::{MediaKind, kind_of};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    /// The other file of a RAW+JPEG pair, shown as one photo with this one.
    pub pair: Option<PathBuf>,
}

impl Entry {
    pub fn from_path(path: &Path) -> Option<Entry> {
        let kind = kind_of(path)?;
        let md = std::fs::metadata(path).ok();
        Some(Entry {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path: path.to_path_buf(),
            kind,
            size: md.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: md.as_ref().and_then(|m| m.modified().ok()),
            created: md.as_ref().and_then(|m| m.created().ok()),
            pair: None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    /// Follow the order of an open Explorer window showing this folder; falls back to name.
    Explorer,
    Name,
    Modified,
    Created,
    Size,
    Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SortMode {
    pub key: SortKey,
    pub desc: bool,
}

impl Default for SortMode {
    fn default() -> Self {
        SortMode { key: SortKey::Explorer, desc: false }
    }
}

/// Natural, case-insensitive comparison like Explorer's `StrCmpLogicalW`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    #[cfg(windows)]
    {
        if let Some(o) = crate::platform::str_cmp_logical(a, b) {
            return o;
        }
    }
    natural_cmp_portable(a, b)
}

pub fn natural_cmp_portable(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let mut na = String::new();
                    while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                        na.push(c);
                        ai.next();
                    }
                    let mut nb = String::new();
                    while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                        nb.push(c);
                        bi.next();
                    }
                    let ta = na.trim_start_matches('0');
                    let tb = nb.trim_start_matches('0');
                    let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                    if o != Ordering::Equal {
                        return o;
                    }
                    // more leading zeros sorts first, like Explorer
                    let o = nb.len().cmp(&na.len());
                    if o != Ordering::Equal {
                        return o;
                    }
                } else {
                    let la = ca.to_lowercase().next().unwrap_or(ca);
                    let lb = cb.to_lowercase().next().unwrap_or(cb);
                    if la != lb {
                        return la.cmp(&lb);
                    }
                    ai.next();
                    bi.next();
                }
            }
        }
    }
}

pub fn list_folder(dir: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        let Some(kind) = kind_of(&path) else { continue };
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            continue;
        }
        if is_hidden(&path, &md) {
            continue;
        }
        out.push(Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            path,
            kind,
            size: md.len(),
            modified: md.modified().ok(),
            created: md.created().ok(),
            pair: None,
        });
    }
    out
}

pub fn list_subfolders(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter(|e| e.metadata().map(|m| !is_hidden(&e.path(), &m)).unwrap_or(true))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    out
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

#[allow(unused_variables)]
fn is_hidden(path: &Path, md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        md.file_attributes() & (HIDDEN | SYSTEM) != 0
    }
    #[cfg(not(windows))]
    {
        path.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with('.')).unwrap_or(false)
    }
}

pub fn sort_entries(entries: &mut [Entry], mode: SortMode, explorer: Option<&[PathBuf]>) {
    if mode.key == SortKey::Explorer {
        if let Some(order) = explorer {
            let pos: std::collections::HashMap<&Path, usize> =
                order.iter().enumerate().map(|(i, p)| (p.as_path(), i)).collect();
            entries.sort_by(|a, b| match (pos.get(a.path.as_path()), pos.get(b.path.as_path())) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => natural_cmp(&a.name, &b.name),
            });
            return;
        }
    }
    let by_name = |a: &Entry, b: &Entry| natural_cmp(&a.name, &b.name);
    match mode.key {
        SortKey::Explorer | SortKey::Name => entries.sort_by(by_name),
        SortKey::Modified => entries.sort_by(|a, b| a.modified.cmp(&b.modified).then_with(|| by_name(a, b))),
        SortKey::Created => entries.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| by_name(a, b))),
        SortKey::Size => entries.sort_by(|a, b| a.size.cmp(&b.size).then_with(|| by_name(a, b))),
        SortKey::Type => entries.sort_by(|a, b| {
            let ea = super::ext_of(&a.path);
            let eb = super::ext_of(&b.path);
            ea.cmp(&eb).then_with(|| by_name(a, b))
        }),
    }
    if mode.desc {
        entries.reverse();
    }
}

/// Result of listing a folder in the background.
#[derive(Clone)]
pub struct Listing {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub explorer: bool,
}

pub fn list_sorted(dir: &Path, mode: SortMode) -> Listing {
    let mut entries = list_folder(dir);
    let mut explorer = false;
    let order = if mode.key == SortKey::Explorer { crate::platform::explorer_order(dir) } else { None };
    if order.is_some() {
        explorer = true;
    }
    sort_entries(&mut entries, mode, order.as_deref());
    Listing { dir: dir.to_path_buf(), entries, explorer }
}

/// Camera formats that are saved next to a RAW file of the same shot.
const PAIR_EXTS: &[&str] = &["jpg", "jpeg", "heic", "heif"];

/// Files of `all` as they are shown: with `pairs`, a RAW file and the JPEG shot
/// with it are one entry, showing whichever of the two `current` is, else the
/// RAW file if it has corrections (`edited`), else the JPEG.
fn pair_up(all: &[Entry], current: Option<&Path>, edited: impl Fn(&Path) -> bool) -> Vec<Entry> {
    use std::collections::HashMap;
    let stem = |e: &Entry| e.path.with_extension("").to_string_lossy().to_lowercase();
    // one RAW and one JPEG per name; with more there is no telling who is who
    let mut names: HashMap<String, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, e) in all.iter().enumerate() {
        if e.kind == MediaKind::Raw {
            names.entry(stem(e)).or_default().0.push(i);
        } else if PAIR_EXTS.contains(&super::ext_of(&e.path).as_str()) {
            names.entry(stem(e)).or_default().1.push(i);
        }
    }
    // entry -> (what is shown in its place, the other file); None = hidden
    let mut place: HashMap<usize, Option<(usize, usize)>> = HashMap::new();
    for v in names.into_values() {
        if let ([raw], [jpg]) = (v.0.as_slice(), v.1.as_slice()) {
            let is = |i: usize| current == Some(all[i].path.as_path());
            let shown = if is(*raw) || !is(*jpg) && edited(&all[*raw].path) { (*raw, *jpg) } else { (*jpg, *raw) };
            // the pair stands where the JPEG is in the list
            place.insert(*jpg, Some(shown));
            place.insert(*raw, None);
        }
    }
    let mut out = Vec::with_capacity(all.len());
    for (i, e) in all.iter().enumerate() {
        match place.get(&i) {
            None => out.push(e.clone()),
            Some(None) => {}
            Some(Some((shown, other))) => out.push(Entry { pair: Some(all[*other].path.clone()), ..all[*shown].clone() }),
        }
    }
    out
}

/// Ordered list of files a tab can step through.
#[derive(Clone, Default)]
pub struct Navigator {
    pub dir: Option<PathBuf>,
    /// Everything in the folder.
    pub all: Vec<Entry>,
    /// What is shown: pairs joined and the filter applied.
    pub entries: Vec<Entry>,
    pub index: Option<usize>,
    /// The list was built from dropped files rather than a folder.
    pub custom: bool,
    pub pending: bool,
    pub explorer: bool,
    pub filter: Filter,
}

impl Navigator {
    pub fn current(&self) -> Option<&Entry> {
        self.index.and_then(|i| self.entries.get(i))
    }

    /// Rebuild `entries`. The current file stays in the list even when the
    /// filter hides it, so stepping goes on from where the user is.
    pub fn refresh(&mut self, pairs: bool, marks: &Marks, current: Option<&Path>) {
        self.entries = if pairs { pair_up(&self.all, current, |p| marks.get(p).edits) } else { self.all.clone() };
        if !self.filter.is_none() {
            let f = self.filter;
            self.entries.retain(|e| (e.kind.is_image() && f.matches(marks.of(&e.path, e.pair.as_deref()))) || Some(e.path.as_path()) == current);
        }
        self.index = current.and_then(|c| self.entries.iter().position(|e| e.path == c));
    }

    /// Point at `path`, which may be the hidden file of a pair.
    pub fn set_current(&mut self, path: &Path) {
        self.index = self.entries.iter().position(|e| e.path == path);
        if self.index.is_none() {
            let Some(i) = self.entries.iter().position(|e| e.pair.as_deref() == Some(path)) else { return };
            if let Some(e) = self.all.iter().find(|e| e.path == path) {
                self.entries[i] = Entry { pair: Some(self.entries[i].path.clone()), ..e.clone() };
                self.index = Some(i);
            }
        }
    }

    /// The listed file with this path, shown or not.
    pub fn known(&self, path: &Path) -> Option<&Entry> {
        self.all.iter().find(|e| e.path == path)
    }

    /// Forget a file that is gone. Returns where it was shown; the other file
    /// of its pair takes its place.
    pub fn remove(&mut self, path: &Path) -> Option<usize> {
        self.all.retain(|e| e.path != path);
        for e in &mut self.entries {
            if e.pair.as_deref() == Some(path) {
                e.pair = None;
            }
        }
        let i = self.entries.iter().position(|e| e.path == path)?;
        let other = self.entries[i].pair.clone().and_then(|p| self.known(&p).cloned());
        match other {
            Some(e) => self.entries[i] = e,
            None => {
                self.entries.remove(i);
            }
        }
        Some(i)
    }

    /// Put new facts about a file (or its new name) in place of the old ones.
    pub fn replace(&mut self, old: &Path, new: &Entry) {
        for e in self.all.iter_mut().chain(&mut self.entries) {
            if e.path == old {
                *e = Entry { pair: e.pair.take(), ..new.clone() };
            } else if e.pair.as_deref() == Some(old) {
                e.pair = Some(new.path.clone());
            }
        }
    }

    /// Files got new names, all at once: some may have taken an old name of
    /// another.
    pub fn follow(&mut self, map: &std::collections::HashMap<PathBuf, Entry>) {
        for e in self.all.iter_mut().chain(&mut self.entries) {
            let pair = e.pair.take().map(|p| map.get(&p).map_or(p, |n| n.path.clone()));
            if let Some(n) = map.get(&e.path) {
                *e = n.clone();
            }
            e.pair = pair;
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Index reached by moving `delta` steps, optionally only through entries of `group`.
    pub fn step(&self, delta: i32, group: Option<u8>, wrap: bool) -> Option<usize> {
        let n = self.entries.len() as i32;
        if n == 0 {
            return None;
        }
        let start = self.index.map(|i| i as i32).unwrap_or(if delta > 0 { -1 } else { n });
        let mut i = start;
        let dir = delta.signum();
        let mut remaining = delta.abs();
        let mut guard = 0;
        while remaining > 0 {
            i += dir;
            if i < 0 || i >= n {
                if !wrap {
                    return None;
                }
                i = (i + n) % n;
            }
            guard += 1;
            if guard > n + 1 {
                return None;
            }
            let e = &self.entries[i as usize];
            if group.is_none_or(|g| e.kind.group() == g) {
                remaining -= 1;
            }
        }
        if i == start { None } else { Some(i as usize) }
    }

    pub fn neighbors(&self, radius: usize) -> Vec<&Entry> {
        let Some(i) = self.index else { return Vec::new() };
        let mut out = Vec::new();
        for d in 1..=radius {
            if let Some(e) = self.entries.get(i + d) {
                out.push(e);
            }
            if let Some(e) = i.checked_sub(d).and_then(|k| self.entries.get(k)) {
                out.push(e);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["img10.jpg", "img2.jpg", "Img1.jpg", "img02.jpg", "a.jpg", "img2a.jpg"];
        v.sort_by(|a, b| natural_cmp_portable(a, b));
        assert_eq!(v, vec!["a.jpg", "Img1.jpg", "img02.jpg", "img2.jpg", "img2a.jpg", "img10.jpg"]);
    }

    #[test]
    fn step_wraps_and_filters() {
        let mk = |n: &str, k: MediaKind| Entry {
            path: PathBuf::from(n),
            name: n.into(),
            kind: k,
            size: 0,
            modified: None,
            created: None,
            pair: None,
        };
        let nav = Navigator {
            entries: vec![
                mk("a.jpg", MediaKind::Image),
                mk("b.mp4", MediaKind::Video),
                mk("c.png", MediaKind::Image),
            ],
            index: Some(0),
            ..Default::default()
        };
        assert_eq!(nav.step(1, None, false), Some(1));
        assert_eq!(nav.step(1, Some(0), false), Some(2));
        assert_eq!(nav.step(-1, None, false), None);
        assert_eq!(nav.step(-1, None, true), Some(2));
        // files deleted by another program: the index may point past the end
        let empty = Navigator { index: Some(1), ..Default::default() };
        assert!(empty.neighbors(2).is_empty());
        assert_eq!(empty.step(1, None, true), None);
    }

    fn list(names: &[&str]) -> Navigator {
        let all = names.iter().map(|n| Entry::from_path(Path::new(n)).unwrap()).collect();
        Navigator { all, ..Default::default() }
    }

    fn shown(n: &Navigator) -> Vec<String> {
        n.entries.iter().map(|e| e.name.clone() + if e.pair.is_some() { "+" } else { "" }).collect()
    }

    #[test]
    fn raw_and_jpeg_are_one_photo() {
        let marks = Marks::default();
        let mut n = list(&["a.ARW", "a.JPG", "b.jpg", "c.nef", "d.arw", "d.jpg", "d.heic"]);
        n.refresh(true, &marks, Some(Path::new("a.JPG")));
        // three files called "d": no telling which two belong together
        assert_eq!(shown(&n), ["a.JPG+", "b.jpg", "c.nef", "d.arw", "d.jpg", "d.heic"]);
        assert_eq!(n.index, Some(0));
        // opening the RAW shows it in the same place
        n.set_current(Path::new("a.ARW"));
        assert_eq!((n.index, shown(&n)[0].as_str()), (Some(0), "a.ARW+"));
        n.refresh(true, &marks, Some(Path::new("a.ARW")));
        assert_eq!((n.index, shown(&n)[0].as_str()), (Some(0), "a.ARW+"));
        // one of the two is deleted: the other takes over
        assert_eq!(n.remove(Path::new("a.ARW")), Some(0));
        assert_eq!(shown(&n)[..2], ["a.JPG", "b.jpg"]);
        n.refresh(false, &marks, None);
        assert_eq!(n.entries.len(), 6);
    }

    #[test]
    fn filter_keeps_the_current_photo() {
        use crate::media::marks::Mark;
        let mut marks = Marks::default();
        marks.set(Path::new("b.jpg"), Mark { rating: 4, pick: 0, edits: false });
        marks.set(Path::new("c.jpg"), Mark { rating: 2, pick: 1, edits: false });
        let mut n = list(&["a.jpg", "b.jpg", "c.jpg", "d.mp4"]);
        n.filter = Filter { rating: 3, pick: None };
        n.refresh(true, &marks, Some(Path::new("a.jpg")));
        assert_eq!(shown(&n), ["a.jpg", "b.jpg"]);
        assert_eq!(n.index, Some(0));
        n.refresh(true, &marks, Some(Path::new("b.jpg")));
        assert_eq!(shown(&n), ["b.jpg"]);
        n.filter = Filter { rating: 0, pick: Some(1) };
        n.refresh(true, &marks, None);
        assert_eq!(shown(&n), ["c.jpg"]);
    }
}
