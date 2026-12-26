//! Per-window state: tabs, overlays, menus, toasts and input.

use crate::app::App;
use crate::commands::Command;
use crate::geom::Vec2;
use crate::gfx::WindowGfx;
use crate::tab::Tab;
use crate::ui::{Icon, Input, UiState};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use winit::window::{Window, WindowId};

pub type Deferred = Box<dyn FnOnce(&mut App, WindowId)>;

pub enum Action {
    Cmd(Command),
    Do(Deferred),
}

impl Action {
    pub fn run(f: impl FnOnce(&mut App, WindowId) + 'static) -> Action {
        Action::Do(Box::new(f))
    }
}

pub enum MenuItem {
    Item { label: String, shortcut: String, icon: Option<Icon>, enabled: bool, checked: Option<bool>, action: Option<Action> },
    Separator,
    Header(String),
}

impl MenuItem {
    pub fn cmd(label: impl Into<String>, shortcut: impl Into<String>, icon: Option<Icon>, c: Command) -> MenuItem {
        MenuItem::Item { label: label.into(), shortcut: shortcut.into(), icon, enabled: true, checked: None, action: Some(Action::Cmd(c)) }
    }
    pub fn act(label: impl Into<String>, icon: Option<Icon>, a: Action) -> MenuItem {
        MenuItem::Item { label: label.into(), shortcut: String::new(), icon, enabled: true, checked: None, action: Some(a) }
    }
    pub fn check(label: impl Into<String>, checked: bool, a: Action) -> MenuItem {
        MenuItem::Item { label: label.into(), shortcut: String::new(), icon: None, enabled: true, checked: Some(checked), action: Some(a) }
    }
}

