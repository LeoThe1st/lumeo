//! Working through a shoot: ratings, the filter, RAW+JPEG pairs and comparing.

use crate::app::{App, OpenTarget};
use crate::i18n::{t, tf};
use crate::media::decode::{Decoded, Stage};
use crate::media::develop::{self, Settings};
use crate::media::folder::Entry;
use crate::media::loader::{Loader, Msg, PRIO_CURRENT, PRIO_FULL};
use crate::media::marks::{self, Change, Filter};
use crate::gfx::GpuImage;
use crate::geom::{Rect, Vec2, vec2};
use crate::window::Overlay;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use winit::window::WindowId;

pub const COMPARE_MAX: usize = 4;

/// One photo on the comparison screen.
pub struct Shot {
    pub path: PathBuf,
    /// Held here so the cache can't drop what is on screen.
    pub image: Option<Arc<Decoded>>,
    pub gpu: Option<Arc<GpuImage>>,
    pub failed: bool,
    /// Corrections kept with a RAW file.
    pub look: Option<Settings>,
    /// A decode that has to be cropped or turned first.
    waiting: Option<Arc<Decoded>>,
    busy: bool,
}

impl Shot {
    fn new(path: PathBuf) -> Shot {
        let look = develop::read(&path);
        Shot { path, image: None, gpu: None, failed: false, look, waiting: None, busy: false }
    }

    fn take(&mut self, d: Arc<Decoded>) {
        if self.look.as_ref().is_some_and(|s| !s.ops.is_empty()) {
            self.waiting = Some(d);
        } else {
            self.image = Some(d);
            self.gpu = None;
        }
    }

    pub fn shaped(&mut self, r: &Result<Arc<Decoded>, String>) {
        // reloaded meanwhile
        if !std::mem::take(&mut self.busy) {
            return;
        }
        match r {
            Ok(d) => {
                self.image = Some(d.clone());
                self.gpu = None;
            }
            Err(_) => self.failed = true,
        }
    }

    /// The corrections of the file changed.
    pub fn corrected(&mut self) {
        let look = develop::read(&self.path);
        let ops = |s: &Option<Settings>| s.as_ref().map(|s| s.ops.clone()).unwrap_or_default();
        if ops(&look) == ops(&self.look) {
            self.look = look;
        } else {
            self.reload();
        }
    }

    /// A decode of this file has finished.
    pub fn decoded(&mut self, r: &Result<Arc<Decoded>, String>) {
        match r {
            Ok(d) if self.image.is_none() || !d.preview => self.take(d.clone()),
            Ok(_) => {}
            // also stops asking for a develop that doesn't work
            Err(_) => self.failed = true,
        }
    }

    /// The file changed on disk.
    pub fn reload(&mut self) {
        *self = Shot::new(std::mem::take(&mut self.path));
    }

    /// Take the best decode there is; a RAW preview is followed by a develop.
    pub fn load(&mut self, loader: &mut Loader, up: &crate::gfx::Uploader) {
        let full = self.image.as_ref().is_some_and(|d| !d.preview);
        // a decode that has just arrived is not on the graphics card yet
        if self.failed || self.busy || full && self.gpu.is_some() {
            return;
        }
        if !full && self.waiting.is_none() {
            if let Some(d) = loader.cache.peek(&self.path).filter(|d| self.image.is_none() || !d.preview).cloned() {
                self.take(d);
            }
        }
        if let Some(d) = self.waiting.take() {
            self.busy = true;
            let ops = self.look.as_ref().map(|s| s.ops_for((d.width, d.height))).unwrap_or_default();
            let (path, up) = (self.path.clone(), up.clone());
            loader.spawn(PRIO_CURRENT, move || {
                let shape = || -> Result<Arc<Decoded>, String> {
                    let mut out = crate::edit::apply_ops(&*d.with_pixels()?, &ops)?;
                    out.preview = d.preview;
                    out.gpu = Some(Arc::new(out.upload(&up, 0)));
                    // only the texture is needed here
                    out.frames.iter_mut().for_each(|f| f.px = crate::media::decode::Pixels::none());
                    Ok(Arc::new(out))
                };
                Some(Msg::Shaped { path, result: shape() })
            });
            return;
        }
        if self.gpu.is_none() {
            self.gpu = self.image.as_ref().and_then(|d| d.gpu.clone().or_else(|| d.has_pixels().then(|| Arc::new(d.upload(up, 0)))));
        }
        match &self.image {
            None => loader.request_decode(&self.path, Stage::Quick, PRIO_CURRENT),
            Some(d) if d.preview => loader.request_decode(&self.path, Stage::Full, PRIO_FULL),
            _ => {}
        }
    }
}

