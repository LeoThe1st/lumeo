//! Where long videos were left, to go on from there next time.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// Shorter files start from the beginning.
const MIN_DURATION: f64 = 300.0;
const MIN_POSITION: f64 = 30.0;
const MAX_ENTRIES: usize = 500;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Spot {
    path: PathBuf,
    /// Another file under the same name starts from the beginning.
    size: u64,
    position: f64,
}

/// Newest first.
#[derive(Default)]
struct Spots {
    list: Option<Vec<Spot>>,
    dirty: bool,
    saved: Option<Instant>,
}

static SPOTS: Mutex<Spots> = Mutex::new(Spots { list: None, dirty: false, saved: None });

fn file() -> PathBuf {
    crate::config::config_dir().join("positions.json")
}

fn size_of(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

/// Is it worth coming back to? Not when barely started or in the credits.
fn worth(position: f64, duration: f64) -> bool {
    duration >= MIN_DURATION && position >= MIN_POSITION && position < duration * 0.95
}

impl Spots {
    fn list(&mut self) -> &mut Vec<Spot> {
        self.list.get_or_insert_with(|| std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
    }

    fn put(&mut self, path: &Path, size: u64, position: f64, duration: f64) {
        let list = self.list();
        let had = list.iter().position(|s| s.path == path).map(|i| list.remove(i)).is_some();
        let keep = worth(position, duration);
        if keep {
            list.insert(0, Spot { path: path.to_path_buf(), size, position });
            list.truncate(MAX_ENTRIES);
        }
        self.dirty |= had || keep;
    }

    fn get(&mut self, path: &Path, size: u64) -> Option<f64> {
        self.list().iter().find(|s| s.path == path && s.size == size).map(|s| s.position)
    }
}

/// Where to go on in this file.
pub fn position(path: &Path) -> Option<f64> {
    let mut spots = SPOTS.lock().unwrap();
    // don't touch the disk for files never seen before
    spots.list().iter().find(|s| s.path == path)?;
    spots.get(path, size_of(path)?)
}

/// Remember where playback is; near the beginning or the end this forgets
/// the file instead.
pub fn remember(path: &Path, position: f64, duration: f64) {
    let mut spots = SPOTS.lock().unwrap();
    if !worth(position, duration) && !spots.list().iter().any(|s| s.path == path) {
        return;
    }
    if let Some(size) = size_of(path) {
        spots.put(path, size, position, duration);
    }
}

pub fn renamed(from: &Path, to: &Path) {
    let mut spots = SPOTS.lock().unwrap();
    if let Some(s) = spots.list().iter_mut().find(|s| s.path == from) {
        s.path = to.to_path_buf();
        spots.dirty = true;
    }
}

/// Save now and then during playback, so a crash or a power cut loses little.
pub fn save_sometimes() {
    let due = SPOTS.lock().unwrap().saved.is_none_or(|t| t.elapsed().as_secs() >= 20);
    if due {
        save();
    }
}

pub fn save() {
    let mut s = SPOTS.lock().unwrap();
    s.saved = Some(Instant::now());
    if !std::mem::take(&mut s.dirty) {
        return;
    }
    let _ = std::fs::create_dir_all(crate::config::config_dir());
    if let Ok(b) = serde_json::to_vec(s.list()) {
        if let Err(e) = crate::edit::write_atomic(&file(), &b) {
            log::warn!("positions: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_only_what_is_worth_it() {
        let mut s = Spots { list: Some(Vec::new()), ..Default::default() };
        let p = Path::new("film.mkv");
        s.put(p, 10, 1200.0, 7200.0);
        assert_eq!(s.get(p, 10), Some(1200.0));
        assert_eq!(s.get(p, 11), None, "another file");
        s.put(p, 10, 1300.0, 7200.0);
        assert_eq!((s.get(p, 10), s.list().len()), (Some(1300.0), 1));
        // watched to the end, or started again
        s.put(p, 10, 7100.0, 7200.0);
        assert_eq!(s.get(p, 10), None);
        s.put(p, 10, 1300.0, 7200.0);
        s.put(p, 10, 3.0, 7200.0);
        assert_eq!(s.get(p, 10), None);
        s.put(p, 10, 100.0, 200.0);
        assert_eq!(s.get(p, 10), None, "a short clip");
        for i in 0..600 {
            s.put(Path::new(&format!("{i}")), 1, 100.0, 1000.0);
        }
        assert_eq!(s.list().len(), MAX_ENTRIES);
        assert!(s.get(Path::new("599"), 1).is_some() && s.get(Path::new("0"), 1).is_none());
    }
}
