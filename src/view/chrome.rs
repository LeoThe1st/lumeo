//! Title bar with tabs, bottom bar, filmstrip, toasts and popup menus.

use super::Cx;
use crate::commands::Command;
use crate::config::WheelAction;
use crate::geom::{Color, Rect, vec2};
use crate::i18n::t;
use crate::media::MediaKind;
use crate::media::thumbs::ThumbState;
use crate::tab::Content;
use crate::ui::{Align, Btn, Icon, LAYER_MENU, Ui, id};
use crate::window::{Action, Menu, MenuItem, TabDrag, Win};
use std::time::Instant;
use winit::window::{CursorIcon, ResizeDirection};

pub fn kind_icon(k: Option<MediaKind>) -> Icon {
    match k {
        Some(MediaKind::Video) => Icon::Video,
        Some(MediaKind::Audio) => Icon::Audio,
        Some(MediaKind::Raw) => Icon::Raw,
        Some(MediaKind::Image) => Icon::Image,
        None => Icon::Image,
    }
}

pub fn main_menu(cx: &Cx) -> Vec<MenuItem> {
    let k = |c| cx.key(c);
    let sort = cx.config.sort;
    use crate::media::folder::SortKey as S;
    let sort_item = |label: &str, key: S, c: Command| MenuItem::Item {
        label: label.to_string(),
        shortcut: String::new(),
        icon: None,
        enabled: true,
        checked: Some(sort.key == key),
        action: Some(Action::Cmd(c)),
    };
    vec![
        MenuItem::cmd(t("menu.open"), k(Command::OpenFile), Some(Icon::Image), Command::OpenFile),
        MenuItem::cmd(t("menu.openFolder"), k(Command::OpenFolder), Some(Icon::Folder), Command::OpenFolder),
        MenuItem::cmd(t("menu.newWindow"), k(Command::NewWindow), Some(Icon::Window), Command::NewWindow),
        MenuItem::Separator,
        MenuItem::cmd(t("menu.gallery"), k(Command::Gallery), Some(Icon::Grid), Command::Gallery),
        MenuItem::cmd(crate::i18n::command_name(Command::Filter), k(Command::Filter), Some(Icon::Filter), Command::Filter),
        MenuItem::cmd(crate::i18n::command_name(Command::Compare), k(Command::Compare), Some(Icon::Compare), Command::Compare),
        MenuItem::cmd(crate::i18n::command_name(Command::DeleteRejected), k(Command::DeleteRejected), Some(Icon::Trash), Command::DeleteRejected),
        MenuItem::cmd(t("menu.palette"), k(Command::Palette), Some(Icon::Search), Command::Palette),
        MenuItem::Separator,
        MenuItem::Header(t("menu.sort").to_string()),
        sort_item(t("sort.explorer"), S::Explorer, Command::SortExplorer),
        sort_item(t("sort.name"), S::Name, Command::SortName),
        sort_item(t("sort.modified"), S::Modified, Command::SortModified),
        sort_item(t("sort.size"), S::Size, Command::SortSize),
        sort_item(t("sort.type"), S::Type, Command::SortType),
        MenuItem::Item {
            label: t("sort.reverse").to_string(),
            shortcut: String::new(),
            icon: None,
            enabled: true,
            checked: Some(sort.desc),
            action: Some(Action::Cmd(Command::SortReverse)),
        },
        MenuItem::Separator,
        MenuItem::cmd(t("menu.settings"), k(Command::Settings), Some(Icon::Gear), Command::Settings),
        MenuItem::cmd(t("menu.shortcuts"), k(Command::Keybindings), Some(Icon::Keyboard), Command::Keybindings),
        MenuItem::cmd(t("menu.about"), String::new(), Some(Icon::Info), Command::About),
        MenuItem::Separator,
        MenuItem::cmd(t("menu.quit"), k(Command::Quit), None, Command::Quit),
    ]
}

