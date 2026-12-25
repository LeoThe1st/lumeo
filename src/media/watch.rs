//! Watches the folders on screen for changes made by other programs. One
//! thread owns the OS watcher, collects bursts of events and reports them once
//! things settle down.

use super::kind_of;
use super::loader::{Msg, Waker};
use crossbeam_channel::{RecvTimeoutError, Sender, unbounded};
use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{RecursiveMode, Watcher as _};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Report once nothing happened for this long...
const QUIET: Duration = Duration::from_millis(300);
/// ...or when events have been arriving for this long (a big copy).
const MAX_WAIT: Duration = Duration::from_secs(2);

/// What changed in the watched folders.
#[derive(Debug, Default)]
pub struct Changes {
    pub dirs: HashSet<PathBuf>,
    /// Media files that changed, with modification time and size (`None`: gone).
    pub files: HashMap<PathBuf, Option<(Option<SystemTime>, u64)>>,
    pub renames: Vec<(PathBuf, PathBuf)>,
}

impl Changes {
    /// These waited for a while: look at the files again.
    pub fn refreshed(mut self) -> Changes {
        for (p, st) in &mut self.files {
            *st = std::fs::metadata(p).ok().map(|m| (m.modified().ok(), m.len()));
        }
        self.renames.retain(|(from, to)| !from.exists() && to.exists());
        self
    }
}

enum In {
    Watch(Vec<PathBuf>),
    Event(notify::Result<notify::Event>),
}

pub struct FolderWatcher {
    tx: Sender<In>,
    current: Vec<PathBuf>,
}

