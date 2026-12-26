//! Application: event loop handling, windows, opening/loading media, commands.

use crate::commands::{Command, Keymap};
use crate::config::{Config, ThemePref};
use crate::edit::EditOp;
use crate::geom::{Rect, vec2};
use crate::gfx::{Renderer, TextSystem};
use crate::i18n::{t, tf};
use crate::media::decode::Stage;
use crate::media::folder::{Navigator, SortKey};
use crate::media::loader::{Loader, Msg, PRIO_CURRENT, PRIO_FULL, PRIO_PREFETCH};
use crate::media::player::{FramePixels, Options, Player};
use crate::media::thumbs::Thumbs;
use crate::media::watch::{Changes, FolderWatcher};
use crate::platform::Awake;
use crate::media::{MediaKind, kind_of};
use crate::tab::{Content, MediaContent, Tab};
use crate::ui::{Btn, KeyPress, Theme};
use crate::window::{Action, Overlay, Win};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

#[derive(Debug, Clone)]
pub enum UserEvent {
    Wake,
    Ipc { paths: Vec<PathBuf>, new_window: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenTarget {
    Replace,
    NewTab,
    NewWindow,
}

/// Per-second frame statistics, enabled with `LUMEO_PROFILE=1`.
#[derive(Default)]
pub struct Profiler {
    since: Option<Instant>,
    frames: u32,
    build: Duration,
    render: Duration,
    worst: Duration,
    why_ui: u32,
    why_thumbs: u32,
    why_skip: u32,
}

impl Profiler {
    fn record(&mut self, build: Duration, render: Duration, ui: bool, thumbs: bool, skip: bool) {
        let now = Instant::now();
        let t0 = *self.since.get_or_insert(now);
        self.frames += 1;
        self.build += build;
        self.render += render;
        self.worst = self.worst.max(build + render);
        self.why_ui += ui as u32;
        self.why_thumbs += thumbs as u32;
        self.why_skip += skip as u32;
        if now - t0 >= Duration::from_secs(1) {
            let n = self.frames.max(1);
            log::info!(
                "profile: {} fps, build {:.2} ms, render {:.2} ms, worst {:.2} ms, redraw requested by ui {} / thumbs {} / skipped {}, rss {}",
                self.frames,
                self.build.as_secs_f64() * 1000.0 / n as f64,
                self.render.as_secs_f64() * 1000.0 / n as f64,
                self.worst.as_secs_f64() * 1000.0,
                self.why_ui,
                self.why_thumbs,
                self.why_skip,
                crate::platform::memory_usage().map(crate::media::human_size).unwrap_or_default(),
            );
            *self = Profiler { since: Some(now), ..Default::default() };
        }
    }
}

pub struct Shared {
    pub renderer: Renderer,
    pub text: TextSystem,
    pub loader: Loader,
    pub thumbs: Thumbs,
    pub theme: Theme,
}

pub struct App {
    pub sh: Option<Shared>,
    pub config: Config,
    pub keymap: Keymap,
    pub windows: HashMap<WindowId, Win>,
    pub last_active: Option<WindowId>,
    pub proxy: EventLoopProxy<UserEvent>,
    pub wake_pending: Arc<AtomicBool>,
    pub pending_open: Vec<(Vec<PathBuf>, bool)>,
    pub closed_tabs: Vec<PathBuf>,
    pub config_dirty: bool,
    pub config_saved_at: Instant,
    pub export_id: u64,
    /// Work on files in the background.
    pub jobs: Vec<crate::batch::Job>,
    /// Tone and colour to carry to other photos.
    pub copied: Option<(crate::gfx::Adjust, crate::media::develop::Curve)>,
    /// Changes on disk seen while a job was moving files.
    pub deferred: Vec<Changes>,
    /// The user has agreed to stop the jobs and quit.
    pub leaving: bool,
    /// Unsaved edits may be lost: it was asked.
    pub discard: bool,
    pub search_serial: u64,
    pub new_windows: Vec<(Option<Tab>, Vec<PathBuf>)>,
    pub quit: bool,
    pub screenshot: Option<PathBuf>,
    pub schedule: HashMap<WindowId, Option<Instant>>,
    pub pages: HashMap<PathBuf, (Arc<crate::gfx::GpuImage>, Instant)>,
    pub profiler: Option<Profiler>,
    pub first_frame_done: bool,
    pub test_touch: bool,
    pub updates: crate::update::Updates,
    /// Start again after the end.
    pub restart: bool,
    /// Tabs from before a restart.
    pub session: Option<crate::install::Session>,
    pub watcher: Option<FolderWatcher>,
    pub awake: Awake,
    pub marks: crate::media::marks::Marks,
}

pub fn theme_for(pref: ThemePref, system_dark: Option<bool>) -> Theme {
    match pref {
        ThemePref::Dark => Theme::dark(),
        ThemePref::Light => Theme::light(),
        ThemePref::System => {
            if system_dark.or_else(crate::platform::system_dark_mode).unwrap_or(true) {
                Theme::dark()
            } else {
                Theme::light()
            }
        }
    }
}

impl App {
    pub fn new(proxy: EventLoopProxy<UserEvent>, initial: Vec<PathBuf>, new_window: bool) -> App {
        let config = Config::load();
        crate::i18n::set_lang(config.language);
        let keymap = Keymap::new(&config.keybindings);
        App {
            sh: None,
            config,
            keymap,
            windows: HashMap::new(),
            last_active: None,
            proxy,
            wake_pending: Arc::new(AtomicBool::new(false)),
            pending_open: vec![(initial, new_window)],
            closed_tabs: Vec::new(),
            marks: Default::default(),
            config_dirty: false,
            config_saved_at: Instant::now(),
            export_id: 0,
            copied: None,
            jobs: Vec::new(),
            deferred: Vec::new(),
            leaving: false,
            discard: false,
            search_serial: 0,
            new_windows: Vec::new(),
            quit: false,
            screenshot: std::env::var("LUMEO_SCREENSHOT").ok().map(PathBuf::from),
            schedule: HashMap::new(),
            pages: HashMap::new(),
            profiler: std::env::var_os("LUMEO_PROFILE").map(|_| Profiler::default()),
            first_frame_done: false,
            test_touch: std::env::var_os("LUMEO_TEST_TOUCH").is_some(),
            updates: Default::default(),
            restart: false,
            session: None,
            watcher: None,
            awake: Awake::Normal,
        }
    }

    pub fn sh(&mut self) -> &mut Shared {
        self.sh.as_mut().expect("shared state")
    }

    pub fn mark_config(&mut self) {
        self.config_dirty = true;
    }

    // ------------------------------------------------------------------ windows

    fn window_attributes(&self, restore_geom: bool) -> winit::window::WindowAttributes {
        let mut attrs = Window::default_attributes()
            .with_title("Lumeo")
            .with_decorations(false)
            .with_min_inner_size(LogicalSize::new(420.0, 300.0))
            .with_inner_size(LogicalSize::new(1180.0, 760.0))
            .with_visible(false);
        if restore_geom {
            if let Some(g) = &self.config.window {
                if g.w >= 300 && g.h >= 200 {
                    attrs = attrs.with_inner_size(PhysicalSize::new(g.w, g.h)).with_position(PhysicalPosition::new(g.x, g.y));
                }
                attrs = attrs.with_maximized(g.maximized);
            }
        }
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_undecorated_shadow(true);
            if let Some(icon) = crate::app_icon() {
                attrs = attrs.with_taskbar_icon(Some(icon.clone()));
                attrs = attrs.with_window_icon(Some(icon));
            }
        }
        attrs
    }

    pub fn create_window(&mut self, el: &ActiveEventLoop, tab: Option<Tab>) -> Option<WindowId> {
        let first = self.sh.is_none();
        let window = match el.create_window(self.window_attributes(first)) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                log::error!("create window: {e}");
                return None;
            }
        };
        if first {
            crate::startup_mark("window");
        }
        let gfx = if first {
            match Renderer::new(window.clone(), el.owned_display_handle(), self.config.gpu) {
                Ok((r, g)) => {
                    crate::startup_mark("renderer");
                    let mut loader_up = Some(r.up.clone());
                    let wake = self.wake_pending.clone();
                    let proxy = self.proxy.clone();
                    let waker: crate::media::loader::Waker = Arc::new(move || {
                        if !wake.swap(true, Ordering::AcqRel) {
                            let _ = proxy.send_event(UserEvent::Wake);
                        }
                    });
                    let theme = theme_for(self.config.theme, window.theme().map(|t| t == winit::window::Theme::Dark));
                    self.sh = Some(Shared {
                        renderer: r,
                        text: {
                            let t = TextSystem::new();
                            crate::startup_mark("fonts");
                            t
                        },
                        loader: {
                            let mut l = Loader::new(waker);
                            l.uploader = loader_up.take();
                            l
                        },
                        thumbs: Thumbs::new(),
                        theme,
                    });
                    g
                }
                Err(e) => {
                    log::error!("GPU init failed: {e}");
                    rfd::MessageDialog::new()
                        .set_title("Lumeo")
                        .set_description(format!("Could not initialise the GPU renderer:\n{e}"))
                        .show();
                    el.exit();
                    return None;
                }
            }
        } else {
            match self.sh().renderer.create_window_gfx(window.clone()) {
                Ok(g) => g,
                Err(e) => {
                    log::error!("surface: {e}");
                    return None;
                }
            }
        };
        let mut win = Win::new(window.clone(), gfx);
        win.update_frame_interval();
        win.maximized = window.is_maximized();
        if let Some(t) = tab {
            win.tabs = vec![t];
        }
        let id = window.id();
        self.windows.insert(id, win);
        self.last_active = Some(id);
        self.check_monitor(id, true);
        window.set_visible(true);
        window.request_redraw();
        Some(id)
    }

    fn save_window_geom(&mut self, id: WindowId) {
        let Some(w) = self.windows.get(&id) else { return };
        if w.fullscreen {
            return;
        }
        let maximized = w.window.is_maximized();
        let mut g = self.config.window.clone().unwrap_or_default();
        g.maximized = maximized;
        if !maximized {
            let s = w.window.inner_size();
            g.w = s.width;
            g.h = s.height;
            if let Ok(p) = w.window.outer_position() {
                g.x = p.x;
                g.y = p.y;
            }
        }
        self.config.window = Some(g);
        self.mark_config();
    }

    pub fn close_window(&mut self, el: &ActiveEventLoop, id: WindowId) {
        self.save_window_geom(id);
        if let Some(mut w) = self.windows.remove(&id) {
            for t in w.tabs.drain(..) {
                if let Some(p) = &t.path {
                    self.closed_tabs.push(p.clone());
                }
            }
        }
        if self.last_active == Some(id) {
            self.last_active = self.windows.keys().next().copied();
        }
        if self.windows.is_empty() {
            self.config.save();
            el.exit();
        }
    }

    pub fn target_window(&self) -> Option<WindowId> {
        self.last_active.filter(|id| self.windows.contains_key(id)).or_else(|| self.windows.keys().next().copied())
    }

    // ------------------------------------------------------------------ opening

    /// Open paths (files, folders) according to `target`.
    pub fn open_paths(&mut self, wid: WindowId, paths: Vec<PathBuf>, target: OpenTarget) {
        let (subs, media): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| crate::media::tracks::is_subtitles(p));
        if !media.is_empty() {
            self.open_media(wid, media, target);
        }
        if !subs.is_empty() {
            self.add_subtitles(wid, subs, target);
        }
    }

    /// Subtitles go to the video in the active tab, or open the one next to
    /// them.
    fn add_subtitles(&mut self, wid: WindowId, subs: Vec<PathBuf>, target: OpenTarget) {
        let video = |app: &App| app.windows.get(&wid).and_then(|w| w.tab().media()).is_some_and(|m| m.kind == MediaKind::Video);
        if !video(self) {
            if let Some(v) = crate::media::tracks::video_of(&subs[0]) {
                self.open_media(wid, vec![v], target);
            }
        }
        let found = video(self);
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let Some(m) = w.tab().media().filter(|_| found) else {
            w.toast(t("subs.noVideo"), false);
            w.request_redraw();
            return;
        };
        let name = crate::media::folder::file_name(subs.last().unwrap());
        let failed = subs.iter().find(|s| m.player.add_subtitles(s).inspect_err(|e| log::warn!("subtitles {}: {e}", s.display())).is_err());
        match failed.map(|f| crate::media::folder::file_name(f)) {
            Some(f) => w.toast(tf("subs.failed", &[&f]), true),
            None => w.toast_keyed(tf("toast.subtitle", &[&name]), false, Some("track")),
        }
        w.request_redraw();
    }

    fn open_media(&mut self, wid: WindowId, paths: Vec<PathBuf>, target: OpenTarget) {
        let paths: Vec<PathBuf> = paths.into_iter().map(|p| std::fs::canonicalize(&p).map(strip_unc).unwrap_or(p)).collect();
        if paths.is_empty() {
            return;
        }
        if target == OpenTarget::NewWindow {
            self.new_windows.push((None, paths));
            return;
        }
        if target == OpenTarget::Replace {
            let again = paths.clone();
            if self.keep_edits(wid, move |app, wid| app.open_media(wid, again, target)) {
                return;
            }
        }
        let Some(win) = self.windows.get_mut(&wid) else { return };
        let idx = match target {
            OpenTarget::NewTab => {
                let empty = win.tab().path.is_none() && matches!(win.tab().content, Content::Empty);
                if empty {
                    win.active
                } else {
                    win.tabs.insert(win.active + 1, Tab::new());
                    win.active + 1
                }
            }
            _ => win.active,
        };
        self.switch_tab(wid, idx);
        if paths.len() == 1 && paths[0].is_dir() {
            self.open_folder(wid, idx, paths[0].clone());
            return;
        }
        let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file() && kind_of(p).is_some()).cloned().collect();
        if files.is_empty() {
            if let Some(w) = self.windows.get_mut(&wid) {
                w.toast(format!("{}: {}", t("error.open"), paths[0].display()), true);
            }
            return;
        }
        if files.len() > 1 {
            // Browse just the dropped/opened files, in Explorer-like order.
            let mut entries: Vec<_> = files.iter().filter_map(|p| crate::media::folder::Entry::from_path(p)).collect();
            crate::media::folder::sort_entries(&mut entries, self.config.sort, None);
            self.load_marks(entries.clone());
            let mut nav = Navigator { all: entries, custom: true, ..Default::default() };
            nav.refresh(self.config.pair_raw, &self.marks, None);
            let first = nav.entries.first().map(|e| e.path.clone());
            if let Some(w) = self.windows.get_mut(&wid) {
                w.tabs[idx].nav = nav;
            }
            if let Some(f) = first {
                self.load_into_tab(wid, idx, f, false);
            }
            return;
        }
        self.load_into_tab(wid, idx, files[0].clone(), true);
    }

    pub fn open_folder(&mut self, wid: WindowId, idx: usize, dir: PathBuf) {
        let listing = crate::media::folder::list_sorted(&dir, self.config.sort);
        self.load_marks(listing.entries.clone());
        let mut nav = Navigator { dir: Some(dir.clone()), all: listing.entries, explorer: listing.explorer, ..Default::default() };
        nav.refresh(self.config.pair_raw, &self.marks, None);
        let first = nav.entries.first().map(|e| e.path.clone());
        if let Some(w) = self.windows.get_mut(&wid) {
            w.tabs[idx].nav = nav;
        }
        match first {
            Some(f) => self.load_into_tab(wid, idx, f, false),
            None => {
                if let Some(w) = self.windows.get_mut(&wid) {
                    w.toast(format!("{} — {}", dir.display(), t("gallery.empty")), true);
                }
            }
        }
    }

    pub fn switch_tab(&mut self, wid: WindowId, idx: usize) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        if idx >= w.tabs.len() {
            return;
        }
        if idx != w.active {
            // pause media of the tab we leave
            if let Some(m) = w.tab().media() {
                m.player.set_pause(true);
            }
            w.active = idx;
            w.ui.focus = None;
        }
        self.update_title(wid);
        if let Some(w) = self.windows.get_mut(&wid) {
            w.request_redraw();
        }
    }

    pub fn update_title(&mut self, wid: WindowId) {
        if let Some(w) = self.windows.get(&wid) {
            let t = w.tab();
            let dirty = if t.edit.dirty() { "● " } else { "" };
            let title = if t.path.is_some() || t.virtual_name.is_some() { format!("{dirty}{} — Lumeo", t.title()) } else { "Lumeo".into() };
            w.window.set_title(&title);
        }
    }

    /// Load `path` into tab `idx`. When `relist`, the tab's folder listing is rebuilt.
    pub fn load_into_tab(&mut self, wid: WindowId, idx: usize, path: PathBuf, relist: bool) {
        let kind = kind_of(&path);
        self.config.add_recent(&path);
        self.mark_config();
        let volume = self.config.volume;
        let muted = self.config.muted;
        let autoplay = self.config.autoplay_video;
        let loop_video = self.config.loop_video;
        // a looped clip has no place to go on from
        let resume = self.config.resume && !loop_video && kind == Some(MediaKind::Video);
        let gpu = (cfg!(windows) && self.config.video_gpu).then(|| self.sh().renderer.up.clone());
        let sort = self.config.sort;
        let pairs = self.config.pair_raw;
        let waker = self.sh().loader.waker.clone();
        let cached = self.sh().loader.cache.get(&path);
        let Some(win) = self.windows.get_mut(&wid) else { return };
        let Some(tab) = win.tabs.get_mut(idx) else { return };
        let mut ready = None;
        tab.content = Content::Empty; // drops any player
        tab.path = Some(path.clone());
        tab.kind = kind;
        tab.virtual_name = None;
        tab.view = Default::default();
        tab.edit.reset();
        tab.av = Default::default();
        tab.load_started = Instant::now();
        tab.raw_full_requested = false;
        tab.reload = false;
        tab.resized = false;
        tab.loupe_due = tab.loupe.is_some();
        tab.reading_scroll = 0.0;
        tab.push_history(&path);
        if !relist {
            if tab.nav.filter.is_none() {
                tab.nav.set_current(&path);
            } else {
                // the photo we leave may not fit the filter any more
                tab.nav.refresh(pairs, &self.marks, Some(&path));
            }
        }
        let tab_id = tab.id;
        match kind {
            Some(k) if k.is_image() => {
                tab.content = Content::Loading;
                ready = cached;
            }
            Some(k) if k.is_av() => {
                // libmpv is loaded on first use, not at startup
                if !crate::media::mpv::available() {
                    tab.content = Content::Error(t("error.mpv").to_string());
                } else {
                    let start_paused = !autoplay && k == MediaKind::Video;
                    match Player::open(&path, Options { volume, muted, start_paused, resume, gpu: gpu.as_ref() }, waker) {
                        Ok(p) => {
                            if loop_video && k == MediaKind::Video {
                                p.set_loop(true);
                            }
                            tab.content = Content::Media(Box::new(MediaContent {
                                player: p,
                                texture: None,
                                tex_size: (0, 0),
                                shared: false,
                                kind: k,
                                scrub: None,
                                peek: None,
                                peeked: None,
                                resume_note: None,
                            }));
                        }
                        Err(e) => tab.content = Content::Error(e),
                    }
                }
            }
            _ => tab.content = Content::Error(t("error.open").to_string()),
        }
        let is_loading = matches!(tab.content, Content::Loading) && ready.is_none();
        win.request_redraw();
        if let Some(d) = ready {
            self.show_image(wid, idx, d);
        }
        if is_loading {
            self.sh().loader.request_decode(&path, Stage::Quick, PRIO_CURRENT);
        }
        if relist {
            if let Some(dir) = path.parent().map(|p| p.to_path_buf()) {
                if let Some(w) = self.windows.get_mut(&wid) {
                    let tab = &mut w.tabs[idx];
                    let same_dir = tab.nav.dir.as_deref() == Some(dir.as_path()) && !tab.nav.custom;
                    if same_dir {
                        tab.nav.refresh(pairs, &self.marks, Some(&path));
                    } else {
                        let all: Vec<_> = crate::media::folder::Entry::from_path(&path).into_iter().collect();
                        tab.nav = Navigator { dir: Some(dir.clone()), entries: all.clone(), all, index: Some(0), pending: true, ..Default::default() };
                    }
                    if !same_dir || tab.nav.index.is_none() {
                        tab.nav.pending = true;
                        self.sh().loader.spawn_io(move || {
                            let listing = crate::media::folder::list_sorted(&dir, sort);
                            Some(Msg::Listed { tab: tab_id, listing })
                        });
                    }
                }
            }
        }
        self.prefetch(wid, idx);
        self.update_title(wid);
    }

    fn prefetch(&mut self, wid: WindowId, idx: usize) {
        let Some(w) = self.windows.get(&wid) else { return };
        let Some(tab) = w.tabs.get(idx) else { return };
        // next, previous, then the one after next; nearer ones first
        let paths: Vec<PathBuf> =
            tab.nav.neighbors(2).into_iter().take(3).filter(|e| e.kind.is_image()).map(|e| e.path.clone()).collect();
        for (k, p) in paths.iter().enumerate() {
            self.sh().loader.request_decode(p, Stage::Quick, PRIO_PREFETCH - k as i64);
        }
    }

    /// Unsaved edits of the tab shown: ask, and go on with `then` if they may
    /// be lost. False: there are none.
    pub fn keep_edits(&mut self, wid: WindowId, then: impl FnOnce(&mut App, WindowId) + 'static) -> bool {
        let Some(w) = self.windows.get_mut(&wid).filter(|w| w.tab().edit.dirty()) else { return false };
        let yes = Action::run(move |app, wid| {
            if let Some(w) = app.windows.get_mut(&wid) {
                w.tab_mut().edit.reset();
            }
            then(app, wid);
        });
        w.open_dialog(Overlay::Confirm(crate::window::ConfirmState { text: t("confirm.discard").to_string(), yes: Some(yes) }));
        w.request_redraw();
        true
    }

    /// Something is about to close: stop it and ask if that would lose edits.
    fn ask_unsaved(&mut self) -> bool {
        let quit = self.quit;
        let losing = |w: &Win| w.tabs.iter().position(|t| t.edit.dirty());
        let Some((wid, i)) = self.windows.iter().filter(|(_, w)| quit || w.closing).find_map(|(id, w)| Some((*id, losing(w)?))) else { return false };
        self.quit = false;
        for w in self.windows.values_mut().filter(|w| quit || w.closing) {
            w.closing = false;
        }
        let dirty = |w: &Win| w.tabs.iter().filter(|t| t.edit.dirty()).map(|t| t.title()).collect::<Vec<_>>();
        let mut names: Vec<String> = if quit { self.windows.values().flat_map(dirty).collect() } else { dirty(&self.windows[&wid]) };
        if names.len() > 5 {
            let more = names.len() - 4;
            names.truncate(4);
            names.push(tf("confirm.more", &[&more.to_string()]));
        }
        let yes = Action::run(move |app, wid| {
            if quit {
                app.discard = true;
                app.quit = true;
            } else if let Some(w) = app.windows.get_mut(&wid) {
                w.tabs.iter_mut().for_each(|t| t.edit.reset());
                w.closing = true;
            }
        });
        if self.windows[&wid].active != i {
            self.switch_tab(wid, i);
        }
        let w = self.windows.get_mut(&wid).unwrap();
        w.open_dialog(Overlay::Confirm(crate::window::ConfirmState { text: format!("{}\n{}", t("confirm.close"), names.join("\n")), yes: Some(yes) }));
        w.window.focus_window();
        w.request_redraw();
        true
    }

    pub fn navigate(&mut self, wid: WindowId, delta: i32, same_type: bool) {
        let wrap = self.config.wrap_navigation;
        if self.keep_edits(wid, move |app, wid| app.navigate(wid, delta, same_type)) {
            return;
        }
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let idx = w.active;
        let tab = &w.tabs[idx];
        let group = if same_type { tab.kind.map(|k| k.group()) } else { None };
        let tab = &mut w.tabs[idx];
        let next = match &w.compare {
            None => tab.nav.step(delta, group, wrap),
            // change the photo in this pane, skipping the ones in the others
            Some(c) => {
                let start = tab.nav.index;
                let mut next = None;
                for _ in 0..crate::photo::COMPARE_MAX {
                    next = tab.nav.step(delta, Some(0), wrap);
                    tab.nav.index = next.or(start);
                    if next.is_none_or(|i| !c.has(&tab.nav.entries[i].path)) {
                        break;
                    }
                }
                tab.nav.index = start;
                next.filter(|i| !c.has(&tab.nav.entries[*i].path))
            }
        };
        let Some(next) = next else { return };
        let path = tab.nav.entries[next].path.clone();
        self.load_into_tab(wid, idx, path, false);
    }

    pub fn navigate_to_index(&mut self, wid: WindowId, i: usize) {
        let Some(e) = self.windows.get(&wid).and_then(|w| w.tab().nav.entries.get(i)) else { return };
        let path = e.path.clone();
        self.go_to(wid, path);
    }

    /// Show another file of the current list, asking about unsaved edits.
    pub fn go_to(&mut self, wid: WindowId, path: PathBuf) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        if w.tab().path.as_ref() == Some(&path) {
            return;
        }
        let next = path.clone();
        if self.keep_edits(wid, move |app, wid| app.go_to(wid, next)) {
            return;
        }
        let Some(idx) = self.windows.get(&wid).map(|w| w.active) else { return };
        self.load_into_tab(wid, idx, path, false);
    }

    // ------------------------------------------------------------------ messages

    fn handle_messages(&mut self) {
        let Some(sh) = self.sh.as_mut() else { return };
        let msgs: Vec<Msg> = sh.loader.rx.try_iter().collect();
        for m in msgs {
            self.handle_msg(m);
        }
    }

    fn handle_msg(&mut self, m: Msg) {
        match m {
            Msg::Decoded { path, stage, result } => {
                if !self.sh().loader.decode_finished(&path, stage) {
                    // the file changed while it was being decoded: read it again
                    let shown = self.windows.values().any(|w| w.tabs.iter().any(|t| t.path.as_deref() == Some(path.as_path())));
                    if shown {
                        self.sh().loader.request_decode(&path, Stage::Quick, PRIO_CURRENT);
                    }
                    return;
                }
                for w in self.windows.values_mut() {
                    for s in w.compare.iter_mut().flat_map(|c| &mut c.shots).filter(|s| s.path == path) {
                        s.decoded(&result);
                        w.window.request_redraw();
                    }
                }
                match result {
                    Ok(d) => {
                        self.sh().loader.cache.insert(path.clone(), d.clone());
                        let (mut show, mut developed) = (Vec::new(), Vec::new());
                        for (wid, w) in self.windows.iter_mut() {
                            for (i, tab) in w.tabs.iter_mut().enumerate() {
                                if tab.path.as_deref() != Some(path.as_path()) {
                                    continue;
                                }
                                if std::mem::take(&mut tab.reload) {
                                    let same = tab.image().is_some_and(|i| (i.source.width, i.source.height) == (d.width, d.height));
                                    if !same {
                                        tab.view = Default::default();
                                        tab.loupe_due = tab.loupe.is_some();
                                    }
                                    tab.raw_full_requested = false;
                                    show.push((*wid, i));
                                    continue;
                                }
                                match &tab.content {
                                    Content::Loading => show.push((*wid, i)),
                                    Content::Image(img) if img.source.preview && !d.preview => developed.push((*wid, i)),
                                    _ => {}
                                }
                            }
                        }
                        for (wid, i) in show {
                            self.show_image(wid, i, d.clone());
                        }
                        for (wid, i) in developed {
                            self.show_developed(wid, i, d.clone());
                        }
                        for w in self.windows.values().filter(|w| w.tabs.iter().any(|t| t.path.as_deref() == Some(path.as_path()))) {
                            w.window.request_redraw();
                        }
                    }
                    Err(e) => {
                        log::warn!("decode {}: {e}", path.display());
                        for w in self.windows.values_mut() {
                            for tab in w.tabs.iter_mut() {
                                if tab.path.as_deref() == Some(path.as_path()) && matches!(tab.content, Content::Loading) {
                                    tab.content = Content::Error(e.clone());
                                    w.dirty = true;
                                }
                            }
                            w.window.request_redraw();
                        }
                    }
                }
            }
            Msg::Listed { tab: tab_id, listing } => {
                self.load_marks(listing.entries.clone());
                let pairs = self.config.pair_raw;
                let mut target = None;
                for (wid, w) in self.windows.iter_mut() {
                    if let Some(i) = w.tabs.iter().position(|t| t.id == tab_id) {
                        let tab = &mut w.tabs[i];
                        if tab.path.as_ref().and_then(|p| p.parent()) == Some(listing.dir.as_path()) {
                            tab.nav.all = listing.entries;
                            tab.nav.dir = Some(listing.dir);
                            tab.nav.pending = false;
                            tab.nav.explorer = listing.explorer;
                            tab.nav.custom = false;
                            tab.nav.refresh(pairs, &self.marks, tab.path.as_deref());
                            w.filmstrip_target = tab.nav.index;
                            target = Some((*wid, i));
                        }
                        w.request_redraw();
                        break;
                    }
                }
                if let Some((wid, i)) = target {
                    self.prefetch(wid, i);
                }
            }
            Msg::Thumb { path, result } => {
                self.sh().thumbs.deliver(path, result);
                for w in self.windows.values_mut() {
                    w.window.request_redraw();
                }
            }
            Msg::EditDone { tab: tab_id, serial, result } => {
                if let Some(w) = self.windows.values_mut().find(|w| w.tabs.iter().any(|t| t.id == tab_id)) {
                    if let Some(tab) = w.tabs.iter_mut().find(|t| t.id == tab_id && t.edit.serial == serial) {
                        tab.edit.busy = false;
                        tab.edit.level_done = 0.0;
                        tab.edit.hold = false;
                        match result {
                            Ok(d) => {
                                let resized = std::mem::take(&mut tab.resized);
                                if let Content::Image(img) = &mut tab.content {
                                    let (old, new) = (img.size(), (d.width, d.height));
                                    img.display = d;
                                    img.gpu = None;
                                    img.gpu_frame = usize::MAX;
                                    img.frame = 0;
                                    if resized {
                                        tab.rescale_view(old, new);
                                    }
                                }
                            }
                            Err(e) => w.toasts.push(crate::window::Toast { text: e, error: true, until: Instant::now() + Duration::from_secs(4), key: None }),
                        }
                        w.request_redraw();
                    }
                }
            }
            Msg::Saved { tab: tab_id, path, result } => {
                // the new file is written from pixels: put the rating back in
                let from = self.windows.values().flat_map(|w| &w.tabs).find(|t| t.id == tab_id).and_then(|t| t.path.clone());
                let mark = from.map(|p| self.marks.get(&p)).filter(|m| !m.is_none());
                if let Some(m) = mark.filter(|_| result.is_ok()) {
                    self.write_marks(vec![(path.clone(), m)]);
                }
                self.sh().loader.cache.remove(&path);
                self.sh().thumbs.invalidate(&path);
                for s in self.windows.values_mut().filter_map(|w| w.compare.as_mut()).flat_map(|c| &mut c.shots) {
                    if s.path == path {
                        s.reload();
                    }
                }
                for w in self.windows.values_mut() {
                    if let Some(tab) = w.tabs.iter_mut().find(|t| t.id == tab_id) {
                        match &result {
                            Ok(()) => {
                                if tab.path.as_deref() == Some(path.as_path()) {
                                    tab.edit.saved_pos = tab.edit.pos;
                                }
                                if let Some(e) = crate::media::folder::Entry::from_path(&path) {
                                    tab.nav.replace(&path, &e);
                                }
                                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                w.toast(tf("toast.saved", &[&name]), false);
                            }
                            Err(e) => w.toast(tf("toast.saveFailed", &[e]), true),
                        }
                        w.request_redraw();
                    }
                }
                let wids: Vec<WindowId> = self.windows.keys().copied().collect();
                for wid in wids {
                    self.update_title(wid);
                }
            }
            Msg::Update(result) => self.update_checked(result),
            Msg::UpdateProgress(p) => self.update_progress(p),
            Msg::UpdateReady(result) => self.update_ready(result),
            Msg::Toast { text, error } => {
                if let Some(id) = self.target_window() {
                    if let Some(w) = self.windows.get_mut(&id) {
                        w.toast(text, error);
                    }
                }
            }
            Msg::ExportProgress { id, progress } => {
                if let Some(wid) = self.target_window() {
                    if let Some(w) = self.windows.get_mut(&wid) {
                        let pct = format!("{:.0}", progress * 100.0);
                        w.toast_keyed(tf("export.running", &[&pct]), false, Some(&format!("export{id}")));
                    }
                }
            }
            Msg::ExportDone { id, path, result } => {
                if let Some(wid) = self.target_window() {
                    if let Some(w) = self.windows.get_mut(&wid) {
                        let key = format!("export{id}");
                        match result {
                            Ok(()) => w.toast_keyed(tf("export.done", &[&path.display().to_string()]), false, Some(&key)),
                            Err(e) => w.toast_keyed(tf("export.failed", &[&e]), true, Some(&key)),
                        }
                    }
                }
            }
            Msg::Gallery { key, items } => {
                self.load_marks(items.clone());
                let pairs = self.config.pair_raw;
                for w in self.windows.values_mut() {
                    if let Some(g) = w.gallery_mut() {
                        if g.key == key {
                            g.nav.all = items.clone();
                            g.nav.refresh(pairs, &self.marks, g.selected.as_deref());
                            g.loading = false;
                            w.request_redraw();
                        }
                    }
                }
            }
            Msg::Search { serial, items } => {
                for w in self.windows.values_mut() {
                    if let Overlay::Palette(p) = &mut w.overlay {
                        if p.pool_serial == serial {
                            p.pool = items.clone();
                            p.pool_ready = true;
                            p.dirty = true;
                            w.request_redraw();
                        }
                    }
                }
            }
            Msg::Marks { serial, read } => self.marks_arrived(serial, read),
            Msg::Marked { path, edits, result } => self.marked(path, edits, result),
            Msg::Shaped { path, result } => {
                for w in self.windows.values_mut() {
                    for s in w.compare.iter_mut().flat_map(|c| &mut c.shots).filter(|s| s.path == path) {
                        s.shaped(&result);
                        w.window.request_redraw();
                    }
                }
            }
            Msg::Histogram { window, key, data } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.histogram.key = key;
                    w.histogram.data = Some(data);
                    w.histogram.busy = false;
                    w.request_redraw();
                }
            }
            Msg::FolderChanged(c) if self.jobs_move_files() => self.deferred.push(c),
            Msg::FolderChanged(c) => self.folder_changed(c),
            Msg::JobProgress { id, done } => self.job_progress(id, done),
            Msg::JobDone { id, report } => self.job_done(id, report),
            Msg::Relisted { listing } => self.relisted(listing),
            Msg::MonitorColor { window, profile } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    if w.gfx.display.as_ref().map(|p| p.id) != profile.as_ref().map(|p| p.id) {
                        log::info!("monitor {}: {}", w.monitor.as_deref().unwrap_or("?"), profile.as_ref().map_or("sRGB", |p| &p.name));
                        w.gfx.display = profile;
                        w.request_redraw();
                    }
                }
            }
            Msg::OpenPaths { paths, new_window } => {
                self.pending_open.push((paths, new_window));
            }
        }
    }

    // ------------------------------------------------------- changes on disk

    /// Watch the folders that are on screen.
    fn update_watcher(&mut self) {
        let Some(sh) = self.sh.as_ref() else { return };
        let mut dirs: Vec<&std::path::Path> = Vec::new();
        for w in self.windows.values() {
            let gallery = w.gallery().and_then(|g| g.folder.as_deref());
            let tabs = w.tabs.iter().filter_map(|t| t.nav.dir.as_deref().or_else(|| t.path.as_ref()?.parent()));
            for d in tabs.chain(gallery) {
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
            }
        }
        if self.watcher.is_none() {
            if dirs.is_empty() {
                return;
            }
            let (tx, waker) = sh.loader.sender();
            self.watcher = Some(FolderWatcher::new(tx, waker));
        }
        self.watcher.as_mut().unwrap().set_dirs(&dirs);
    }

    /// Another program changed files in a watched folder.
    pub fn folder_changed(&mut self, c: Changes) {
        let wids: Vec<WindowId> = self.windows.keys().copied().collect();
        // follow renamed files
        for (from, to) in &c.renames {
            for wid in &wids {
                let w = self.windows.get_mut(wid).unwrap();
                for tab in w.tabs.iter_mut().filter(|t| t.path.as_deref() == Some(from.as_path()) && !t.edit.dirty()) {
                    tab.path = Some(to.clone());
                    for h in tab.history.iter_mut().filter(|h| *h == from) {
                        *h = to.clone();
                    }
                    if let Some(e) = crate::media::folder::Entry::from_path(to) {
                        tab.nav.replace(from, &e);
                    }
                    // the image can be decoded again from its new name only
                    tab.reload = tab.image().is_some();
                }
                self.update_title(*wid);
            }
        }
        // forget what was made from files that changed
        for (path, stat) in &c.files {
            let known = |t: &Tab| t.nav.known(path).map(|e| (e.modified, e.size));
            // our own saves and events about attributes leave date and size as known
            let same = stat.is_some() && self.windows.values().flat_map(|w| &w.tabs).filter_map(known).all(|k| Some(k) == *stat);
            let listed = self.windows.values().flat_map(|w| &w.tabs).any(|t| known(t).is_some());
            let sh = self.sh();
            if !(same && listed) {
                sh.loader.invalidate(path);
                sh.thumbs.invalidate(path);
                self.pages.remove(path);
                for s in self.windows.values_mut().filter_map(|w| w.compare.as_mut()).flat_map(|c| &mut c.shots) {
                    if s.path == *path {
                        s.reload();
                    }
                }
            }
            for wid in &wids {
                for i in 0..self.windows[wid].tabs.len() {
                    let tab = &mut self.windows.get_mut(wid).unwrap().tabs[i];
                    if tab.path.as_deref() != Some(path.as_path()) || tab.edit.dirty() {
                        continue;
                    }
                    match stat {
                        None => self.current_file_gone(*wid, i),
                        Some(st) if known(tab).is_some_and(|k| k != *st) && !tab.is_av() => tab.reload = true,
                        _ => {}
                    }
                }
            }
        }
        // remember the new dates, so listing the folder again finds nothing new
        for e in self.windows.values_mut().flat_map(|w| w.tabs.iter_mut()).flat_map(|t| t.nav.all.iter_mut().chain(&mut t.nav.entries)) {
            if let Some(Some((modified, size))) = c.files.get(&e.path) {
                e.modified = *modified;
                e.size = *size;
            }
        }
        // decode what is shown again; the old picture stays until it is ready
        let reload: Vec<PathBuf> =
            self.windows.values().flat_map(|w| &w.tabs).filter(|t| t.reload).filter_map(|t| t.path.clone()).collect();
        for p in reload {
            self.sh().loader.request_decode(&p, Stage::Quick, PRIO_CURRENT);
        }
        self.relist(|d| c.dirs.contains(d));
    }

    /// The file in this tab was deleted: go to the one that took its place.
    fn current_file_gone(&mut self, wid: WindowId, idx: usize) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let tab = &mut w.tabs[idx];
        let pos = tab.path.clone().and_then(|p| tab.nav.remove(&p));
        // several files may have been deleted at once
        let after = pos.unwrap_or(0).min(tab.nav.entries.len());
        let (head, tail) = tab.nav.entries.split_at(after);
        let next = tail.iter().chain(head.iter().rev()).find(|e| e.path.exists()).map(|e| e.path.clone());
        match next {
            Some(n) => self.load_into_tab(wid, idx, n, false),
            None => {
                tab.path = None;
                tab.kind = None;
                tab.reload = false;
                tab.nav.index = None;
                tab.content = Content::Empty;
                w.request_redraw();
                self.update_title(wid);
            }
        }
    }

    /// List folders again in the background, for tabs and open galleries.
    pub fn relist(&mut self, which: impl Fn(&std::path::Path) -> bool) {
        let sort = self.config.sort;
        let Some(sh) = self.sh.as_ref() else { return };
        let mut dirs: Vec<PathBuf> = Vec::new();
        for w in self.windows.values() {
            for t in &w.tabs {
                if let Some(d) = t.nav.dir.as_ref().filter(|d| !t.nav.custom && which(d) && !dirs.contains(d)) {
                    dirs.push(d.clone());
                }
            }
            if let Some(g) = w.gallery() {
                if let Some(d) = g.folder.clone().filter(|d| which(d)) {
                    let key = g.key.clone();
                    sh.loader.spawn_io(move || {
                        let l = crate::media::folder::list_sorted(&d, sort);
                        Some(Msg::Gallery { key, items: l.entries })
                    });
                }
            }
        }
        for d in dirs {
            sh.loader.spawn_io(move || Some(Msg::Relisted { listing: crate::media::folder::list_sorted(&d, sort) }));
        }
    }

    fn relisted(&mut self, listing: crate::media::folder::Listing) {
        // a drive that went away lists as empty: keep what we have
        if listing.entries.is_empty() && !listing.dir.is_dir() {
            return;
        }
        // sidecars may have changed even when no photo did
        self.load_marks(listing.entries.clone());
        let pairs = self.config.pair_raw;
        let mut stale: Vec<PathBuf> = Vec::new();
        let mut touched: Vec<(WindowId, usize)> = Vec::new();
        for (wid, w) in self.windows.iter_mut() {
            for (i, tab) in w.tabs.iter_mut().enumerate() {
                if tab.nav.custom || tab.nav.dir.as_ref() != Some(&listing.dir) {
                    continue;
                }
                let same = tab.nav.all.len() == listing.entries.len()
                    && tab.nav.all.iter().zip(&listing.entries).all(|(a, b)| a.path == b.path && a.modified == b.modified && a.size == b.size);
                if same {
                    continue;
                }
                let mut entries = listing.entries.clone();
                let mut explorer = listing.explorer;
                if tab.nav.explorer && !explorer {
                    // the Explorer window was closed: keep the order it gave us
                    let order: Vec<PathBuf> = tab.nav.all.iter().map(|e| e.path.clone()).collect();
                    crate::media::folder::sort_entries(&mut entries, crate::media::folder::SortMode::default(), Some(&order));
                    explorer = true;
                }
                // without a watcher this is where changed files are noticed
                let old: HashMap<&std::path::Path, _> = tab.nav.all.iter().map(|e| (e.path.as_path(), (e.modified, e.size))).collect();
                for e in &entries {
                    if old.get(e.path.as_path()).is_some_and(|o| *o != (e.modified, e.size)) && !stale.contains(&e.path) {
                        stale.push(e.path.clone());
                    }
                }
                let before = tab.nav.index;
                tab.nav.all = entries;
                tab.nav.explorer = explorer;
                tab.nav.refresh(pairs, &self.marks, tab.path.as_deref());
                if i == w.active && before != tab.nav.index {
                    w.filmstrip_target = tab.nav.index;
                }
                touched.push((*wid, i));
            }
        }
        for p in stale {
            self.sh().loader.invalidate(&p);
            self.sh().thumbs.invalidate(&p);
            self.pages.remove(&p);
            let mut shown = false;
            for tab in self.windows.values_mut().flat_map(|w| w.tabs.iter_mut()) {
                if tab.path.as_ref() == Some(&p) && !tab.is_av() && !tab.edit.dirty() {
                    tab.reload = true;
                    shown = true;
                }
            }
            if shown {
                self.sh().loader.request_decode(&p, Stage::Quick, PRIO_CURRENT);
            }
        }
        for (wid, i) in touched {
            let w = self.windows.get_mut(&wid).unwrap();
            w.request_redraw();
            if i == w.active {
                self.prefetch(wid, i);
            }
        }
    }

    // ------------------------------------------------------- screen

    /// Use the colour profile of the monitor the window is on. `again`: the
    /// profile may have changed, so read it even for the same monitor.
    fn check_monitor(&mut self, wid: WindowId, again: bool) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let name = w.window.current_monitor().and_then(|m| m.name());
        if name == w.monitor && !again {
            return;
        }
        w.monitor = name.clone();
        // reading the profile can touch the disk and the driver
        self.sh().loader.spawn_io(move || {
            let icc = crate::platform::monitor_icc(name.as_deref().unwrap_or(""));
            let profile = icc.and_then(|d| crate::color::Profile::from_icc(&d));
            Some(Msg::MonitorColor { window: wid, profile })
        });
    }

    /// Keep the screen on during videos and slideshows.
    fn update_awake(&mut self) {
        let mut want = Awake::Normal;
        for w in self.windows.values() {
            if w.slideshow.is_some() {
                want = Awake::Display;
            } else if let Some(m) = w.tab().media() {
                let st = m.player.state.lock().unwrap();
                if st.loaded && !st.paused && !st.eof && !st.ended {
                    if st.has_video && !st.album_art {
                        want = Awake::Display;
                    } else if want == Awake::Normal {
                        want = Awake::System;
                    }
                }
            }
        }
        if want != self.awake {
            self.awake = want;
            crate::platform::keep_awake(want);
        }
    }

    // ------------------------------------------------------------------ editing

    pub fn edit_push(&mut self, wid: WindowId, op: EditOp) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let tab = w.tab_mut();
        if tab.image().is_none() {
            return;
        }
        tab.edit.push(op);
        tab.edit.selection = None;
        self.edits_changed(wid);
    }

    /// Recompute the displayed image from the edit list (in the background).
    pub fn rebuild_edits(&mut self, wid: WindowId) {
        if let Some(i) = self.windows.get(&wid).map(|w| w.active) {
            self.rebuild_tab(wid, i);
        }
    }

    pub fn rebuild_tab(&mut self, wid: WindowId, i: usize) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let Some(tab) = w.tabs.get_mut(i) else { return };
        let tab_id = tab.id;
        let geo = tab.edit.geometric();
        let Some(img) = tab.image_mut() else { return };
        let source = img.source.clone();
        let current = img.display.clone();
        if geo == tab.edit.applied {
            w.request_redraw();
            self.update_title(wid);
            return;
        }
        tab.edit.serial += 1;
        let serial = tab.edit.serial;
        tab.edit.busy = true;
        // fast path: one more op on top of what is shown
        let (base, ops) = if !tab.edit.applied.is_empty() && geo.len() == tab.edit.applied.len() + 1 && geo[..tab.edit.applied.len()] == tab.edit.applied[..] {
            (current, vec![geo.last().unwrap().clone()])
        } else {
            (source.clone(), geo.clone())
        };
        tab.edit.applied = geo;
        let unchanged = ops.is_empty();
        if unchanged {
            let img = tab.image_mut().unwrap();
            img.display = source;
            img.gpu = None;
            img.gpu_frame = usize::MAX;
            tab.edit.busy = false;
            tab.edit.hold = false;
            w.request_redraw();
            self.update_title(wid);
            return;
        }
        let up = self.sh().loader.uploader.clone();
        self.sh().loader.spawn(PRIO_CURRENT + 100, move || {
            let result = base.with_pixels().and_then(|b| crate::edit::apply_ops(&b, &ops)).map(|mut d| {
                // keep the pixels: the next edit starts from them
                if let (Some(up), 1) = (&up, d.frames.len()) {
                    d.gpu = Some(Arc::new(d.upload(up, 0)));
                }
                Arc::new(d)
            });
            Some(Msg::EditDone { tab: tab_id, serial, result })
        });
        if let Some(w) = self.windows.get_mut(&wid) {
            w.request_redraw();
        }
        self.update_title(wid);
    }

    pub fn save_current(&mut self, wid: WindowId, save_as: bool) {
        let quality = self.config.jpeg_quality;
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let tab = w.tab();
        let tab_id = tab.id;
        let Some(img) = tab.image() else {
            if tab.is_av() {
                self.exec(wid, Command::Export);
            }
            return;
        };
        if tab.edit.busy {
            return;
        }
        let display = img.display.clone();
        let info = img.source.info.clone();
        let (adjust, curve) = tab.edit.adjust();
        let src_path = tab.path.clone();
        let is_raw = tab.kind == Some(MediaKind::Raw);
        let mut dst = src_path.clone();
        let writable = src_path.as_ref().map(|p| crate::edit::can_write(&crate::media::ext_of(p))).unwrap_or(false);
        if !save_as && !tab.edit.dirty() && src_path.is_some() {
            w.toast(t(if is_raw { "toast.rawKept" } else { "toast.nothingToSave" }), false);
            return;
        }
        if save_as || dst.is_none() || is_raw || !writable {
            if is_raw && !save_as {
                w.toast(t("toast.rawSaveAs"), false);
            }
            let stem = src_path
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image".into());
            let dir = src_path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
            let default_ext = if is_raw || !writable { "jpg".to_string() } else { src_path.as_ref().map(|p| crate::media::ext_of(p)).unwrap_or("png".into()) };
            let mut dlg = rfd::FileDialog::new().set_title(t("dialog.save")).set_file_name(format!("{stem}.{default_ext}"));
            if let Some(d) = dir {
                dlg = dlg.set_directory(d);
            }
            for (name, exts) in crate::edit::SAVE_FORMATS {
                dlg = dlg.add_filter(*name, exts);
            }
            match dlg.save_file() {
                Some(p) => dst = Some(p),
                None => return,
            }
        }
        let Some(dst) = dst else { return };
        let job = crate::edit::SaveJob { image: display, adjust, curve, info, quality, path: dst.clone() };
        self.sh().loader.spawn(PRIO_CURRENT, move || {
            // titles, keywords and so on; RAW files keep theirs in a sidecar
            let xmp = src_path.as_deref().and_then(crate::media::marks::packet);
            let result = crate::edit::save_image(job);
            if let Some(x) = xmp.filter(|_| result.is_ok()) {
                if let Err(e) = crate::media::marks::put_packet(&dst, &x) {
                    log::warn!("XMP of {}: {e}", dst.display());
                }
            }
            Some(Msg::Saved { tab: tab_id, path: dst, result })
        });
    }

    // ------------------------------------------------------------------ commands

    pub fn exec(&mut self, wid: WindowId, c: Command) {
        crate::exec::exec(self, wid, c);
    }

    pub fn apply(&mut self, wid: WindowId, a: Action) {
        match a {
            Action::Cmd(c) => self.exec(wid, c),
            Action::Do(f) => f(self, wid),
        }
    }

    pub fn set_theme(&mut self, pref: ThemePref) {
        self.config.theme = pref;
        self.mark_config();
        let dark = self.windows.values().next().and_then(|w| w.window.theme()).map(|t| t == winit::window::Theme::Dark);
        let th = theme_for(pref, dark);
        self.sh().theme = th;
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
    }

    pub fn toast(&mut self, wid: WindowId, text: impl Into<String>, error: bool) {
        if let Some(w) = self.windows.get_mut(&wid) {
            w.toast(text, error);
            w.request_redraw();
        }
    }

    // ------------------------------------------------------------------ frame

    fn sync_content(&mut self, wid: WindowId) -> Option<Instant> {
        let mut next_wake: Option<Instant> = None;
        let now = Instant::now();
        let sh = self.sh.as_mut()?;
        let w = self.windows.get_mut(&wid)?;
        // animation & uploads for the active tab
        let ti = w.active.min(w.tabs.len() - 1);
        let tab = &mut w.tabs[ti];
        let tab_path = tab.path.clone();
        let is_raw = tab.kind == Some(MediaKind::Raw);
        match &mut tab.content {
            Content::Image(img) => {
                let nframes = img.display.frames.len();
                if nframes > 1 && img.playing {
                    let delay = Duration::from_millis(img.display.frames[img.frame.min(nframes - 1)].delay_ms.max(20) as u64);
                    match img.next_frame_at {
                        None => img.next_frame_at = Some(now + delay),
                        Some(t0) if now >= t0 => {
                            img.frame = (img.frame + 1) % nframes;
                            let d2 = Duration::from_millis(img.display.frames[img.frame].delay_ms.max(20) as u64);
                            let next = if now - t0 > d2 { now + d2 } else { t0 + d2 };
                            img.next_frame_at = Some(next);
                        }
                        _ => {}
                    }
                    next_wake = img.next_frame_at;
                }
                if img.gpu.is_none() || img.gpu_frame != img.frame {
                    let f = img.frame.min(nframes - 1);
                    let d = &img.display;
                    img.gpu = match &d.gpu {
                        // uploaded by the loader or the edit worker
                        Some(g) if nframes == 1 => Some(clone_gpu(g)),
                        _ if d.has_pixels() => Some(d.upload(&sh.renderer.up, f)),
                        _ => None,
                    };
                    img.gpu_frame = f;
                }
                if is_raw && img.source.preview && !tab.raw_full_requested {
                    tab.raw_full_requested = true;
                    if let Some(p) = &tab_path {
                        sh.loader.request_decode(p, Stage::Full, PRIO_FULL);
                    }
                }
            }
            Content::Media(m) => {
                if let Some(f) = m.player.take_frame() {
                    match f.px {
                        FramePixels::Texture(tex) => {
                            m.shared = true;
                            // mpv may draw into the old one when the frames
                            // that show it are done
                            if let Some(old) = m.texture.replace(tex) {
                                sh.renderer.queue.on_submitted_work_done(move || drop(old));
                            }
                        }
                        FramePixels::Memory(data) => match &m.texture {
                            // never write into a texture that belongs to mpv
                            Some(t) if !m.shared && (t.width, t.height) == (f.w, f.h) => {
                                sh.renderer.write_texture(t, &data, f.w * 4, 0, 0, f.w, f.h);
                            }
                            _ => {
                                m.texture = Some(sh.renderer.upload_texture(f.w, f.h, &data, false));
                                m.shared = false;
                            }
                        },
                    }
                    m.tex_size = (f.w, f.h);
                }
                // take the note away in time, also while paused
                if let Some(t0) = m.resume_note.filter(|_| m.player.resumed_at.is_some()) {
                    let end = t0 + crate::view::content::RESUME_NOTE + Duration::from_millis(20);
                    next_wake = Some(next_wake.map_or(end, |n| n.min(end)));
                }
            }
            Content::Loading => {
                next_wake = Some(now + Duration::from_millis(50));
            }
            _ => {}
        }
        // slideshow
        if let Some(t0) = w.slideshow {
            next_wake = Some(next_wake.map_or(t0, |n| n.min(t0)));
        }
        // toasts
        w.toasts.retain(|t| t.until > now);
        if let Some(t) = w.toasts.iter().map(|t| t.until).min() {
            next_wake = Some(next_wake.map_or(t, |n| n.min(t)));
        }
        next_wake
    }

    /// For tests (`LUMEO_TEST_TOUCH`): the left mouse button is a finger, and
    /// the middle one leaves another finger where it was pressed.
    fn mouse_as_finger(&mut self, wid: WindowId, event: WindowEvent) -> Option<WindowEvent> {
        use winit::event::{DeviceId, Touch, TouchPhase};
        if !self.test_touch {
            return Some(event);
        }
        let w = self.windows.get_mut(&wid)?;
        let touch = |phase, id, p: crate::geom::Vec2| {
            let location = winit::dpi::PhysicalPosition::new(p.x as f64, p.y as f64);
            Some(WindowEvent::Touch(Touch { device_id: DeviceId::dummy(), phase, location, force: None, id }))
        };
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                w.test_finger = vec2(position.x as f32, position.y as f32);
                touch(TouchPhase::Moved, 0, w.test_finger)
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let id = if button == MouseButton::Left { 0 } else { 1 };
                touch(if state == ElementState::Pressed { TouchPhase::Started } else { TouchPhase::Ended }, id, w.test_finger)
            }
            WindowEvent::CursorEntered { .. } | WindowEvent::CursorLeft { .. } => None,
            e => Some(e),
        }
    }

    fn redraw(&mut self, wid: WindowId) {
        if self.sh.is_none() {
            return;
        }
        // slideshow tick
        let slideshow_due = self.windows.get(&wid).and_then(|w| w.slideshow).is_some_and(|t| Instant::now() >= t);
        if slideshow_due {
            let secs = self.config.slideshow_seconds.max(0.5);
            if let Some(w) = self.windows.get_mut(&wid) {
                w.slideshow = Some(Instant::now() + Duration::from_secs_f32(secs));
            }
            self.navigate(wid, 1, false);
        }
        if let Some(w) = self.windows.get_mut(&wid) {
            let scale = w.scale();
            if w.touch.step(&mut w.input, Instant::now(), scale) {
                // fingers don't hit the same spot twice
                w.count_click(24.0 * scale);
            }
        }
        let more_thumbs = {
            let sh = self.sh.as_mut().unwrap();
            sh.thumbs.begin_frame();
            sh.thumbs.upload(&sh.renderer)
        };
        let t_build = Instant::now();
        let next_wake = self.sync_content(wid);
        let (dl, actions, clear) = crate::view::build_frame(self, wid);
        let ui_wake = self.windows.get(&wid).and_then(|w| w.ui.wake_at.into_iter().chain(w.touch.wake_at()).min());
        let next_wake = match (next_wake, ui_wake) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let t_render = Instant::now();
        let sh = self.sh.as_mut().unwrap();
        sh.renderer.color_managed = self.config.color_managed;
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let status = sh.renderer.render(&mut w.gfx, &w.window, &dl, &mut sh.text, clear);
        let ok = status == crate::gfx::FrameStatus::Presented;
        w.hidden = status == crate::gfx::FrameStatus::Hidden;
        w.last_frame_at = Instant::now();
        w.frame_now = false;
        w.input.end_frame();
        w.dirty = false;
        let wants = !w.hidden && (w.ui.wants_redraw || w.touch.busy() || more_thumbs || !ok);
        if ok && !self.first_frame_done {
            self.first_frame_done = true;
            crate::startup_mark("first frame");
            if std::env::var_os("LUMEO_EXIT_AFTER_FIRST_FRAME").is_some() {
                // smoke test: the app started and drew a frame
                self.quit = true;
            }
            crate::logging::crash_test();
        }
        if let Some(p) = self.profiler.as_mut() {
            let now = Instant::now();
            p.record(t_render - t_build, now - t_render, w.ui.wants_redraw, more_thumbs, !ok);
        }
        if w.cursor != w.ui.cursor {
            w.cursor = w.ui.cursor;
            w.window.set_cursor(w.cursor);
        }
        let want_ime = w.ui.focus.is_some();
        if want_ime != w.ime_allowed {
            w.ime_allowed = want_ime;
            w.window.set_ime_allowed(want_ime);
        }
        if let Some(path) = self.screenshot.take() {
            // test hook: dump the frame later via an external capture
            log::info!("frame rendered (screenshot hook: {})", path.display());
        }
        for a in actions {
            self.apply(wid, a);
        }
        if let Some(w) = self.windows.get_mut(&wid) {
            if wants || w.dirty {
                w.window.request_redraw();
            } else if let Some(t) = next_wake {
                let now = Instant::now();
                if t <= now {
                    w.window.request_redraw();
                }
            }
        }
        self.schedule.insert(wid, next_wake);
    }
}