pub fn title_bar(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    ui.dl.rect(r, th.chrome, 0.0);
    let bh = r.h();
    let cap_w = ui.sp(46.0);
    // window buttons (right)
    let (rest, caps) = r.split_right(cap_w * 3.0);
    let close_r = Rect::new(caps.x1 - cap_w, caps.y0, caps.x1, caps.y1);
    let max_r = close_r.translate(vec2(-cap_w, 0.0));
    let min_r = max_r.translate(vec2(-cap_w, 0.0));
    let rc = ui.interact(close_r, id("cap.close"));
    if rc.hovered {
        ui.dl.rect(close_r, Color::hex(0xc42b1c), 0.0);
    }
    let s = ui.sp(10.0);
    ui.icon(Rect::from_center(close_r.center(), s, s), Icon::Close, if rc.hovered { Color::WHITE } else { th.text });
    if rc.clicked {
        cx.run(|app, wid| {
            if let Some(w) = app.windows.get_mut(&wid) {
                w.closing = true;
            }
        });
    }
    let rm = ui.interact(max_r, id("cap.max"));
    if rm.hovered {
        ui.dl.rect(max_r, th.hover, 0.0);
    }
    ui.icon(Rect::from_center(max_r.center(), s, s), if w.maximized { Icon::Restore } else { Icon::Maximize }, th.text);
    ui.tooltip(&rm, if w.maximized { t("tip.restore") } else { t("tip.maximize") });
    if rm.clicked {
        let m = !w.window.is_maximized();
        w.window.set_maximized(m);
    }
    let rn = ui.interact(min_r, id("cap.min"));
    if rn.hovered {
        ui.dl.rect(min_r, th.hover, 0.0);
    }
    ui.icon(Rect::from_center(min_r.center(), s, s), Icon::Minimize, th.text);
    if rn.clicked {
        w.window.set_minimized(true);
    }

    // menu button (left)
    let pad = ui.sp(6.0);
    let mb = Rect::from_xywh(r.x0 + pad, r.y0 + pad, bh - pad * 2.0, bh - pad * 2.0);
    let resp = ui.icon_button(mb, id("menu.main"), Icon::Menu, t("tip.menu"));
    if resp.clicked {
        let items = main_menu(cx);
        w.menu = Some(Menu { pos: vec2(mb.x0, mb.y1 + ui.sp(4.0)), items, opened: Instant::now(), scroll: 0.0 });
    }

    // tabs
    let tabs_r = Rect::new(mb.x1 + pad, r.y0, rest.x1 - ui.sp(40.0), r.y1);
    let n = w.tabs.len();
    let plus_w = ui.sp(30.0);
    let avail = (tabs_r.w() - plus_w - pad).max(0.0);
    let tab_w = (avail / n as f32).min(ui.sp(230.0)).max(ui.sp(48.0));
    let tab_h = bh - ui.sp(8.0);
    let mut x = tabs_r.x0;
    let mut close_idx = None;
    let mut activate = None;
    let mut reorder: Option<(usize, usize)> = None;
    let drag = w.tab_drag.as_ref().map(|d| (d.index, d.grab_dx, d.moved));
    ui.dl.push_clip(Rect::new(tabs_r.x0, r.y0, tabs_r.x1, r.y1));
    for i in 0..n {
        let mut tr = Rect::from_xywh(x, r.y0 + ui.sp(6.0), tab_w - ui.sp(2.0), tab_h);
        x += tab_w;
        let dragging_this = matches!(drag, Some((di, _, true)) if di == i);
        if dragging_this {
            let gx = drag.unwrap().1;
            let nx = (ui.inp.mouse.x - gx).clamp(tabs_r.x0, tabs_r.x0 + tab_w * (n as f32 - 1.0));
            tr = Rect::from_xywh(nx, tr.y0, tr.w(), tr.h());
            let target = (((nx - tabs_r.x0) / tab_w) + 0.5).floor().clamp(0.0, (n - 1) as f32) as usize;
            if target != i {
                reorder = Some((i, target));
            }
        }
        let tab = &w.tabs[i];
        let tid = id(("tab", tab.id));
        let resp = ui.interact(tr, tid);
        let active = i == w.active;
        let bg = if active {
            th.raised
        } else if resp.hovered {
            th.hover
        } else {
            Color::TRANSPARENT
        };
        let rad = ui.sp(8.0);
        ui.dl.rect(tr, bg, rad);
        if active {
            ui.dl.rect(Rect::new(tr.x0 + rad, tr.y1 - ui.sp(2.0), tr.x1 - rad, tr.y1), th.accent, 1.0);
        }
        // icon + title
        let ic = ui.sp(14.0);
        let icr = Rect::from_xywh(tr.x0 + ui.sp(10.0), tr.center().y - ic / 2.0, ic, ic);
        let loading = matches!(tab.content, Content::Loading);
        if loading {
            let a = (ui.now.elapsed().as_secs_f32() + Instant::now().elapsed().as_secs_f32()) * 0.0 + ui_time() * 6.0;
            ui.dl.arc(icr.center(), ic * 0.45, ui.sp(2.0), a, 4.0, th.accent);
            ui.st.wants_redraw = true;
        } else {
            ui.icon(icr, kind_icon(tab.kind), if active { th.text } else { th.text_dim });
        }
        let close_s = ui.sp(20.0);
        let cr = Rect::from_xywh(tr.x1 - close_s - ui.sp(6.0), tr.center().y - close_s / 2.0, close_s, close_s);
        let show_close = resp.hovered || active || ui.mouse_over(cr);
        let title_r = Rect::new(icr.x1 + ui.sp(8.0), tr.y0, if show_close { cr.x0 - ui.sp(2.0) } else { tr.x1 - ui.sp(8.0) }, tr.y1);
        let mut title = tab.title();
        if tab.edit.dirty() {
            title = format!("● {title}");
        }
        let st = ui.font(12.5).width(title_r.w().max(1.0));
        ui.text_in(title_r, &title, st, if active { th.text } else { th.text_dim }, Align::Start);
        if show_close {
            let rcl = ui.interact(cr, id(("tabclose", tab.id)));
            if rcl.hovered {
                ui.dl.rect(cr, th.press, ui.sp(4.0));
            }
            let cs = ui.sp(8.0);
            ui.icon(Rect::from_center(cr.center(), cs, cs), Icon::Close, th.text_dim);
            if rcl.clicked {
                close_idx = Some(i);
            }
        }
        if let Some(p) = &tab.path {
            ui.tooltip(&resp, &p.to_string_lossy());
        }
        if resp.pressed && !ui.mouse_over(cr) {
            activate = Some(i);
            w.tab_drag = Some(TabDrag { index: i, grab_dx: ui.inp.mouse.x - tr.x0, start: ui.inp.mouse, moved: false });
        }
        if resp.middle_clicked {
            close_idx = Some(i);
        }
        if resp.right_clicked {
            let items = tab_menu(i, n, cx);
            w.menu = Some(Menu { pos: ui.inp.mouse, items, opened: Instant::now(), scroll: 0.0 });
        }
    }
    ui.dl.pop_clip();
    // drag state
    if let Some(d) = &mut w.tab_drag {
        if ui.inp.down(Btn::Left) {
            if (ui.inp.mouse - d.start).len() > ui.sp(6.0) {
                d.moved = true;
            }
            // dragged far below the bar: detach into a new window
            if d.moved && ui.inp.mouse.y > r.y1 + ui.sp(60.0) && n > 1 {
                let idx = d.index;
                w.tab_drag = None;
                cx.run(move |app, wid| {
                    app.switch_tab(wid, idx);
                    app.exec(wid, Command::MoveTabToNewWindow);
                });
            }
        } else {
            w.tab_drag = None;
        }
    }
    if let Some((from, to)) = reorder {
        let tab = w.tabs.remove(from);
        w.tabs.insert(to, tab);
        if w.active == from {
            w.active = to;
        } else if from < w.active && to >= w.active {
            w.active -= 1;
        } else if from > w.active && to <= w.active {
            w.active += 1;
        }
        if let Some(d) = &mut w.tab_drag {
            d.index = to;
        }
    }
    // new tab button
    let px = (tabs_r.x0 + tab_w * n as f32).min(tabs_r.x1 - plus_w);
    let pr = Rect::from_xywh(px + ui.sp(2.0), r.center().y - plus_w / 2.0, plus_w, plus_w);
    let rp = ui.icon_button(pr, id("tab.new"), Icon::Plus, &cx.tip(t("tip.newTab"), Command::OpenFile));
    if rp.clicked {
        cx.run(|app, wid| {
            if let Some(w) = app.windows.get_mut(&wid) {
                let a = w.active + 1;
                w.tabs.insert(a, crate::tab::Tab::new());
                app.switch_tab(wid, a);
            }
        });
    }
    if let Some(i) = activate {
        if i != w.active {
            cx.run(move |app, wid| app.switch_tab(wid, i));
        }
    }
    if let Some(i) = close_idx {
        cx.run(move |app, wid| crate::exec::close_tab(app, wid, i));
    }

    // empty title area: drag / double-click maximize
    let drag_r = Rect::new(pr.x1 + ui.sp(4.0), r.y0, min_r.x0, r.y1);
    if drag_r.w() > 0.0 {
        let resp = ui.interact(drag_r, id("title.drag"));
        if resp.pressed {
            if ui.inp.double_click {
                let m = !w.window.is_maximized();
                w.window.set_maximized(m);
            } else if !ui.inp.touch {
                let _ = w.window.drag_window();
            }
        }
        // Windows moves windows with the mouse only
        if ui.inp.touch && resp.dragging && !resp.pressed && !w.window.is_maximized() {
            let d = ui.inp.mouse - ui.st.press_pos;
            if let Ok(p) = w.window.outer_position() {
                w.window.set_outer_position(winit::dpi::PhysicalPosition::new(p.x + d.x.round() as i32, p.y + d.y.round() as i32));
            }
        }
        if resp.right_clicked {
            let items = main_menu(cx);
            w.menu = Some(Menu { pos: ui.inp.mouse, items, opened: Instant::now(), scroll: 0.0 });
        }
    }
}

