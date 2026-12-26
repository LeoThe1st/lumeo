//! What is done with the photos selected in the gallery, or the open one:
//! deleting, copying, moving, renaming and export. The work runs in the
//! background; tabs and galleries follow when it is finished.

use crate::app::App;
use crate::files::{self, JpegSet, Photo, Report, What};
use crate::i18n::{t, tf};
use crate::media::decode::Stage;
use crate::media::folder::{Entry, Navigator, file_name};
use crate::media::loader::{Msg, PRIO_CURRENT};
use crate::media::marks::{self, Filter};
use crate::tab::Content;
use crate::window::{Action, ConfirmState, Overlay};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use winit::window::WindowId;

pub struct Job {
    pub id: u64,
    pub what: What,
    pub done: usize,
    pub total: usize,
    pub started: Instant,
    pub cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    wid: WindowId,
    /// Where copies go.
    dir: Option<PathBuf>,
    /// Tabs whose player was closed to let go of the file.
    released: Vec<(WindowId, u64, PathBuf)>,
}

impl Job {
    /// Changes files that are on screen.
    fn moves(&self) -> bool {
        matches!(self.what, What::Trash | What::Move | What::Rename | What::Adjust)
    }
}

/// Short jobs are over before anyone could read about them.
pub const SHOW_AFTER: Duration = Duration::from_millis(500);

/// Two jobs must not change the same files at once. An export only reads
/// them, so sorting photos can go on while a long one is running.
static CHANGES: Mutex<()> = Mutex::new(());
static EXPORTS: Mutex<()> = Mutex::new(());

/// The photo to show when some are gone: the next one, or the one before.
fn next_of(entries: &[Entry], current: &Path, gone: &HashSet<PathBuf>) -> Option<PathBuf> {
    let i = entries.iter().position(|e| e.path == current || e.pair.as_deref() == Some(current)).unwrap_or(0);
    let (head, tail) = entries.split_at(i);
    tail.iter().chain(head.iter().rev()).find(|e| !gone.contains(&e.path)).map(|e| e.path.clone())
}

impl App {
    /// The photos a command is about, in the order they are listed.
    pub fn selection(&self, wid: WindowId) -> Vec<Photo> {
        let Some(w) = self.windows.get(&wid) else { return Vec::new() };
        let photo = |e: &Entry| Photo { path: e.path.clone(), pair: e.pair.clone() };
        if let Overlay::Gallery(g) = &w.overlay {
            let chosen: HashSet<&PathBuf> = if g.picked.is_empty() { g.selected.iter().collect() } else { g.picked.iter().collect() };
            return g.nav.entries.iter().filter(|e| chosen.contains(&e.path)).map(photo).collect();
        }
        let tab = w.tab();
        match (&tab.path, tab.nav.current()) {
            (Some(p), Some(e)) if e.path == *p => vec![photo(e)],
            (Some(p), _) => vec![Photo { path: p.clone(), pair: None }],
            _ => Vec::new(),
        }
    }

    /// The selection, or a hint when there is none.
    pub fn selection_or_hint(&mut self, wid: WindowId) -> Option<Vec<Photo>> {
        let list = self.selection(wid);
        if list.is_empty() {
            self.toast(wid, t("files.none"), false);
            return None;
        }
        Some(list)
    }

    /// Every rejected photo of the folder, whatever the filter shows.
    pub fn rejected(&self, wid: WindowId) -> Vec<Photo> {
        let Some(w) = self.windows.get(&wid) else { return Vec::new() };
        let (nav, folder) = match &w.overlay {
            Overlay::Gallery(g) => (&g.nav, g.folder.is_some()),
            _ => (&w.tab().nav, true),
        };
        let mut n = Navigator { all: nav.all.clone(), filter: Filter { rating: 0, pick: Some(-1) }, ..Default::default() };
        n.refresh(self.config.pair_raw && folder, &self.marks, None);
        n.entries.into_iter().map(|e| Photo { path: e.path, pair: e.pair }).collect()
    }