fn clone_gpu(g: &Arc<crate::gfx::GpuImage>) -> crate::gfx::GpuImage {
    crate::gfx::GpuImage {
        width: g.width,
        height: g.height,
        tiles: g
            .tiles
            .iter()
            .map(|t| crate::gfx::texture::Tile { x: t.x, y: t.y, w: t.w, h: t.h, tex: t.tex.clone() })
            .collect(),
        color: g.color.clone(),
    }
}

pub fn strip_unc(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if !rest.starts_with("UNC\\") {
            return PathBuf::from(rest);
        }
    }
    p
}

// ---------------------------------------------------------------------- event loop

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.windows.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_open);
        let Some(mut wid) = self.create_window(el, None) else { return };
        if let Some(s) = self.session.take() {
            for (n, (files, shown)) in s.windows.into_iter().enumerate() {
                if n > 0 {
                    let Some(id) = self.create_window(el, None) else { break };
                    wid = id;
                }
                for f in files {
                    self.open_paths(wid, vec![f], OpenTarget::NewTab);
                }
                self.switch_tab(wid, shown);
            }
        }
        if self.updates.installed {
            self.toast(wid, tf("update.done", &[env!("CARGO_PKG_VERSION")]), false);
        }
        for (paths, _) in pending {
            if !paths.is_empty() {
                self.open_paths(wid, paths, OpenTarget::Replace);
            }
        }
        self.flush_new_windows(el);
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Wake => {
                self.wake_pending.store(false, Ordering::Release);
                self.handle_messages();
                // new video frames → redraw windows showing media
                for w in self.windows.values_mut() {
                    if w.tab().is_av() || w.dirty {
                        w.window.request_redraw();
                    }
                }
            }
            UserEvent::Ipc { paths, new_window } => {
                self.pending_open.push((paths, new_window));
            }
        }
        self.process_pending(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, wid: WindowId, event: WindowEvent) {
        if !self.windows.contains_key(&wid) {
            return;
        }
        let scale = self.windows[&wid].scale();
        let Some(event) = self.mouse_as_finger(wid, event) else { return };
        match event {
            WindowEvent::CloseRequested => {
                self.quit_window(wid);
                return;
            }
            WindowEvent::RedrawRequested => {
                let w = &self.windows[&wid];
                let size = w.window.inner_size();
                if size.width == 0 || size.height == 0 {
                    return; // minimised
                }
                // Pace frames to the display: input can arrive far faster than
                // it can be shown, and presenting doesn't wait for vsync.
                let due = w.last_frame_at + w.frame_interval;
                if !w.frame_now && Instant::now() < due {
                    let t = self.schedule.get(&wid).copied().flatten().map_or(due, |t| t.min(due));
                    self.schedule.insert(wid, Some(t));
                    return;
                }
                self.redraw(wid);
                self.process_pending(el);
                return;
            }
            WindowEvent::Resized(size) => {
                if let Some(sh) = self.sh.as_mut() {
                    let w = self.windows.get_mut(&wid).unwrap();
                    sh.renderer.resize(&mut w.gfx, size.width, size.height);
                    w.maximized = w.window.is_maximized();
                    // live resize happens inside a modal loop on Windows:
                    // draw each new size right away
                    w.frame_now = true;
                    w.update_frame_interval();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.windows.get_mut(&wid).unwrap().update_frame_interval();
            }
            WindowEvent::Occluded(occluded) => {
                let w = self.windows.get_mut(&wid).unwrap();
                w.hidden = occluded;
                if occluded {
                    return;
                }
            }
            WindowEvent::Moved(_) => {
                self.check_monitor(wid, false);
                return;
            }
            WindowEvent::Focused(f) => {
                if f {
                    self.check_monitor(wid, true);
                    // folders the watcher can't follow (memory cards)
                    self.relist(crate::platform::is_removable);
                }
                let w = self.windows.get_mut(&wid).unwrap();
                if f {
                    w.update_frame_interval();
                }
                w.input.focused = f;
                if f {
                    self.last_active = Some(wid);
                } else {
                    w.input.down = [false; 5];
                    w.input.mods = Default::default();
                }
            }
            WindowEvent::ThemeChanged(th) => {
                if self.config.theme == ThemePref::System {
                    let t = theme_for(ThemePref::System, Some(th == winit::window::Theme::Dark));
                    self.sh().theme = t;
                    for w in self.windows.values_mut() {
                        w.request_redraw();
                    }
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.windows.get_mut(&wid).unwrap().input.mods = m.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let w = self.windows.get_mut(&wid).unwrap();
                let p = vec2(position.x as f32, position.y as f32);
                if w.input.mouse_inside {
                    w.input.mouse_delta += p - w.input.mouse;
                }
                w.input.mouse = p;
                w.input.mouse_inside = true;
                w.input.touch = false;
                w.last_mouse_move = Instant::now();
                if !w.cursor_visible {
                    w.cursor_visible = true;
                    w.window.set_cursor_visible(true);
                }
            }
            WindowEvent::Touch(tc) => {
                use crate::ui::touch::Phase;
                use winit::event::TouchPhase;
                let w = self.windows.get_mut(&wid).unwrap();
                let phase = match tc.phase {
                    TouchPhase::Started => Phase::Started,
                    TouchPhase::Moved => Phase::Moved,
                    TouchPhase::Ended => Phase::Ended,
                    TouchPhase::Cancelled => Phase::Cancelled,
                };
                let p = vec2(tc.location.x as f32, tc.location.y as f32);
                w.touch.event(phase, tc.id, p, Instant::now(), scale, |p| w.ui.under_finger(p));
                w.last_mouse_move = Instant::now();
                w.cursor_visible = true;
                self.last_active = Some(wid);
            }
            WindowEvent::CursorEntered { .. } => self.windows.get_mut(&wid).unwrap().input.mouse_inside = true,
            WindowEvent::CursorLeft { .. } => self.windows.get_mut(&wid).unwrap().input.mouse_inside = false,
            WindowEvent::MouseInput { state, button, .. } => {
                let w = self.windows.get_mut(&wid).unwrap();
                let b = match button {
                    MouseButton::Left => Btn::Left,
                    MouseButton::Right => Btn::Right,
                    MouseButton::Middle => Btn::Middle,
                    MouseButton::Back => Btn::Back,
                    MouseButton::Forward => Btn::Forward,
                    _ => return,
                };
                let i = b as usize;
                match state {
                    ElementState::Pressed => {
                        w.input.down[i] = true;
                        w.input.pressed[i] = true;
                        if b == Btn::Left {
                            w.count_click(6.0 * scale);
                        }
                    }
                    ElementState::Released => {
                        w.input.down[i] = false;
                        w.input.released[i] = true;
                    }
                }
                self.last_active = Some(wid);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let w = self.windows.get_mut(&wid).unwrap();
                match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        w.input.wheel += vec2(x, y);
                        w.input.wheel_precise = false;
                    }
                    MouseScrollDelta::PixelDelta(p) => {
                        let k = 1.0 / (50.0 * scale);
                        w.input.wheel += vec2(p.x as f32 * k, p.y as f32 * k);
                        w.input.wheel_precise = true;
                    }
                }
            }
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                if is_synthetic {
                    return;
                }
                let w = self.windows.get_mut(&wid).unwrap();
                if event.state == ElementState::Pressed {
                    let named = match &event.logical_key {
                        Key::Named(n) => Some(*n),
                        _ => None,
                    };
                    let code = match event.physical_key {
                        PhysicalKey::Code(c) => Some(c),
                        _ => None,
                    };
                    let text = event.text.as_ref().map(|s| s.to_string());
                    if let Some(tx) = &text {
                        if !w.input.mods.control_key() && !w.input.mods.alt_key() && tx.chars().all(|c| !c.is_control()) {
                            w.input.text.push_str(tx);
                        }
                    }
                    w.input.keys.push(KeyPress { code, named, text, mods: w.input.mods, repeat: event.repeat });
                }
            }
            WindowEvent::Ime(Ime::Commit(s)) => {
                self.windows.get_mut(&wid).unwrap().input.text.push_str(&s);
            }
            WindowEvent::DroppedFile(p) => {
                let w = self.windows.get_mut(&wid).unwrap();
                w.drops.push(p);
                w.drop_deadline = Some(Instant::now() + Duration::from_millis(120));
            }
            _ => return,
        }
        if let Some(w) = self.windows.get_mut(&wid) {
            w.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.process_pending(el);
        self.update_watcher();
        self.update_awake();
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        // dropped files batch
        let ready: Vec<WindowId> =
            self.windows.iter().filter(|(_, w)| w.drop_deadline.is_some_and(|d| d <= now)).map(|(id, _)| *id).collect();
        for wid in ready {
            let w = self.windows.get_mut(&wid).unwrap();
            w.drop_deadline = None;
            let paths = std::mem::take(&mut w.drops);
            let target = if w.input.mods.control_key() { OpenTarget::NewTab } else { OpenTarget::Replace };
            self.open_paths(wid, paths, target);
        }
        for w in self.windows.values() {
            if let Some(d) = w.drop_deadline {
                next = Some(next.map_or(d, |n: Instant| n.min(d)));
            }
        }
        // scheduled wakeups (animation, slideshow, toasts)
        let sched: Vec<(WindowId, Option<Instant>)> = self.schedule.iter().map(|(k, v)| (*k, *v)).collect();
        for (wid, t) in sched {
            if let Some(t) = t {
                if t <= now {
                    if let Some(w) = self.windows.get_mut(&wid) {
                        w.window.request_redraw();
                    }
                    self.schedule.insert(wid, None);
                } else {
                    next = Some(next.map_or(t, |n| n.min(t)));
                }
            }
        }
        // fullscreen: hide cursor after inactivity
        for w in self.windows.values_mut() {
            if w.fullscreen && w.cursor_visible && now - w.last_mouse_move > Duration::from_secs(2) && w.overlay.is_none() && w.menu.is_none() {
                w.cursor_visible = false;
                w.window.set_cursor_visible(false);
                w.window.request_redraw();
            } else if w.fullscreen && w.cursor_visible {
                let t = w.last_mouse_move + Duration::from_millis(2050);
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        }
        // persist config at most every 2 seconds
        if let Some(t) = self.auto_check_updates() {
            next = Some(next.map_or(t, |n| n.min(t)));
        }
        if self.config_dirty && now - self.config_saved_at > Duration::from_secs(2) {
            self.config.save();
            self.config_dirty = false;
            self.config_saved_at = now;
        } else if self.config_dirty {
            let t = self.config_saved_at + Duration::from_millis(2100);
            next = Some(next.map_or(t, |n| n.min(t)));
        }
        match next {
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
        if !self.discard && self.ask_unsaved() {
            return;
        }
        let last = self.quit || self.windows.values().all(|w| w.closing);
        if last && !self.jobs.is_empty() && !self.leaving {
            self.quit = false;
            self.discard = false;
            for w in self.windows.values_mut() {
                w.closing = false;
            }
            self.ask_stop_jobs();
        }
        let closing: Vec<WindowId> = self.windows.iter().filter(|(_, w)| w.closing).map(|(id, _)| *id).collect();
        for id in closing {
            self.close_window(el, id);
        }
        if self.quit {
            let ids: Vec<WindowId> = self.windows.keys().copied().collect();
            for id in ids {
                self.close_window(el, id);
            }
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        self.finish_jobs();
        self.config.save();
        for m in self.windows.values().flat_map(|w| &w.tabs).filter_map(|t| t.media()) {
            m.player.remember();
        }
        crate::media::resume::save();
    }
}

impl App {
    fn process_pending(&mut self, el: &ActiveEventLoop) {
        let pending = std::mem::take(&mut self.pending_open);
        for (paths, new_window) in pending {
            if new_window || self.windows.is_empty() {
                self.new_windows.push((None, paths));
            } else if let Some(wid) = self.target_window() {
                if !paths.is_empty() {
                    self.open_paths(wid, paths, OpenTarget::NewTab);
                }
                if let Some(w) = self.windows.get(&wid) {
                    w.window.focus_window();
                    if w.window.is_minimized().unwrap_or(false) {
                        w.window.set_minimized(false);
                    }
                }
            }
        }
        self.flush_new_windows(el);
    }

    fn flush_new_windows(&mut self, el: &ActiveEventLoop) {
        let list = std::mem::take(&mut self.new_windows);
        for (tab, paths) in list {
            if let Some(wid) = self.create_window(el, tab) {
                if !paths.is_empty() {
                    self.open_paths(wid, paths, OpenTarget::Replace);
                }
            }
        }
    }

    pub fn toggle_fullscreen(&mut self, wid: WindowId) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.fullscreen = !w.fullscreen;
        w.window.set_fullscreen(if w.fullscreen { Some(Fullscreen::Borderless(None)) } else { None });
        if !w.fullscreen && !w.cursor_visible {
            w.cursor_visible = true;
            w.window.set_cursor_visible(true);
        }
        w.request_redraw();
    }

    /// Resize the window so the media is shown at `zoom` (Alt+1..4) or at the current zoom (Alt+5).
    pub fn fit_window_to_media(&mut self, wid: WindowId, zoom: Option<f32>) {
        let timeline = self.config.timeline;
        let filmstrip = self.config.filmstrip;
        let Some(w) = self.windows.get_mut(&wid) else { return };
        if w.fullscreen {
            return;
        }
        let vp = w.content_rect;
        let tab = w.tab_mut();
        let Some((iw, ih)) = tab.display_size() else { return };
        let z = match zoom {
            Some(z) => {
                tab.view.fit = false;
                tab.view.zoom = z;
                tab.view.center = vec2(iw / 2.0, ih / 2.0);
                z
            }
            None => tab.view.effective(iw, ih, vp),
        };
        let size = w.window.inner_size();
        let chrome_w = size.width as f32 - vp.w();
        let chrome_h = size.height as f32 - vp.h();
        let _ = (timeline, filmstrip);
        let mut tw = (iw * z + chrome_w).round();
        let mut th = (ih * z + chrome_h).round();
        if let Some(m) = w.window.current_monitor() {
            let ms = m.size();
            tw = tw.min(ms.width as f32 * 0.95);
            th = th.min(ms.height as f32 * 0.92);
        }
        let s = w.scale();
        tw = tw.max(420.0 * s);
        th = th.max(300.0 * s);
        if w.window.is_maximized() {
            w.window.set_maximized(false);
        }
        let _ = w.window.request_inner_size(PhysicalSize::new(tw as u32, th as u32));
        w.request_redraw();
    }

    pub fn content_viewport(&self, wid: WindowId) -> Rect {
        self.windows.get(&wid).map(|w| w.content_rect).unwrap_or(Rect::ZERO)
    }

    pub fn current_sort_key(&self) -> SortKey {
        self.config.sort.key
    }
}