fn ui_time() -> f32 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

pub fn spinner(ui: &mut Ui, c: crate::geom::Vec2, r: f32, color: Color) {
    let a = ui_time() * 5.0;
    ui.dl.arc(c, r, ui.sp(3.0), a, 4.2, color);
    ui.st.wants_redraw = true;
}

fn tab_menu(i: usize, n: usize, _cx: &Cx) -> Vec<MenuItem> {
    let mut v = vec![
        MenuItem::act(
            t("ctx.closeTab"),
            Some(Icon::Close),
            Action::run(move |app, wid| crate::exec::close_tab(app, wid, i)),
        ),
        MenuItem::act(
            t("ctx.closeOthers"),
            None,
            Action::run(move |app, wid| {
                if let Some(w) = app.windows.get_mut(&wid) {
                    if i < w.tabs.len() {
                        let keep = w.tabs.remove(i);
                        for t in w.tabs.drain(..) {
                            if let Some(p) = t.path {
                                app.closed_tabs.push(p);
                            }
                        }
                        let w = app.windows.get_mut(&wid).unwrap();
                        w.tabs.push(keep);
                        w.active = 0;
                        app.switch_tab(wid, 0);
                    }
                }
            }),
        ),
        MenuItem::act(
            t("ctx.duplicate"),
            Some(Icon::Copy),
            Action::run(move |app, wid| {
                app.switch_tab(wid, i);
                app.exec(wid, Command::DuplicateTab);
            }),
        ),
    ];
    if n > 1 {
        v.push(MenuItem::act(
            t("ctx.moveToWindow"),
            Some(Icon::Window),
            Action::run(move |app, wid| {
                app.switch_tab(wid, i);
                app.exec(wid, Command::MoveTabToNewWindow);
            }),
        ));
    }
    v
}