    pub fn delete_rejected(&mut self, wid: WindowId) {
        let list = self.rejected(wid);
        if list.is_empty() {
            self.toast(wid, t("files.noRejected"), false);
            return;
        }
        self.ask_delete(wid, list, "confirm.deleteRejected");
    }

    pub fn delete_selected(&mut self, wid: WindowId) {
        if let Some(list) = self.selection_or_hint(wid) {
            self.ask_delete(wid, list, "confirm.deleteMany");
        }
    }

    fn ask_delete(&mut self, wid: WindowId, list: Vec<Photo>, many: &str) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let files = list.iter().map(|p| p.files().count()).sum::<usize>();
        let text = match &list[..] {
            [Photo { path, pair: Some(b) }] => tf("confirm.deletePair", &[&file_name(path), &file_name(b)]),
            [Photo { path, .. }] => tf("confirm.delete", &[&file_name(path)]),
            _ if files > list.len() => format!("{}\n{}", tf(many, &[&list.len().to_string()]), tf("confirm.withPairs", &[&files.to_string()])),
            _ => tf(many, &[&list.len().to_string()]),
        };
        let yes = Action::run(move |app, wid| {
            app.start_job(wid, What::Trash, list, None, |list, step| files::trash(&list, step));
        });
        w.open_dialog(Overlay::Confirm(ConfirmState { text, yes: Some(yes) }));
        w.request_redraw();
    }

    /// Ask for a folder and copy or move the selection there.
    pub fn transfer_selected(&mut self, wid: WindowId, mv: bool) {
        let Some(list) = self.selection_or_hint(wid) else { return };
        if mv && self.unsaved(wid, &list) {
            return;
        }
        let from = list[0].path.parent().map(|p| p.to_path_buf());
        let start = self.config.last_target.clone().filter(|d| d.is_dir()).or(from);
        let Some(dir) = pick_folder(if mv { t("dialog.moveTo") } else { t("dialog.copyTo") }, start) else { return };
        if mv && list.iter().all(|p| p.path.parent() == Some(dir.as_path())) {
            self.toast(wid, t("files.sameFolder"), false);
            return;
        }
        self.config.last_target = Some(dir.clone());
        self.mark_config();
        let to = dir.clone();
        let what = if mv { What::Move } else { What::Copy };
        self.start_job(wid, what, list, Some(dir), move |list, step| files::transfer(&list, &to, mv, step));
    }

    pub fn rename_selected(&mut self, wid: WindowId) {
        let Some(list) = self.selection_or_hint(wid) else { return };
        if self.unsaved(wid, &list) {
            return;
        }
        let state = crate::view::files::RenameState::new(list);
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.open_dialog(Overlay::Rename(state));
        w.ui.focus_requested = Some(crate::ui::id("rename.name"));
        w.request_redraw();
    }

    pub fn start_rename(&mut self, wid: WindowId, list: Vec<Photo>, names: Vec<String>) {
        self.start_job(wid, What::Rename, list, None, move |list, _| {
            files::rename(&list, &names).unwrap_or_else(|e| Report { failed: vec![(list[0].path.clone(), e)], ..Default::default() })
        });
    }

    pub fn export_selected(&mut self, wid: WindowId) {
        let Some(mut list) = self.selection_or_hint(wid) else { return };
        list.retain(|p| marks::supported(&p.path));
        if list.is_empty() {
            self.toast(wid, t("files.noPhotos"), false);
            return;
        }
        let edited = self.edited_among(&list).is_some();
        let state = crate::view::files::JpegState::new(list, &self.config, edited);
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.open_dialog(Overlay::Jpeg(state));
        w.request_redraw();
    }

    pub fn start_export(&mut self, wid: WindowId, list: Vec<Photo>, dir: PathBuf, quality: u8, side: Option<u32>, raw: bool) {
        let is_raw = |p: &Path| crate::media::kind_of(p) == Some(crate::media::MediaKind::Raw);
        let photos = list.iter().map(|p| {
            let src = p.pair.as_ref().filter(|b| is_raw(b) && (raw || self.marks.get(b).edits)).unwrap_or(&p.path);
            (src.clone(), self.marks.of(&p.path, p.pair.as_deref()))
        });
        let set = JpegSet { photos: photos.collect(), dir: dir.clone(), quality, side };
        self.start_job(wid, What::Export, list, Some(dir), move |_, step| {
            // the two workers report one at a time
            let step = Mutex::new(step);
            files::export_jpeg(&set, &|n| (step.lock().unwrap())(n))
        });
    }

    /// A photo of the list with edits that are not saved yet.
    fn edited_among(&self, list: &[Photo]) -> Option<PathBuf> {
        let mut dirty = self.windows.values().flat_map(|w| &w.tabs).filter(|t| t.edit.dirty()).filter_map(|t| t.path.as_ref());
        dirty.find(|p| list.iter().any(|x| x.files().any(|f| f == *p))).cloned()
    }

    pub fn unsaved(&mut self, wid: WindowId, list: &[Photo]) -> bool {
        let Some(p) = self.edited_among(list) else { return false };
        self.toast(wid, tf("files.unsaved", &[&file_name(&p)]), true);
        true
    }

    // ------------------------------------------------------------ jobs

    pub fn start_job<F>(&mut self, wid: WindowId, what: What, list: Vec<Photo>, dir: Option<PathBuf>, work: F)
    where
        F: FnOnce(Vec<Photo>, files::Step) -> Report + Send + 'static,
    {
        self.export_id += 1;
        let id = self.export_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let mut job = Job {
            id,
            what,
            done: 0,
            total: list.len(),
            started: Instant::now(),
            cancel: cancel.clone(),
            thread: None,
            wid,
            dir,
            released: Vec::new(),
        };
        if job.moves() {
            // players keep their file open
            let named: HashSet<&PathBuf> = list.iter().flat_map(|p| p.files()).collect();
            for (wid, w) in self.windows.iter_mut() {
                for tab in w.tabs.iter_mut().filter(|t| t.is_av()) {
                    if let Some(p) = tab.path.clone().filter(|p| named.contains(p)) {
                        if let Some(m) = tab.media() {
                            m.player.remember();
                        }
                        tab.content = Content::Empty;
                        job.released.push((*wid, tab.id, p));
                    }
                }
            }
        }
        let (tx, waker) = self.sh().loader.sender();
        let run = move || {
            let turn = if what == What::Export { &EXPORTS } else { &CHANGES };
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            // ratings on their way to these files come first
            marks::flush(|path, edits, r| {
                let result = r.map(|_| Entry::from_path(&path));
                let _ = tx.send(Msg::Marked { path, edits, result });
            });
            let mut last = Instant::now();
            let mut step = |done: usize| {
                if last.elapsed() > Duration::from_millis(100) {
                    last = Instant::now();
                    let _ = tx.send(Msg::JobProgress { id, done });
                    waker();
                }
                !cancel.load(Ordering::Relaxed)
            };
            let first = list[0].path.clone();
            let work = std::panic::AssertUnwindSafe(|| work(list, &mut step));
            let report = std::panic::catch_unwind(work).unwrap_or_else(|_| Report { failed: vec![(first, "internal error".into())], ..Default::default() });
            let _ = tx.send(Msg::JobDone { id, report });
            waker();
        };
        match std::thread::Builder::new().name("files".into()).spawn(run) {
            Ok(h) => job.thread = Some(h),
            Err(e) => {
                self.toast(wid, e.to_string(), true);
                return;
            }
        }
        // show the notice when it takes longer
        if let Some(w) = self.windows.get_mut(&wid) {
            w.request_redraw();
        }
        self.jobs.push(job);
    }

    pub fn job_progress(&mut self, id: u64, done: usize) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.done = done;
            for w in self.windows.values_mut() {
                w.request_redraw();
            }
        }
    }

    /// Changes on disk are looked at after the jobs that make them.
    pub fn jobs_move_files(&self) -> bool {
        self.jobs.iter().any(|j| j.moves())
    }

    pub fn job_done(&mut self, id: u64, report: Report) {
        let Some(i) = self.jobs.iter().position(|j| j.id == id) else { return };
        let job = self.jobs.remove(i);
        let wid = if self.windows.contains_key(&job.wid) { Some(job.wid) } else { self.target_window() };
        self.marks.follow(&report.gone, &report.copies);
        if job.what == What::Rename {
            self.follow_renames(&report.gone);
        } else {
            self.files_gone(&report.gone);
        }
        self.files_changed(&report.changed);
        for (wid, tab, path) in &job.released {
            // still there, or under a new name
            let Some(i) = self.windows.get(wid).and_then(|w| w.tabs.iter().position(|t| t.id == *tab)) else { continue };
            let tab = &self.windows[wid].tabs[i];
            if let Some(p) = tab.path.clone().filter(|_| matches!(tab.content, Content::Empty)) {
                if p == *path || job.what == What::Rename {
                    self.load_into_tab(*wid, i, p, false);
                }
            }
        }
        // list the folders again: this puts everything in its place
        let new = report.gone.iter().filter_map(|g| g.1.as_ref()).chain(report.copies.iter().map(|c| &c.1));
        let touched = report.gone.iter().map(|g| &g.0).chain(new).filter_map(|p| p.parent().map(|d| d.to_path_buf()));
        let mut dirs: HashSet<PathBuf> = touched.collect();
        dirs.extend(job.dir.clone());
        dirs.extend(report.changed.iter().filter_map(|p| p.parent().map(|d| d.to_path_buf())));
        self.relist(|d| dirs.contains(d));
        for e in &report.failed {
            log::warn!("{:?} {}: {}", job.what, e.0.display(), e.1);
        }
        if let Some(wid) = wid {
            let (text, error) = summary(&job, &report);
            self.toast(wid, text, error);
        }
        if !self.jobs_move_files() {
            for c in std::mem::take(&mut self.deferred) {
                self.folder_changed(c.refreshed());
            }
        }
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
    }

    /// Photos were deleted or moved away: go on with the ones that follow.
    fn files_gone(&mut self, gone: &[(PathBuf, Option<PathBuf>)]) {
        if gone.is_empty() {
            return;
        }
        let set: HashSet<PathBuf> = gone.iter().map(|g| g.0.clone()).collect();
        for p in &set {
            self.sh().loader.invalidate(p);
            self.sh().thumbs.invalidate(p);
            self.pages.remove(p);
        }
        let mut load: Vec<(WindowId, usize, Option<PathBuf>)> = Vec::new();
        for (wid, w) in self.windows.iter_mut() {
            // when comparing, go on with one of the others
            let partner = w.compare.as_ref().and_then(|c| c.shots.iter().map(|s| &s.path).find(|p| !set.contains(*p))).cloned();
            for p in &set {
                w.drop_compared(p);
            }
            let active = w.active;
            for (i, tab) in w.tabs.iter_mut().enumerate() {
                if let Some(p) = tab.path.clone().filter(|p| set.contains(p)) {
                    let next = partner.clone().filter(|_| i == active).or_else(|| next_of(&tab.nav.entries, &p, &set));
                    load.push((*wid, i, next));
                }
                for p in &set {
                    tab.nav.remove(p);
                }
                if let Some(p) = &tab.path {
                    tab.nav.set_current(p);
                }
            }
            if let Some(g) = w.gallery_mut() {
                if let Some(s) = g.selected.clone().filter(|s| set.contains(s)) {
                    g.selected = next_of(&g.nav.entries, &s, &set);
                }
                g.picked.retain(|p| !set.contains(p));
                for p in &set {
                    g.nav.remove(p);
                }
            }
        }
        self.config.recent.retain(|r| !set.contains(&r.path));
        self.mark_config();
        for (wid, i, next) in load {
            match next {
                Some(n) => self.load_into_tab(wid, i, n, false),
                None => {
                    let Some(w) = self.windows.get_mut(&wid) else { continue };
                    let tab = &mut w.tabs[i];
                    tab.path = None;
                    tab.kind = None;
                    tab.reload = false;
                    tab.nav.index = None;
                    tab.content = Content::Empty;
                    tab.edit.reset();
                    self.update_title(wid);
                }
            }
        }
    }

    /// Files got new contents under the same name.
    fn files_changed(&mut self, changed: &[PathBuf]) {
        for p in changed {
            self.sh().loader.invalidate(p);
            self.sh().thumbs.invalidate(p);
            self.pages.remove(p);
            let entry = Entry::from_path(p);
            let mut shown = false;
            for w in self.windows.values_mut() {
                for s in w.compare.iter_mut().flat_map(|c| &mut c.shots).filter(|s| s.path == *p) {
                    s.reload();
                }
                for tab in &mut w.tabs {
                    if let Some(e) = &entry {
                        tab.nav.replace(p, e);
                    }
                    if tab.path.as_ref() == Some(p) && tab.image().is_some() {
                        tab.reload = true;
                        shown = true;
                    }
                }
                if let (Some(g), Some(e)) = (w.gallery_mut(), &entry) {
                    g.nav.replace(p, e);
                }
            }
            if shown {
                self.sh().loader.request_decode(p, Stage::Quick, PRIO_CURRENT);
            }
        }
    }

    fn follow_renames(&mut self, moved: &[(PathBuf, Option<PathBuf>)]) {
        let map: HashMap<PathBuf, Entry> = moved.iter().filter_map(|(a, b)| Some((a.clone(), Entry::from_path(b.as_ref()?)?))).collect();
        if map.is_empty() {
            return;
        }
        for p in map.iter().flat_map(|(a, b)| [a, &b.path]) {
            self.sh().loader.invalidate(p);
            self.sh().thumbs.invalidate(p);
            self.pages.remove(p);
        }
        let follow = |p: &mut PathBuf| {
            let new = map.get(p);
            if let Some(e) = new {
                *p = e.path.clone();
            }
            new.is_some()
        };
        let mut reload = Vec::new();
        for w in self.windows.values_mut() {
            for tab in &mut w.tabs {
                tab.nav.follow(&map);
                tab.history.iter_mut().for_each(|h| {
                    follow(h);
                });
                if tab.path.as_mut().is_some_and(&follow) && tab.image().is_some() {
                    // the image can be decoded again from its new name only
                    tab.reload = true;
                    reload.extend(tab.path.clone());
                } else if matches!(tab.content, Content::Loading) {
                    reload.extend(tab.path.clone());
                }
            }
            for s in w.compare.iter_mut().flat_map(|c| &mut c.shots) {
                if follow(&mut s.path) {
                    s.reload();
                }
            }
            if let Some(g) = w.gallery_mut() {
                g.nav.follow(&map);
                g.selected.as_mut().map(&follow);
                g.picked.iter_mut().for_each(|p| {
                    follow(p);
                });
            }
        }
        self.config.recent.iter_mut().for_each(|r| {
            follow(&mut r.path);
        });
        self.mark_config();
        for (a, b) in &map {
            crate::media::resume::renamed(a, &b.path);
        }
        for p in reload {
            self.sh().loader.request_decode(&p, Stage::Quick, PRIO_CURRENT);
        }
        for wid in self.windows.keys().copied().collect::<Vec<_>>() {
            self.update_title(wid);
        }
    }

    pub fn cancel_jobs(&mut self) {
        for j in &self.jobs {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The program is about to end while files are being worked on.
    pub fn ask_stop_jobs(&mut self) {
        let Some(wid) = self.target_window() else { return };
        let Some(j) = self.jobs.first() else { return };
        let text = tf("confirm.stopJob", &[t(title(j.what)), &j.done.to_string(), &j.total.to_string()]);
        let yes = Action::run(|app, _| {
            app.cancel_jobs();
            app.leaving = true;
            app.quit = true;
        });
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.open_dialog(Overlay::Confirm(ConfirmState { text, yes: Some(yes) }));
        w.request_redraw();
    }

    /// Let the photo in work be finished before the program ends.
    pub fn finish_jobs(&mut self) {
        self.cancel_jobs();
        for h in self.jobs.iter_mut().filter_map(|j| j.thread.take()) {
            let _ = h.join();
        }
    }
}

pub fn pick_folder(title: &str, start: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("LUMEO_TEST_FOLDER") {
        return Some(d.into());
    }
    let mut dlg = rfd::FileDialog::new().set_title(title);
    if let Some(d) = start {
        dlg = dlg.set_directory(d);
    }
    dlg.pick_folder()
}

pub fn title(w: What) -> &'static str {
    match w {
        What::Trash => "job.trash",
        What::Copy => "job.copy",
        What::Move => "job.move",
        What::Rename => "job.rename",
        What::Export => "job.export",
        What::Adjust => "job.adjust",
    }
}

