//! Building each frame's UI: layout, chrome, content, panels and overlays.

pub mod chrome;
pub mod compare;
pub mod content;
pub mod marks;
pub mod overlays;
pub mod palette;
pub mod panels;

use crate::app::App;
use crate::commands::{Command, Keymap};
use crate::config::Config;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::gfx::{DrawList, GpuImage, Renderer};
use crate::media::loader::Loader;
use crate::media::thumbs::Thumbs;
use crate::ui::{Btn, LAYER_CHROME, LAYER_CONTENT, Ui};
use crate::window::{Action, Overlay, SidePanel, Win};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use winit::window::WindowId;

pub const TITLE_H: f32 = 38.0;
pub const BAR_H: f32 = 40.0;
pub const TIMELINE_H: f32 = 30.0;
pub const FILM_H: f32 = 86.0;
pub const SIDE_W: f32 = 304.0;

/// Everything the view needs besides the window itself.
pub struct Cx<'a> {
    pub config: &'a mut Config,
    pub keymap: &'a mut Keymap,
    pub thumbs: &'a mut Thumbs,
    pub loader: &'a mut Loader,
    pub renderer: &'a Renderer,
    pub pages: &'a mut HashMap<PathBuf, (Arc<GpuImage>, Instant)>,
    pub marks: &'a crate::media::marks::Marks,
    pub updates: &'a crate::update::Updates,
    pub actions: Vec<Action>,
    pub wid: WindowId,
    pub window_count: usize,
    pub config_changed: bool,
}

impl Cx<'_> {
    pub fn cmd(&mut self, c: Command) {
        self.actions.push(Action::Cmd(c));
    }
    pub fn run(&mut self, f: impl FnOnce(&mut App, WindowId) + 'static) {
        self.actions.push(Action::run(f));
    }
    pub fn key(&self, c: Command) -> String {
        self.keymap.first_key(c)
    }
    /// Tooltip text with the command's shortcut.
    pub fn tip(&self, label: &str, c: Command) -> String {
        let k = self.key(c);
        if k.is_empty() { label.to_string() } else { format!("{label} ({k})") }
    }
}

pub fn build_frame(app: &mut App, wid: WindowId) -> (DrawList, Vec<Action>, Color) {
    let window_count = app.windows.len();
    let App { sh, windows, config, keymap, pages, marks, updates, .. } = app;
    let sh = sh.as_mut().unwrap();
    let crate::app::Shared { renderer, text, loader, thumbs, theme } = sh;
    let w = windows.get_mut(&wid).unwrap();
    let input = std::mem::take(&mut w.input);
    let mut st = std::mem::take(&mut w.ui);
    let th = theme.clone();
    let mut dl = DrawList::new();
    let size = w.window.inner_size();
    let screen = Rect::new(0.0, 0.0, size.width as f32, size.height as f32);
    let scale = w.scale();
    let mut cx = Cx {
        config,
        keymap,
        thumbs,
        loader,
        renderer,
        pages,
        marks,
        updates,
        actions: Vec::new(),
        wid,
        window_count,
        config_changed: false,
    };
    {
        let mut ui = Ui::begin(&input, &mut dl, text, &th, &mut st, scale, screen);
        frame(&mut ui, &mut cx, w);
        ui.end();
    }
    if cx.config_changed {
        // language, theme and similar settings change every window: draw
        // them again so nothing stays half updated
        cx.actions.push(Action::run(|app, _| {
            app.mark_config();
            for w in app.windows.values_mut() {
                w.request_redraw();
            }
        }));
    }
    w.input = input;
    w.ui = st;
    (dl, cx.actions, th.canvas)
}

fn frame(ui: &mut Ui, cx: &mut Cx, w: &mut Win) {
    let screen = ui.screen();
    let th = ui.th.clone();
    ui.dl.rect(screen, th.canvas, 0.0);

    let full = w.fullscreen;
    let show_chrome = !full || w.cursor_visible && (ui.inp.mouse.y < ui.sp(TITLE_H * 1.5) || ui.inp.mouse.y > screen.y1 - ui.sp(BAR_H + FILM_H + 20.0));
    let mut rest = screen;
    let title_r = if !full {
        let (t, r) = rest.split_top(ui.sp(TITLE_H));
        rest = r;
        Some(t)
    } else {
        None
    };

    // bottom bars
    let is_av = w.tab().is_av();
    let has_video = w.tab().display_size().is_some();
    let film_on = cx.config.filmstrip && w.tab().nav.entries.len() > 1 && !w.reading;
    let mut bar_h = ui.sp(BAR_H);
    if is_av && cx.config.timeline {
        bar_h += ui.sp(TIMELINE_H);
    }
    let film_h = if film_on { ui.sp(FILM_H) } else { 0.0 };
    let overlay_bars = full || (is_av && !has_video && false);
    let (content_area, bars) = if overlay_bars {
        (rest, Rect::new(rest.x0, rest.y1 - bar_h - film_h, rest.x1, rest.y1))
    } else {
        let (c, b) = rest.split_bottom(bar_h + film_h);
        (c, b)
    };
    let (mut content, side_r) = if w.side != SidePanel::None {
        let (c, s) = content_area.split_right(ui.sp(SIDE_W));
        (c, Some(s))
    } else {
        (content_area, None)
    };
    if content.w() < 10.0 {
        content = content_area;
    }
    w.content_rect = content;

    // ---- content
    ui.layer = LAYER_CONTENT;
    ui.dl.push_clip(content);
    content::content(ui, cx, w, content);
    ui.dl.pop_clip();

    // ---- chrome
    ui.layer = LAYER_CHROME;
    if let Some(s) = side_r {
        ui.block(s);
        panels::side_panel(ui, cx, w, s);
    }
    if !overlay_bars || show_chrome {
        if overlay_bars {
            ui.dl.rect(bars, th.chrome.alpha(0.86), 0.0);
        }
        ui.block(bars);
        let (film_r, bar_r) = bars.split_top(film_h);
        if film_on {
            chrome::filmstrip(ui, cx, w, film_r);
        }
        chrome::bottom_bar(ui, cx, w, bar_r);
    }
    if let Some(t) = title_r {
        ui.block(t);
        chrome::title_bar(ui, cx, w, t);
    }
    if !full && !w.maximized {
        chrome::resize_edges(ui, w);
    }

    if !full && w.slideshow.is_none() {
        chrome::update_notice(ui, cx, content);
    }

    // ---- overlays & menus
    overlays::overlays(ui, cx, w, content_area);
    chrome::toasts(ui, w, Rect::new(content.x0, content.y0, content.x1, bars.y0.min(content.y1)));
    chrome::menu(ui, cx, w);

    // ---- keyboard
    keyboard(ui, cx, w);
}

