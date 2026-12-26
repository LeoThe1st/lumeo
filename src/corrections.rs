//! Corrections across photos: RAW files keep theirs next to them, and tone and
//! colour can be carried from one photo to others.

use crate::app::App;
use crate::edit::{EditOp, IDENTITY_CURVE};
use crate::files::{self, Photo, What};
use crate::gfx::Adjust;
use crate::i18n::{t, tf};
use crate::media::decode::Decoded;
use crate::media::develop::{self, Curve, Settings};
use crate::media::marks::{self, Marks};
use crate::tab::{Content, ImageContent};
use crate::window::{Action, ConfirmState, GalleryState, Overlay};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use winit::window::WindowId;

fn raw_of(p: &Photo) -> Option<&PathBuf> {
    p.files().find(|f| develop::supported(f))
}

/// The gallery shows a pair as its RAW file once that has corrections: point
/// at the file that is shown now.
pub fn follow_shown(g: &mut GalleryState, marks: &Marks) {
    let entries = &g.nav.entries;
    let shown = |p: &PathBuf| {
        let e = entries.iter().find(|e| e.path == *p || e.pair.as_ref() == Some(p))?;
        let other = if e.path == *p { e.pair.as_ref()? } else { &e.path };
        let raw = if develop::supported(p) { p } else { other };
        let best = if marks.get(raw).edits { raw } else { &e.path };
        (best != p).then(|| best.clone())
    };
    for p in g.picked.iter_mut().chain(&mut g.selected) {
        if let Some(new) = shown(p) {
            *p = new;
        }
    }
}

impl App {
    // ------------------------------------------------------------- showing

    /// Put a picture into a tab, with the corrections kept for it.
    pub fn show_image(&mut self, wid: WindowId, i: usize, d: Arc<Decoded>) {
        let Some(tab) = self.windows.get_mut(&wid).and_then(|w| w.tabs.get_mut(i)) else { return };
        let size = (d.width, d.height);
        tab.content = Content::Image(ImageContent::new(d));
        tab.edit.reset();
        tab.edit.base = size;
        if let Some(s) = tab.path.as_deref().and_then(develop::read) {
            tab.edit.load(&s, size);
        }
        self.rebuild_tab(wid, i);
    }

    /// The develop of a RAW file takes the place of its preview.
    pub fn show_developed(&mut self, wid: WindowId, i: usize, d: Arc<Decoded>) {
        let Some(tab) = self.windows.get_mut(&wid).and_then(|w| w.tabs.get_mut(i)) else { return };
        tab.edit.rescale((d.width, d.height));
        let turned = !tab.edit.geometric().is_empty();
        let Some(img) = tab.image_mut() else { return };
        img.source = d;
        if turned {
            // what is on screen stays until the new one is cropped and turned
            tab.resized = true;
            self.rebuild_tab(wid, i);
            return;
        }
        let (old, new) = (img.size(), (img.source.width, img.source.height));
        img.display = img.source.clone();
        img.gpu = None;
        img.gpu_frame = usize::MAX;
        tab.rescale_view(old, new);
    }

    // ------------------------------------------------------------- keeping