pub fn resize_edges(ui: &mut Ui, w: &mut Win) {
    let s = ui.screen();
    let e = ui.sp(5.0);
    let m = ui.inp.mouse;
    if !ui.inp.mouse_inside || ui.inp.touch || ui.st.active.is_some() {
        return;
    }
    let left = m.x < s.x0 + e;
    let right = m.x > s.x1 - e;
    let top = m.y < s.y0 + e;
    let bottom = m.y > s.y1 - e;
    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::NwResize)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::NeResize)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::SwResize)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::SeResize)),
        (true, ..) => Some((ResizeDirection::West, CursorIcon::WResize)),
        (_, true, ..) => Some((ResizeDirection::East, CursorIcon::EResize)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::NResize)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::SResize)),
        _ => None,
    };
    if let Some((d, c)) = dir {
        ui.st.cursor = c;
        if ui.inp.pressed(Btn::Left) {
            let _ = w.window.drag_resize_window(d);
        }
    }
}

pub fn bottom_bar(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    if !w.fullscreen {
        ui.dl.rect(r, th.chrome, 0.0);
        ui.dl.rect(Rect::new(r.x0, r.y0, r.x1, r.y0 + 1.0), th.border, 0.0);
    }
    if w.tab().is_av() {
        content::av_controls(ui, cx, w, r);
        return;
    }
    let bh = ui.sp(BAR_H);
    let bs = ui.sp(30.0);
    let pad = ui.sp(8.0);
    let cy = r.center().y;
    let gap2 = ui.sp(2.0);
    let btn = |i: f32, x0: f32| Rect::from_xywh(x0 + i * (bs + gap2), cy - bs / 2.0, bs, bs);
    // left: position and name/size
    let tab = w.tab();
    let mut left_text = String::new();
    if let Some(i) = tab.nav.index {
        left_text = format!("{} / {}", i + 1, tab.nav.entries.len());
    }
    let mut info = String::new();
    if let Some((iw, ih)) = tab.display_size() {
        info = format!("{} × {}", iw as u32, ih as u32);
    }
    if let Some(e) = tab.nav.current() {
        if !info.is_empty() {
            info.push_str("   ");
        }
        info.push_str(&crate::media::human_size(e.size));
    }
    let st = ui.font(12.5);
    let mut x = r.x0 + pad + ui.sp(4.0);
    if !left_text.is_empty() {
        let l = ui.text_in(Rect::new(x, r.y0, x + ui.sp(120.0), r.y1), &left_text, st, th.text, Align::Start);
        x += l.w + ui.sp(14.0);
    }
    let cw = (bs + ui.sp(2.0)) * 7.0 + ui.sp(64.0);
    let cx0 = r.center().x - cw / 2.0;
    // marks, then the size if there is still room for it
    let info_w = if info.is_empty() { 0.0 } else { ui.layout(&info, st).w + ui.sp(14.0) };
    let photo = w.tab().path.clone().filter(|p| crate::media::marks::supported(p));
    let marks_w = super::marks::bar_width(ui) + ui.sp(14.0);
    let marks_fit = photo.is_some() && x + marks_w <= cx0;
    if info_w > 0.0 && x + info_w + if marks_fit { marks_w } else { 0.0 } <= cx0 {
        ui.text_in(Rect::new(x, r.y0, x + info_w, r.y1), &info, st, th.text_dim, Align::Start);
        x += info_w;
    }
    if let Some(p) = photo.filter(|_| marks_fit) {
        if let Some(c) = super::marks::bar(ui, cx, x, cy, ("bb.mark", 0), super::marks::current(cx, w, &p), false) {
            cx.run(move |app, wid| app.mark_selected(wid, c));
        }
    }

    // center: navigation & zoom
    let has_img = w.tab().image().is_some();
    if ui.icon_button(btn(0.0, cx0), id("bb.prev"), Icon::ChevronLeft, &cx.tip(t("tip.prev"), Command::Prev)).clicked {
        cx.cmd(Command::Prev);
    }
    if ui.icon_button(btn(1.0, cx0), id("bb.next"), Icon::ChevronRight, &cx.tip(t("tip.next"), Command::Next)).clicked {
        cx.cmd(Command::Next);
    }
    // zoom readout (click = fit / 100%)
    let vp = w.content_rect;
    let zoom_txt = match w.tab().display_size() {
        _ if w.compare.is_some() => super::compare::scale(w).map_or("—".into(), |z| format!("{:.0}%", z * 100.0)),
        Some((iw, ih)) => format!("{:.0}%", w.tab().view.effective(iw, ih, vp) * 100.0),
        None => "—".into(),
    };
    let zr = Rect::from_xywh(btn(2.0, cx0).x0, cy - bs / 2.0, ui.sp(60.0), bs);
    let zresp = ui.interact(zr, id("bb.zoom"));
    if zresp.hovered {
        ui.dl.rect(zr, th.hover, ui.sp(6.0));
    }
    let checking = w.compare.is_none() && w.tab().loupe.is_some();
    ui.text_in(zr, &zoom_txt, ui.font(12.5), if checking { th.accent } else { th.text }, Align::Center);
    ui.tooltip(&zresp, &cx.tip(t("tip.zoomFit"), Command::ZoomFit));
    if zresp.clicked && w.compare.is_some() {
        cx.cmd(Command::ZoomFit);
    } else if zresp.clicked {
        let tab = w.tab_mut();
        if tab.view.fit {
            if let Some((iw, ih)) = tab.display_size() {
                tab.view.set_zoom_at(1.0, vp.center(), iw, ih, vp);
            }
        } else {
            tab.view.fit = true;
        }
    }
    let cx1 = zr.x1 + ui.sp(4.0);
    if has_img {
        if ui.icon_button(btn(0.0, cx1), id("bb.rotl"), Icon::RotateLeft, &cx.tip(t("ctx.rotateLeft"), Command::RotateLeft)).clicked {
            cx.cmd(Command::RotateLeft);
        }
        if ui.icon_button(btn(1.0, cx1), id("bb.rotr"), Icon::RotateRight, &cx.tip(t("ctx.rotateRight"), Command::RotateRight)).clicked {
            cx.cmd(Command::RotateRight);
        }
        let crop_on = w.tab().edit.mode == crate::edit::EditMode::Select;
        if ui.icon_button_ex(btn(2.0, cx1), id("bb.crop"), Icon::Crop, &cx.tip(t("ctx.crop"), Command::CropMode), th.text, crop_on).clicked {
            cx.cmd(Command::CropMode);
        }
        let level_on = w.tab().edit.level.is_some();
        let tip = cx.tip(&crate::i18n::command_name(Command::Straighten), Command::Straighten);
        if ui.icon_button_ex(btn(3.0, cx1), id("bb.level"), Icon::Level, &tip, th.text, level_on).clicked {
            cx.cmd(Command::Straighten);
        }
        let adj_on = w.side == crate::window::SidePanel::Adjust;
        if ui.icon_button_ex(btn(4.0, cx1), id("bb.adjust"), Icon::Sliders, &cx.tip(t("tip.edit"), Command::Adjust), th.text, adj_on).clicked {
            cx.cmd(Command::Adjust);
        }
        if w.tab().edit.dirty() {
            if ui.icon_button_ex(btn(5.0, cx1), id("bb.save"), Icon::Save, &cx.tip(t("edit.save"), Command::Save), th.accent, false).clicked {
                cx.cmd(Command::Save);
            }
        }
    }

    // right side
    let rx = r.x1 - pad;
    let rb = |i: f32| Rect::from_xywh(rx - (i + 1.0) * (bs + gap2), cy - bs / 2.0, bs, bs);
    let fs_icon = if w.fullscreen { Icon::ExitFullscreen } else { Icon::Fullscreen };
    if ui.icon_button(rb(0.0), id("bb.fs"), fs_icon, &cx.tip(t("tip.fullscreen"), Command::Fullscreen)).clicked {
        cx.cmd(Command::Fullscreen);
    }
    let info_on = w.side == crate::window::SidePanel::Info;
    if ui.icon_button_ex(rb(1.0), id("bb.info"), Icon::Info, &cx.tip(t("tip.info"), Command::Info), th.text, info_on).clicked {
        cx.cmd(Command::Info);
    }
    if ui.icon_button_ex(rb(2.0), id("bb.reading"), Icon::Book, &cx.tip(t("tip.reading"), Command::Reading), th.text, w.reading).clicked {
        cx.cmd(Command::Reading);
    }
    if ui.icon_button_ex(rb(3.0), id("bb.film"), Icon::Film, &cx.tip(t("tip.filmstrip"), Command::ToggleFilmstrip), th.text, cx.config.filmstrip).clicked {
        cx.cmd(Command::ToggleFilmstrip);
    }
    if ui.icon_button(rb(4.0), id("bb.gallery"), Icon::Grid, &cx.tip(t("tip.gallery"), Command::Gallery)).clicked {
        cx.cmd(Command::Gallery);
    }
    // the last two only where they don't run into the middle
    if rb(6.0).x0 > cx1 + (bs + gap2) * 5.0 {
        if ui.icon_button_ex(rb(5.0), id("bb.compare"), Icon::Compare, &cx.tip(t("compare.title"), Command::Compare), th.text, w.compare.is_some()).clicked {
            cx.cmd(Command::Compare);
        }
        let on = !w.tab().nav.filter.is_none();
        let fr = rb(6.0);
        if ui.icon_button_ex(fr, id("bb.filter"), Icon::Filter, &cx.tip(t("filter.title"), Command::Filter), th.text, on).clicked {
            super::marks::open_filter_menu(w, Some(vec2(fr.x0, fr.y0 - ui.sp(4.0))));
        }
    }
    let _ = (bh, WheelAction::Zoom);
}

