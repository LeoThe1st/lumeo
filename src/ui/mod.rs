//! A small immediate-mode UI toolkit: input snapshot, layered hit testing,
//! widgets that draw straight into a [`DrawList`].

pub mod touch;
pub mod icons;
pub mod theme;

pub use icons::{Icon, draw_icon};
pub use theme::Theme;

use crate::geom::{Color, Rect, Vec2, vec2};
use crate::gfx::{DrawList, TextLayout, TextStyle, TextSystem};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};
use winit::keyboard::{KeyCode, ModifiersState, NamedKey};
use winit::window::CursorIcon;

pub type Id = u64;

pub fn id(v: impl Hash) -> Id {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Left = 0,
    Right = 1,
    Middle = 2,
    Back = 3,
    Forward = 4,
}

#[derive(Clone, Debug)]
pub struct KeyPress {
    pub code: Option<KeyCode>,
    pub named: Option<NamedKey>,
    pub text: Option<String>,
    pub mods: ModifiersState,
    pub repeat: bool,
}

/// Snapshot of input for one frame.
#[derive(Default, Clone)]
pub struct Input {
    pub mouse: Vec2,
    pub mouse_delta: Vec2,
    pub mouse_inside: bool,
    pub down: [bool; 5],
    pub pressed: [bool; 5],
    pub released: [bool; 5],
    pub double_click: bool,
    /// Wheel in "lines" (positive = up / away from the user).
    pub wheel: Vec2,
    /// True when the wheel delta came from a precise touchpad.
    pub wheel_precise: bool,
    /// The pointer is a finger.
    pub touch: bool,
    pub scroll: Option<touch::Scroll>,
    pub pinch: Option<touch::Pinch>,
    pub swipe: Option<touch::Swipe>,
    pub keys: Vec<KeyPress>,
    pub text: String,
    pub mods: ModifiersState,
    pub focused: bool,
}

impl Input {
    pub fn pressed(&self, b: Btn) -> bool {
        self.pressed[b as usize]
    }
    pub fn released(&self, b: Btn) -> bool {
        self.released[b as usize]
    }
    pub fn down(&self, b: Btn) -> bool {
        self.down[b as usize]
    }
    pub fn ctrl(&self) -> bool {
        self.mods.control_key()
    }
    pub fn shift(&self) -> bool {
        self.mods.shift_key()
    }
    pub fn alt(&self) -> bool {
        self.mods.alt_key()
    }
    /// Reset per-frame fields, keeping held state.
    pub fn end_frame(&mut self) {
        self.mouse_delta = Vec2::ZERO;
        self.pressed = [false; 5];
        self.released = [false; 5];
        self.double_click = false;
        self.wheel = Vec2::ZERO;
        self.scroll = None;
        self.pinch = None;
        self.swipe = None;
        self.keys.clear();
        self.text.clear();
    }
}

#[derive(Default, Clone, Debug)]
pub struct TextEdit {
    pub cursor: usize,
    pub anchor: usize,
    pub scroll: f32,
    pub select_all_on_focus: bool,
}

pub struct UiState {
    pub hot: Option<Id>,
    pub active: Option<Id>,
    pub focus: Option<Id>,
    pub focus_requested: Option<Id>,
    pub edit: TextEdit,
    /// Where fingers scroll or swipe, in the last frame and in this one.
    prev_touch_areas: Vec<(u8, Rect, touch::Under)>,
    touch_areas: Vec<(u8, Rect, touch::Under)>,
    prev_blockers: Vec<(u8, Rect)>,
    blockers: Vec<(u8, Rect)>,
    pub press_pos: Vec2,
    pub cursor: CursorIcon,
    hover_id: Option<Id>,
    hover_since: Instant,
    /// Rect of the hot widget: the innermost (smallest) one under the mouse.
    hot_rect: Rect,
    hover_rect: Rect,
    pub tooltip: Option<(String, Rect)>,
    pub anim: HashMap<Id, f32>,
    pub wants_redraw: bool,
    /// Draw again at this time even without input (tooltip delay).
    pub wake_at: Option<Instant>,
    pub keyboard_captured: bool,
    pub last_frame: Instant,
    /// A focused text field was drawn this frame.
    pub focus_alive: bool,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            hot: None,
            active: None,
            focus: None,
            focus_requested: None,
            edit: TextEdit::default(),
            prev_touch_areas: Vec::new(),
            touch_areas: Vec::new(),
            prev_blockers: Vec::new(),
            blockers: Vec::new(),
            press_pos: Vec2::ZERO,
            cursor: CursorIcon::Default,
            hover_id: None,
            hover_since: Instant::now(),
            hot_rect: Rect::ZERO,
            hover_rect: Rect::ZERO,
            tooltip: None,
            anim: HashMap::new(),
            wants_redraw: false,
            wake_at: None,
            keyboard_captured: false,
            last_frame: Instant::now(),
            focus_alive: false,
        }
    }
}

