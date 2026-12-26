//! Thumbnail cache for the filmstrip and gallery. Thumbnails come from the
//! Windows shell when possible (fast, cached by Windows, covers video) and are
//! decoded by us otherwise.

use super::loader::{Loader, Msg};
use crate::gfx::{GpuTexture, Renderer};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

pub const THUMB_SIZE: u32 = 256;

pub enum ThumbState {
    Pending,
    Ready { tex: Arc<GpuTexture>, w: u32, h: u32 },
    Failed,
}

pub struct Thumbs {
    map: HashMap<PathBuf, (ThumbState, u64)>,
    frame: u64,
    pending_upload: Vec<(PathBuf, Option<(u32, u32, Vec<u8>)>)>,
}

static SEQ: AtomicI64 = AtomicI64::new(0);

fn request(path: &Path, loader: &Loader) {
    let p = path.to_path_buf();
    let (tx, waker) = loader.sender();
    let prio = SEQ.fetch_add(1, Ordering::Relaxed);
    loader.thumb_pool.spawn(prio, move || {
        let result = crate::platform::shell_thumbnail(&p, THUMB_SIZE).or_else(|| super::decode::decode_thumbnail(&p, THUMB_SIZE).ok());
        let result = result.map(|r| super::develop::on_thumbnail(&p, r));
        let _ = tx.send(Msg::Thumb { path: p, result });
        waker();
    });
}

impl Thumbs {
    pub fn new() -> Self {
        Thumbs { map: HashMap::new(), frame: 0, pending_upload: Vec::new() }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        if self.map.len() > 400 && self.frame % 60 == 0 {
            let f = self.frame;
            self.map.retain(|_, (s, used)| matches!(s, ThumbState::Pending) || f - *used < 600);
        }
    }

    /// Get a thumbnail, requesting it if needed.
    pub fn get(&mut self, path: &Path, loader: &Loader) -> &ThumbState {
        let frame = self.frame;
        if !self.map.contains_key(path) {
            request(path, loader);
            self.map.insert(path.to_path_buf(), (ThumbState::Pending, frame));
        }
        let e = self.map.get_mut(path).unwrap();
        e.1 = frame;
        &e.0
    }

    /// The photo looks different now: make its thumbnail again, and keep the
    /// old one on screen until then.
    pub fn refresh(&mut self, path: &Path, loader: &Loader) {
        if self.map.contains_key(path) {
            request(path, loader);
        }
    }

    pub fn deliver(&mut self, path: PathBuf, result: Option<(u32, u32, Vec<u8>)>) {
        self.pending_upload.push((path, result));
    }

    pub fn invalidate(&mut self, path: &Path) {
        self.map.remove(path);
    }

    /// Upload a bounded number of finished thumbnails per frame. Returns true if more remain.
    pub fn upload(&mut self, r: &Renderer) -> bool {
        let n = self.pending_upload.len().min(24);
        for (path, res) in self.pending_upload.drain(..n) {
            let state = match res {
                Some((w, h, rgba)) if w > 0 && h > 0 && rgba.len() >= (w * h * 4) as usize => {
                    let tex = r.upload_texture(w, h, &rgba, true);
                    ThumbState::Ready { tex, w, h }
                }
                _ => ThumbState::Failed,
            };
            let f = self.frame;
            self.map.insert(path, (state, f));
        }
        !self.pending_upload.is_empty()
    }
}