use super::{BAR_H, content};

pub fn filmstrip(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    if !w.fullscreen {
        ui.dl.rect(r, th.chrome, 0.0);
    }
    let n = w.tab().nav.entries.len();
    if n == 0 {
        return;
    }
    let pad = ui.sp(6.0);
    let cell_h = r.h() - pad * 2.0;
    let cell_w = (cell_h * 1.35).round();
    let gap = ui.sp(4.0);
    let step = cell_w + gap;
    let total = step * n as f32 - gap;
    // keep current centered (smoothly)
    let cur = w.tab().nav.index;
    if let Some(t) = w.filmstrip_target.take().or(cur.filter(|_| !ui.mouse_over(r))) {
        let target = (t as f32 * step + cell_w / 2.0 - r.w() / 2.0).clamp(0.0, (total - r.w() + pad * 2.0).max(0.0));
        // only auto-scroll when the current item is near or off the edges
        let vis0 = w.filmstrip_scroll;
        let item_x = t as f32 * step;
        if item_x < vis0 + step || item_x + cell_w > vis0 + r.w() - step || ui.mouse_over(r) == false {
            let k = 1.0 - (-14.0 * ui.dt).exp();
            let ns = w.filmstrip_scroll + (target - w.filmstrip_scroll) * k;
            if (ns - target).abs() > 0.5 {
                ui.st.wants_redraw = true;
                w.filmstrip_scroll = ns;
            } else {
                w.filmstrip_scroll = target;
            }
        }
    }
    let resp = ui.interact(r, id("film.bg"));
    if resp.hovered && ui.inp.wheel != crate::geom::Vec2::ZERO {
        let d = if ui.inp.wheel.x.abs() > ui.inp.wheel.y.abs() { ui.inp.wheel.x } else { ui.inp.wheel.y };
        w.filmstrip_scroll -= d * step * if ui.inp.wheel_precise { 1.0 } else { 1.5 };
    }
    w.filmstrip_scroll -= ui.touch_scroll_x(r);
    w.filmstrip_scroll = w.filmstrip_scroll.clamp(0.0, (total - r.w() + pad * 2.0).max(0.0));
    let x0 = if total < r.w() { r.center().x - total / 2.0 } else { r.x0 + pad - w.filmstrip_scroll };
    let first = (((r.x0 - x0) / step).floor().max(0.0)) as usize;
    let last = ((((r.x1 - x0) / step).ceil()) as usize).min(n);
    ui.dl.push_clip(r);
    let mut clicked = None;
    for i in first..last {
        let cr = Rect::from_xywh(x0 + i as f32 * step, r.y0 + pad, cell_w, cell_h);
        let e = &w.tab().nav.entries[i];
        let path = e.path.clone();
        let kind = e.kind;
        let name = e.name.clone();
        let pair = e.pair.clone();
        let cresp = ui.interact(cr, id(("film", i)));
        let is_cur = Some(i) == cur;
        let rad = ui.sp(6.0);
        ui.dl.rect(cr, th.raised.alpha(0.5), rad);
        match cx.thumbs.get(&path, cx.loader) {
            ThumbState::Ready { tex, w: tw, h: th_ } => {
                let s = (cr.w() / *tw as f32).max(cr.h() / *th_ as f32);
                let dw = *tw as f32 * s;
                let dh = *th_ as f32 * s;
                // cover-crop via clip
                ui.dl.push_clip(cr);
                let tex = tex.clone();
                ui.dl.texture(&tex, Rect::from_center(cr.center(), dw, dh), 0.0, 1.0);
                ui.dl.pop_clip();
            }
            ThumbState::Pending => {}
            ThumbState::Failed => {
                let s = ui.sp(20.0);
                ui.icon(Rect::from_center(cr.center(), s, s), kind_icon(Some(kind)), th.text_faint);
            }
        }
        if kind.is_av() {
            let s = ui.sp(14.0);
            let br = Rect::from_xywh(cr.x0 + ui.sp(4.0), cr.y1 - s - ui.sp(6.0), s + ui.sp(6.0), s + ui.sp(2.0));
            ui.dl.rect(br, Color::BLACK.alpha(0.55), ui.sp(3.0));
            ui.icon(Rect::from_center(br.center(), s * 0.8, s * 0.8), kind_icon(Some(kind)), Color::WHITE);
        }
        super::marks::badges(ui, cr, cx.marks.of(&path, pair.as_deref()), pair.is_some(), 9.0);
        if is_cur {
            ui.dl.rect_border(cr.expand(1.0), Color::TRANSPARENT, rad + 1.0, ui.sp(2.0), th.accent);
        } else if cresp.hovered {
            ui.dl.rect_border(cr, Color::WHITE.alpha(0.12), rad, 1.0, th.text.alpha(0.3));
        }
        ui.tooltip(&cresp, &name);
        if cresp.clicked {
            clicked = Some(i);
        }
        if cresp.middle_clicked {
            cx.run(move |app, wid| app.open_paths(wid, vec![path], crate::app::OpenTarget::NewTab));
        }
    }
    ui.dl.pop_clip();
    if let Some(i) = clicked {
        cx.run(move |app, wid| app.navigate_to_index(wid, i));
    }
}