/// Two to four photos side by side. All are shown at the same zoom around the
/// same spot, measured in shares of the picture so sizes may differ.
pub struct Compare {
    pub shots: Vec<Shot>,
    /// The one that is open in the tab: commands act on it.
    pub active: usize,
    /// 1 = the whole photo.
    pub zoom: f32,
    pub center: Vec2,
    /// Size and pane of the open photo in the last frame.
    pub last: Option<(Vec2, Rect)>,
    /// The same for the pane under the mouse.
    pub under: Option<(Vec2, Rect)>,
}

impl Compare {
    pub fn new(paths: Vec<PathBuf>) -> Compare {
        Compare { shots: paths.into_iter().map(Shot::new).collect(), active: 0, zoom: 1.0, center: vec2(0.5, 0.5), last: None, under: None }
    }

    pub fn has(&self, p: &Path) -> bool {
        self.shots.iter().any(|s| s.path == p)
    }

    /// The tab shows another file now.
    pub fn follow(&mut self, path: &Path) {
        if self.shots.get(self.active).is_some_and(|s| s.path == path) {
            return;
        }
        match self.shots.iter().position(|s| s.path == path) {
            Some(i) => self.active = i,
            None => {
                self.active = self.active.min(self.shots.len() - 1);
                self.shots[self.active] = Shot::new(path.to_path_buf());
            }
        }
    }

    /// Where a photo of this size is drawn in its pane.
    pub fn place(&self, size: Vec2, pane: Rect) -> Rect {
        let s = crate::geom::fit_scale(size.x, size.y, pane.w(), pane.h()) * self.zoom;
        let (w, h) = (size.x * s, size.y * s);
        let c = clamp_center(self.center, vec2(w, h), pane);
        let p = pane.center();
        Rect::from_xywh(p.x - c.x * w, p.y - c.y * h, w, h)
    }

    /// Zoom, keeping the spot under `m` in this pane where it is.
    pub fn zoom_at(&mut self, zoom: f32, m: Vec2, size: Vec2, pane: Rect) {
        let r = self.place(size, pane);
        let spot = vec2((m.x - r.x0) / r.w(), (m.y - r.y0) / r.h());
        let k = zoom.clamp(1.0, 200.0) / self.zoom;
        self.zoom *= k;
        let (w, h) = (r.w() * k, r.h() * k);
        let p = pane.center();
        self.center = clamp_center(vec2(spot.x - (m.x - p.x) / w, spot.y - (m.y - p.y) / h), vec2(w, h), pane);
    }

    pub fn pan(&mut self, d: Vec2, size: Vec2, pane: Rect) {
        let r = self.place(size, pane);
        let c = clamp_center(self.center, vec2(r.w(), r.h()), pane);
        self.center = clamp_center(vec2(c.x - d.x / r.w(), c.y - d.y / r.h()), vec2(r.w(), r.h()), pane);
    }

    /// The zoom at which a photo of this size is shown pixel for pixel.
    pub fn actual_size(&self, size: Vec2, pane: Rect) -> f32 {
        1.0 / crate::geom::fit_scale(size.x, size.y, pane.w(), pane.h())
    }
}

fn clamp_center(c: Vec2, img: Vec2, pane: Rect) -> Vec2 {
    let axis = |c: f32, img: f32, pane: f32| {
        let half = pane / img / 2.0;
        if half >= 0.5 { 0.5 } else { c.clamp(half, 1.0 - half) }
    };
    vec2(axis(c.x, img.x, pane.w()), axis(c.y, img.y, pane.h()))
}

/// Split `area` for `n` photos of this shape so that they come out largest.
pub fn panes(area: Rect, n: usize, aspect: f32, gap: f32) -> Vec<Rect> {
    let grid = |cols: usize| {
        let rows = n.div_ceil(cols);
        let w = (area.w() - gap * (cols - 1) as f32) / cols as f32;
        let h = (area.h() - gap * (rows - 1) as f32) / rows as f32;
        (cols, w.max(1.0), h.max(1.0))
    };
    let (cols, w, h) = (1..=n).map(grid).max_by(|a, b| (a.1.min(a.2 * aspect)).total_cmp(&b.1.min(b.2 * aspect))).unwrap();
    (0..n)
        .map(|i| Rect::from_xywh(area.x0 + (i % cols) as f32 * (w + gap), area.y0 + (i / cols) as f32 * (h + gap), w, h))
        .map(|r| r.round())
        .collect()
}