impl UiState {
    /// What a finger at `p` can do.
    pub fn under_finger(&self, p: Vec2) -> touch::Under {
        let blocked = |layer: u8| self.prev_blockers.iter().any(|(l, r)| *l > layer && r.contains(p));
        let mut u = touch::Under::default();
        for (layer, r, a) in &self.prev_touch_areas {
            if r.contains(p) && !blocked(*layer) {
                u.scroll_x |= a.scroll_x;
                u.scroll_y |= a.scroll_y;
                u.swipe |= a.swipe;
            }
        }
        u
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Response {
    pub id: Id,
    pub rect: Rect,
    pub hovered: bool,
    pub pressed: bool,
    pub clicked: bool,
    pub released: bool,
    pub dragging: bool,
    pub drag_delta: Vec2,
    pub right_clicked: bool,
    pub middle_clicked: bool,
    pub double_clicked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

pub struct Ui<'a> {
    pub inp: &'a Input,
    pub dl: &'a mut DrawList,
    pub ts: &'a mut TextSystem,
    pub th: &'a Theme,
    pub st: &'a mut UiState,
    pub scale: f32,
    pub layer: u8,
    pub now: Instant,
    pub dt: f32,
    screen_rect: Rect,
    /// Only here does the mouse reach what is registered: for what scrolls.
    pub limit: Option<Rect>,
}

pub const LAYER_CONTENT: u8 = 0;
pub const LAYER_CHROME: u8 = 1;
pub const LAYER_POPUP: u8 = 2;
pub const LAYER_MODAL: u8 = 3;
pub const LAYER_MENU: u8 = 4;

impl<'a> Ui<'a> {
    pub fn begin(
        inp: &'a Input,
        dl: &'a mut DrawList,
        ts: &'a mut TextSystem,
        th: &'a Theme,
        st: &'a mut UiState,
        scale: f32,
        screen: Rect,
    ) -> Ui<'a> {
        let now = Instant::now();
        let dt = (now - st.last_frame).as_secs_f32().min(0.1);
        st.last_frame = now;
        st.hot = None;
        st.cursor = CursorIcon::Default;
        st.tooltip = None;
        st.wants_redraw = false;
        st.wake_at = None;
        st.keyboard_captured = false;
        // drop focus that belongs to a text field no longer on screen
        if st.focus.is_some() && !st.focus_alive {
            st.focus = None;
        }
        st.focus_alive = false;
        if let Some(f) = st.focus_requested.take() {
            st.focus = Some(f);
            st.edit.select_all_on_focus = true;
        }
        ts.begin_frame();
        Ui { inp, dl, ts, th, st, scale, layer: LAYER_CONTENT, now, dt, screen_rect: screen, limit: None }
    }

    /// Finish the frame; draws the tooltip and swaps blocker lists.
    pub fn end(&mut self) {
        if self.inp.pressed(Btn::Left) && self.st.hot.is_none() {
            // clicking on nothing removes text focus
            if self.st.focus.is_some() && !self.st.keyboard_captured {
                self.st.focus = None;
            }
        }
        if !self.inp.down(Btn::Left) && self.st.active.is_some() && !self.inp.released(Btn::Left) {
            self.st.active = None;
        }
        // tooltip
        if self.st.hot != self.st.hover_id {
            self.st.hover_id = self.st.hot;
            self.st.hover_since = self.now;
        }
        self.st.hover_rect = self.st.hot_rect;
        if let Some((text, anchor)) = self.st.tooltip.take() {
            let waited = self.now - self.st.hover_since;
            if waited > Duration::from_millis(550) && self.st.active.is_none() {
                self.layer = LAYER_MENU;
                let style = TextStyle::new(self.sp(12.0));
                let l = self.ts.layout(&text, style);
                let pad = self.sp(7.0);
                let w = l.w + pad * 2.0;
                let h = l.h + pad * 1.2;
                let screen = self.screen();
                let mut x = anchor.center().x - w / 2.0;
                x = x.clamp(screen.x0 + 4.0, screen.x1 - w - 4.0);
                let mut y = anchor.y1 + self.sp(6.0);
                if y + h > screen.y1 - 4.0 {
                    y = anchor.y0 - h - self.sp(6.0);
                }
                let r = Rect::from_xywh(x, y, w, h);
                self.dl.shadow(r.translate(vec2(0.0, 2.0)), self.sp(6.0), self.sp(10.0), self.th.shadow.alpha(0.6));
                self.dl.rect_border(r, self.th.surface, self.sp(6.0), 1.0, self.th.border);
                self.dl.text_layout(&l, vec2(r.x0 + pad, r.y0 + pad * 0.6), self.th.text);
            } else if self.st.hover_id.is_some() {
                // come back when the tooltip is due instead of drawing every frame
                self.st.wake_at = Some(self.st.hover_since + Duration::from_millis(560));
            }
        }
        self.st.prev_blockers = std::mem::take(&mut self.st.blockers);
        self.st.prev_touch_areas = std::mem::take(&mut self.st.touch_areas);
    }

    pub fn screen(&self) -> Rect {
        self.screen_rect
    }

    /// Scale a logical size to physical pixels.
    pub fn sp(&self, v: f32) -> f32 {
        (v * self.scale).round().max(if v > 0.0 { 1.0 } else { v * self.scale })
    }

    pub fn spf(&self, v: f32) -> f32 {
        v * self.scale
    }

    /// Register a rect at the current layer that blocks input to lower layers (next frame).
    pub fn block(&mut self, r: Rect) {
        self.st.blockers.push((self.layer, r));
    }

    pub fn is_blocked(&self, p: Vec2) -> bool {
        self.st.prev_blockers.iter().any(|(l, r)| *l > self.layer && r.contains(p))
    }

    /// A list that fingers scroll up and down. Returns how far it moved.
    pub fn touch_scroll(&mut self, r: Rect) -> f32 {
        self.st.touch_areas.push((self.layer, r, touch::Under { scroll_y: true, ..Default::default() }));
        self.inp.scroll.filter(|s| r.contains(s.start) && !self.is_blocked(s.start)).map_or(0.0, |s| s.delta.y)
    }

    /// The same for a list that goes from left to right.
    pub fn touch_scroll_x(&mut self, r: Rect) -> f32 {
        self.st.touch_areas.push((self.layer, r, touch::Under { scroll_x: true, ..Default::default() }));
        self.inp.scroll.filter(|s| r.contains(s.start) && !self.is_blocked(s.start)).map_or(0.0, |s| s.delta.x)
    }

    /// Something to leaf through. Returns how far the finger has pulled it,
    /// and whether to go forward or back.
    pub fn touch_swipe(&mut self, r: Rect) -> (f32, Option<bool>) {
        self.st.touch_areas.push((self.layer, r, touch::Under { swipe: true, ..Default::default() }));
        self.inp.swipe.filter(|s| r.contains(s.start) && !self.is_blocked(s.start)).map_or((0.0, None), |s| (s.dx, s.turn))
    }

    /// Two fingers moving over `r`.
    pub fn touch_pinch(&self, r: Rect) -> Option<touch::Pinch> {
        self.inp.pinch.filter(|p| r.contains(p.center) && !self.is_blocked(p.center))
    }

    pub fn mouse_over(&self, r: Rect) -> bool {
        self.inp.mouse_inside && r.contains(self.inp.mouse) && !self.is_blocked(self.inp.mouse)
    }

    /// Whether clicks at the mouse position belong to widget `id`. Widgets
    /// overlap (a list's background under its rows), and a press must go to
    /// the innermost one, which isn't known until every widget is drawn. The
    /// widget hot in the previous frame is that one; if the mouse has left
    /// it, fall back to the first widget that claims the press.
    fn owns_click(&self, id: Id) -> bool {
        match self.st.hover_id {
            Some(h) if h == id => true,
            Some(_) if self.st.hover_rect.contains(self.inp.mouse) => false,
            _ => true,
        }
    }

    pub fn interact(&mut self, r: Rect, id: Id) -> Response {
        let m = self.inp.mouse;
        let over = self.inp.mouse_inside && r.contains(m) && self.limit.is_none_or(|l| l.contains(m)) && !self.is_blocked(m);
        let hovered = over && (self.st.active.is_none() || self.st.active == Some(id));
        let mut resp = Response { id, rect: r, hovered, ..Default::default() };
        if hovered {
            // The innermost widget under the mouse is the hot one: rows sit
            // inside their list, buttons inside the page, and a background
            // may be registered before or after what is drawn on it.
            let area = r.w() * r.h();
            if self.st.hot.is_none() || area <= self.st.hot_rect.w() * self.st.hot_rect.h() {
                self.st.hot = Some(id);
                self.st.hot_rect = r;
            }
            let owner = self.owns_click(id);
            if self.inp.pressed(Btn::Left) && owner && self.st.active.is_none() {
                self.st.active = Some(id);
                self.st.press_pos = m;
                resp.pressed = true;
            }
            if owner {
                resp.right_clicked = self.inp.pressed(Btn::Right);
                resp.middle_clicked = self.inp.pressed(Btn::Middle);
                resp.double_clicked = self.inp.double_click;
            }
        }
        if self.st.active == Some(id) {
            resp.dragging = self.inp.down(Btn::Left) || resp.pressed;
            resp.drag_delta = self.inp.mouse_delta;
            if self.inp.released(Btn::Left) {
                resp.released = true;
                resp.clicked = over;
                self.st.active = None;
            }
        }
        resp
    }

    pub fn tooltip(&mut self, resp: &Response, text: &str) {
        if resp.hovered && !self.inp.touch && !text.is_empty() {
            self.st.tooltip = Some((text.to_string(), resp.rect));
        }
    }

    // ---- animation helpers -------------------------------------------------

    /// Exponentially approach `target` for value keyed by `id`. Returns current value.
    pub fn animate(&mut self, id: Id, target: f32, speed: f32) -> f32 {
        let v = self.st.anim.entry(id).or_insert(target);
        let k = 1.0 - (-speed * self.dt).exp();
        *v += (target - *v) * k;
        if (*v - target).abs() < 0.002 {
            *v = target;
        } else {
            self.st.wants_redraw = true;
        }
        *v
    }

    // ---- text --------------------------------------------------------------

    pub fn layout(&mut self, text: &str, style: TextStyle) -> TextLayout {
        self.ts.layout(text, style)
    }

    pub fn text(&mut self, pos: Vec2, text: &str, style: TextStyle, color: Color) -> TextLayout {
        let l = self.ts.layout(text, style);
        self.dl.text_layout(&l, pos, color);
        l
    }

    /// Draw text aligned within a rect (vertically centered).
    pub fn text_in(&mut self, r: Rect, text: &str, style: TextStyle, color: Color, align: Align) -> TextLayout {
        let style = if style.max_width.is_none() { style.width(r.w()) } else { style };
        let l = self.ts.layout(text, style);
        let x = match align {
            Align::Start => r.x0,
            Align::Center => r.x0 + (r.w() - l.w) / 2.0,
            Align::End => r.x1 - l.w,
        };
        let y = r.y0 + (r.h() - l.h) / 2.0;
        self.dl.text_layout(&l, vec2(x, y), color);
        l
    }

    pub fn font(&self, size: f32) -> TextStyle {
        TextStyle::new(self.spf(size))
    }

    // ---- widgets -----------------------------------------------------------

    pub fn icon(&mut self, r: Rect, icon: Icon, color: Color) {
        draw_icon(self.dl, icon, r, color);
    }

    /// Flat icon button.
    pub fn icon_button(&mut self, r: Rect, id: Id, icon: Icon, tip: &str) -> Response {
        let resp = self.interact(r, id);
        let bg = if resp.dragging && resp.hovered {
            self.th.press
        } else if resp.hovered {
            self.th.hover
        } else {
            Color::TRANSPARENT
        };
        self.dl.rect(r, bg, self.sp(6.0));
        let s = self.sp(16.0).min(r.h() * 0.62);
        draw_icon(self.dl, icon, Rect::from_center(r.center(), s, s), self.th.text);
        self.tooltip(&resp, tip);
        resp
    }

    /// Icon button with explicit colours (used over media).
    pub fn icon_button_ex(&mut self, r: Rect, id: Id, icon: Icon, tip: &str, fg: Color, active: bool) -> Response {
        let resp = self.interact(r, id);
        let bg = if active {
            self.th.accent.alpha(0.25)
        } else if resp.dragging && resp.hovered {
            self.th.press
        } else if resp.hovered {
            self.th.hover
        } else {
            Color::TRANSPARENT
        };
        self.dl.rect(r, bg, self.sp(6.0));
        let s = self.sp(16.0).min(r.h() * 0.62);
        draw_icon(self.dl, icon, Rect::from_center(r.center(), s, s), if active { self.th.accent } else { fg });
        self.tooltip(&resp, tip);
        resp
    }

    pub fn button(&mut self, r: Rect, id: Id, label: &str, primary: bool) -> Response {
        let resp = self.interact(r, id);
        let rad = self.sp(6.0);
        if primary {
            let mut c = self.th.accent;
            if resp.hovered {
                c = c.lerp(Color::WHITE, 0.1);
            }
            if resp.dragging && resp.hovered {
                c = c.lerp(Color::BLACK, 0.1);
            }
            self.dl.rect(r, c, rad);
            let st = self.font(13.0);
            self.text_in(r, label, st, self.th.on_accent, Align::Center);
        } else {
            let bg = if resp.dragging && resp.hovered {
                self.th.press
            } else if resp.hovered {
                self.th.hover
            } else {
                self.th.raised.alpha(0.6)
            };
            self.dl.rect_border(r, bg, rad, 1.0, self.th.border);
            let st = self.font(13.0);
            self.text_in(r, label, st, self.th.text, Align::Center);
        }
        resp
    }

    /// Horizontal slider. Returns true when the value changed.
    pub fn slider(&mut self, r: Rect, id: Id, value: &mut f32, min: f32, max: f32) -> bool {
        let resp = self.interact(r, id);
        let track_h = self.sp(4.0);
        let cy = r.center().y;
        let track = Rect::new(r.x0, cy - track_h / 2.0, r.x1, cy + track_h / 2.0);
        let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
        self.dl.rect(track, self.th.text.alpha(0.18), track_h);
        let fx = r.x0 + t * r.w();
        self.dl.rect(Rect::new(r.x0, track.y0, fx, track.y1), self.th.accent, track_h);
        let kr = if resp.hovered || resp.dragging { self.sp(7.0) } else { self.sp(6.0) };
        self.dl.circle(vec2(fx, cy), kr, self.th.accent);
        self.dl.circle(vec2(fx, cy), kr - self.sp(2.5), Color::WHITE);
        let mut changed = false;
        if resp.dragging {
            let nt = ((self.inp.mouse.x - r.x0) / r.w()).clamp(0.0, 1.0);
            let nv = min + nt * (max - min);
            if (nv - *value).abs() > f32::EPSILON {
                *value = nv;
                changed = true;
            }
        }
        if resp.double_clicked {
            changed = true; // caller may reset
        }
        changed
    }

    pub fn toggle(&mut self, r: Rect, id: Id, value: &mut bool, label: &str) -> bool {
        let resp = self.interact(r, id);
        let sw_w = self.sp(36.0);
        let sw_h = self.sp(20.0);
        let sw = Rect::new(r.x1 - sw_w, r.center().y - sw_h / 2.0, r.x1, r.center().y + sw_h / 2.0);
        let t = self.animate(id, if *value { 1.0 } else { 0.0 }, 18.0);
        let bg = self.th.text.alpha(0.2).lerp(self.th.accent, t);
        self.dl.rect(sw, bg, sw_h);
        let kx = sw.x0 + sw_h / 2.0 + t * (sw_w - sw_h);
        self.dl.circle(vec2(kx, sw.center().y), sw_h / 2.0 - self.sp(3.0), Color::WHITE);
        let st = self.font(13.0);
        self.text_in(Rect::new(r.x0, r.y0, sw.x0 - self.sp(8.0), r.y1), label, st, self.th.text, Align::Start);
        if resp.clicked {
            *value = !*value;
            return true;
        }
        false
    }

    /// Segmented choice. Returns Some(index) when changed.
    pub fn segmented(&mut self, r: Rect, id: Id, options: &[&str], selected: usize) -> Option<usize> {
        let n = options.len().max(1);
        let rad = self.sp(6.0);
        self.dl.rect_border(r, self.th.raised.alpha(0.5), rad, 1.0, self.th.border);
        let w = r.w() / n as f32;
        let mut out = None;
        for (i, o) in options.iter().enumerate() {
            let cr = Rect::new(r.x0 + w * i as f32, r.y0, r.x0 + w * (i + 1) as f32, r.y1).shrink(self.sp(2.0));
            let resp = self.interact(cr, id ^ (i as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15));
            if i == selected {
                self.dl.rect(cr, self.th.accent, rad - 1.0);
            } else if resp.hovered {
                self.dl.rect(cr, self.th.hover, rad - 1.0);
            }
            let st = self.font(12.5);
            let col = if i == selected { self.th.on_accent } else { self.th.text };
            self.text_in(cr, o, st, col, Align::Center);
            if resp.clicked && i != selected {
                out = Some(i);
            }
        }
        out
    }

    /// Single-line text field. Returns (changed, submitted).
    pub fn text_field(&mut self, r: Rect, id: Id, text: &mut String, placeholder: &str) -> TextFieldResult {
        let resp = self.interact(r, id);
        let focused = self.st.focus == Some(id);
        if resp.pressed {
            self.st.focus = Some(id);
            self.st.focus_alive = true;
        }
        if resp.hovered {
            self.st.cursor = CursorIcon::Text;
        }
        let rad = self.sp(6.0);
        let border = if focused { self.th.accent } else { self.th.border };
        self.dl.rect_border(r, self.th.canvas.alpha(0.6), rad, if focused { self.sp(1.5) } else { 1.0 }, border);
        let pad = self.sp(10.0);
        let inner = r.shrink2(pad, 0.0);
        let style = self.font(14.0);
        let mut res = TextFieldResult::default();
        if focused {
            self.st.keyboard_captured = true;
            self.st.focus_alive = true;
            let ed = &mut self.st.edit;
            if ed.select_all_on_focus {
                ed.select_all_on_focus = false;
                ed.anchor = 0;
                ed.cursor = text.len();
            }
            ed.cursor = ed.cursor.min(text.len());
            ed.anchor = ed.anchor.min(text.len());
            res = edit_text(text, ed, self.inp);
        }
        let shown = if text.is_empty() { placeholder } else { text.as_str() };
        let col = if text.is_empty() { self.th.text_faint } else { self.th.text };
        let l = self.ts.layout(shown, style);
        self.dl.push_clip(inner);
        let ty = r.y0 + (r.h() - l.h) / 2.0;
        let mut scroll = if focused { self.st.edit.scroll } else { 0.0 };
        if focused && !text.is_empty() {
            let ed = self.st.edit.clone();
            let cx = self.ts.caret_x(l.key, ed.cursor);
            if cx - scroll > inner.w() - 2.0 {
                scroll = cx - inner.w() + 2.0;
            }
            if cx - scroll < 0.0 {
                scroll = cx;
            }
            self.st.edit.scroll = scroll;
            if ed.anchor != ed.cursor {
                let ax = self.ts.caret_x(l.key, ed.anchor);
                let (a, b) = (ax.min(cx), ax.max(cx));
                self.dl.rect(
                    Rect::new(inner.x0 + a - scroll, ty, inner.x0 + b - scroll, ty + l.h),
                    self.th.selection,
                    0.0,
                );
            }
            if resp.pressed {
                let idx = self.ts.hit_index(l.key, self.inp.mouse.x - inner.x0 + scroll, text.len());
                self.st.edit.cursor = idx;
                if !self.inp.shift() {
                    self.st.edit.anchor = idx;
                }
            } else if resp.dragging {
                let idx = self.ts.hit_index(l.key, self.inp.mouse.x - inner.x0 + scroll, text.len());
                self.st.edit.cursor = idx;
            }
        }
        self.dl.text_layout(&l, vec2(inner.x0 - scroll, ty), col);
        if focused {
            let cx = if text.is_empty() { 0.0 } else { self.ts.caret_x(l.key, self.st.edit.cursor) };
            {
                let x = inner.x0 + cx - scroll;
                self.dl.rect(Rect::new(x, ty + 1.0, x + self.spf(1.5).max(1.0), ty + l.h - 1.0), self.th.text, 0.0);
            }
        }
        self.dl.pop_clip();
        res.focused = focused;
        res
    }

    /// Simple scrollbar for a vertical list. Returns new scroll offset.
    pub fn vscrollbar(&mut self, r: Rect, id: Id, scroll: f32, content_h: f32) -> f32 {
        if content_h <= r.h() + 0.5 {
            return 0.0;
        }
        let max = content_h - r.h();
        let thumb_h = (r.h() * r.h() / content_h).max(self.sp(24.0));
        let t = (scroll / max).clamp(0.0, 1.0);
        let ty = r.y0 + t * (r.h() - thumb_h);
        let bar = Rect::new(r.x1 - self.sp(6.0), ty, r.x1 - self.sp(2.0), ty + thumb_h);
        let resp = self.interact(bar.expand(self.sp(3.0)), id);
        let col = if resp.hovered || resp.dragging { self.th.text.alpha(0.45) } else { self.th.text.alpha(0.22) };
        self.dl.rect(bar, col, self.sp(2.0));
        if resp.dragging {
            let dy = resp.drag_delta.y;
            return (scroll + dy * max / (r.h() - thumb_h).max(1.0)).clamp(0.0, max);
        }
        scroll.clamp(0.0, max)
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct TextFieldResult {
    pub changed: bool,
    pub submitted: bool,
    pub cancelled: bool,
    pub focused: bool,
    pub up: bool,
    pub down: bool,
}

fn prev_boundary(s: &str, i: usize) -> usize {
    let mut j = i.saturating_sub(1);
    while j > 0 && !s.is_char_boundary(j) {
        j -= 1;
    }
    j
}

fn next_boundary(s: &str, i: usize) -> usize {
    let mut j = (i + 1).min(s.len());
    while j < s.len() && !s.is_char_boundary(j) {
        j += 1;
    }
    j
}

fn word_left(s: &str, i: usize) -> usize {
    let b = &s[..i];
    let t = b.trim_end_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation());
    t.rfind(|c: char| c.is_whitespace() || c.is_ascii_punctuation()).map(|p| p + 1).unwrap_or(0)
}

fn word_right(s: &str, i: usize) -> usize {
    let rest = &s[i..];
    let skip = rest.len() - rest.trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation()).len();
    let r2 = &rest[skip..];
    let end = r2.find(|c: char| c.is_whitespace() || c.is_ascii_punctuation()).unwrap_or(r2.len());
    i + skip + end
}

fn edit_text(text: &mut String, ed: &mut TextEdit, inp: &Input) -> TextFieldResult {
    let mut res = TextFieldResult::default();
    let del_sel = |text: &mut String, ed: &mut TextEdit| -> bool {
        if ed.anchor != ed.cursor {
            let (a, b) = (ed.anchor.min(ed.cursor), ed.anchor.max(ed.cursor));
            text.replace_range(a..b, "");
            ed.cursor = a;
            ed.anchor = a;
            true
        } else {
            false
        }
    };
    for k in &inp.keys {
        let ctrl = k.mods.control_key();
        let shift = k.mods.shift_key();
        let mut moved = None;
        match (k.named, k.code) {
            (Some(NamedKey::Enter), _) => res.submitted = true,
            (Some(NamedKey::Escape), _) => res.cancelled = true,
            (Some(NamedKey::ArrowUp), _) => res.up = true,
            (Some(NamedKey::ArrowDown), _) => res.down = true,
            (Some(NamedKey::Backspace), _) => {
                if !del_sel(text, ed) && ed.cursor > 0 {
                    let p = if ctrl { word_left(text, ed.cursor) } else { prev_boundary(text, ed.cursor) };
                    text.replace_range(p..ed.cursor, "");
                    ed.cursor = p;
                    ed.anchor = p;
                }
                res.changed = true;
            }
            (Some(NamedKey::Delete), _) => {
                if !del_sel(text, ed) && ed.cursor < text.len() {
                    let n = if ctrl { word_right(text, ed.cursor) } else { next_boundary(text, ed.cursor) };
                    text.replace_range(ed.cursor..n, "");
                }
                res.changed = true;
            }
            (Some(NamedKey::ArrowLeft), _) => {
                moved = Some(if ctrl {
                    word_left(text, ed.cursor)
                } else if !shift && ed.anchor != ed.cursor {
                    ed.anchor.min(ed.cursor)
                } else {
                    prev_boundary(text, ed.cursor)
                })
            }
            (Some(NamedKey::ArrowRight), _) => {
                moved = Some(if ctrl {
                    word_right(text, ed.cursor)
                } else if !shift && ed.anchor != ed.cursor {
                    ed.anchor.max(ed.cursor)
                } else {
                    next_boundary(text, ed.cursor)
                })
            }
            (Some(NamedKey::Home), _) => moved = Some(0),
            (Some(NamedKey::End), _) => moved = Some(text.len()),
            (_, Some(KeyCode::KeyA)) if ctrl => {
                ed.anchor = 0;
                ed.cursor = text.len();
            }
            (_, Some(KeyCode::KeyC)) if ctrl => {
                if ed.anchor != ed.cursor {
                    let (a, b) = (ed.anchor.min(ed.cursor), ed.anchor.max(ed.cursor));
                    crate::platform::set_clipboard_text(&text[a..b]);
                }
            }
            (_, Some(KeyCode::KeyX)) if ctrl => {
                if ed.anchor != ed.cursor {
                    let (a, b) = (ed.anchor.min(ed.cursor), ed.anchor.max(ed.cursor));
                    crate::platform::set_clipboard_text(&text[a..b]);
                    del_sel(text, ed);
                    res.changed = true;
                }
            }
            (_, Some(KeyCode::KeyV)) if ctrl => {
                if let Some(t) = crate::platform::get_clipboard_text() {
                    let t: String = t.chars().filter(|c| !c.is_control()).collect();
                    del_sel(text, ed);
                    text.insert_str(ed.cursor, &t);
                    ed.cursor += t.len();
                    ed.anchor = ed.cursor;
                    res.changed = true;
                }
            }
            _ => {}
        }
        if let Some(m) = moved {
            ed.cursor = m;
            if !shift {
                ed.anchor = m;
            }
        }
    }
    if !inp.text.is_empty() && !inp.ctrl() {
        let t: String = inp.text.chars().filter(|c| !c.is_control()).collect();
        if !t.is_empty() {
            del_sel(text, ed);
            text.insert_str(ed.cursor, &t);
            ed.cursor += t.len();
            ed.anchor = ed.cursor;
            res.changed = true;
        }
    }
    res
}