fn summary(job: &Job, r: &Report) -> (String, bool) {
    let folder = job.dir.as_ref().map(|d| file_name(d)).unwrap_or_default();
    let n = r.photos.to_string();
    let mut text = match job.what {
        What::Trash if r.photos == 1 && job.total == 1 => t("toast.deleted").to_string(),
        What::Trash => tf("files.trashed", &[&n]),
        What::Copy => tf("files.copied", &[&n, &folder]),
        What::Move => tf("files.moved", &[&n, &folder]),
        What::Rename => tf("files.renamed", &[&n]),
        What::Export => tf("files.exported", &[&n, &folder]),
        What::Adjust => tf("files.adjusted", &[&n]),
    };
    if r.numbered > 0 {
        text += &format!("\n{}", tf("files.numbered", &[&r.numbered.to_string()]));
    }
    if let Some((p, e)) = r.failed.first() {
        let why = format!("{}: {e}", file_name(p));
        let fail = if r.failed.len() == 1 { tf("files.failedOne", &[&why]) } else { tf("files.failed", &[&r.failed.len().to_string(), &why]) };
        text = if r.photos == 0 { fail } else { format!("{text}\n{fail}") };
    } else if r.photos < job.total {
        text = format!("{text}\n{}", t("files.stopped"));
    }
    (text, !r.failed.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_on_after_a_delete() {
        let e = |n: &str, pair: Option<&str>| Entry {
            path: n.into(),
            name: n.into(),
            kind: crate::media::MediaKind::Image,
            size: 0,
            modified: None,
            created: None,
            pair: pair.map(|p| p.into()),
        };
        let list = [e("a", None), e("b", Some("b2")), e("c", None), e("d", None)];
        let next = |cur: &str, gone: &[&str]| next_of(&list, Path::new(cur), &gone.iter().map(PathBuf::from).collect()).map(|p| p.display().to_string());
        assert_eq!(next("b", &["b", "c"]).as_deref(), Some("d"));
        assert_eq!(next("b2", &["b", "b2"]).as_deref(), Some("c"));
        assert_eq!(next("d", &["c", "d"]).as_deref(), Some("b"));
        assert_eq!(next("a", &["a", "b", "c", "d"]), None);
        let map = HashMap::from([(PathBuf::from("a"), e("b", None)), (PathBuf::from("b"), e("a", None)), (PathBuf::from("b2"), e("a2", None))]);
        let mut nav = Navigator { all: list.to_vec(), entries: list.to_vec(), ..Default::default() };
        nav.follow(&map);
        let names: Vec<_> = nav.entries.iter().map(|e| e.path.display().to_string()).collect();
        assert_eq!((names.join(" "), nav.entries[1].pair.clone()), ("b a c d".into(), Some("a2".into())));
    }
}
