//! Background work: a prioritised thread pool, decoded-image cache and the
//! message channel back to the UI thread.

use super::decode::{Decoded, Stage};
use super::folder::Listing;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub enum Msg {
    Decoded { path: PathBuf, stage: Stage, result: Result<Arc<Decoded>, String> },
    Listed { tab: u64, listing: Listing },
    Thumb { path: PathBuf, result: Option<(u32, u32, Vec<u8>)> },
    EditDone { tab: u64, serial: u64, result: Result<Arc<Decoded>, String> },
    Saved { tab: u64, path: PathBuf, result: Result<(), String> },
    Toast { text: String, error: bool },
    ExportProgress { id: u64, progress: f32 },
    ExportDone { id: u64, path: PathBuf, result: Result<(), String> },
    Gallery { key: String, items: Vec<super::folder::Entry> },
    /// Marks read from files; `serial` is from before the reading started.
    Marks { serial: u64, read: Vec<(PathBuf, super::marks::Mark)> },
    /// A mark, or with `edits` the corrections, were written: the file's new
    /// date and size, or what went wrong.
    Marked { path: PathBuf, edits: bool, result: Result<Option<super::folder::Entry>, String> },
    /// A photo to compare, cropped and turned.
    Shaped { path: PathBuf, result: Result<Arc<Decoded>, String> },
    Histogram { window: winit::window::WindowId, key: u64, data: crate::media::histogram::Histogram },
    Search { serial: u64, items: Vec<PathBuf> },
    FolderChanged(super::watch::Changes),
    /// A folder that changed, listed again for every tab that shows it.
    Relisted { listing: Listing },
    MonitorColor { window: winit::window::WindowId, profile: Option<Arc<crate::color::Profile>> },
    /// Work on many files, see [`crate::batch`].
    JobProgress { id: u64, done: usize },
    JobDone { id: u64, report: crate::files::Report },
    /// What the update check found.
    Update(Result<Option<crate::update::Release>, String>),
    UpdateProgress(f32),
    UpdateReady(Result<(), String>),
    OpenPaths { paths: Vec<PathBuf>, new_window: bool },
}

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Queued {
    prio: i64,
    seq: u64,
    job: Job,
}
impl PartialEq for Queued {
    fn eq(&self, o: &Self) -> bool {
        self.prio == o.prio && self.seq == o.seq
    }
}
impl Eq for Queued {}
impl PartialOrd for Queued {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Queued {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        // higher prio first; among equal prio, newer first (LIFO) to favour what's on screen now
        self.prio.cmp(&o.prio).then(self.seq.cmp(&o.seq))
    }
}

struct PoolInner {
    queue: Mutex<(BinaryHeap<Queued>, u64)>,
    cv: Condvar,
}

#[derive(Clone)]
pub struct Pool {
    inner: Arc<PoolInner>,
}

impl Pool {
    pub fn new(threads: usize, name: &str) -> Pool {
        let inner = Arc::new(PoolInner { queue: Mutex::new((BinaryHeap::new(), 0)), cv: Condvar::new() });
        for i in 0..threads.max(1) {
            let inner = inner.clone();
            std::thread::Builder::new()
                .name(format!("{name}-{i}"))
                .spawn(move || {
                    crate::platform::init_worker_thread();
                    loop {
                        let job = {
                            let mut q = inner.queue.lock().unwrap();
                            loop {
                                if let Some(j) = q.0.pop() {
                                    break j;
                                }
                                q = inner.cv.wait(q).unwrap();
                            }
                        };
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.job)).is_err() {
                            log::error!("worker job panicked");
                        }
                    }
                })
                .expect("spawn worker");
        }
        Pool { inner }
    }

    pub fn spawn(&self, prio: i64, f: impl FnOnce() + Send + 'static) {
        let mut q = self.inner.queue.lock().unwrap();
        q.1 += 1;
        let seq = q.1;
        q.0.push(Queued { prio, seq, job: Box::new(f) });
        drop(q);
        self.inner.cv.notify_one();
    }

    pub fn queued(&self) -> usize {
        self.inner.queue.lock().unwrap().0.len()
    }
}

/// Decoded images, newest last. Still images keep only their GPU texture
/// (pixels are released after upload), so the cache is bounded by two
/// budgets: pixel bytes in RAM and texture bytes on the GPU.
pub struct ImageCache {
    map: HashMap<PathBuf, Arc<Decoded>>,
    order: VecDeque<PathBuf>,
    ram: u64,
    gpu: u64,
    ram_budget: u64,
    gpu_budget: u64,
}

impl ImageCache {
    pub fn new(ram_budget: u64, gpu_budget: u64) -> Self {
        ImageCache { map: HashMap::new(), order: VecDeque::new(), ram: 0, gpu: 0, ram_budget, gpu_budget }
    }

    pub fn get(&mut self, path: &Path) -> Option<Arc<Decoded>> {
        let d = self.map.get(path)?.clone();
        if let Some(pos) = self.order.iter().position(|p| p == path) {
            let p = self.order.remove(pos).unwrap();
            self.order.push_back(p);
        }
        Some(d)
    }

    pub fn peek(&self, path: &Path) -> Option<&Arc<Decoded>> {
        self.map.get(path)
    }