    /// The edits of the open photo changed.
    pub fn edits_changed(&mut self, wid: WindowId) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let tab = w.tab_mut();
        tab.edit.level = None;
        if let Some(p) = tab.path.clone().filter(|p| develop::supported(p) && tab.image().is_some()) {
            let (s, id) = (tab.edit.settings(), tab.id);
            tab.edit.saved_pos = tab.edit.pos;
            self.keep_settings(vec![(p, s)], Some(id));
        }
        self.rebuild_edits(wid);
    }

    /// Write corrections of RAW files and show them wherever the files are on
    /// screen, except in the tab they come from.
    pub fn keep_settings(&mut self, list: Vec<(PathBuf, Settings)>, from: Option<u64>) {
        let mut news = false;
        let mut load = Vec::new();
        for (p, s) in &list {
            develop::enqueue(p, s);
            news |= self.marks.set_edits(p, !s.is_empty());
            let sh = self.sh();
            sh.thumbs.refresh(p, &sh.loader);
            for (wid, w) in self.windows.iter_mut() {
                for shot in w.compare.iter_mut().flat_map(|c| &mut c.shots).filter(|x| x.path == *p) {
                    shot.corrected();
                }
                for (i, tab) in w.tabs.iter_mut().enumerate() {
                    if tab.path.as_ref() != Some(p) || Some(tab.id) == from {
                        continue;
                    }
                    if let Some(img) = tab.image() {
                        let size = (img.source.width, img.source.height);
                        tab.edit.load(s, size);
                        load.push((*wid, i));
                    }
                }
            }
        }
        for (wid, i) in load {
            self.rebuild_tab(wid, i);
        }
        if news {
            self.refresh_lists(false);
        }
        self.write_queued();
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
    }

    /// The corrections of a file could not be written.
    pub fn edits_failed(&mut self, p: &Path) {
        for tab in self.windows.values_mut().flat_map(|w| &mut w.tabs).filter(|t| t.path.as_deref() == Some(p)) {
            // asked about before they are lost
            tab.edit.saved_pos = usize::MAX;
        }
        for wid in self.windows.keys().copied().collect::<Vec<_>>() {
            self.update_title(wid);
        }
    }

    // ------------------------------------------------------------- carrying

    /// Tone and colour of a photo: as it is on screen, or as kept for the RAW.
    fn colour_of(&self, p: &Photo) -> Option<(Adjust, Curve)> {
        let mut tabs = self.windows.values().flat_map(|w| &w.tabs);
        let open = tabs.find(|t| t.path.as_ref() == Some(&p.path) && t.image().is_some()).map(|t| t.edit.adjust());
        let kept = || raw_of(p).and_then(|r| develop::read(r)).map(|s| (s.adjust, s.curve));
        open.or_else(kept).filter(|(a, c)| !a.is_identity() || !crate::edit::curve_is_identity(c))
    }

    pub fn copy_adjust(&mut self, wid: WindowId) {
        let Some(list) = self.selection_or_hint(wid) else { return };
        // of several photos the one that was clicked last
        let last = self.windows.get(&wid).and_then(|w| w.gallery()).and_then(|g| g.selected.clone());
        let photo = list.iter().find(|p| Some(&p.path) == last.as_ref()).unwrap_or(&list[0]);
        match self.colour_of(photo) {
            Some(c) => {
                let name = crate::media::folder::file_name(&photo.path);
                self.copied = Some(c);
                self.toast(wid, tf("adjust.copied", &[&name]), false);
            }
            None => self.toast(wid, t("adjust.nothing"), false),
        }
    }

    pub fn paste_adjust(&mut self, wid: WindowId) {
        match self.copied.clone() {
            Some((a, c)) => self.set_adjust(wid, a, c),
            None => self.toast(wid, t("adjust.empty"), false),
        }
    }

    pub fn reset_adjust(&mut self, wid: WindowId) {
        self.set_adjust(wid, Adjust::default(), IDENTITY_CURVE.to_vec());
    }

    /// Give the selected photos this tone and colour. RAW files only get new
    /// settings; other files are written anew, after asking.
    fn set_adjust(&mut self, wid: WindowId, a: Adjust, c: Curve) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        if !matches!(w.overlay, Overlay::Gallery(_)) {
            let tab = w.tab_mut();
            tab.edit.live_adjust = None;
            tab.edit.live_curve = None;
            if tab.image().is_some() && tab.edit.committed_adjust() != (a, c.clone()) {
                self.edit_push(wid, EditOp::Adjust(a, c));
            }
            return;
        }
        let Some(mut list) = self.selection_or_hint(wid) else { return };
        list.retain(|p| marks::supported(&p.path));
        let reset = a.is_identity() && crate::edit::curve_is_identity(&c);
        let (raws, others): (Vec<Photo>, Vec<Photo>) = list.into_iter().partition(|p| raw_of(p).is_some());
        let others = if reset { Vec::new() } else { others };
        let raws: Vec<(PathBuf, Settings)> = raws.iter().filter_map(raw_of).map(|r| (r.clone(), develop::read(r).unwrap_or_default())).collect();
        if raws.is_empty() && others.is_empty() {
            self.toast(wid, t(if reset { "adjust.onlyRaw" } else { "files.noPhotos" }), false);
            return;
        }
        if self.unsaved(wid, &others) {
            return;
        }
        let had = raws.iter().filter(|(_, s)| s.has_colour() && (s.adjust, &s.curve) != (a, &c)).count();
        let mut ask = Vec::new();
        if had > 0 && !reset {
            ask.push(tf("confirm.replaceAdjust", &[&had.to_string()]));
        }
        if !others.is_empty() {
            ask.push(tf("confirm.adjustFiles", &[&others.len().to_string()]));
        }
        let go = move |app: &mut App, wid: WindowId| app.adjust_photos(wid, raws, others, a, c);
        if ask.is_empty() {
            go(self, wid);
            return;
        }
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.open_dialog(Overlay::Confirm(ConfirmState { text: ask.join("\n"), yes: Some(Action::run(go)) }));
        w.request_redraw();
    }

    fn adjust_photos(&mut self, wid: WindowId, raws: Vec<(PathBuf, Settings)>, others: Vec<Photo>, a: Adjust, c: Curve) {
        if !raws.is_empty() {
            let reset = a.is_identity() && crate::edit::curve_is_identity(&c);
            let n = raws.len().to_string();
            // JPEGs of these pairs that are open: their RAW is the photo now
            let mut open = Vec::new();
            for (id, w) in &self.windows {
                for (i, tab) in w.tabs.iter().enumerate().filter(|(_, t)| !t.edit.dirty()) {
                    let pair = tab.nav.current().filter(|e| Some(&e.path) == tab.path.as_ref()).and_then(|e| e.pair.clone());
                    if let Some(p) = pair.filter(|p| !reset && raws.iter().any(|r| r.0 == *p)) {
                        open.push((*id, i, p));
                    }
                }
            }
            let set = raws.into_iter().map(|(p, s)| (p, Settings { adjust: a, curve: c.clone(), ..s })).collect();
            self.keep_settings(set, None);
            for (id, i, p) in open {
                self.load_into_tab(id, i, p, false);
            }
            self.toast(wid, tf(if reset { "adjust.removed" } else { "adjust.pasted" }, &[&n]), false);
        }
        if !others.is_empty() {
            let quality = self.config.jpeg_quality;
            self.start_job(wid, What::Adjust, others, None, move |list, step| files::adjust(&list, &a, &c, quality, step));
        }
    }
}