/// "Lumeo 1.2.3 is out" in the corner, until it is answered.
pub fn update_notice(ui: &mut Ui, cx: &mut Cx, area: Rect) {
    use crate::update::Status;
    if !cx.updates.notice {
        return;
    }
    let (rel, text, first, second, progress) = match &cx.updates.status {
        Status::Found(r) => {
            let get = if cx.updates.automatic(r) { "update.install" } else { "update.download" };
            (r, "update.found", t("update.news"), Some(t(get)), None)
        }
        Status::Loading(r, p) => (r, "update.loading", t("update.cancel"), None, Some(*p)),
        Status::Ready(r) => (r, "update.ready", t("update.later"), Some(t("update.restart")), None),
        _ => return,
    };
    let th = ui.th.clone();
    let pad = ui.sp(14.0);
    let text = ui.layout(&t(text).replace("{}", &rel.version), ui.font(13.5).bold());
    let mut width = |s: &str| ui.layout(s, ui.font(13.0)).w + ui.sp(26.0);
    let (w1, w2) = (width(first), second.map_or(0.0, &mut width));
    let skip = matches!(cx.updates.status, Status::Found(_)).then(|| t("update.skip"));
    let ws = skip.map_or(0.0, |s| ui.layout(s, ui.font(13.0)).w + ui.sp(26.0 + 8.0));
    let x = ui.sp(26.0);
    let wdt = (text.w + x + ui.sp(8.0)).max(w1 + ws + w2 + ui.sp(8.0)).max(ui.sp(230.0)) + pad * 2.0;
    let h = ui.sp(92.0);
    if area.w() < wdt + pad * 2.0 || area.h() < h + pad * 2.0 {
        return;
    }
    let r = Rect::from_xywh(area.x1 - wdt - pad, area.y0 + pad, wdt, h).round();
    ui.block(r);
    ui.dl.shadow(r.translate(vec2(0.0, 2.0)), ui.sp(10.0), ui.sp(18.0), th.shadow.alpha(0.6));
    ui.dl.rect_border(r, th.surface, ui.sp(10.0), 1.0, th.border);
    ui.dl.text_layout(&text, vec2(r.x0 + pad, r.y0 + pad), th.text);
    let (bh, y) = (ui.sp(30.0), r.y1 - pad - ui.sp(30.0));
    let b2 = Rect::from_xywh(r.x1 - pad - w2, y, w2, bh);
    let b1 = Rect::from_xywh(if second.is_some() { b2.x0 - ui.sp(8.0) } else { r.x1 - pad } - ws - w1, y, w1, bh);
    let clicked1 = ui.button(b1, id("update.first"), first, false).clicked;
    let clicked2 = second.is_some_and(|s| ui.button(b2, id("update.second"), s, true).clicked);
    if let Some(s) = skip {
        let b = Rect::from_xywh(b1.x1 + ui.sp(8.0), y, ws - ui.sp(8.0), bh);
        let resp = ui.button(b, id("update.skip"), s, false);
        ui.tooltip(&resp, t("update.skipTip"));
        if resp.clicked {
            cx.run(|app, _| app.skip_update());
        }
    }
    if let Some(p) = progress {
        let bar = Rect::new(r.x0 + pad, b1.center().y - ui.sp(2.0), b1.x0 - pad, b1.center().y + ui.sp(2.0));
        ui.dl.rect(bar, th.border, ui.sp(2.0));
        ui.dl.rect(Rect::new(bar.x0, bar.y0, bar.x0 + bar.w() * p, bar.y1), th.accent, ui.sp(2.0));
    }
    match &cx.updates.status {
        Status::Found(_) => {
            let c = Rect::from_xywh(r.x1 - x - ui.sp(8.0), r.y0 + ui.sp(9.0), x, x);
            if ui.icon_button(c, id("update.close"), Icon::Close, t("update.notNow")).clicked {
                cx.run(|app, _| app.close_notice());
            }
            if clicked1 {
                crate::platform::open_url(&rel.page);
            }
            if clicked2 {
                cx.run(|app, wid| app.get_update(wid));
            }
        }
        Status::Loading(..) if clicked1 => cx.run(|app, _| app.cancel_update()),
        Status::Ready(_) => {
            if clicked1 {
                // it is installed when the program ends
                cx.run(|app, _| app.close_notice());
            }
            if clicked2 {
                cx.run(|app, wid| app.restart_asking(wid));
            }
        }
        _ => {}
    }
}

