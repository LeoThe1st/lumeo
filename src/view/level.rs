//! Straightening the horizon: a line drawn along it, or a slider. The photo is
//! shown turned and without its empty corners, the way it will be.

use super::Cx;
use crate::app::App;
use crate::edit::{EditOp, LEVEL_MAX, level_scale};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::i18n::t;
use crate::ui::{Icon, Response, Ui, id};
use crate::window::Win;
use winit::keyboard::NamedKey;
use winit::window::{CursorIcon, WindowId};

/// Range of the slider; a drawn line can ask for more.
const SLIDER: f32 = 15.0;

impl App {
    /// Start straightening, or stop without a change.
    pub fn toggle_level(&mut self, wid: WindowId) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        w.compare = None;
        let tab = w.tab_mut();
        if tab.edit.level.is_some() {
            let was = tab.edit.level_was();
            self.finish_level(wid, was);
            return;
        }
        if tab.image().is_none_or(|i| i.source.frames.len() > 1) || tab.edit.busy {
            return;
        }
        tab.edit.mode = Default::default();
        tab.edit.selection = None;
        tab.edit.level_line = None;
        tab.edit.level = Some(tab.edit.level_was());
        tab.view.fit = true;
        w.reading = false;
        // an angle given before is taken back while it is being changed
        self.rebuild_edits(wid);
    }

    pub fn finish_level(&mut self, wid: WindowId, deg: f32) {
        let Some(w) = self.windows.get_mut(&wid) else { return };
        let edit = &mut w.tab_mut().edit;
        if edit.level.take().is_none() {
            return;
        }
        edit.level_line = None;
        edit.level_done = deg;
        if (deg - edit.level_was()).abs() > 0.01 {
            self.edit_push(wid, EditOp::Straighten(deg));
        } else {
            self.rebuild_edits(wid);
        }
    }
}

/// Where the picture goes when it is turned by `deg` inside of `ir`.
pub fn turned(ir: Rect, deg: f32) -> (Vec2, Vec2, Vec2) {
    let (s, c) = deg.to_radians().sin_cos();
    let k = 1.0 / level_scale(ir.w(), ir.h(), deg);
    let ax = vec2(c, s) * (ir.w() * k);
    let ay = vec2(-s, c) * (ir.h() * k);
    (ir.center() - ax * 0.5 - ay * 0.5, ax, ay)
}

/// How far the line is from the nearest of horizontal and vertical.
fn slope(d: Vec2) -> f32 {
    let a = d.y.atan2(d.x).to_degrees();
    a - (a / 90.0).round() * 90.0
}