fn keyboard(ui: &mut Ui, cx: &mut Cx, w: &mut Win) {
    // key capture for the shortcuts editor
    if let Overlay::Shortcuts(s) = &mut w.overlay {
        if let Some(c) = s.capturing {
            for k in &ui.inp.keys {
                if k.named == Some(winit::keyboard::NamedKey::Escape) {
                    s.capturing = None;
                    return;
                }
                if let Some(ch) = crate::commands::Chord::from_press(k) {
                    if matches!(ch.key.as_str(), "Ctrl" | "Shift" | "Alt" | "Super") {
                        continue;
                    }
                    let key = ch.display();
                    let mut keys = cx.keymap.keys_for(c);
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                    cx.config.keybindings.insert(c.id().to_string(), keys);
                    *cx.keymap = Keymap::new(&cx.config.keybindings);
                    cx.config_changed = true;
                    s.capturing = None;
                    return;
                }
            }
            return;
        }
    }
    let text_focus = ui.st.focus.is_some();
    let modal = !w.overlay.is_none();
    let image = w.tab().image().is_some() || (w.tab().is_image() && !w.tab().is_av());
    let av = w.tab().is_av();
    let keys: Vec<_> = ui.inp.keys.clone();
    for k in &keys {
        if text_focus {
            // a focused text field consumes plain keys; allow a few global chords
            let ctrl_chord = k.mods.control_key() && !matches!(k.code, Some(winit::keyboard::KeyCode::KeyA | winit::keyboard::KeyCode::KeyC | winit::keyboard::KeyCode::KeyV | winit::keyboard::KeyCode::KeyX | winit::keyboard::KeyCode::KeyZ | winit::keyboard::KeyCode::KeyY | winit::keyboard::KeyCode::ArrowLeft | winit::keyboard::KeyCode::ArrowRight | winit::keyboard::KeyCode::Backspace | winit::keyboard::KeyCode::Delete | winit::keyboard::KeyCode::Home | winit::keyboard::KeyCode::End));
            let fkey = matches!(k.named, Some(winit::keyboard::NamedKey::F1 | winit::keyboard::NamedKey::F11));
            if !(ctrl_chord || fkey) {
                continue;
            }
        }
        let gallery = matches!(w.overlay, Overlay::Gallery(_));
        let Some(c) = cx.keymap.resolve(k, image || gallery, av && !gallery) else { continue };
        if modal && !text_focus {
            // only commands that make sense above a dialog
            let allowed = matches!(
                c,
                Command::Escape
                    | Command::Palette
                    | Command::QuickOpen
                    | Command::SearchFolders
                    | Command::SearchCurrent
                    | Command::SearchSubfolders
                    | Command::Gallery
                    | Command::Fullscreen
                    | Command::Settings
                    | Command::Keybindings
                    | Command::Quit
                    | Command::NewWindow
            );
            // these work on what is selected in the gallery
            let on_selection = matches!(
                c,
                Command::Rate1
                    | Command::Rate2
                    | Command::Rate3
                    | Command::Rate4
                    | Command::Rate5
                    | Command::RateNone
                    | Command::Pick
                    | Command::Reject
                    | Command::Unflag
                    | Command::Filter
                    | Command::Compare
            );
            if !(allowed || gallery && on_selection) {
                continue;
            }
        }
        if c == Command::Escape && text_focus {
            continue;
        }
        cx.cmd(c);
    }
    let _ = (Vec2::ZERO, vec2(0.0, 0.0), Btn::Left);
}

/// Common modal card: dims `area`, draws a centered card and returns its rect.
pub fn modal_card(ui: &mut Ui, area: Rect, w: f32, h: f32) -> Rect {
    ui.layer = crate::ui::LAYER_MODAL;
    let th = ui.th.clone();
    ui.dl.rect(area, th.shadow.alpha(0.45), 0.0);
    ui.block(area);
    let w = w.min(area.w() - ui.sp(24.0));
    let h = h.min(area.h() - ui.sp(24.0));
    let r = Rect::from_center(area.center(), w, h).round();
    ui.dl.shadow(r.translate(vec2(0.0, ui.sp(6.0))), ui.sp(12.0), ui.sp(28.0), th.shadow);
    ui.dl.rect_border(r, th.surface, ui.sp(12.0), 1.0, th.border);
    r
}

/// Returns true when a click landed outside `r` (used to dismiss popups).
pub fn clicked_outside(ui: &Ui, r: Rect) -> bool {
    (ui.inp.pressed(Btn::Left) || ui.inp.pressed(Btn::Right)) && !r.contains(ui.inp.mouse)
}
