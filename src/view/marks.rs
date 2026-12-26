//! Stars and flags on screen: controls, badges on thumbnails, the filter menu.

use super::Cx;
use crate::commands::Command;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::i18n::{t, tf};
use crate::media::marks::{Change, Filter, Mark};
use crate::ui::{Icon, Ui, id};
use crate::window::{Action, Menu, MenuItem, Overlay, Win};
use std::time::Instant;

pub const GOLD: Color = Color::rgb(0.98, 0.74, 0.18);
pub const GREEN: Color = Color::rgb(0.30, 0.78, 0.42);
pub const RED: Color = Color::rgb(0.93, 0.30, 0.28);

const CELL: f32 = 20.0;

pub fn bar_width(ui: &Ui) -> f32 {
    ui.sp(CELL * 7.0 + 8.0)
}

/// Clickable flags and stars, starting at `x`. Returns what was clicked.
pub fn bar(ui: &mut Ui, cx: &Cx, x: f32, cy: f32, idv: (&str, usize), m: Mark, on_photo: bool) -> Option<Change> {
    let th = ui.th.clone();
    let (dim, line) = if on_photo { (Color::WHITE.alpha(0.65), Color::WHITE) } else { (th.text_faint, th.text) };
    let c = ui.sp(CELL);
    let s = ui.sp(14.0);
    let mut out = None;
    let flags = [(1i8, Icon::Flag, GREEN, "mark.pick", Command::Pick), (-1, Icon::FlagX, RED, "mark.reject", Command::Reject)];
    for (i, (pick, icon, color, tip, cmd)) in flags.into_iter().enumerate() {
        let r = Rect::from_xywh(x + i as f32 * c, cy - c / 2.0, c, c);
        let resp = ui.interact(r, id((idv, "flag", i)));
        let col = if m.pick == pick { color } else if resp.hovered { line } else { dim };
        ui.icon(Rect::from_center(r.center(), s, s), icon, col);
        ui.tooltip(&resp, &cx.tip(t(tip), cmd));
        if resp.clicked {
            out = Some(Change::Pick(pick).clicked(m));
        }
    }
    let x = x + c * 2.0 + ui.sp(8.0);
    // the stars fill up to the mouse
    let row = Rect::from_xywh(x, cy - c / 2.0, c * 5.0, c);
    let under = ui.mouse_over(row).then(|| ((ui.inp.mouse.x - x) / c) as u8 + 1);
    let cmds = [Command::Rate1, Command::Rate2, Command::Rate3, Command::Rate4, Command::Rate5];
    for i in 0..5u8 {
        let r = Rect::from_xywh(x + i as f32 * c, cy - c / 2.0, c, c);
        let resp = ui.interact(r, id((idv, "star", i)));
        let on = i < m.rating;
        let icon = if on { Icon::Star } else { Icon::StarEmpty };
        let col = if on { GOLD } else if under.is_some_and(|u| i < u) { line } else { dim };
        ui.icon(Rect::from_center(r.center(), s, s), icon, col);
        ui.tooltip(&resp, &cx.tip(&tf("mark.stars", &[&(i + 1).to_string()]), cmds[i as usize]));
        if resp.clicked {
            out = Some(Change::Rating(i + 1).clicked(m));
        }
    }
    out
}

/// The mark of a photo in the open tab's list.
pub fn current(cx: &Cx, w: &Win, path: &std::path::Path) -> Mark {
    let pair = w.tab().nav.entries.iter().find(|e| e.path == path).and_then(|e| e.pair.as_deref());
    cx.marks.of(path, pair)
}

/// Marks drawn over a thumbnail.
pub fn badges(ui: &mut Ui, r: Rect, m: Mark, pair: bool, size: f32) {
    if m.pick == -1 {
        ui.dl.rect(r, Color::BLACK.alpha(0.5), ui.sp(4.0));
    }
    let s = ui.sp(size);
    let pad = ui.sp(3.0);
    let back = Color::BLACK.alpha(0.6);
    if m.rating > 0 {
        let w = s * m.rating as f32;
        let b = Rect::from_xywh(r.x0 + pad, r.y1 - s - pad * 2.0, w + pad * 2.0, s + pad);
        ui.dl.rect(b, back, ui.sp(3.0));
        for i in 0..m.rating {
            ui.icon(Rect::from_xywh(b.x0 + pad + i as f32 * s, b.y0 + pad / 2.0, s, s), Icon::Star, GOLD);
        }
    }
    if m.pick != 0 {
        let b = Rect::from_xywh(r.x0 + pad, r.y0 + pad, s + pad * 2.0, s + pad);
        ui.dl.rect(b, back, ui.sp(3.0));
        let (icon, col) = if m.pick > 0 { (Icon::Flag, GREEN) } else { (Icon::FlagX, RED) };
        ui.icon(Rect::from_center(b.center(), s, s), icon, col);
    }
    if m.edits {
        let b = Rect::from_xywh(r.x1 - s - pad * 3.0, r.y1 - s - pad * 2.0, s + pad * 2.0, s + pad);
        ui.dl.rect(b, back, ui.sp(3.0));
        ui.icon(Rect::from_center(b.center(), s, s), Icon::Sliders, Color::WHITE);
    }
    if pair {
        let l = ui.layout("RAW+J", ui.font(size * 0.85).bold());
        let b = Rect::from_xywh(r.x1 - l.w - pad * 3.0, r.y0 + pad, l.w + pad * 2.0, l.h + pad);
        ui.dl.rect(b, back, ui.sp(3.0));
        ui.dl.text_layout(&l, vec2(b.x0 + pad, b.y0 + pad / 2.0), Color::WHITE);
    }
}

