//! Modal overlays: gallery, palette, settings, shortcuts, about, export,
//! confirmation and resize dialogs.

use super::chrome::kind_icon;
use super::{Cx, modal_card};
use crate::app::OpenTarget;
use crate::commands::{Command, Keymap};
use crate::config::{GpuPref, LangPref, ThemePref, WheelAction};
use crate::edit::EditOp;
use crate::geom::{Color, Rect, vec2};
use crate::i18n::{t, tf};
use crate::media::folder::SortKey;
use crate::media::thumbs::ThumbState;
use crate::ui::{Align, Btn, Icon, LAYER_MODAL, LAYER_POPUP, Ui, id};
use crate::window::{Action, Overlay, Win};
use std::path::PathBuf;

pub fn overlays(ui: &mut Ui, cx: &mut Cx, w: &mut Win, area: Rect) {
    w.back_to_gallery();
    // the gallery stays in view under its dialogs
    if let Some(mut g) = w.behind.take() {
        gallery(ui, cx, w, area, &mut g, true);
        w.behind = Some(g);
    }
    let mut ov = std::mem::replace(&mut w.overlay, Overlay::None);
    let keep = match &mut ov {
        Overlay::None => true,
        Overlay::Gallery(g) => gallery(ui, cx, w, area, g, false),
        Overlay::Palette(p) => super::palette::palette(ui, cx, w, area, p),
        Overlay::Settings { scroll } => settings(ui, cx, area, scroll),
        Overlay::Shortcuts(s) => shortcuts(ui, cx, area, s),
        Overlay::About => about(ui, cx, area),
        Overlay::Export(e) => export(ui, cx, w, area, e),
        Overlay::Confirm(c) => confirm(ui, cx, area, c),
        Overlay::Resize => resize(ui, cx, w, area),
        Overlay::Rename(s) => super::files::rename(ui, cx, area, s),
        Overlay::Jpeg(s) => super::files::jpeg(ui, cx, area, s),
    };
    // an action may have replaced the overlay during this frame
    if keep && w.overlay.is_none() {
        w.overlay = ov;
    }
    // actions of a dialog work on the gallery it was opened from
    if w.overlay.is_none() && w.behind.is_some() {
        w.back_to_gallery();
        ui.st.wants_redraw = true;
    }
}

pub fn header(ui: &mut Ui, r: Rect, title: &str) -> (Rect, bool) {
    let th = ui.th.clone();
    let (h, body) = r.split_top(ui.sp(52.0));
    ui.text_in(h.shrink2(ui.sp(20.0), 0.0), title, ui.font(16.0).bold(), th.text, Align::Start);
    let cb = ui.sp(30.0);
    let cr = Rect::from_xywh(h.x1 - cb - ui.sp(12.0), h.center().y - cb / 2.0, cb, cb);
    let close = ui.icon_button(cr, id(("ov.close", title)), Icon::Close, t("tip.close")).clicked;
    (body, close)
}

fn section(ui: &mut Ui, x: f32, y: &mut f32, w: f32, title: &str) {
    let th = ui.th.clone();
    *y += ui.sp(10.0);
    ui.text_in(Rect::from_xywh(x, *y, w, ui.sp(22.0)), title, ui.font(11.5).bold(), th.accent, Align::Start);
    *y += ui.sp(28.0);
}

// ------------------------------------------------------------------ gallery