pub fn toasts(ui: &mut Ui, w: &mut Win, area: Rect) {
    if w.toasts.is_empty() {
        return;
    }
    let th = ui.th.clone();
    ui.layer = LAYER_MENU;
    let mut y = area.y1 - ui.sp(16.0);
    let now = Instant::now();
    for tst in w.toasts.iter().rev() {
        let st = ui.font(13.0).width(area.w() * 0.8);
        let l = ui.layout(&tst.text, st);
        let pad = ui.sp(12.0);
        let h = l.h + ui.sp(14.0);
        let wdt = l.w + pad * 2.0 + if tst.error { ui.sp(22.0) } else { 0.0 };
        let left = (tst.until - now).as_secs_f32();
        let a = left.min(0.25) / 0.25;
        let r = Rect::from_xywh(area.center().x - wdt / 2.0, y - h, wdt, h).round();
        ui.dl.shadow(r.translate(vec2(0.0, 2.0)), ui.sp(8.0), ui.sp(14.0), th.shadow.alpha(0.6 * a));
        ui.dl.rect_border(r, th.surface.alpha(0.97 * a), ui.sp(8.0), 1.0, if tst.error { th.danger.alpha(a) } else { th.border.alpha(a) });
        let mut tx = r.x0 + pad;
        if tst.error {
            let s = ui.sp(14.0);
            ui.icon(Rect::from_xywh(tx, r.center().y - s / 2.0, s, s), Icon::Warning, th.danger.alpha(a));
            tx += ui.sp(22.0);
        }
        ui.dl.text_layout(&l, vec2(tx, r.y0 + (h - l.h) / 2.0), th.text.alpha(a));
        y -= h + ui.sp(8.0);
        if left < 0.3 {
            ui.st.wants_redraw = true;
        }
    }
}