impl App {
    /// Read the ratings of a new listing in the background.
    pub fn load_marks(&mut self, entries: Vec<Entry>) {
        let serial = self.marks.serial();
        let loader = &self.sh().loader;
        let (tx, waker) = loader.sender();
        loader.marks_pool.spawn(0, move || {
            marks::read_all(&entries, |read| {
                let _ = tx.send(Msg::Marks { serial, read });
                waker();
            });
        });
    }

    pub fn marks_arrived(&mut self, serial: u64, read: Vec<(PathBuf, marks::Mark)>) {
        // the RAW file of a pair is shown when it has corrections
        let shown = self.config.pair_raw && read.iter().any(|(p, m)| m.edits != self.marks.get(p).edits);
        if self.marks.merge(read, serial) {
            self.refresh_lists(!shown);
        }
    }

    /// Rebuild what the tabs and galleries list; `filtered`: only where a
    /// filter depends on the ratings.
    pub fn refresh_lists(&mut self, filtered: bool) {
        let pairs = self.config.pair_raw;
        for w in self.windows.values_mut() {
            for tab in &mut w.tabs {
                if !(filtered && tab.nav.filter.is_none()) {
                    tab.nav.refresh(pairs, &self.marks, tab.path.as_deref());
                }
            }
            if let Some(g) = w.gallery_mut() {
                if !(filtered && g.nav.filter.is_none()) {
                    crate::corrections::follow_shown(g, &self.marks);
                    g.nav.refresh(pairs && g.folder.is_some(), &self.marks, g.selected.as_deref());
                    crate::corrections::follow_shown(g, &self.marks);
                }
            }
            w.request_redraw();
        }
    }

    /// Rate or flag what is selected: photos in the gallery, else the open one.
    pub fn mark_selected(&mut self, wid: WindowId, c: Change) {
        let Some(w) = self.windows.get(&wid) else { return };
        let (paths, in_gallery) = match &w.overlay {
            Overlay::Gallery(g) if !g.picked.is_empty() => (g.picked.clone(), true),
            Overlay::Gallery(g) => (g.selected.iter().cloned().collect(), true),
            _ => (w.tab().path.iter().cloned().collect(), false),
        };
        let single = w.compare.is_none() && !in_gallery;
        let set = self.mark_files(wid, paths, c);
        if single && set && self.config.mark_advance {
            self.navigate(wid, 1, false);
        }
    }