    pub fn insert(&mut self, path: PathBuf, d: Arc<Decoded>) {
        if let Some(old) = self.map.get(&path) {
            // never replace a full decode with a preview
            if !old.preview && d.preview {
                return;
            }
        }
        self.remove(&path);
        self.ram += d.bytes();
        self.gpu += d.gpu_bytes();
        self.map.insert(path.clone(), d);
        self.order.push_back(path);
        while (self.ram > self.ram_budget || self.gpu > self.gpu_budget) && self.order.len() > 1 {
            if let Some(p) = self.order.pop_front() {
                if let Some(d) = self.map.remove(&p) {
                    self.ram = self.ram.saturating_sub(d.bytes());
                    self.gpu = self.gpu.saturating_sub(d.gpu_bytes());
                }
            }
        }
    }

    pub fn remove(&mut self, path: &Path) {
        if let Some(d) = self.map.remove(path) {
            self.ram = self.ram.saturating_sub(d.bytes());
            self.gpu = self.gpu.saturating_sub(d.gpu_bytes());
            self.order.retain(|p| p != path);
        }
    }

    /// Forget everything except the given paths (used when memory matters
    /// more than instant navigation, e.g. when a window is minimised).
    pub fn retain_only(&mut self, keep: &[&Path]) {
        let drop: Vec<PathBuf> = self.order.iter().filter(|p| !keep.contains(&p.as_path())).cloned().collect();
        for p in drop {
            self.remove(&p);
        }
    }
}

pub struct Loader {
    pub pool: Pool,
    pub io_pool: Pool,
    pub thumb_pool: Pool,
    /// Reads ratings: a long folder must not hold up listing the next one.
    pub marks_pool: Pool,
    pub cache: ImageCache,
    /// Set once the GPU exists: decoded still images are uploaded on the
    /// worker that decoded them, off the UI thread.
    pub uploader: Option<crate::gfx::Uploader>,
    inflight: HashSet<(PathBuf, Stage)>,
    /// Files that changed on disk while they were being decoded.
    stale: HashSet<PathBuf>,
    pub tx: Sender<Msg>,
    pub rx: Receiver<Msg>,
    pub waker: Waker,
}

pub const PRIO_CURRENT: i64 = 1000;
pub const PRIO_FULL: i64 = 900;
pub const PRIO_PREFETCH: i64 = 500;

impl Loader {
    pub fn new(waker: Waker) -> Loader {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let (tx, rx) = unbounded();
        Loader {
            // A 24 MP decode needs ~250 MB at its peak (pixels, colour
            // conversion and upload staging), so only two run at once.
            pool: Pool::new(2, "decode"),
            io_pool: Pool::new(2, "io"),
            thumb_pool: Pool::new((n / 2).clamp(2, 4), "thumb"),
            marks_pool: Pool::new(1, "marks"),
            cache: ImageCache::new(256 << 20, 640 << 20),
            uploader: None,
            inflight: HashSet::new(),
            stale: HashSet::new(),
            tx,
            rx,
            waker,
        }
    }

    pub fn sender(&self) -> (Sender<Msg>, Waker) {
        (self.tx.clone(), self.waker.clone())
    }

    pub fn request_decode(&mut self, path: &Path, stage: Stage, prio: i64) {
        let key = (path.to_path_buf(), stage);
        if self.inflight.contains(&key) {
            return;
        }
        if let Some(d) = self.cache.peek(path) {
            if !d.preview || stage == Stage::Quick {
                return;
            }
        }
        self.inflight.insert(key);
        let (tx, waker) = self.sender();
        let path = path.to_path_buf();
        let up = self.uploader.clone();
        self.pool.spawn(prio, move || {
            // a codec that panics on a broken file must not leave it "loading"
            let decoded = std::panic::catch_unwind(|| super::decode::decode(&path, stage))
                .unwrap_or_else(|_| Err("the decoder failed on this file".into()));
            let result = decoded.map(|mut d| {
                if let Some(up) = &up {
                    d.upload_and_release(up, &path, stage);
                }
                Arc::new(d)
            });
            let _ = tx.send(Msg::Decoded { path, stage, result });
            waker();
        });
    }

    /// The file changed on disk: forget what was decoded from it. A decode that
    /// is running now may have read the old contents.
    pub fn invalidate(&mut self, path: &Path) {
        self.cache.remove(path);
        if self.is_loading(path) {
            self.stale.insert(path.to_path_buf());
        }
    }

    /// Returns false when the result is out of date and must be dropped.
    pub fn decode_finished(&mut self, path: &Path, stage: Stage) -> bool {
        self.inflight.remove(&(path.to_path_buf(), stage));
        if !self.stale.contains(path) {
            return true;
        }
        if !self.is_loading(path) {
            self.stale.remove(path);
        }
        false
    }

    pub fn is_loading(&self, path: &Path) -> bool {
        self.inflight.iter().any(|(p, _)| p == path)
    }

    /// Run arbitrary work on the general pool and deliver its message.
    pub fn spawn(&self, prio: i64, f: impl FnOnce() -> Option<Msg> + Send + 'static) {
        let (tx, waker) = self.sender();
        self.pool.spawn(prio, move || {
            if let Some(m) = f() {
                let _ = tx.send(m);
                waker();
            }
        });
    }

    /// Like `spawn` but on the IO pool (folder listing, shell queries).
    pub fn spawn_io(&self, f: impl FnOnce() -> Option<Msg> + Send + 'static) {
        let (tx, waker) = self.sender();
        self.io_pool.spawn(0, move || {
            if let Some(m) = f() {
                let _ = tx.send(m);
                waker();
            }
        });
    }
}