pub fn menu(ui: &mut Ui, cx: &mut Cx, w: &mut Win) {
    let Some(m) = &mut w.menu else { return };
    ui.st.tooltip = None;
    let th = ui.th.clone();
    ui.layer = LAYER_MENU;
    let row_h = ui.sp(30.0);
    let sep_h = ui.sp(9.0);
    let pad = ui.sp(5.0);
    // measure
    let mut width = ui.sp(180.0);
    let st = ui.font(13.0);
    let sst = ui.font(12.0);
    for it in &m.items {
        if let MenuItem::Item { label, shortcut, .. } = it {
            let lw = ui.layout(label, st).w;
            let sw = if shortcut.is_empty() { 0.0 } else { ui.layout(shortcut, sst).w + ui.sp(28.0) };
            width = width.max(lw + sw + ui.sp(64.0));
        }
    }
    let height: f32 = m
        .items
        .iter()
        .map(|i| match i {
            MenuItem::Separator => sep_h,
            MenuItem::Header(_) => ui.sp(26.0),
            _ => row_h,
        })
        .sum::<f32>()
        + pad * 2.0;
    let s = ui.screen();
    let content_h = height;
    let height = content_h.min(s.h() - 8.0);
    let mut x = m.pos.x;
    let mut y = m.pos.y;
    if x + width > s.x1 - 4.0 {
        x = (s.x1 - width - 4.0).max(4.0);
    }
    if y + height > s.y1 - 4.0 {
        y = (m.pos.y - height).max(4.0);
    }
    let r = Rect::from_xywh(x, y, width, height).round();
    ui.block(r);
    let age = m.opened.elapsed().as_secs_f32();
    let a = (age / 0.08).min(1.0);
    if a < 1.0 {
        ui.st.wants_redraw = true;
    }
    ui.dl.shadow(r.translate(vec2(0.0, ui.sp(4.0))), ui.sp(10.0), ui.sp(20.0), th.shadow.alpha(a));
    ui.dl.rect_border(r, th.surface.alpha(a), ui.sp(8.0), 1.0, th.border);
    let over = content_h - height;
    if over > 0.5 {
        if r.contains(ui.inp.mouse) {
            m.scroll -= ui.inp.wheel.y * row_h * 2.0;
        }
        m.scroll -= ui.touch_scroll(r);
    }
    m.scroll = m.scroll.clamp(0.0, over.max(0.0));
    ui.dl.push_clip(r.shrink2(0.0, 1.0));
    let mut yy = r.y0 + pad - m.scroll;
    let mut chosen: Option<usize> = None;
    for (i, it) in m.items.iter().enumerate() {
        match it {
            MenuItem::Separator => {
                ui.dl.rect(Rect::new(r.x0 + pad * 2.0, yy + sep_h / 2.0, r.x1 - pad * 2.0, yy + sep_h / 2.0 + 1.0), th.border, 0.0);
                yy += sep_h;
            }
            MenuItem::Header(h) => {
                let hr = Rect::new(r.x0 + ui.sp(14.0), yy, r.x1, yy + ui.sp(26.0));
                ui.text_in(hr, h, ui.font(11.5).bold(), th.text_faint, Align::Start);
                yy += ui.sp(26.0);
            }
            MenuItem::Item { label, shortcut, icon, enabled, checked, .. } => {
                let ir = Rect::new(r.x0 + pad, yy, r.x1 - pad, yy + row_h);
                let resp = ui.interact(ir.intersect(&r), id(("menuitem", i)));
                if resp.hovered && *enabled {
                    ui.dl.rect(ir, th.hover, ui.sp(5.0));
                }
                let col = if *enabled { th.text } else { th.text_faint };
                let ics = ui.sp(15.0);
                let icr = Rect::from_xywh(ir.x0 + ui.sp(8.0), ir.center().y - ics / 2.0, ics, ics);
                if let Some(c) = checked {
                    if *c {
                        ui.icon(icr, Icon::Check, th.accent);
                    }
                } else if let Some(ic) = icon {
                    ui.icon(icr, *ic, th.text_dim);
                }
                let lr = Rect::new(icr.x1 + ui.sp(10.0), ir.y0, ir.x1 - ui.sp(10.0), ir.y1);
                ui.text_in(lr, label, st, col, Align::Start);
                if !shortcut.is_empty() {
                    ui.text_in(lr, shortcut, sst, th.text_faint, Align::End);
                }
                if resp.clicked && *enabled {
                    chosen = Some(i);
                }
                yy += row_h;
            }
        }
    }
    ui.dl.pop_clip();
    if over > 0.5 {
        let bar = ui.vscrollbar(r.shrink2(0.0, pad), id("menu.sb"), m.scroll, content_h);
        m.scroll = bar;
    }
    let close = super::clicked_outside(ui, r) && age > 0.05;
    if let Some(i) = chosen {
        let mut m = w.menu.take().unwrap();
        if let MenuItem::Item { action: Some(a), .. } = m.items.swap_remove(i) {
            cx.actions.push(a);
        }
    } else if close {
        w.menu = None;
    }
}