    /// Returns whether a mark was set rather than taken off.
    pub fn mark_files(&mut self, wid: WindowId, paths: Vec<PathBuf>, c: Change) -> bool {
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| marks::supported(p)).collect();
        if paths.is_empty() {
            return false;
        }
        // both files of a pair carry the mark
        let pairs = paths.iter().map(|p| (p, c.apply(self.marks.of(p, self.pair_of(p).as_deref()))));
        let list = pairs.flat_map(|(p, m)| std::iter::once(p.clone()).chain(self.pair_of(p)).map(move |f| (f, m))).collect();
        self.write_marks(list);
        self.refresh_lists(true);
        if let Some(w) = self.windows.get_mut(&wid) {
            w.mark_shown = Some((Instant::now(), self.marks.get(&paths[0])));
            w.request_redraw();
        }
        !matches!(c, Change::Rating(0) | Change::Pick(0))
    }

    /// Set marks and write them to the files in the background.
    pub fn write_marks(&mut self, list: Vec<(PathBuf, marks::Mark)>) {
        for (p, m) in list.iter().filter(|(p, _)| marks::supported(p)) {
            self.marks.set(p, *m);
            marks::enqueue(p, *m);
        }
        self.write_queued();
    }

    /// Write queued marks and corrections in the background.
    pub fn write_queued(&mut self) {
        let (tx, waker) = self.sh().loader.sender();
        self.sh().loader.spawn_io(move || {
            // one by one, so the folder watcher doesn't take these for new photos
            marks::flush(|path, edits, r| {
                let result = r.map(|_| Entry::from_path(&path));
                let _ = tx.send(Msg::Marked { path, edits, result });
                waker();
            });
            None
        });
    }

    /// The other file of the pair this one belongs to.
    pub fn pair_of(&self, p: &Path) -> Option<PathBuf> {
        let galleries = self.windows.values().filter_map(|w| w.gallery()).map(|g| &g.nav);
        let mut lists = self.windows.values().flat_map(|w| w.tabs.iter().map(|t| &t.nav)).chain(galleries);
        lists.find_map(|n| n.entries.iter().find(|e| e.path == p)?.pair.clone())
    }

    pub fn marked(&mut self, p: PathBuf, edits: bool, result: Result<Option<Entry>, String>) {
        match result {
            // our own change: the photo itself is the same, keep it as it is
            Ok(Some(e)) => {
                for w in self.windows.values_mut() {
                    for t in &mut w.tabs {
                        t.nav.replace(&p, &e);
                    }
                    if let Some(g) = w.gallery_mut() {
                        g.nav.replace(&p, &e);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => {
                if edits {
                    self.edits_failed(&p);
                }
                let name = crate::media::folder::file_name(&p);
                if let Some(w) = self.last_active.and_then(|id| self.windows.get_mut(&id)) {
                    w.toast_keyed(tf(if edits { "toast.editsFailed" } else { "toast.markFailed" }, &[&name, &e]), true, Some("mark"));
                    w.request_redraw();
                }
                // show what the file really says
                self.load_marks(Entry::from_path(&p).into_iter().collect());
            }
        }
    }

    // -------------------------------------------------------------- filter

    pub fn set_filter(&mut self, wid: WindowId, f: Filter) {
        let pairs = self.config.pair_raw;
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.request_redraw();
        if let Overlay::Gallery(g) = &mut w.overlay {
            g.nav.filter = f;
            g.picked.clear();
            g.nav.refresh(pairs && g.folder.is_some(), &self.marks, None);
            // keep the selection when it is still there
            let shown = g.selected.as_ref().is_some_and(|s| g.nav.entries.iter().any(|e| e.path == *s));
            if !shown {
                g.selected = None;
            }
            return;
        }
        let tab = w.tab_mut();
        let path = tab.path.clone();
        tab.nav.filter = f;
        tab.nav.refresh(pairs, &self.marks, path.as_deref());
        w.filmstrip_target = w.tab().nav.index;
        if f.is_none() {
            return;
        }
        let tab = w.tab();
        let fits = |e: &Entry| e.kind.is_image() && f.matches(self.marks.of(&e.path, e.pair.as_deref()));
        if tab.nav.current().is_some_and(fits) {
            return;
        }
        // go to the next photo that fits, or the last one before this
        let i = tab.nav.index;
        let next = tab.nav.entries.iter().enumerate().filter(|(k, _)| Some(*k) != i).map(|(k, _)| k);
        let target = next.clone().find(|k| i.is_none_or(|i| *k > i)).or(next.last());
        match target {
            Some(k) => self.navigate_to_index(wid, k),
            None => w.toast_keyed(t("filter.nothing"), false, Some("filter")),
        }
    }

    // -------------------------------------------------------------- pairs

    /// Show the RAW file instead of the JPEG, or the other way round.
    pub fn switch_pair(&mut self, wid: WindowId) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        match w.tab().nav.current().and_then(|e| e.pair.clone()) {
            Some(p) => {
                let view = w.tab().view;
                self.go_to(wid, p.clone());
                let Some(w) = self.windows.get_mut(&wid) else { return };
                if w.tab().path.as_deref() == Some(p.as_path()) {
                    // the two differ in size a little at most: stay at the same spot
                    w.tab_mut().view = view;
                    w.toast_keyed(crate::media::folder::file_name(&p), false, Some("pair"));
                }
            }
            None => w.toast_keyed(t("toast.noPair"), false, Some("pair")),
        }
    }

    // -------------------------------------------------------------- compare

    /// Compare the photos picked in the gallery, or this one with the next.
    pub fn toggle_compare(&mut self, wid: WindowId) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let (nav, start, picked) = match &w.overlay {
            Overlay::Gallery(g) => (&g.nav, g.selected.clone(), g.picked.clone()),
            _ if w.compare.take().is_some() => {
                w.request_redraw();
                return;
            }
            _ => (&w.tab().nav, w.tab().path.clone(), Vec::new()),
        };
        let paths = if picked.len() >= 2 {
            picked
        } else {
            let i = start.as_ref().and_then(|s| nav.entries.iter().position(|e| e.path == *s)).unwrap_or(0);
            // this one and the next, or the one before at the end of the list
            let photo = |e: &&Entry| e.kind.is_image();
            let mut v: Vec<PathBuf> = nav.entries.iter().skip(i).filter(photo).take(2).map(|e| e.path.clone()).collect();
            if v.len() == 1 {
                v.extend(nav.entries[..i].iter().rev().find(photo).map(|e| e.path.clone()));
            }
            v
        };
        self.start_compare(wid, paths);
    }

    pub fn start_compare(&mut self, wid: WindowId, mut paths: Vec<PathBuf>) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        if paths.len() < 2 {
            w.toast_keyed(t("compare.needTwo"), false, Some("compare"));
            return;
        }
        if paths.len() > COMPARE_MAX {
            w.toast_keyed(t("compare.max"), false, Some("compare"));
            paths.truncate(COMPARE_MAX);
        }
        let first = paths[0].clone();
        let from_gallery = matches!(w.overlay, Overlay::Gallery(_));
        if from_gallery {
            self.open_from_gallery(wid, first, OpenTarget::Replace);
        }
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.reading = false;
        w.slideshow = None;
        w.compare = Some(Compare::new(paths));
        w.request_redraw();
    }

    /// Show `n` photos: add the ones that follow, or drop the last ones.
    pub fn compare_count(&mut self, wid: WindowId, n: usize) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let ti = w.active;
        let Some(c) = &mut w.compare else { return };
        while c.shots.len() > n {
            // the active one stays
            let i = if c.active + 1 == c.shots.len() { c.shots.len() - 2 } else { c.shots.len() - 1 };
            c.shots.remove(i);
            c.active = c.active.min(c.shots.len() - 1);
        }
        let entries = &w.tabs[ti].nav.entries;
        let last = c.shots.iter().filter_map(|s| entries.iter().position(|e| e.path == s.path)).max().unwrap_or(0);
        for e in entries.iter().skip(last + 1).chain(entries.iter().take(last)) {
            if c.shots.len() >= n {
                break;
            }
            if e.kind.is_image() && !c.has(&e.path) {
                c.shots.push(Shot::new(e.path.clone()));
            }
        }
        w.request_redraw();
    }

    /// Open a file picked in the gallery, with the gallery's filter.
    pub fn open_from_gallery(&mut self, wid: WindowId, path: PathBuf, target: OpenTarget) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let filter = match std::mem::replace(&mut w.overlay, Overlay::None) {
            Overlay::Gallery(g) if g.folder.is_some() => g.nav.filter,
            _ => Filter::default(),
        };
        if target == OpenTarget::Replace {
            let (p, f) = (path.clone(), filter.clone());
            if self.keep_edits(wid, move |app, wid| app.open_filtered(wid, p, f, target)) {
                return;
            }
        }
        self.open_filtered(wid, path, filter, target);
    }

    fn open_filtered(&mut self, wid: WindowId, path: PathBuf, filter: Filter, target: OpenTarget) {
        self.open_paths(wid, vec![path], target);
        let pairs = self.config.pair_raw;
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let tab = w.tab_mut();
        if tab.nav.filter != filter {
            tab.nav.filter = filter;
            tab.nav.refresh(pairs, &self.marks, tab.path.as_deref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panes_use_the_space() {
        let wide = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let cols = |v: &[Rect]| v.iter().filter(|r| r.y0 == v[0].y0).count();
        assert_eq!(cols(&panes(wide, 2, 1.5, 4.0)), 2);
        assert_eq!(cols(&panes(wide, 4, 1.5, 4.0)), 2);
        assert_eq!(cols(&panes(wide, 4, 0.5, 4.0)), 4);
        assert_eq!(cols(&panes(Rect::new(0.0, 0.0, 600.0, 1200.0), 2, 1.5, 4.0)), 1);
    }

    #[test]
    fn zoom_keeps_the_spot_under_the_mouse() {
        let pane = Rect::new(100.0, 0.0, 900.0, 600.0);
        let size = vec2(6000.0, 4000.0);
        let mut c = Compare::new(vec!["a".into(), "b".into()]);
        let m = vec2(300.0, 200.0);
        let spot = |c: &Compare| {
            let r = c.place(size, pane);
            vec2((m.x - r.x0) / r.w(), (m.y - r.y0) / r.h())
        };
        let before = spot(&c);
        c.zoom_at(c.actual_size(size, pane), m, size, pane);
        assert!((spot(&c) - before).len() < 1e-3);
        // pixel for pixel now
        assert!((c.place(size, pane).w() - size.x).abs() < 0.5);
        c.pan(vec2(1e6, 0.0), size, pane);
        assert!((c.place(size, pane).x0 - pane.x0).abs() < 0.5, "stops at the edge");
        c.zoom_at(0.1, m, size, pane);
        assert_eq!(c.zoom, 1.0);
    }

    #[test]
    fn following_the_tab() {
        let mut c = Compare::new(vec!["a".into(), "b".into()]);
        c.follow(Path::new("b"));
        assert_eq!(c.active, 1);
        c.follow(Path::new("c"));
        assert_eq!((c.active, c.has(Path::new("b")), c.has(Path::new("a"))), (1, false, true));
    }
}