pub fn tool(ui: &mut Ui, cx: &mut Cx, w: &mut Win, vp: Rect, ir: Rect, resp: &Response) {
    let th = ui.th.clone();
    let clip = ir.intersect(&vp);
    let edit = &mut w.tab_mut().edit;
    let Some(now) = edit.level else { return };
    let mut deg = now;

    // ---- a line on the photo
    let m = ui.inp.mouse;
    if resp.pressed && clip.contains(m) {
        edit.level_line = Some((m, m));
    }
    if let Some((a, b)) = &mut edit.level_line {
        if resp.dragging {
            *b = vec2(m.x.clamp(clip.x0, clip.x1), m.y.clamp(clip.y0, clip.y1));
        }
        let (a, b) = (*a, *b);
        if resp.released || !resp.dragging && !resp.pressed {
            edit.level_line = None;
            if (b - a).len() > ui.sp(24.0) {
                deg = (now - slope(b - a)).clamp(-LEVEL_MAX, LEVEL_MAX);
            }
        }
    }
    if resp.hovered {
        ui.st.cursor = CursorIcon::Crosshair;
    }

    // ---- grid
    ui.dl.push_clip(clip);
    let line = edit.level_line;
    let n = if line.is_some() { 0 } else { 8 };
    for i in 1..n {
        let f = i as f32 / n as f32;
        let c = Color::WHITE.alpha(if i * 2 == n { 0.55 } else { 0.25 });
        let (x, y) = ((ir.x0 + ir.w() * f).round(), (ir.y0 + ir.h() * f).round());
        ui.dl.line(vec2(x, ir.y0), vec2(x, ir.y1), 1.0, c);
        ui.dl.line(vec2(ir.x0, y), vec2(ir.x1, y), 1.0, c);
    }
    if let Some((a, b)) = line {
        ui.dl.line(a, b, ui.sp(4.0), Color::BLACK.alpha(0.5));
        ui.dl.line(a, b, ui.sp(2.0), th.accent);
        for p in [a, b] {
            ui.dl.circle(p, ui.sp(4.0), Color::WHITE);
        }
    }
    ui.dl.pop_clip();

    // ---- hint
    let l = ui.layout(t("level.hint"), ui.font(12.5));
    let hr = Rect::from_xywh(vp.center().x - l.w / 2.0 - ui.sp(10.0), vp.y0 + ui.sp(12.0), l.w + ui.sp(20.0), l.h + ui.sp(10.0));
    ui.dl.rect(hr, Color::BLACK.alpha(0.6), ui.sp(6.0));
    ui.dl.text_layout(&l, vec2(hr.x0 + ui.sp(10.0), hr.y0 + ui.sp(5.0)), Color::WHITE);

    // ---- bar
    let (bh, gap) = (ui.sp(32.0), ui.sp(8.0));
    let done_w = ui.layout(t("edit.done"), ui.font(13.0)).w + ui.sp(28.0);
    let cancel_w = ui.layout(t("edit.cancel"), ui.font(13.0)).w + ui.sp(28.0);
    let fixed = done_w + cancel_w + bh * 3.0 + ui.sp(64.0) + gap * 8.0;
    let bar_w = (fixed + ui.sp(260.0)).min(vp.w() - ui.sp(16.0));
    let bar = Rect::from_xywh((vp.center().x - bar_w / 2.0).round(), vp.y1 - bh - ui.sp(28.0), bar_w, bh + ui.sp(16.0));
    // the photo below must not take what misses a button
    ui.interact(bar, id("level.bar"));
    ui.dl.rect_border(bar, th.chrome, ui.sp(10.0), 1.0, th.border);
    let y = bar.y0 + ui.sp(8.0);
    let mut x = bar.x0 + gap;
    let mut place = |w: f32| {
        let r = Rect::from_xywh(x, y, w, bh);
        x += w + gap;
        r
    };
    if ui.icon_button(place(bh), id("level.minus"), Icon::Minus, t("level.minus")).clicked {
        deg = ((deg - 0.1) * 10.0).round() / 10.0;
    }
    let sr = place((bar_w - fixed).max(ui.sp(40.0)));
    let mut v = deg.clamp(-SLIDER, SLIDER);
    if ui.slider(sr, id("level.slider"), &mut v, -SLIDER, SLIDER) {
        // easy to find the way back to the middle
        deg = if ui.inp.double_click || v.abs() < 0.12 { 0.0 } else { (v * 10.0).round() / 10.0 };
    }
    if ui.icon_button(place(bh), id("level.plus"), Icon::Plus, t("level.plus")).clicked {
        deg = ((deg + 0.1) * 10.0).round() / 10.0;
    }
    let text = crate::i18n::decimal(if deg.abs() < 0.05 { "0.0°".into() } else { format!("{deg:+.1}°") });
    ui.text_in(place(ui.sp(56.0)), &text, ui.font(13.0), th.text, crate::ui::Align::Center);
    if ui.icon_button(place(bh), id("level.reset"), Icon::Undo, t("edit.reset")).clicked {
        deg = 0.0;
    }
    let cancel = ui.button(place(cancel_w), id("level.cancel"), t("edit.cancel"), false).clicked;
    let mut done = ui.button(place(done_w), id("level.done"), t("edit.done"), true).clicked;
    done |= ui.inp.keys.iter().any(|k| k.named == Some(NamedKey::Enter));
    deg = deg.clamp(-LEVEL_MAX, LEVEL_MAX);
    let edit = &mut w.tab_mut().edit;
    if deg != now {
        edit.level = Some(deg);
        ui.st.wants_redraw = true;
    }
    if done {
        cx.run(move |app, wid| app.finish_level(wid, deg));
    } else if cancel {
        cx.run(|app, wid| app.toggle_level(wid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slope_of_a_line() {
        for (d, want) in [((10.0, 0.0), 0.0), ((-10.0, 0.0), 0.0), ((0.0, 7.0), 0.0), ((100.0, 1.7455), 1.0), ((-100.0, -1.7455), 1.0), ((1.7455, -100.0), 1.0)] {
            assert!((slope(vec2(d.0, d.1)) - want).abs() < 0.01, "{d:?}: {}", slope(vec2(d.0, d.1)));
        }
    }

    #[test]
    fn no_empty_corners() {
        // every corner of the frame lies on the turned picture
        for (w, h) in [(300.0, 200.0), (100.0, 400.0)] {
            for deg in [-44.0f32, -3.0, 0.0, 10.0, 45.0] {
                let ir = Rect::from_xywh(50.0, 20.0, w, h);
                let (o, ax, ay) = turned(ir, deg);
                for c in [ir.min(), vec2(ir.x1, ir.y0), vec2(ir.x0, ir.y1), vec2(ir.x1, ir.y1)] {
                    let d = c - o;
                    let u = (d.x * ax.x + d.y * ax.y) / (ax.x * ax.x + ax.y * ax.y);
                    let v = (d.x * ay.x + d.y * ay.y) / (ay.x * ay.x + ay.y * ay.y);
                    assert!((-1e-3..=1.001).contains(&u) && (-1e-3..=1.001).contains(&v), "{deg}: {u} {v}");
                }
            }
        }
    }
}