impl FolderWatcher {
    pub fn new(out: Sender<Msg>, waker: Waker) -> FolderWatcher {
        let (tx, rx) = unbounded();
        let events = tx.clone();
        let spawned = std::thread::Builder::new().name("watch".into()).spawn(move || {
            let handler = move |e| {
                let _ = events.send(In::Event(e));
            };
            let mut watcher = match notify::recommended_watcher(handler) {
                Ok(w) => w,
                Err(e) => {
                    log::warn!("folder watching is off: {e}");
                    return;
                }
            };
            let mut watched: HashSet<PathBuf> = HashSet::new();
            let mut burst = Burst::default();
            loop {
                let msg = match burst.deadline() {
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    Some(t) => rx.recv_deadline(t),
                };
                match msg {
                    Ok(In::Watch(dirs)) => {
                        for d in watched.iter().filter(|d| !dirs.contains(d)).cloned().collect::<Vec<_>>() {
                            let _ = watcher.unwatch(&d);
                            watched.remove(&d);
                        }
                        for d in dirs {
                            if watched.contains(&d) {
                                continue;
                            }
                            match watcher.watch(&d, RecursiveMode::NonRecursive) {
                                Ok(()) => {
                                    watched.insert(d);
                                }
                                Err(e) => log::warn!("can't watch a folder: {e}"),
                            }
                        }
                    }
                    Ok(In::Event(Ok(e))) => burst.add(e, &watched),
                    Ok(In::Event(Err(e))) => {
                        // events were lost: look at everything again
                        log::warn!("folder watching: {e}");
                        burst.touch(watched.iter().cloned());
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(c) = burst.finish() {
                            if out.send(Msg::FolderChanged(c)).is_err() {
                                return;
                            }
                            waker();
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        if let Err(e) = spawned {
            log::warn!("folder watching is off: {e}");
        }
        FolderWatcher { tx, current: Vec::new() }
    }

    /// Watch exactly these folders. Cheap to call when nothing changed.
    pub fn set_dirs(&mut self, dirs: &[&Path]) {
        if dirs.len() == self.current.len() && dirs.iter().all(|d| self.current.iter().any(|c| c == d)) {
            return;
        }
        // An open handle keeps Windows from ejecting a memory card, so
        // removable drives are listed again on window focus instead.
        self.current = dirs.iter().map(|d| d.to_path_buf()).collect();
        let watch = self.current.iter().filter(|d| !crate::platform::is_removable(d)).cloned().collect();
        let _ = self.tx.send(In::Watch(watch));
    }
}

#[derive(Default)]
struct Burst {
    since: Option<(Instant, Instant)>,
    dirs: HashSet<PathBuf>,
    files: HashSet<PathBuf>,
    renames: Vec<(PathBuf, PathBuf)>,
    from: Option<PathBuf>,
}

impl Burst {
    fn deadline(&self) -> Option<Instant> {
        self.since.map(|(first, last)| (last + QUIET).min(first + MAX_WAIT))
    }

    fn touch(&mut self, dirs: impl Iterator<Item = PathBuf>) {
        let now = Instant::now();
        let first = self.since.map_or(now, |s| s.0);
        self.since = Some((first, now));
        self.dirs.extend(dirs);
    }

    fn add(&mut self, e: notify::Event, watched: &HashSet<PathBuf>) {
        if e.need_rescan() {
            self.touch(watched.iter().cloned());
            return;
        }
        if matches!(e.kind, EventKind::Access(_)) {
            return;
        }
        match (&e.kind, e.paths.as_slice()) {
            (EventKind::Modify(ModifyKind::Name(RenameMode::Both)), [a, b]) => self.rename(a.clone(), b.clone()),
            // Windows reports the two halves one after the other
            (EventKind::Modify(ModifyKind::Name(RenameMode::From)), [a]) => self.from = Some(a.clone()),
            (EventKind::Modify(ModifyKind::Name(RenameMode::To)), [b]) => {
                if let Some(a) = self.from.take() {
                    self.rename(a, b.clone());
                }
            }
            _ => {}
        }
        for p in e.paths {
            let Some(dir) = p.parent().filter(|d| watched.contains(*d)) else { continue };
            // only media files matter; this also skips our own temporary files
            if kind_of(&p).is_some() {
                self.touch(std::iter::once(dir.to_path_buf()));
                self.files.insert(p);
            } else if super::ext_of(&p) == "xmp" {
                // ratings changed in Lightroom: list the folder again
                self.touch(std::iter::once(dir.to_path_buf()));
            }
        }
    }

    fn rename(&mut self, a: PathBuf, b: PathBuf) {
        // inotify reports From, To and then Both for the same rename
        if a != b && a.parent() == b.parent() && kind_of(&a).is_some() && kind_of(&b).is_some() && !self.renames.contains(&(a.clone(), b.clone())) {
            self.renames.push((a, b));
        }
    }

    fn finish(&mut self) -> Option<Changes> {
        let b = std::mem::take(self);
        // a folder that is gone (unplugged drive) leaves what's open alone
        let dirs: HashSet<PathBuf> = b.dirs.into_iter().filter(|d| d.is_dir()).collect();
        if dirs.is_empty() {
            return None;
        }
        let files = b
            .files
            .into_iter()
            .filter(|p| p.parent().is_some_and(|d| dirs.contains(d)))
            .map(|p| {
                let st = std::fs::metadata(&p).ok().map(|m| (m.modified().ok(), m.len()));
                (p, st)
            })
            .collect();
        Some(Changes { dirs, files, renames: b.renames })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn reports_changes_once() {
        let dir = std::env::temp_dir().join(format!("lumeo-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // the same form of path the app uses (macOS and Windows short names differ)
        let dir = crate::app::strip_unc(std::fs::canonicalize(&dir).unwrap());
        std::fs::write(dir.join("a.jpg"), b"1").unwrap();
        std::fs::write(dir.join("c.jpg"), b"1").unwrap();
        let (tx, rx) = unbounded();
        let mut w = FolderWatcher::new(tx, Arc::new(|| {}));
        w.set_dirs(&[&dir]);
        std::thread::sleep(Duration::from_millis(400));

        std::fs::write(dir.join("a.jpg"), b"22").unwrap();
        std::fs::write(dir.join("b.png"), b"333").unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignored").unwrap();
        std::fs::remove_file(dir.join("c.jpg")).unwrap();
        let Ok(Msg::FolderChanged(c)) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("no report") };
        assert_eq!(c.dirs, HashSet::from([dir.clone()]));
        assert_eq!(c.files.len(), 3, "{c:?}");
        assert_eq!(c.files[&dir.join("a.jpg")].unwrap().1, 2);
        assert_eq!(c.files[&dir.join("b.png")].unwrap().1, 3);
        assert!(c.files[&dir.join("c.jpg")].is_none());

        std::fs::rename(dir.join("a.jpg"), dir.join("z.jpg")).unwrap();
        let Ok(Msg::FolderChanged(c)) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("no report") };
        assert_eq!(c.renames, vec![(dir.join("a.jpg"), dir.join("z.jpg"))]);

        // no longer watched: silence
        w.set_dirs(&[]);
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("d.jpg"), b"1").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