pub struct Menu {
    pub pos: Vec2,
    pub items: Vec<MenuItem>,
    pub opened: Instant,
    /// For menus taller than the window.
    pub scroll: f32,
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub until: Instant,
    pub key: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteMode {
    Commands,
    Files,
    Folders,
    Current,
    Subfolders,
}

pub struct PaletteItem {
    pub label: String,
    pub detail: String,
    pub icon: Icon,
    pub shortcut: String,
    pub path: Option<PathBuf>,
    pub command: Option<Command>,
    pub is_dir: bool,
}

pub struct PaletteState {
    pub mode: PaletteMode,
    pub query: String,
    pub selected: usize,
    pub scroll: f32,
    pub items: Vec<PaletteItem>,
    pub dirty: bool,
    /// Candidate paths gathered in the background for file/folder modes.
    pub pool: Vec<PathBuf>,
    pub pool_serial: u64,
    pub pool_ready: bool,
}

pub struct GalleryState {
    /// None = recent files; Some(dir) = contents of a folder.
    pub folder: Option<PathBuf>,
    pub query: String,
    pub scroll: f32,
    /// The files, with pairs joined and the filter applied.
    pub nav: crate::media::folder::Navigator,
    pub subfolders: Vec<PathBuf>,
    pub loading: bool,
    pub key: String,
    /// Highlighted item: a click selects, a double click or Enter opens.
    pub selected: Option<PathBuf>,
    /// Several photos picked with Ctrl+click, to rate or compare them.
    pub picked: Vec<PathBuf>,
}

/// The histogram on screen and what it was made from.
#[derive(Default)]
pub struct HistogramState {
    pub key: u64,
    pub data: Option<crate::media::histogram::Histogram>,
    pub busy: bool,
}

pub struct ShortcutsState {
    pub filter: String,
    pub scroll: f32,
    pub capturing: Option<Command>,
}

pub struct ExportState {
    pub audio_only: bool,
    pub format: usize,
    pub use_trim: bool,
}

pub struct ConfirmState {
    pub text: String,
    pub yes: Option<Action>,
}

pub enum Overlay {
    None,
    Gallery(GalleryState),
    Palette(PaletteState),
    Settings { scroll: f32 },
    Shortcuts(ShortcutsState),
    About,
    Export(ExportState),
    Confirm(ConfirmState),
    Resize,
    Rename(crate::view::files::RenameState),
    /// Export of photos.
    Jpeg(crate::view::files::JpegState),
}

impl Overlay {
    pub fn is_none(&self) -> bool {
        matches!(self, Overlay::None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SidePanel {
    None,
    Info,
    Adjust,
}

pub struct TabDrag {
    pub index: usize,
    pub grab_dx: f32,
    pub start: Vec2,
    pub moved: bool,
}

pub struct Win {
    pub window: Arc<Window>,
    pub gfx: WindowGfx,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub ui: UiState,
    pub input: Input,
    pub overlay: Overlay,
    /// The gallery a dialog was opened from: it comes back afterwards.
    pub behind: Option<Box<GalleryState>>,
    pub menu: Option<Menu>,
    pub toasts: Vec<Toast>,
    pub fullscreen: bool,
    pub maximized: bool,
    pub side: SidePanel,
    pub reading: bool,
    pub slideshow: Option<Instant>,
    pub last_mouse_move: Instant,
    pub tab_drag: Option<TabDrag>,
    pub drops: Vec<PathBuf>,
    pub drop_deadline: Option<Instant>,
    pub filmstrip_scroll: f32,
    pub filmstrip_target: Option<usize>,
    pub last_click: (Instant, Vec2, u8),
    pub touch: crate::ui::touch::Touch,
    pub test_finger: Vec2,
    pub dirty: bool,
    pub ime_allowed: bool,
    pub closing: bool,
    pub content_rect: crate::geom::Rect,
    pub cursor: winit::window::CursorIcon,
    pub cursor_visible: bool,
    pub audio_list_scroll: f32,
    pub selecting: Option<Vec2>,
    /// When the last frame was presented, and the shortest gap allowed
    /// between frames (a little under the display's refresh period).
    pub last_frame_at: Instant,
    pub frame_interval: std::time::Duration,
    /// The next frame must not be delayed (the window was resized).
    pub frame_now: bool,
    /// The surface can't be drawn (minimised or occluded).
    pub hidden: bool,
    /// Monitor whose colour profile is in use (see App::check_monitor).
    pub monitor: Option<String>,
    pub compare: Option<crate::photo::Compare>,
    /// Show clipped highlights and shadows.
    pub clipping: bool,
    pub histogram: HistogramState,
    /// When a rating was changed: it is shown over the photo for a moment.
    pub mark_shown: Option<(Instant, crate::media::marks::Mark)>,
}

impl Win {
    pub fn new(window: Arc<Window>, gfx: WindowGfx) -> Win {
        Win {
            window,
            gfx,
            tabs: vec![Tab::new()],
            active: 0,
            ui: UiState::default(),
            input: Input { focused: true, ..Default::default() },
            overlay: Overlay::None,
            behind: None,
            menu: None,
            toasts: Vec::new(),
            fullscreen: false,
            maximized: false,
            side: SidePanel::None,
            reading: false,
            slideshow: None,
            last_mouse_move: Instant::now(),
            tab_drag: None,
            drops: Vec::new(),
            drop_deadline: None,
            filmstrip_scroll: 0.0,
            filmstrip_target: None,
            last_click: (Instant::now(), Vec2::ZERO, 0),
            touch: Default::default(),
            test_finger: Vec2::ZERO,
            dirty: true,
            ime_allowed: false,
            closing: false,
            content_rect: crate::geom::Rect::ZERO,
            cursor: winit::window::CursorIcon::Default,
            cursor_visible: true,
            audio_list_scroll: 0.0,
            selecting: None,
            last_frame_at: Instant::now() - std::time::Duration::from_secs(1),
            frame_interval: std::time::Duration::from_millis(14),
            frame_now: true,
            hidden: false,
            monitor: None,
            compare: None,
            clipping: false,
            histogram: Default::default(),
            mark_shown: None,
        }
    }

    /// A compared photo is gone.
    pub fn gallery_mut(&mut self) -> Option<&mut GalleryState> {
        match &mut self.overlay {
            Overlay::Gallery(g) => Some(g),
            _ => self.behind.as_deref_mut(),
        }
    }

    pub fn gallery(&self) -> Option<&GalleryState> {
        match &self.overlay {
            Overlay::Gallery(g) => Some(g),
            _ => self.behind.as_deref(),
        }
    }

    /// Show a dialog, over the gallery if that is open.
    pub fn open_dialog(&mut self, o: Overlay) {
        if let Overlay::Gallery(g) = std::mem::replace(&mut self.overlay, o) {
            self.behind = Some(Box::new(g));
        }
    }

    /// When the dialog is closed.
    pub fn back_to_gallery(&mut self) {
        if self.overlay.is_none() {
            if let Some(g) = self.behind.take() {
                self.overlay = Overlay::Gallery(*g);
            }
        }
    }

    pub fn drop_compared(&mut self, p: &std::path::Path) {
        if let Some(c) = &mut self.compare {
            c.shots.retain(|s| s.path != p);
            c.active = c.active.min(c.shots.len().saturating_sub(1));
            if c.shots.len() < 2 {
                self.compare = None;
            }
        }
    }

    /// Re-read the refresh rate of the monitor the window is on.
    pub fn update_frame_interval(&mut self) {
        let mhz = self.window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(60_000).clamp(24_000, 500_000);
        // 85% of the period: never slower than the display, never far faster
        self.frame_interval = std::time::Duration::from_micros(850_000_000 / mhz as u64);
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        let i = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[i]
    }

    pub fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    /// The left button went down: is this a double click? `near`: how far
    /// apart the two may be.
    pub fn count_click(&mut self, near: f32) {
        let now = Instant::now();
        let (t0, p0, n) = self.last_click;
        let again = n == 1 && now - t0 < std::time::Duration::from_millis(450) && (self.input.mouse - p0).len() < near;
        self.input.double_click |= again;
        self.last_click = (now, self.input.mouse, if again { 2 } else { 1 });
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast_keyed(text, error, None);
    }

    pub fn toast_keyed(&mut self, text: impl Into<String>, error: bool, key: Option<&str>) {
        let text = text.into();
        let dur = if error { 5.0 } else { 2.2 };
        let until = Instant::now() + std::time::Duration::from_secs_f32(dur);
        if let Some(k) = key {
            if let Some(t) = self.toasts.iter_mut().find(|t| t.key.as_deref() == Some(k)) {
                t.text = text;
                t.until = until;
                t.error = error;
                return;
            }
        }
        self.toasts.push(Toast { text, error, until, key: key.map(|s| s.to_string()) });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        self.dirty = true;
    }

    pub fn request_redraw(&mut self) {
        self.dirty = true;
        self.window.request_redraw();
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }
}