/// The new mark, shown over the photo for a moment (the bars may be hidden).
pub fn flash(ui: &mut Ui, w: &mut Win, vp: Rect) {
    const SHOWN: f32 = 1.1;
    let Some((at, m)) = w.mark_shown else { return };
    let age = at.elapsed().as_secs_f32();
    if age > SHOWN {
        w.mark_shown = None;
        return;
    }
    ui.st.wants_redraw = true;
    let a = ((SHOWN - age) / 0.25).min(1.0);
    let s = ui.sp(22.0);
    let n = 5.0 + if m.pick != 0 { 1.5 } else { 0.0 };
    let r = Rect::from_center(vec2(vp.center().x, vp.y1 - ui.sp(44.0)), s * n + ui.sp(24.0), s + ui.sp(18.0));
    ui.dl.rect(r, Color::BLACK.alpha(0.62 * a), ui.sp(9.0));
    let mut x = r.x0 + ui.sp(12.0);
    let mut put = |ui: &mut Ui, icon, col: Color, step: f32| {
        ui.icon(Rect::from_xywh(x, r.center().y - s / 2.0, s, s).shrink(ui.sp(1.5)), icon, col.alpha(a));
        x += s * step;
    };
    match m.pick {
        1 => put(ui, Icon::Flag, GREEN, 1.5),
        -1 => put(ui, Icon::FlagX, RED, 1.5),
        _ => {}
    }
    for i in 0..5 {
        let on = i < m.rating;
        put(ui, if on { Icon::Star } else { Icon::StarEmpty }, if on { GOLD } else { Color::WHITE.alpha(0.5) }, 1.0);
    }
}

pub fn current_filter(w: &Win) -> Filter {
    match &w.overlay {
        Overlay::Gallery(g) => g.nav.filter,
        _ => w.tab().nav.filter,
    }
}

pub fn open_filter_menu(w: &mut Win, pos: Option<Vec2>) {
    let f = current_filter(w);
    let item = |label: String, on: bool, new: Filter| MenuItem::Item {
        label,
        shortcut: String::new(),
        icon: None,
        enabled: true,
        checked: Some(on),
        action: Some(Action::run(move |app, wid| app.set_filter(wid, new))),
    };
    let mut items = vec![MenuItem::Header(t("filter.rating").into()), item(t("filter.anyRating").into(), f.rating == 0, Filter { rating: 0, ..f })];
    for n in 1..=5u8 {
        let label = if n == 5 { t("filter.five").to_string() } else { tf("filter.atLeast", &[&n.to_string()]) };
        items.push(item(label, f.rating == n, Filter { rating: n, ..f }));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::Header(t("filter.flag").into()));
    for (key, p) in [("filter.anyFlag", None), ("filter.picked", Some(1)), ("filter.unflagged", Some(0)), ("filter.rejected", Some(-1))] {
        items.push(item(t(key).into(), f.pick == p, Filter { pick: p, ..f }));
    }
    if !f.is_none() {
        items.push(MenuItem::Separator);
        items.push(MenuItem::act(t("filter.clear"), Some(Icon::Close), Action::run(|app, wid| app.set_filter(wid, Filter::default()))));
    }
    items.push(MenuItem::Separator);
    let c = Command::DeleteRejected;
    items.push(MenuItem::cmd(crate::i18n::command_name(c), "", Some(Icon::Trash), c));
    let c = w.content_rect.center();
    w.menu = Some(Menu { pos: pos.unwrap_or(vec2(c.x - 100.0, c.y - 200.0)), items, opened: Instant::now(), scroll: 0.0 });
}