fn gallery(ui: &mut Ui, cx: &mut Cx, w: &mut Win, area: Rect, g: &mut crate::window::GalleryState, under: bool) -> bool {
    let th = ui.th.clone();
    ui.layer = if under { LAYER_POPUP } else { LAYER_MODAL };
    ui.block(area);
    ui.dl.rect(area, th.canvas, 0.0);
    // sidebar
    let (side, main) = area.split_left(ui.sp(230.0).min(area.w() * 0.35));
    ui.dl.rect(side, th.chrome, 0.0);
    let mut y = side.y0 + ui.sp(12.0);
    let sx = side.x0 + ui.sp(10.0);
    let sw = side.w() - ui.sp(20.0);
    let row = ui.sp(30.0);
    let mut nav_to: Option<Option<PathBuf>> = None;
    let item = |ui: &mut Ui, y: &mut f32, idv: (&str, usize), icon: Icon, label: &str, active: bool| -> crate::ui::Response {
        let rr = Rect::from_xywh(sx, *y, sw, row);
        let resp = ui.interact(rr, id(idv));
        if active {
            ui.dl.rect(rr, th.accent.alpha(0.18), ui.sp(6.0));
        } else if resp.hovered {
            ui.dl.rect(rr, th.hover, ui.sp(6.0));
        }
        let s = ui.sp(15.0);
        ui.icon(Rect::from_xywh(rr.x0 + ui.sp(8.0), rr.center().y - s / 2.0, s, s), icon, if active { th.accent } else { th.text_dim });
        ui.text_in(Rect::new(rr.x0 + ui.sp(32.0), rr.y0, rr.x1 - ui.sp(6.0), rr.y1), label, ui.font(13.0), th.text, Align::Start);
        *y += row + ui.sp(2.0);
        resp
    };
    if item(ui, &mut y, ("gal.recent", 0), Icon::Clock, t("gallery.recent"), g.folder.is_none()).clicked {
        nav_to = Some(None);
    }
    if let Some(d) = w.tab().nav.dir.clone() {
        let name = crate::media::folder::file_name(&d);
        if item(ui, &mut y, ("gal.cur", 0), Icon::Folder, &name, g.folder.as_deref() == Some(d.as_path())).clicked {
            nav_to = Some(Some(d));
        }
    }
    y += ui.sp(8.0);
    ui.text_in(Rect::from_xywh(sx + ui.sp(8.0), y, sw, ui.sp(20.0)), t("gallery.pinned"), ui.font(11.5).bold(), th.text_faint, Align::Start);
    y += ui.sp(24.0);
    let pinned = cx.config.pinned.clone();
    let mut unpin = None;
    for (i, p) in pinned.iter().enumerate() {
        let name = crate::media::folder::file_name(p);
        let resp = item(ui, &mut y, ("gal.pin", i), Icon::Pin, &name, g.folder.as_deref() == Some(p.as_path()));
        ui.tooltip(&resp, &p.to_string_lossy());
        if resp.clicked {
            nav_to = Some(Some(p.clone()));
        }
        if resp.right_clicked {
            unpin = Some(p.clone());
        }
    }
    if let Some(p) = unpin {
        cx.config.toggle_pin(&p);
        cx.config_changed = true;
    }

    // top bar of main area
    let (top, grid_r) = main.split_top(ui.sp(56.0));
    let pad = ui.sp(14.0);
    let bs = ui.sp(32.0);
    let mut x = top.x0 + pad;
    let cy = top.center().y;
    if let Some(f) = g.folder.clone() {
        if let Some(parent) = f.parent() {
            if ui.icon_button(Rect::from_xywh(x, cy - bs / 2.0, bs, bs), id("gal.up"), Icon::ChevronUp, t("gallery.up")).clicked {
                nav_to = Some(Some(parent.to_path_buf()));
            }
            x += bs + ui.sp(6.0);
        }
        let pinned_now = cx.config.pinned.contains(&f);
        if ui.icon_button_ex(Rect::from_xywh(x, cy - bs / 2.0, bs, bs), id("gal.pin"), Icon::Pin, t("gallery.pinCurrent"), th.text, pinned_now).clicked {
            cx.config.toggle_pin(&f);
            cx.config_changed = true;
        }
        x += bs + ui.sp(10.0);
    }
    let title = match &g.folder {
        Some(f) => f.to_string_lossy().into_owned(),
        None => t("gallery.recent").to_string(),
    };
    let fw = ui.sp(260.0).min(top.w() * 0.4);
    let field = Rect::from_xywh(top.x1 - pad - fw - bs - ui.sp(8.0), cy - ui.sp(16.0), fw, ui.sp(32.0));
    let mut right = field.x0 - ui.sp(8.0);
    let fbtn = Rect::from_xywh(right - bs, cy - bs / 2.0, bs, bs);
    if ui.icon_button_ex(fbtn, id("gal.filter"), Icon::Filter, &cx.tip(t("filter.title"), Command::Filter), th.text, !g.nav.filter.is_none()).clicked {
        let pos = vec2(fbtn.x0, fbtn.y1 + ui.sp(4.0));
        cx.run(move |app, wid| super::marks::open_filter_menu(app.windows.get_mut(&wid).unwrap(), Some(pos)));
    }
    right = fbtn.x0 - ui.sp(8.0);
    // what can be done with the selection
    if g.picked.is_empty() {
        let br = Rect::from_xywh(right - bs, cy - bs / 2.0, bs, bs);
        if ui.icon_button(br, id("gal.more"), Icon::More, t("files.actions")).clicked {
            let pos = vec2(br.x0, br.y1 + ui.sp(4.0));
            cx.run(move |app, wid| super::files::open_selection_menu(app, wid, pos));
        }
        right = br.x0 - ui.sp(8.0);
    } else {
        let label = tf("files.selected", &[&g.picked.len().to_string()]);
        let bw = ui.layout(&label, ui.font(13.0)).w + ui.sp(28.0);
        let br = Rect::from_xywh(right - bw, cy - bs / 2.0, bw, bs);
        if ui.button(br, id("gal.more"), &label, false).clicked {
            let pos = vec2(br.x0, br.y1 + ui.sp(4.0));
            cx.run(move |app, wid| super::files::open_selection_menu(app, wid, pos));
        }
        right = br.x0 - ui.sp(8.0);
    }
    if (2..=crate::photo::COMPARE_MAX).contains(&g.picked.len()) {
        let label = tf("compare.button", &[&g.picked.len().to_string()]);
        let bw = ui.layout(&label, ui.font(13.0)).w + ui.sp(28.0);
        let br = Rect::from_xywh(right - bw, cy - bs / 2.0, bw, bs);
        if ui.button(br, id("gal.compare"), &label, true).clicked {
            cx.cmd(Command::Compare);
        }
        right = br.x0 - ui.sp(8.0);
    }
    ui.text_in(Rect::new(x, top.y0, right, top.y1), &title, ui.font(14.0).bold(), th.text, Align::Start);
    let fr = ui.text_field(field, id("gal.query"), &mut g.query, t("gallery.search"));
    let close_r = Rect::from_xywh(top.x1 - pad - bs, cy - bs / 2.0, bs, bs);
    let mut close = ui.icon_button(close_r, id("gal.close"), Icon::Close, t("tip.close")).clicked;
    if fr.cancelled {
        if g.query.is_empty() {
            close = true;
        } else {
            g.query.clear();
        }
    }

    // grid
    let q = crate::view::palette::Query::parse(&g.query);
    let items: Vec<&crate::media::folder::Entry> = g.nav.entries.iter().filter(|e| q.matches(&e.path)).collect();
    let subs: Vec<PathBuf> = g.subfolders.iter().filter(|p| q.matches_name(&crate::media::folder::file_name(p))).cloned().collect();
    let cell = ui.sp(168.0);
    let gap = ui.sp(10.0);
    let gpad = ui.sp(16.0);
    let cols = (((grid_r.w() - gpad * 2.0 + gap) / (cell + gap)).floor() as usize).max(1);
    let cw = (grid_r.w() - gpad * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32;
    let ch = cw * 0.78 + ui.sp(26.0);
    let n = subs.len() + items.len();
    let rows = n.div_ceil(cols);
    let content_h = rows as f32 * (ch + gap) + gpad * 2.0;
    if ui.mouse_over(grid_r) && ui.inp.wheel.y != 0.0 {
        g.scroll -= ui.inp.wheel.y * if ui.inp.wheel_precise { ui.sp(40.0) } else { ch * 0.6 };
    }
    g.scroll -= ui.touch_scroll(grid_r);
    // keyboard: arrows move the selection, Enter opens it
    let path_at = |i: usize| -> &PathBuf { if i < subs.len() { &subs[i] } else { &items[i - subs.len()].path } };
    let mut sel_idx = g.selected.as_ref().and_then(|s| (0..n).find(|&i| path_at(i) == s));
    let mut step: i64 = 0;
    let mut enter = fr.submitted;
    if fr.down {
        step = cols as i64;
    }
    if fr.up {
        step = -(cols as i64);
    }
    // the search field reports Up/Down/Enter only while it has focus
    let field_focused = ui.st.focus == Some(id("gal.query"));
    for k in ui.inp.keys.iter().filter(|_| !under) {
        use winit::keyboard::NamedKey as K;
        match k.named {
            Some(K::ArrowRight) if g.query.is_empty() || !field_focused => step = 1,
            Some(K::ArrowLeft) if g.query.is_empty() || !field_focused => step = -1,
            Some(K::ArrowDown) if !field_focused => step = cols as i64,
            Some(K::ArrowUp) if !field_focused => step = -(cols as i64),
            Some(K::Enter) if !field_focused => enter = true,
            _ => {}
        }
    }
    let mut reveal = false;
    if step != 0 && n > 0 {
        let next = match sel_idx {
            Some(i) => (i as i64 + step).clamp(0, n as i64 - 1) as usize,
            None => 0,
        };
        sel_idx = Some(next);
        g.selected = Some(path_at(next).clone());
        g.picked.clear();
        reveal = true;
    }
    if reveal {
        if let Some(i) = sel_idx {
            let top = gpad + (i / cols) as f32 * (ch + gap);
            if top < g.scroll + gpad {
                g.scroll = top - gpad;
            } else if top + ch > g.scroll + grid_r.h() - gpad {
                g.scroll = top + ch - grid_r.h() + gpad;
            }
        }
    }
    g.scroll = g.scroll.clamp(0.0, (content_h - grid_r.h()).max(0.0));
    ui.dl.push_clip(grid_r);
    let first_row = ((g.scroll - gpad) / (ch + gap)).floor().max(0.0) as usize;
    let last_row = (((g.scroll + grid_r.h()) / (ch + gap)).ceil() as usize + 1).min(rows);
    let mut open: Option<(PathBuf, bool)> = None;
    for rix in first_row..last_row {
        for c in 0..cols {
            let i = rix * cols + c;
            if i >= n {
                break;
            }
            let cr = Rect::from_xywh(grid_r.x0 + gpad + c as f32 * (cw + gap), grid_r.y0 + gpad + rix as f32 * (ch + gap) - g.scroll, cw, ch);
            let resp = ui.interact(cr.intersect(&grid_r), id(("gal.item", i)));
            let picked = i >= subs.len() && g.picked.contains(path_at(i));
            let selected = if g.picked.is_empty() { sel_idx == Some(i) } else { picked };
            if selected {
                ui.dl.rect_border(cr.expand(ui.sp(4.0)), th.accent.alpha(0.16), ui.sp(8.0), ui.sp(2.0), th.accent);
            } else if resp.hovered {
                ui.dl.rect(cr.expand(ui.sp(4.0)), th.hover, ui.sp(8.0));
            }
            let several = ui.inp.ctrl() || ui.inp.shift();
            if resp.pressed && several && i >= subs.len() {
                // like in Explorer: Ctrl adds one, Shift takes everything between
                let p = path_at(i).clone();
                let from = sel_idx.filter(|s| *s >= subs.len()).unwrap_or(i);
                if ui.inp.shift() {
                    g.picked = (from.min(i)..=from.max(i)).map(|k| path_at(k).clone()).collect();
                } else {
                    if g.picked.is_empty() && from != i {
                        g.picked.push(path_at(from).clone());
                    }
                    match g.picked.iter().position(|x| *x == p) {
                        Some(k) => {
                            g.picked.remove(k);
                        }
                        None => g.picked.push(p.clone()),
                    }
                    g.selected = Some(p);
                }
            } else if resp.pressed || resp.right_clicked {
                // a right click on one of the picked photos is about them all
                if !(resp.right_clicked && picked) {
                    g.selected = Some(path_at(i).clone());
                    g.picked.clear();
                }
                if resp.right_clicked && i >= subs.len() {
                    let pos = ui.inp.mouse;
                    cx.run(move |app, wid| super::files::open_selection_menu(app, wid, pos));
                }
            }
            let img_r = Rect::new(cr.x0, cr.y0, cr.x1, cr.y1 - ui.sp(26.0));
            let name_r = Rect::new(cr.x0 + ui.sp(2.0), img_r.y1, cr.x1 - ui.sp(2.0), cr.y1);
            if i < subs.len() {
                let p = &subs[i];
                ui.dl.rect(img_r, th.raised.alpha(0.5), ui.sp(6.0));
                let s = img_r.h() * 0.4;
                ui.icon(Rect::from_center(img_r.center(), s, s), Icon::Folder, th.accent);
                ui.text_in(name_r, &crate::media::folder::file_name(p), ui.font(12.5), th.text, Align::Center);
                if resp.double_clicked {
                    nav_to = Some(Some(p.clone()));
                }
            } else {
                let e = items[i - subs.len()];
                let p = &e.path;
                let mut thumb_r = img_r;
                ui.dl.rect(img_r, th.raised.alpha(0.35), ui.sp(6.0));
                match cx.thumbs.get(p, cx.loader) {
                    ThumbState::Ready { tex, w: tw, h: thh } => {
                        let s = (img_r.w() / *tw as f32).min(img_r.h() / *thh as f32);
                        let r2 = Rect::from_center(img_r.center(), *tw as f32 * s, *thh as f32 * s);
                        let tex = tex.clone();
                        thumb_r = r2;
                        ui.dl.texture(&tex, r2, ui.sp(4.0), 1.0);
                    }
                    ThumbState::Pending => {}
                    ThumbState::Failed => {
                        let s = img_r.h() * 0.3;
                        ui.icon(Rect::from_center(img_r.center(), s, s), kind_icon(crate::media::kind_of(p)), th.text_faint);
                    }
                }
                let k = crate::media::kind_of(p);
                if k.is_some_and(|k| k.is_av()) {
                    let s = ui.sp(16.0);
                    let br = Rect::from_xywh(img_r.x0 + ui.sp(6.0), img_r.y1 - s - ui.sp(10.0), s + ui.sp(8.0), s + ui.sp(4.0));
                    ui.dl.rect(br, Color::BLACK.alpha(0.6), ui.sp(4.0));
                    ui.icon(Rect::from_center(br.center(), s * 0.8, s * 0.8), kind_icon(k), Color::WHITE);
                }
                super::marks::badges(ui, thumb_r, cx.marks.of(p, e.pair.as_deref()), e.pair.is_some(), 11.0);
                let name = crate::media::folder::file_name(p);
                ui.text_in(name_r, &name, ui.font(12.0), if selected { th.accent } else { th.text }, Align::Center);
                ui.tooltip(&resp, &p.to_string_lossy());
                if resp.double_clicked && !several {
                    open = Some((p.clone(), false));
                }
                if resp.middle_clicked {
                    open = Some((p.clone(), true));
                }
            }
        }
    }
    if n == 0 && !g.loading {
        ui.text_in(grid_r, if g.nav.filter.is_none() { t("gallery.empty") } else { t("filter.nothing") }, ui.font(14.0), th.text_faint, Align::Center);
    }
    if g.loading {
        super::chrome::spinner(ui, grid_r.center(), ui.sp(16.0), th.accent);
    }
    ui.dl.pop_clip();
    g.scroll = ui.vscrollbar(grid_r.shrink2(ui.sp(2.0), ui.sp(4.0)), id("gal.sb"), g.scroll, content_h);
    if enter {
        // Enter: the selection, else the first match
        match sel_idx {
            Some(i) if i < subs.len() => nav_to = Some(Some(subs[i].clone())),
            Some(i) => open = Some((items[i - subs.len()].path.clone(), ui.inp.ctrl())),
            None if !items.is_empty() => open = Some((items[0].path.clone(), ui.inp.ctrl())),
            None => {}
        }
    }

    if let Some(target) = nav_to {
        cx.run(move |app, wid| crate::exec::open_gallery(app, wid, target));
        return false;
    }
    if let Some((p, new_tab)) = open {
        cx.run(move |app, wid| {
            app.open_from_gallery(wid, p, if new_tab { OpenTarget::NewTab } else { OpenTarget::Replace });
        });
        return true;
    }
    !close
}

// ------------------------------------------------------------------ settings

fn settings(ui: &mut Ui, cx: &mut Cx, area: Rect, scroll: &mut f32) -> bool {
    let th = ui.th.clone();
    let card = modal_card(ui, area, ui.sp(600.0), ui.sp(720.0));
    if super::clicked_outside(ui, card) {
        return false;
    }
    let (body, close) = header(ui, card, t("settings.title"));
    if close {
        return false;
    }
    let resp = ui.interact(body, id("set.bg"));
    if resp.hovered && ui.inp.wheel.y != 0.0 {
        *scroll -= ui.inp.wheel.y * ui.sp(50.0);
    }
    *scroll -= ui.touch_scroll(body);
    let pad = ui.sp(22.0);
    let x = body.x0 + pad;
    let wdt = body.w() - pad * 2.0;
    let label_w = wdt * 0.42;
    let ctl_x = x + label_w;
    let ctl_w = wdt - label_w;
    let rh = ui.sp(34.0);
    ui.dl.push_clip(body);
    let mut y = body.y0 - *scroll;
    let c = &mut *cx.config;
    let mut changed = false;
    let label = |ui: &mut Ui, y: f32, s: &str| {
        ui.text_in(Rect::from_xywh(x, y, label_w - ui.sp(10.0), rh), s, ui.font(13.0), th.text, Align::Start);
    };

    section(ui, x, &mut y, wdt, t("settings.appearance"));
    label(ui, y, t("settings.theme"));
    let opts = [t("settings.theme.system"), t("settings.theme.dark"), t("settings.theme.light")];
    let sel = match c.theme {
        ThemePref::System => 0,
        ThemePref::Dark => 1,
        ThemePref::Light => 2,
    };
    if let Some(i) = ui.segmented(Rect::from_xywh(ctl_x, y + ui.sp(2.0), ctl_w, rh - ui.sp(4.0)), id("set.theme"), &opts, sel) {
        let p = [ThemePref::System, ThemePref::Dark, ThemePref::Light][i];
        cx.actions.push(Action::run(move |app, _| app.set_theme(p)));
    }
    y += rh + ui.sp(8.0);
    label(ui, y, t("settings.language"));
    let opts = [t("settings.lang.system"), "English", "Русский"];
    let sel = match c.language {
        LangPref::System => 0,
        LangPref::En => 1,
        LangPref::Ru => 2,
    };
    if let Some(i) = ui.segmented(Rect::from_xywh(ctl_x, y + ui.sp(2.0), ctl_w, rh - ui.sp(4.0)), id("set.lang"), &opts, sel) {
        c.language = [LangPref::System, LangPref::En, LangPref::Ru][i];
        crate::i18n::set_lang(c.language);
        changed = true;
    }
    y += rh + ui.sp(8.0);

    section(ui, x, &mut y, wdt, t("settings.browsing"));
    label(ui, y, t("settings.sort"));
    let keys = [SortKey::Explorer, SortKey::Name, SortKey::Modified, SortKey::Size, SortKey::Type];
    let opts = [t("sort.explorer"), t("sort.name"), t("sort.modified"), t("sort.size"), t("sort.type")];
    let sel = keys.iter().position(|k| *k == c.sort.key).unwrap_or(0);
    if let Some(i) = ui.segmented(Rect::from_xywh(ctl_x, y + ui.sp(2.0), ctl_w, rh - ui.sp(4.0)), id("set.sort"), &opts, sel) {
        let cmd = [Command::SortExplorer, Command::SortName, Command::SortModified, Command::SortSize, Command::SortType][i];
        cx.actions.push(Action::Cmd(cmd));
    }
    y += rh + ui.sp(8.0);
    label(ui, y, t("settings.wheel"));
    let opts = [t("settings.wheel.zoom"), t("settings.wheel.navigate")];
    let sel = if c.wheel == WheelAction::Zoom { 0 } else { 1 };
    if let Some(i) = ui.segmented(Rect::from_xywh(ctl_x, y + ui.sp(2.0), ctl_w, rh - ui.sp(4.0)), id("set.wheel"), &opts, sel) {
        c.wheel = if i == 0 { WheelAction::Zoom } else { WheelAction::Navigate };
        changed = true;
    }
    y += rh + ui.sp(8.0);
    let full = |y: f32| Rect::from_xywh(x, y, wdt, rh);
    changed |= ui.toggle(full(y), id("set.wrap"), &mut c.wrap_navigation, t("settings.wrap"));
    y += rh;
    changed |= ui.toggle(full(y), id("set.film"), &mut c.filmstrip, t("settings.filmstrip"));
    y += rh;
    changed |= ui.toggle(full(y), id("set.smooth"), &mut c.smooth_pixels, t("settings.smoothPixels"));
    y += rh;
    changed |= ui.toggle(full(y), id("set.color"), &mut c.color_managed, t("settings.colorManaged"));
    y += rh;
    if ui.toggle(full(y), id("set.pairs"), &mut c.pair_raw, t("settings.pairRaw")) {
        changed = true;
        cx.actions.push(Action::run(|app, _| app.refresh_lists(false)));
    }
    y += rh;
    changed |= ui.toggle(full(y), id("set.advance"), &mut c.mark_advance, t("settings.markAdvance"));
    y += rh;
    label(ui, y, &format!("{} ({:.1} s)", t("settings.slideshow"), c.slideshow_seconds));
    let mut v = c.slideshow_seconds;
    if ui.slider(Rect::from_xywh(ctl_x, y, ctl_w, rh), id("set.slide"), &mut v, 1.0, 15.0) {
        c.slideshow_seconds = (v * 2.0).round() / 2.0;
        changed = true;
    }
    y += rh + ui.sp(4.0);

    section(ui, x, &mut y, wdt, t("settings.playback"));
    changed |= ui.toggle(full(y), id("set.autoplay"), &mut c.autoplay_video, t("settings.autoplay"));
    y += rh;
    changed |= ui.toggle(full(y), id("set.autonext"), &mut c.autoplay_next_audio, t("settings.autonext"));
    y += rh;
    changed |= ui.toggle(full(y), id("set.loop"), &mut c.loop_video, t("settings.loop"));
    y += rh;
    changed |= ui.toggle(full(y), id("set.resume"), &mut c.resume, t("settings.resume"));
    y += rh;
    if cfg!(windows) {
        changed |= ui.toggle(full(y), id("set.video_gpu"), &mut c.video_gpu, t("settings.video_gpu"));
        y += rh;
    }
    label(ui, y, t("settings.mpv"));
    let (txt, col) = match crate::media::mpv::api() {
        Ok(_) => (t("settings.mpv.ok").to_string(), th.text_dim),
        Err(e) => (format!("{} — {}", t("settings.mpv.missing"), e), th.danger),
    };
    let l = ui.layout(&txt, ui.font(12.0).wrap(ctl_w));
    ui.dl.text_layout(&l, vec2(ctl_x, y + (rh - l.h.min(rh)) / 2.0), col);
    y += rh.max(l.h + ui.sp(8.0));

    section(ui, x, &mut y, wdt, t("settings.saving"));
    label(ui, y, &format!("{} ({})", t("settings.jpegQuality"), c.jpeg_quality));
    let mut q = c.jpeg_quality as f32;
    if ui.slider(Rect::from_xywh(ctl_x, y, ctl_w, rh), id("set.jpeg"), &mut q, 50.0, 100.0) {
        c.jpeg_quality = q.round() as u8;
        changed = true;
    }
    y += rh + ui.sp(4.0);

    section(ui, x, &mut y, wdt, t("settings.system"));
    let bw = (wdt - ui.sp(10.0)) / 2.0;
    let bh = ui.sp(32.0);
    if ui.button(Rect::from_xywh(x, y, bw, bh), id("set.assoc"), t("settings.assoc"), true).clicked {
        cx.actions.push(Action::Cmd(Command::RegisterAssoc));
    }
    if ui.button(Rect::from_xywh(x + bw + ui.sp(10.0), y, bw, bh), id("set.unassoc"), t("settings.unassoc"), false).clicked {
        cx.actions.push(Action::run(|app, wid| match crate::platform::unregister_file_associations() {
            Ok(()) => app.toast(wid, t("toast.assocDone"), false),
            Err(e) => app.toast(wid, e, true),
        }));
    }
    y += bh + ui.sp(8.0);
    if ui.button(Rect::from_xywh(x, y, bw, bh), id("set.defapps"), t("settings.defaultApps"), false).clicked {
        crate::platform::open_default_apps_settings();
    }
    if ui.button(Rect::from_xywh(x + bw + ui.sp(10.0), y, bw, bh), id("set.cfg"), t("settings.configFolder"), false).clicked {
        let d = crate::config::config_dir();
        let _ = std::fs::create_dir_all(&d);
        crate::platform::open_with_default(&d);
    }
    y += bh + ui.sp(14.0);
    changed |= ui.toggle(full(y), id("set.updates"), &mut c.check_updates, t("settings.updates"));
    y += rh + ui.sp(6.0);
    label(ui, y, t("settings.gpu"));
    let prefs = [GpuPref::Auto, GpuPref::Integrated, GpuPref::Discrete];
    let opts = [t("settings.gpu.auto"), t("settings.gpu.integrated"), t("settings.gpu.discrete")];
    let sel = prefs.iter().position(|p| *p == c.gpu).unwrap_or(0);
    if let Some(i) = ui.segmented(Rect::from_xywh(ctl_x, y + ui.sp(2.0), ctl_w, rh - ui.sp(4.0)), id("set.gpu"), &opts, sel) {
        c.gpu = prefs[i];
        changed = true;
    }
    y += rh + ui.sp(4.0);
    let (now, rw) = (format!("{}: {}", t("settings.gpu.now"), cx.renderer.adapter_name), ui.sp(140.0));
    let restart = c.gpu != cx.renderer.gpu_pref;
    ui.text_in(Rect::from_xywh(x, y, if restart { wdt - rw - ui.sp(10.0) } else { wdt }, bh), &now, ui.font(11.5), th.text_faint, Align::Start);
    if restart && ui.button(Rect::from_xywh(x + wdt - rw, y, rw, bh), id("set.restart"), t("update.restart"), true).clicked {
        cx.actions.push(Action::run(|app, wid| app.restart_asking(wid)));
    }
    y += bh + ui.sp(10.0);
    ui.dl.pop_clip();
    let content_h = y + *scroll - body.y0;
    let s = ui.vscrollbar(body.shrink2(ui.sp(4.0), ui.sp(4.0)), id("set.sb"), *scroll, content_h);
    // scrolled past the end: draw again in the right place
    ui.st.wants_redraw |= s != *scroll;
    *scroll = s;
    if changed {
        cx.config_changed = true;
    }
    true
}

// ------------------------------------------------------------------ shortcuts

fn shortcuts(ui: &mut Ui, cx: &mut Cx, area: Rect, s: &mut crate::window::ShortcutsState) -> bool {
    let th = ui.th.clone();
    let card = modal_card(ui, area, ui.sp(720.0), ui.sp(760.0));
    if super::clicked_outside(ui, card) && s.capturing.is_none() {
        return false;
    }
    let (body, close) = header(ui, card, t("shortcuts.title"));
    if close {
        return false;
    }
    let pad = ui.sp(20.0);
    let (fr, list) = body.split_top(ui.sp(48.0));
    let f = ui.text_field(Rect::new(fr.x0 + pad, fr.y0 + ui.sp(4.0), fr.x1 - pad, fr.y1 - ui.sp(8.0)), id("shortcuts.filter"), &mut s.filter, t("shortcuts.filter"));
    if f.cancelled {
        if s.filter.is_empty() {
            return false;
        }
        s.filter.clear();
    }
    let q = s.filter.to_lowercase();
    let cmds: Vec<Command> = Command::ALL
        .iter()
        .copied()
        .filter(|c| *c != Command::Escape)
        .filter(|c| {
            q.is_empty()
                || crate::i18n::command_name(*c).to_lowercase().contains(&q)
                || c.id().to_lowercase().contains(&q)
                || cx.keymap.keys_for(*c).join(" ").to_lowercase().contains(&q)
        })
        .collect();
    let row = ui.sp(36.0);
    let content_h = row * cmds.len() as f32 + ui.sp(10.0);
    let resp = ui.interact(list, id("sc.bg"));
    if resp.hovered && ui.inp.wheel.y != 0.0 {
        s.scroll -= ui.inp.wheel.y * row * 2.0;
    }
    s.scroll -= ui.touch_scroll(list);
    s.scroll = s.scroll.clamp(0.0, (content_h - list.h()).max(0.0));
    ui.dl.push_clip(list);
    let mut new_bindings: Option<(Command, Option<Vec<String>>)> = None;
    for (i, c) in cmds.iter().enumerate() {
        let rr = Rect::from_xywh(list.x0 + pad - ui.sp(8.0), list.y0 + i as f32 * row - s.scroll, list.w() - pad * 2.0 + ui.sp(16.0), row);
        if rr.y1 < list.y0 || rr.y0 > list.y1 {
            continue;
        }
        let rresp = ui.interact(rr.intersect(&list), id(("sc.row", i)));
        if rresp.hovered {
            ui.dl.rect(rr, th.hover.alpha(0.6), ui.sp(6.0));
        }
        let name = crate::i18n::command_name(*c);
        ui.text_in(Rect::new(rr.x0 + ui.sp(10.0), rr.y0, rr.x0 + rr.w() * 0.45, rr.y1), &name, ui.font(13.0), th.text, Align::Start);
        // key chips
        let mut kx = rr.x0 + rr.w() * 0.47;
        let keys = cx.keymap.keys_for(*c);
        for (ki, k) in keys.iter().enumerate() {
            let l = ui.layout(k, ui.font(12.0));
            let kr = Rect::from_xywh(kx, rr.center().y - ui.sp(11.0), l.w + ui.sp(14.0), ui.sp(22.0));
            let kresp = ui.interact(kr, id(("sc.key", i, ki)));
            ui.dl.rect_border(kr, if kresp.hovered { th.danger.alpha(0.2) } else { th.raised }, ui.sp(4.0), 1.0, th.border);
            ui.dl.text_layout(&l, vec2(kr.x0 + ui.sp(7.0), kr.center().y - l.h / 2.0), th.text);
            ui.tooltip(&kresp, "×");
            if kresp.clicked {
                let mut nk = keys.clone();
                nk.remove(ki);
                new_bindings = Some((*c, Some(nk)));
            }
            kx = kr.x1 + ui.sp(6.0);
        }
        let capturing = s.capturing == Some(*c);
        let bw = ui.sp(26.0);
        let add_r = Rect::from_xywh(rr.x1 - bw * 2.0 - ui.sp(12.0), rr.center().y - bw / 2.0, bw, bw);
        if capturing {
            let l = ui.layout(t("shortcuts.press"), ui.font(12.0));
            let pr = Rect::from_xywh(kx, rr.center().y - ui.sp(11.0), l.w + ui.sp(14.0), ui.sp(22.0));
            ui.dl.rect_border(pr, th.accent.alpha(0.2), ui.sp(4.0), 1.0, th.accent);
            ui.dl.text_layout(&l, vec2(pr.x0 + ui.sp(7.0), pr.center().y - l.h / 2.0), th.accent);
        }
        if ui.icon_button(add_r, id(("sc.add", i)), Icon::Plus, t("shortcuts.add")).clicked {
            s.capturing = Some(*c);
        }
        let reset_r = add_r.translate(vec2(bw + ui.sp(4.0), 0.0));
        if cx.config.keybindings.contains_key(c.id()) {
            if ui.icon_button(reset_r, id(("sc.reset", i)), Icon::Undo, t("shortcuts.reset")).clicked {
                new_bindings = Some((*c, None));
            }
        }
    }
    ui.dl.pop_clip();
    s.scroll = ui.vscrollbar(list.shrink2(ui.sp(4.0), 0.0), id("sc.sb"), s.scroll, content_h);
    if let Some((c, b)) = new_bindings {
        match b {
            Some(v) => {
                cx.config.keybindings.insert(c.id().to_string(), v);
            }
            None => {
                cx.config.keybindings.remove(c.id());
            }
        }
        *cx.keymap = Keymap::new(&cx.config.keybindings);
        cx.config_changed = true;
    }
    true
}

// ------------------------------------------------------------------ about / confirm / export / resize

fn about(ui: &mut Ui, cx: &mut Cx, area: Rect) -> bool {
    let th = ui.th.clone();
    let card = modal_card(ui, area, ui.sp(440.0), ui.sp(300.0));
    if super::clicked_outside(ui, card) {
        return false;
    }
    let (body, close) = header(ui, card, t("menu.about"));
    let pad = ui.sp(22.0);
    let mut y = body.y0;
    let logo = ui.sp(44.0);
    let lr = Rect::from_xywh(body.x0 + pad, y, logo, logo);
    ui.dl.rect(lr, th.accent.alpha(0.16), ui.sp(12.0));
    ui.icon(lr.shrink(ui.sp(10.0)), Icon::Image, th.accent);
    ui.text(vec2(lr.x1 + ui.sp(14.0), y + ui.sp(2.0)), "Lumeo", ui.font(18.0).bold(), th.text);
    ui.text(vec2(lr.x1 + ui.sp(14.0), y + ui.sp(26.0)), &format!("{} {}", "v", env!("CARGO_PKG_VERSION")), ui.font(12.0), th.text_dim);
    y += logo + ui.sp(18.0);
    let l = ui.layout(t("about.text"), ui.font(13.0).wrap(body.w() - pad * 2.0));
    ui.dl.text_layout(&l, vec2(body.x0 + pad, y), th.text_dim);
    let r = Rect::from_xywh(body.x0 + pad, card.y1 - ui.sp(52.0), ui.sp(170.0), ui.sp(32.0));
    if ui.button(r, id("about.log"), t("about.log"), false).clicked {
        cx.cmd(Command::OpenLog);
    }
    let b = Rect::from_xywh(r.x1 + ui.sp(10.0), r.y0, body.x1 - pad - r.x1 - ui.sp(10.0), r.h());
    use crate::update::Status;
    match &cx.updates.status {
        Status::Found(rel) => {
            let get = if cx.updates.automatic(rel) { "update.installVersion" } else { "update.downloadVersion" };
            if ui.button(b, id("about.download"), &t(get).replace("{}", &rel.version), true).clicked {
                cx.run(|app, wid| app.get_update(wid));
            }
        }
        Status::Loading(_, p) => {
            let text = format!("{} {:.0}%", t("update.loadingShort"), p * 100.0);
            ui.text_in(b, &text, ui.font(13.0), th.text_dim, Align::Center);
        }
        Status::Ready(_) => {
            if ui.button(b, id("about.restart"), t("update.restart"), true).clicked {
                cx.run(|app, wid| app.restart_asking(wid));
            }
        }
        Status::Checking => {
            ui.text_in(b, t("update.checking"), ui.font(13.0), th.text_dim, Align::Center);
        }
        _ => {
            if ui.button(b, id("about.update"), t("update.check"), false).clicked {
                cx.cmd(Command::CheckUpdates);
            }
        }
    }
    !close
}

fn confirm(ui: &mut Ui, cx: &mut Cx, area: Rect, c: &mut crate::window::ConfirmState) -> bool {
    let th = ui.th.clone();
    let st = ui.font(14.0).wrap(ui.sp(380.0));
    let l = ui.layout(&c.text, st);
    let card = modal_card(ui, area, ui.sp(440.0), l.h + ui.sp(120.0));
    ui.dl.text_layout(&l, vec2(card.x0 + ui.sp(28.0), card.y0 + ui.sp(28.0)), th.text);
    let bw = ui.sp(110.0);
    let bh = ui.sp(34.0);
    let y = card.y1 - bh - ui.sp(20.0);
    let yes = ui.button(Rect::from_xywh(card.x1 - bw - ui.sp(20.0), y, bw, bh), id("confirm.yes"), t("confirm.yes"), true).clicked;
    let no = ui.button(Rect::from_xywh(card.x1 - bw * 2.0 - ui.sp(30.0), y, bw, bh), id("confirm.no"), t("confirm.no"), false).clicked;
    let enter = ui.inp.keys.iter().any(|k| k.named == Some(winit::keyboard::NamedKey::Enter));
    if yes || enter {
        if let Some(a) = c.yes.take() {
            cx.actions.push(a);
        }
        return false;
    }
    !(no || super::clicked_outside(ui, card))
}

fn export(ui: &mut Ui, cx: &mut Cx, w: &mut Win, area: Rect, e: &mut crate::window::ExportState) -> bool {
    let th = ui.th.clone();
    let card = modal_card(ui, area, ui.sp(520.0), ui.sp(330.0));
    if super::clicked_outside(ui, card) {
        return false;
    }
    let (body, close) = header(ui, card, t("export.title"));
    if close {
        return false;
    }
    let pad = ui.sp(22.0);
    let x = body.x0 + pad;
    let wdt = body.w() - pad * 2.0;
    let mut y = body.y0 + ui.sp(4.0);
    let tab = w.tab();
    let Some(m) = tab.media() else { return false };
    let is_video = m.kind == crate::media::MediaKind::Video;
    let st = m.player.snapshot();
    if is_video {
        let opts = [crate::i18n::t("info.video"), crate::i18n::t("info.audio")];
        if let Some(i) = ui.segmented(Rect::from_xywh(x, y, wdt, ui.sp(32.0)), id("exp.kind"), &opts, if e.audio_only { 1 } else { 0 }) {
            e.audio_only = i == 1;
            e.format = 0;
        }
        y += ui.sp(44.0);
    }
    let formats = if e.audio_only || !is_video { crate::edit::AUDIO_EXPORT } else { crate::edit::VIDEO_EXPORT };
    ui.text_in(Rect::from_xywh(x, y, wdt, ui.sp(20.0)), t("export.format"), ui.font(12.5), th.text_dim, Align::Start);
    y += ui.sp(24.0);
    let names: Vec<&str> = formats.iter().map(|f| f.0).collect();
    if let Some(i) = ui.segmented(Rect::from_xywh(x, y, wdt, ui.sp(32.0)), id("exp.fmt"), &names, e.format.min(formats.len() - 1)) {
        e.format = i;
    }
    y += ui.sp(46.0);
    let range = tab.av.trim.or(tab.av.sel);
    let range_txt = match range {
        Some((a, b)) => format!("{}  ({} – {})", t("export.range"), crate::media::format_time(a), crate::media::format_time(b)),
        None => t("export.whole").to_string(),
    };
    if range.is_some() {
        ui.toggle(Rect::from_xywh(x, y, wdt, ui.sp(32.0)), id("exp.trim"), &mut e.use_trim, &range_txt);
    } else {
        ui.text_in(Rect::from_xywh(x, y, wdt, ui.sp(32.0)), &range_txt, ui.font(13.0), th.text, Align::Start);
    }
    y += ui.sp(36.0);
    let extra = format!("{} {:.2}×   {} {:+.0} dB", t("edit.speed"), st.speed, t("edit.gain"), st.gain_db);
    ui.text_in(Rect::from_xywh(x, y, wdt, ui.sp(24.0)), &extra, ui.font(12.0), th.text_faint, Align::Start);
    let bw = ui.sp(130.0);
    let bh = ui.sp(34.0);
    let br = Rect::from_xywh(card.x1 - bw - pad, card.y1 - bh - ui.sp(20.0), bw, bh);
    if ui.button(br, id("exp.go"), t("export.start"), true).clicked {
        let (fname, ext) = formats[e.format.min(formats.len() - 1)];
        let Some(src) = tab.path.clone() else { return false };
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let dlg = rfd::FileDialog::new()
            .set_title(t("dialog.export"))
            .set_file_name(format!("{stem}_edit.{ext}"))
            .add_filter(fname, &[ext])
            .set_directory(src.parent().map(|p| p.to_path_buf()).unwrap_or_default());
        let Some(dst) = dlg.save_file() else { return true };
        if dst == src {
            cx.run(|app, wid| app.toast(wid, t("confirm.overwrite"), true));
            return true;
        }
        let job = crate::edit::ExportJob {
            src,
            dst: dst.clone(),
            range: if e.use_trim { range } else { None },
            speed: st.speed.max(0.1),
            gain_db: st.gain_db,
            audio_only: e.audio_only || !is_video,
        };
        cx.run(move |app, wid| {
            app.export_id += 1;
            let eid = app.export_id;
            let (tx, waker) = app.sh().loader.sender();
            app.toast(wid, tf("export.running", &["0"]), false);
            std::thread::spawn(move || {
                let tx2 = tx.clone();
                let w2 = waker.clone();
                let last = std::sync::Mutex::new(std::time::Instant::now());
                let res = crate::edit::export_media(&job, &move |p| {
                    let mut l = last.lock().unwrap();
                    if l.elapsed().as_millis() > 300 {
                        *l = std::time::Instant::now();
                        let _ = tx2.send(crate::media::loader::Msg::ExportProgress { id: eid, progress: p });
                        w2();
                    }
                });
                let _ = tx.send(crate::media::loader::Msg::ExportDone { id: eid, path: dst, result: res });
                waker();
            });
        });
        return false;
    }
    let _ = Btn::Left;
    true
}

fn resize(ui: &mut Ui, cx: &mut Cx, w: &mut Win, area: Rect) -> bool {
    let th = ui.th.clone();
    let card = modal_card(ui, area, ui.sp(420.0), ui.sp(290.0));
    if super::clicked_outside(ui, card) {
        return false;
    }
    let (body, close) = header(ui, card, t("edit.resize"));
    if close {
        return false;
    }
    let Some((iw, ih)) = w.tab().display_size() else { return false };
    let pad = ui.sp(22.0);
    let x = body.x0 + pad;
    let wdt = body.w() - pad * 2.0;
    let mut y = body.y0 + ui.sp(4.0);
    let fw = (wdt - ui.sp(12.0)) / 2.0;
    ui.text_in(Rect::from_xywh(x, y, fw, ui.sp(20.0)), t("edit.width"), ui.font(12.5), th.text_dim, Align::Start);
    ui.text_in(Rect::from_xywh(x + fw + ui.sp(12.0), y, fw, ui.sp(20.0)), t("edit.height"), ui.font(12.5), th.text_dim, Align::Start);
    y += ui.sp(24.0);
    let tab = w.tab_mut();
    let keep = tab.edit.resize_keep;
    let rw = ui.text_field(Rect::from_xywh(x, y, fw, ui.sp(34.0)), id("resize.w"), &mut tab.edit.resize_w, "");
    let rh = ui.text_field(Rect::from_xywh(x + fw + ui.sp(12.0), y, fw, ui.sp(34.0)), id("resize.h"), &mut tab.edit.resize_h, "");
    tab.edit.resize_w.retain(|c| c.is_ascii_digit());
    tab.edit.resize_h.retain(|c| c.is_ascii_digit());
    if keep {
        if rw.changed {
            if let Ok(v) = tab.edit.resize_w.parse::<f32>() {
                tab.edit.resize_h = format!("{}", (v * ih / iw).round().max(1.0) as u32);
            }
        } else if rh.changed {
            if let Ok(v) = tab.edit.resize_h.parse::<f32>() {
                tab.edit.resize_w = format!("{}", (v * iw / ih).round().max(1.0) as u32);
            }
        }
    }
    y += ui.sp(46.0);
    let mut k = tab.edit.resize_keep;
    if ui.toggle(Rect::from_xywh(x, y, wdt, ui.sp(30.0)), id("resize.keep"), &mut k, t("edit.keepAspect")) {
        tab.edit.resize_keep = k;
    }
    // percentage presets
    y += ui.sp(40.0);
    let presets = ["25%", "50%", "75%", "200%"];
    if let Some(i) = ui.segmented(Rect::from_xywh(x, y, wdt * 0.6, ui.sp(30.0)), id("resize.preset"), &presets, usize::MAX) {
        let f = [0.25, 0.5, 0.75, 2.0][i];
        tab.edit.resize_w = format!("{}", (iw * f).round().max(1.0) as u32);
        tab.edit.resize_h = format!("{}", (ih * f).round().max(1.0) as u32);
    }
    let bw = ui.sp(110.0);
    let bh = ui.sp(34.0);
    let br = Rect::from_xywh(card.x1 - bw - pad, card.y1 - bh - ui.sp(18.0), bw, bh);
    let apply = ui.button(br, id("resize.apply"), t("edit.apply"), true).clicked || rw.submitted || rh.submitted;
    if rw.cancelled || rh.cancelled {
        return false;
    }
    if apply {
        let nw = tab.edit.resize_w.parse::<u32>().unwrap_or(0);
        let nh = tab.edit.resize_h.parse::<u32>().unwrap_or(0);
        if nw >= 1 && nh >= 1 && nw <= 65535 && nh <= 65535 && (nw != iw as u32 || nh != ih as u32) {
            cx.run(move |app, wid| app.edit_push(wid, EditOp::Resize { w: nw, h: nh }));
        }
        return false;
    }
    true
}
