//! Folder listing, Explorer-compatible natural sorting and in-folder navigation.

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

/// Ordered list of files a tab can step through.
#[derive(Clone, Default)]
pub struct Navigator {
    pub dir: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub index: Option<usize>,
    /// The list was built from dropped files rather than a folder.
    pub custom: bool,
    pub pending: bool,
    pub explorer: bool,
}

impl Navigator {
    pub fn current(&self) -> Option<&Entry> {
        self.index.and_then(|i| self.entries.get(i))
    }

    pub fn set_current(&mut self, path: &Path) {
        self.index = self.entries.iter().position(|e| e.path == path);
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
}
