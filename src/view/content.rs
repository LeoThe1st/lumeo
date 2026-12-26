//! The content area: images (zoom, pan, selection), reading mode, video and
//! audio with their controls, and the welcome screen.

use super::Cx;
use super::chrome::{kind_icon, spinner};
use crate::app::{App, OpenTarget};
use crate::commands::Command;
use crate::config::{ReadingLayout, WheelAction};
use crate::edit::{EditMode, EditOp};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::gfx::GpuImage;
use crate::i18n::{command_name, t, tf};
use crate::media::MediaKind;
use crate::media::decode::Stage;
use crate::media::loader::PRIO_PREFETCH;
use crate::media::tracks::{TrackKind, chapter_at, chapter_now};
use crate::tab::{Content, ViewState};
use crate::ui::{Align, Btn, Icon, Ui, id};
use crate::window::{Action, Menu, MenuItem, Win};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::window::{CursorIcon, WindowId};

pub fn content(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    if w.compare.is_some() {
        super::compare::compare_view(ui, cx, w, r);
        if w.compare.is_some() {
            return;
        }
    }
    let th = ui.th.clone();
    if w.reading && w.tab().image().is_some() && w.tab().nav.entries.len() > 0 {
        reading(ui, cx, w, r);
        return;
    }
    let loading_for = w.tab().load_started.elapsed();
    let view = w.tab().view;
    match &w.tab().content {
        Content::Empty => welcome(ui, cx, w, r),
        Content::Loading => {
            if loading_for > Duration::from_millis(120) {
                spinner(ui, r.center(), ui.sp(18.0), th.accent);
            } else {
                ui.st.wants_redraw = true;
            }
            background_interact(ui, cx, w, r);
        }
        Content::Error(e) => {
            let e = e.clone();
            let s = ui.sp(40.0);
            let c = r.center();
            ui.icon(Rect::from_center(vec2(c.x, c.y - s), s, s), Icon::Warning, th.text_faint);
            let st = ui.font(14.0).wrap(r.w().min(ui.sp(560.0)));
            let l = ui.layout(&e, st);
            ui.dl.text_layout(&l, vec2(c.x - l.w / 2.0, c.y), th.text_dim);
            if let Some(p) = w.tab().path.clone() {
                let st2 = ui.font(12.0).width(r.w() - ui.sp(40.0));
                let l2 = ui.layout(&p.to_string_lossy(), st2);
                ui.dl.text_layout(&l2, vec2(c.x - l2.w / 2.0, c.y + l.h + ui.sp(10.0)), th.text_faint);
            }
            background_interact(ui, cx, w, r);
        }
        Content::Image(_) => {
            image_view(ui, cx, w, r);
            let tab = w.tab_mut();
            if let Some((iw, ih)) = tab.display_size().filter(|_| !tab.loupe_due) {
                tab.track_loupe(iw, ih, r);
            }
        }
        Content::Media(_) => media_view(ui, cx, w, r),
    }
    if w.tab().view != view {
        // input is handled after drawing: show the new zoom
        ui.st.wants_redraw = true;
    }
}

/// Interaction on content that shows no media: wheel navigation and the context menu.
fn background_interact(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let resp = ui.interact(r, id("content.bg"));
    if resp.hovered && ui.inp.wheel.y.abs() > 0.0 && !ui.inp.ctrl() {
        cx.cmd(if ui.inp.wheel.y > 0.0 { Command::Prev } else { Command::Next });
    }
    if let (_, Some(forward)) = ui.touch_swipe(r) {
        cx.cmd(if forward { Command::Next } else { Command::Prev });
    }
    if resp.right_clicked {
        open_context_menu(ui, cx, w);
    }
    side_buttons(ui, cx, w, r);
}

fn welcome(ui: &mut Ui, cx: &mut Cx, _w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    let c = r.center();
    let recent: Vec<_> = cx.config.recent.iter().take(6).map(|e| e.path.clone()).collect();
    let list_h = if recent.is_empty() { 0.0 } else { ui.sp(34.0) + recent.len() as f32 * ui.sp(30.0) };
    let block_h = ui.sp(190.0) + list_h;
    let mut y = c.y - block_h / 2.0;
    let logo = ui.sp(52.0);
    let lr = Rect::from_center(vec2(c.x, y + logo / 2.0), logo, logo);
    ui.dl.rect(lr, th.accent.alpha(0.16), ui.sp(14.0));
    ui.icon(lr.shrink(ui.sp(12.0)), Icon::Image, th.accent);
    y += logo + ui.sp(18.0);
    let st = ui.font(20.0).bold();
    let l = ui.layout(t("welcome.title"), st);
    ui.dl.text_layout(&l, vec2(c.x - l.w / 2.0, y), th.text);
    y += l.h + ui.sp(6.0);
    let st = ui.font(13.0);
    let l = ui.layout(t("welcome.hint"), st);
    ui.dl.text_layout(&l, vec2(c.x - l.w / 2.0, y), th.text_dim);
    y += l.h + ui.sp(22.0);
    let bw = ui.sp(132.0);
    let bh = ui.sp(34.0);
    let gap = ui.sp(10.0);
    let x0 = c.x - (bw * 3.0 + gap * 2.0) / 2.0;
    if ui.button(Rect::from_xywh(x0, y, bw, bh), id("wel.open"), t("welcome.open"), true).clicked {
        cx.cmd(Command::OpenFile);
    }
    if ui.button(Rect::from_xywh(x0 + bw + gap, y, bw, bh), id("wel.folder"), t("welcome.folder"), false).clicked {
        cx.cmd(Command::OpenFolder);
    }
    if ui.button(Rect::from_xywh(x0 + (bw + gap) * 2.0, y, bw, bh), id("wel.gallery"), t("welcome.gallery"), false).clicked {
        cx.cmd(Command::Gallery);
    }
    y += bh + ui.sp(28.0);
    if !recent.is_empty() {
        let lw = ui.sp(420.0).min(r.w() - ui.sp(40.0));
        let lx = c.x - lw / 2.0;
        ui.text_in(Rect::from_xywh(lx, y, lw, ui.sp(24.0)), t("welcome.recent"), ui.font(12.0).bold(), th.text_faint, Align::Start);
        y += ui.sp(30.0);
        for (i, p) in recent.into_iter().enumerate() {
            let rr = Rect::from_xywh(lx - ui.sp(8.0), y, lw + ui.sp(16.0), ui.sp(28.0));
            let resp = ui.interact(rr, id(("wel.recent", i)));
            if resp.hovered {
                ui.dl.rect(rr, th.hover, ui.sp(6.0));
            }
            let s = ui.sp(14.0);
            ui.icon(Rect::from_xywh(lx, rr.center().y - s / 2.0, s, s), kind_icon(crate::media::kind_of(&p)), th.text_dim);
            let name = crate::media::folder::file_name(&p);
            let dir = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
            let tr = Rect::new(lx + ui.sp(24.0), rr.y0, rr.x1 - ui.sp(8.0), rr.y1);
            let l = ui.text_in(tr, &name, ui.font(13.0).width(tr.w() * 0.55), th.text, Align::Start);
            let dr = Rect::new(tr.x0 + l.w + ui.sp(10.0), tr.y0, tr.x1, tr.y1);
            if dr.w() > 20.0 {
                ui.text_in(dr, &dir, ui.font(12.0), th.text_faint, Align::Start);
            }
            if resp.clicked {
                let ctrl = ui.inp.ctrl();
                cx.run(move |app, wid| app.open_paths(wid, vec![p], if ctrl { OpenTarget::NewTab } else { OpenTarget::Replace }));
            }
            y += ui.sp(30.0);
        }
    }
    let resp = ui.interact(r, id("content.bg"));
    if resp.right_clicked {
        cx.run(|app, wid| {
            let pos = app.windows[&wid].input.mouse;
            let items = vec![
                MenuItem::cmd(t("menu.open"), app.keymap.first_key(Command::OpenFile), Some(Icon::Image), Command::OpenFile),
                MenuItem::cmd(t("ctx.paste"), app.keymap.first_key(Command::Paste), Some(Icon::Copy), Command::Paste),
            ];
            app.windows.get_mut(&wid).unwrap().menu = Some(Menu { pos, items, opened: Instant::now(), scroll: 0.0 });
        });
    }
}

/// Large prev/next click zones at the content edges (shown on hover).
fn side_buttons(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    if w.tab().nav.entries.len() < 2 || r.w() < ui.sp(300.0) {
        return;
    }
    let th = ui.th.clone();
    let bw = ui.sp(44.0);
    let bh = ui.sp(64.0);
    for (i, dir) in [(-1i32), 1].iter().enumerate() {
        let x = if *dir < 0 { r.x0 + ui.sp(10.0) } else { r.x1 - bw - ui.sp(10.0) };
        let br = Rect::from_xywh(x, r.center().y - bh / 2.0, bw, bh);
        let zone = Rect::new(if *dir < 0 { r.x0 } else { r.x1 - bw * 2.5 }, r.y0, if *dir < 0 { r.x0 + bw * 2.5 } else { r.x1 }, r.y1);
        let near = ui.mouse_over(zone) && ui.st.active.is_none();
        let a = ui.animate(id(("side.a", i)), if near { 1.0 } else { 0.0 }, 14.0);
        if a <= 0.01 {
            continue;
        }
        let resp = ui.interact(br, id(("side", i)));
        let bg = if resp.hovered { Color::BLACK.alpha(0.6 * a) } else { Color::BLACK.alpha(0.38 * a) };
        ui.dl.rect(br, bg, ui.sp(10.0));
        let s = ui.sp(18.0);
        ui.icon(Rect::from_center(br.center(), s, s), if *dir < 0 { Icon::ChevronLeft } else { Icon::ChevronRight }, Color::WHITE.alpha(a));
        if resp.clicked {
            cx.cmd(if *dir < 0 { Command::Prev } else { Command::Next });
        }
        let _ = th.text;
    }
}

pub fn open_context_menu(ui: &Ui, cx: &mut Cx, w: &mut Win) {
    let k = |c| cx.key(c);
    let tab = w.tab();
    let mut items = Vec::new();
    let has_path = tab.path.is_some();
    if tab.image().is_some() {
        if tab.edit.selection.is_some() {
            items.push(MenuItem::cmd(t("ctx.crop"), k(Command::Crop), Some(Icon::Crop), Command::Crop));
            items.push(MenuItem::cmd(t("ctx.copySelection"), k(Command::CopyImage), Some(Icon::Copy), Command::CopyImage));
            items.push(MenuItem::Separator);
        } else {
            items.push(MenuItem::cmd(t("ctx.copy"), k(Command::CopyImage), Some(Icon::Copy), Command::CopyImage));
        }
        items.push(MenuItem::cmd(t("ctx.rotateLeft"), k(Command::RotateLeft), Some(Icon::RotateLeft), Command::RotateLeft));
        items.push(MenuItem::cmd(t("ctx.rotateRight"), k(Command::RotateRight), Some(Icon::RotateRight), Command::RotateRight));
        items.push(MenuItem::cmd(crate::i18n::command_name(Command::Straighten), k(Command::Straighten), Some(Icon::Level), Command::Straighten));
        items.push(MenuItem::cmd(crate::i18n::command_name(Command::FlipH), k(Command::FlipH), Some(Icon::FlipH), Command::FlipH));
        items.push(MenuItem::cmd(crate::i18n::command_name(Command::FlipV), k(Command::FlipV), Some(Icon::FlipV), Command::FlipV));
        items.push(MenuItem::cmd(t("edit.resize"), k(Command::Resize), Some(Icon::Resize), Command::Resize));
        items.push(MenuItem::cmd(t("edit.adjust"), k(Command::Adjust), Some(Icon::Sliders), Command::Adjust));
        let mut carry = |c| items.push(MenuItem::cmd(crate::i18n::command_name(c), k(c), None, c));
        let (a, curve) = tab.edit.committed_adjust();
        let changed = !a.is_identity() || !crate::edit::curve_is_identity(&curve);
        if changed {
            carry(Command::CopyAdjust);
        }
        if cx.can_paste {
            carry(Command::PasteAdjust);
        }
        if tab.edit.dirty() {
            items.push(MenuItem::cmd(t("edit.save"), k(Command::Save), Some(Icon::Save), Command::Save));
        }
        items.push(MenuItem::cmd(t("edit.saveAs"), k(Command::SaveAs), None, Command::SaveAs));
        items.push(MenuItem::Separator);
        if tab.nav.entries.iter().filter(|e| e.kind.is_image()).count() > 1 {
            items.push(MenuItem::cmd(crate::i18n::command_name(Command::Compare), k(Command::Compare), Some(Icon::Compare), Command::Compare));
        }
        if let Some(p) = tab.nav.current().and_then(|e| e.pair.as_ref()) {
            let raw = crate::media::kind_of(p) == Some(MediaKind::Raw);
            let label = if raw { t("ctx.showRaw") } else { t("ctx.showJpeg") };
            items.push(MenuItem::cmd(label, k(Command::SwitchPair), Some(Icon::Raw), Command::SwitchPair));
        }
        items.push(MenuItem::Separator);
    } else if tab.is_av() {
        if tab.media().is_some_and(|m| m.kind == MediaKind::Video) {
            items.push(MenuItem::cmd(t("ctx.saveFrame"), k(Command::SaveFrame), Some(Icon::Camera), Command::SaveFrame));
        }
        if tab.av.sel.is_some() {
            items.push(MenuItem::cmd(t("edit.trim"), k(Command::Crop), Some(Icon::Scissors), Command::Crop));
        }
        items.push(MenuItem::cmd(t("ctx.export"), k(Command::Export), Some(Icon::Save), Command::Export));
        let st = tab.media().map(|m| (m.kind, m.player.snapshot()));
        let pos = ui.inp.mouse;
        if st.as_ref().is_some_and(|(kind, _)| *kind == MediaKind::Video) {
            items.push(MenuItem::act(t("tracks.menu"), Some(Icon::Subtitles), Action::run(move |app, wid| open_tracks_menu(app, wid, pos))));
        }
        if st.is_some_and(|(_, st)| !st.chapters.is_empty()) {
            items.push(MenuItem::act(t("chapters.menu"), Some(Icon::Chapters), Action::run(move |app, wid| open_chapters_menu(app, wid, pos))));
        }
        items.push(MenuItem::Separator);
    }
    if has_path {
        items.push(MenuItem::cmd(t("ctx.copyFile"), String::new(), Some(Icon::Copy), Command::OpenExternal));
        // replace with proper copy-file action
        if let Some(MenuItem::Item { action, .. }) = items.last_mut() {
            let p = tab.path.clone().unwrap();
            *action = Some(Action::run(move |app, wid| match crate::platform::copy_files(&[p]) {
                Ok(()) => app.toast(wid, t("toast.copied"), false),
                Err(e) => app.toast(wid, e, true),
            }));
        }
        items.push(MenuItem::cmd(t("ctx.copyPath"), k(Command::CopyPath), None, Command::CopyPath));
        items.push(MenuItem::cmd(t("ctx.reveal"), k(Command::Reveal), Some(Icon::Folder), Command::Reveal));
        items.push(MenuItem::cmd(t("ctx.openExternal"), String::new(), Some(Icon::External), Command::OpenExternal));
        if tab.image().is_some() {
            items.push(MenuItem::cmd(t("ctx.wallpaper"), String::new(), None, Command::SetWallpaper));
        }
        items.push(MenuItem::cmd(t("ctx.properties"), k(Command::Properties), Some(Icon::Info), Command::Properties));
        items.push(MenuItem::Separator);
        super::files::file_items(&mut items, tab.image().is_some(), &k);
        items.push(MenuItem::cmd(t("ctx.delete"), k(Command::Delete), Some(Icon::Trash), Command::Delete));
    }
    items.push(MenuItem::cmd(t("ctx.paste"), k(Command::Paste), None, Command::Paste));
    w.menu = Some(Menu { pos: ui.inp.mouse, items, opened: Instant::now(), scroll: 0.0 });
}

// ------------------------------------------------------------------ images

fn image_view(ui: &mut Ui, cx: &mut Cx, w: &mut Win, vp: Rect) {
    let th = ui.th.clone();
    let clipping = w.clipping;
    let tab = w.tab_mut();
    if tab.edit.hold {
        // the photo as it was shot must not flash up before its crop
        if tab.load_started.elapsed() > Duration::from_millis(120) {
            spinner(ui, vp.center(), ui.sp(18.0), th.accent);
        } else {
            ui.st.wants_redraw = true;
        }
        background_interact(ui, cx, w, vp);
        return;
    }
    let Some((iw, ih)) = tab.display_size() else { return };
    tab.follow_loupe(iw, ih);
    tab.view.clamp(iw, ih, vp);
    let zoom = tab.view.effective(iw, ih, vp);
    // leafing through with a finger pulls the photo along
    let swipe = tab.edit.mode != EditMode::Select && tab.edit.level.is_none() && tab.edit.selection.is_none() && !tab.view.can_pan(iw, ih, vp);
    let (pulled, turn) = if swipe { ui.touch_swipe(vp) } else { (0.0, None) };
    if let Some(forward) = turn {
        cx.cmd(if forward { Command::Next } else { Command::Prev });
    }
    let ir = tab.view.image_rect(iw, ih, vp).translate(vec2(pulled, 0.0));
    let img = tab.image().unwrap();
    let has_alpha = img.display.info.has_alpha;
    let preview = img.source.preview;
    let (adj, curve) = tab.edit.adjust();
    let adjust = if adj.is_identity() { None } else { Some(adj) };
    let curve_lut = if crate::edit::curve_is_identity(&curve) { None } else { Some(Arc::new(crate::edit::curve_lut(&curve))) };
    let nearest = zoom > 1.5 && !cx.config.smooth_pixels;
    let free_rot = tab.edit.free_rotate_drag;
    let busy = tab.edit.busy;
    let mode = tab.edit.mode;
    let animated = img.display.frames.len() > 1;

    // checkerboard behind transparent images
    if has_alpha {
        ui.dl.checker(ir.intersect(&vp), ui.sp(8.0), th.checker1, th.checker2, 0.0);
    }
    // straightening: shown the way it will be, also while that is worked out
    let level = match tab.edit.level {
        Some(deg) if !busy => Some(deg),
        None if busy && tab.edit.level_done != 0.0 => Some(tab.edit.level_done),
        _ => None,
    };
    let leveling = tab.edit.level.is_some();
    if let Some(g) = &img.gpu {
        ui.dl.push_clip(if level.is_some() { ir.intersect(&vp) } else { vp });
        let (origin, ax, ay) = match free_rot {
            None if level.is_some() => super::level::turned(ir, level.unwrap()),
            Some(deg) => {
                let a = deg.to_radians();
                let (s, c) = a.sin_cos();
                let ax = vec2(c, s) * ir.w();
                let ay = vec2(-s, c) * ir.h();
                let ctr = ir.center();
                (ctr - ax * 0.5 - ay * 0.5, ax, ay)
            }
            None => (ir.min(), vec2(ir.w(), 0.0), vec2(0.0, ir.h())),
        };
        ui.dl.clipping = clipping;
        ui.dl.gpu_image(g, origin, ax, ay, None, nearest, !has_alpha, adjust, curve_lut, 1.0);
        ui.dl.clipping = false;
        ui.dl.pop_clip();
    }
    if busy || (preview && w.tab().kind == Some(MediaKind::Raw)) {
        // small badge: working / developing RAW
        let txt = if busy { t("loading") } else { t("developing") };
        let st = ui.font(12.0);
        let l = ui.layout(txt, st);
        let br = Rect::from_xywh(vp.x0 + ui.sp(12.0), vp.y0 + ui.sp(12.0), l.w + ui.sp(36.0), l.h + ui.sp(12.0));
        ui.dl.rect(br, Color::BLACK.alpha(0.55), ui.sp(6.0));
        spinner(ui, vec2(br.x0 + ui.sp(14.0), br.center().y), ui.sp(6.0), Color::WHITE);
        ui.dl.text_layout(&l, vec2(br.x0 + ui.sp(26.0), br.y0 + ui.sp(6.0)), Color::WHITE);
    }

    // ---- interaction
    let resp = ui.interact(vp, id("content.image"));
    let m = ui.inp.mouse;
    let shift = ui.inp.shift();
    let alt = ui.inp.alt();
    let ctrl = ui.inp.ctrl();
    let tab = w.tab_mut();
    // wheel
    if resp.hovered && ui.inp.wheel.y != 0.0 {
        let zoom_mode = (cx.config.wheel == WheelAction::Zoom) != ctrl;
        if zoom_mode {
            let f = if ui.inp.wheel_precise { 1.0018f32.powf(ui.inp.wheel.y * 50.0) } else { 1.15f32.powf(ui.inp.wheel.y) };
            tab.view.zoom_by(f, m, iw, ih, vp);
        } else if !shift {
            cx.cmd(if ui.inp.wheel.y > 0.0 { Command::Prev } else { Command::Next });
        }
    }
    if resp.hovered && ui.inp.wheel.x != 0.0 && tab.view.can_pan(iw, ih, vp) {
        tab.view.pan(vec2(ui.inp.wheel.x * ui.sp(40.0), 0.0), iw, ih, vp);
    }
    if let Some(p) = ui.touch_pinch(vp) {
        tab.view.pan(p.pan, iw, ih, vp);
        tab.view.zoom_by(p.factor, p.center, iw, ih, vp);
    }
    if leveling {
        super::level::tool(ui, cx, w, vp, ir, &resp);
        return;
    }
    let img_pt = tab.view.screen_to_image(m, iw, ih, vp);
    // press: decide the gesture
    if resp.pressed {
        if resp.double_clicked && mode != EditMode::Select {
            if tab.view.fit && zoom < 1.0 {
                tab.view.set_zoom_at(1.0, m, iw, ih, vp);
            } else {
                tab.view.fit = true;
            }
        } else if alt {
            tab.edit.free_rotate_drag = Some(0.0);
        } else if let Some(sel) = tab.edit.selection.filter(|_| mode == EditMode::Select || shift || tab.edit.selection.is_some()) {
            let handle = sel_handle(sel, img_pt, ui.sp(10.0) / zoom);
            if handle.is_some() || (sel.contains(img_pt) && (mode == EditMode::Select || shift)) {
                w.selecting = Some(vec2(handle.unwrap_or(8) as f32, 0.0));
            } else if mode == EditMode::Select || shift {
                tab.edit.selection = None;
                w.selecting = Some(vec2(-1.0, 0.0));
                ui.st.press_pos = m;
            } else {
                tab.edit.selection = None;
                w.selecting = None;
            }
        } else if mode == EditMode::Select || shift {
            tab.edit.selection = None;
            w.selecting = Some(vec2(-1.0, 0.0));
            ui.st.press_pos = m;
        } else {
            w.selecting = None;
        }
    }
    let mut selecting = w.selecting;
    let tab = w.tab_mut();
    if resp.dragging && !resp.pressed {
        let d = resp.drag_delta;
        if let Some(a) = tab.edit.free_rotate_drag.as_mut() {
            *a += d.x * 0.15;
            if shift {
                // snap to 15°
            }
            ui.st.cursor = CursorIcon::Grabbing;
        } else if let Some(s) = selecting {
            let p0 = tab.view.screen_to_image(ui.st.press_pos, iw, ih, vp);
            let clampv = |p: Vec2| vec2(p.x.clamp(0.0, iw), p.y.clamp(0.0, ih));
            let h = s.x as i32;
            if h < 0 {
                let a = clampv(p0);
                let b = clampv(img_pt);
                tab.edit.selection = Some(Rect::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)));
            } else if let Some(mut sel) = tab.edit.selection {
                let dz = d / zoom;
                match h {
                    0 => {
                        sel.x0 += dz.x;
                        sel.y0 += dz.y;
                    }
                    1 => {
                        sel.x1 += dz.x;
                        sel.y0 += dz.y;
                    }
                    2 => {
                        sel.x1 += dz.x;
                        sel.y1 += dz.y;
                    }
                    3 => {
                        sel.x0 += dz.x;
                        sel.y1 += dz.y;
                    }
                    _ => {
                        let mut dx = dz.x;
                        let mut dy = dz.y;
                        dx = dx.clamp(-sel.x0, iw - sel.x1);
                        dy = dy.clamp(-sel.y0, ih - sel.y1);
                        sel = sel.translate(vec2(dx, dy));
                    }
                }
                let n = Rect::new(sel.x0.min(sel.x1), sel.y0.min(sel.y1), sel.x0.max(sel.x1), sel.y0.max(sel.y1));
                tab.edit.selection = Some(Rect::new(n.x0.max(0.0), n.y0.max(0.0), n.x1.min(iw), n.y1.min(ih)));
                if h < 4 {
                    // keep handle identity when crossing over
                    if (sel.x0 > sel.x1) != (sel.y0 > sel.y1) || sel.x0 > sel.x1 {
                        let nh = match (sel.x0 > sel.x1, sel.y0 > sel.y1) {
                            (true, false) => [1, 0, 3, 2][h as usize],
                            (false, true) => [3, 2, 1, 0][h as usize],
                            (true, true) => [2, 3, 0, 1][h as usize],
                            _ => h as usize,
                        };
                        selecting = Some(vec2(nh as f32, 0.0));
                    }
                }
            }
        } else if tab.view.can_pan(iw, ih, vp) {
            tab.view.pan(d, iw, ih, vp);
            ui.st.cursor = CursorIcon::Grabbing;
        }
    }
    w.selecting = selecting;
    let tab = w.tab_mut();
    if resp.released {
        if let Some(a) = tab.edit.free_rotate_drag.take() {
            let a = (a * 10.0).round() / 10.0;
            if a.abs() >= 0.1 {
                cx.run(move |app, wid| app.edit_push(wid, EditOp::FreeRotate(a)));
            }
        }
        if let Some(sel) = tab.edit.selection {
            if sel.w() < 2.0 || sel.h() < 2.0 {
                tab.edit.selection = None;
            }
        }
        w.selecting = None;
    }
    let tab = w.tab_mut();
    if resp.hovered && !resp.dragging {
        if mode == EditMode::Select || shift {
            ui.st.cursor = CursorIcon::Crosshair;
        } else if alt {
            ui.st.cursor = CursorIcon::Grab;
        } else if tab.view.can_pan(iw, ih, vp) {
            ui.st.cursor = CursorIcon::Grab;
        }
        if let Some(sel) = tab.edit.selection {
            match sel_handle(sel, img_pt, ui.sp(10.0) / zoom) {
                Some(0) | Some(2) => ui.st.cursor = CursorIcon::NwseResize,
                Some(1) | Some(3) => ui.st.cursor = CursorIcon::NeswResize,
                _ if sel.contains(img_pt) && (mode == EditMode::Select || shift) => ui.st.cursor = CursorIcon::Move,
                _ => {}
            }
        }
    }
    if resp.right_clicked {
        open_context_menu(ui, cx, w);
    }

    // selection overlay
    let tab = w.tab();
    if let Some(sel) = tab.edit.selection {
        let to_screen = |p: Vec2| vec2(ir.x0 + p.x * zoom, ir.y0 + p.y * zoom);
        let a = to_screen(sel.min());
        let b = to_screen(vec2(sel.x1, sel.y1));
        let sr = Rect::new(a.x, a.y, b.x, b.y);
        let dim = Color::BLACK.alpha(0.5);
        let clip = ir.intersect(&vp);
        ui.dl.rect(Rect::new(clip.x0, clip.y0, clip.x1, sr.y0.max(clip.y0)), dim, 0.0);
        ui.dl.rect(Rect::new(clip.x0, sr.y1.min(clip.y1), clip.x1, clip.y1), dim, 0.0);
        ui.dl.rect(Rect::new(clip.x0, sr.y0.max(clip.y0), sr.x0.max(clip.x0), sr.y1.min(clip.y1)), dim, 0.0);
        ui.dl.rect(Rect::new(sr.x1.min(clip.x1), sr.y0.max(clip.y0), clip.x1, sr.y1.min(clip.y1)), dim, 0.0);
        ui.dl.rect_border(sr, Color::TRANSPARENT, 0.0, ui.sp(1.5), Color::WHITE);
        // rule of thirds
        for i in 1..3 {
            let fx = sr.x0 + sr.w() * i as f32 / 3.0;
            let fy = sr.y0 + sr.h() * i as f32 / 3.0;
            ui.dl.line(vec2(fx, sr.y0), vec2(fx, sr.y1), 1.0, Color::WHITE.alpha(0.3));
            ui.dl.line(vec2(sr.x0, fy), vec2(sr.x1, fy), 1.0, Color::WHITE.alpha(0.3));
        }
        let hs = ui.sp(9.0);
        for c in [sr.min(), vec2(sr.x1, sr.y0), vec2(sr.x1, sr.y1), vec2(sr.x0, sr.y1)] {
            let hr = Rect::from_center(c, hs, hs);
            ui.dl.rect_border(hr, Color::WHITE, ui.sp(2.0), 1.0, Color::BLACK.alpha(0.4));
        }
        let label = format!("{} × {}", sel.w().round() as u32, sel.h().round() as u32);
        let st = ui.font(12.0);
        let l = ui.layout(&label, st);
        let lr = Rect::from_xywh(sr.x0, (sr.y0 - l.h - ui.sp(10.0)).max(vp.y0 + 2.0), l.w + ui.sp(12.0), l.h + ui.sp(6.0));
        ui.dl.rect(lr, Color::BLACK.alpha(0.65), ui.sp(4.0));
        ui.dl.text_layout(&l, vec2(lr.x0 + ui.sp(6.0), lr.y0 + ui.sp(3.0)), Color::WHITE);
        // crop button
        let bw = ui.layout(t("ctx.crop"), ui.font(13.0)).w + ui.sp(28.0);
        let bh = ui.sp(30.0);
        let br = Rect::from_xywh((sr.x1 - bw).max(vp.x0 + 4.0), (sr.y1 + ui.sp(8.0)).min(vp.y1 - bh - 4.0), bw, bh);
        if ui.button(br, id("sel.crop"), t("ctx.crop"), true).clicked {
            cx.cmd(Command::Crop);
        }
    }
    if mode == EditMode::Select && w.tab().edit.selection.is_some() && ui.inp.keys.iter().any(|k| k.named == Some(winit::keyboard::NamedKey::Enter)) {
        cx.cmd(Command::Crop);
    }
    if let Some(a) = free_rot {
        let label = format!("{a:.1}°");
        let st = ui.font(14.0).bold();
        let l = ui.layout(&label, st);
        let lr = Rect::from_center(vp.center(), l.w + ui.sp(20.0), l.h + ui.sp(12.0));
        ui.dl.rect(lr, Color::BLACK.alpha(0.6), ui.sp(6.0));
        ui.dl.text_layout(&l, vec2(lr.x0 + ui.sp(10.0), lr.y0 + ui.sp(6.0)), Color::WHITE);
    }
    if mode == EditMode::Select && w.tab().edit.selection.is_none() {
        let st = ui.font(12.5);
        let l = ui.layout(t("edit.cropHint"), st);
        let lr = Rect::from_xywh(vp.center().x - l.w / 2.0 - ui.sp(10.0), vp.y0 + ui.sp(12.0), l.w + ui.sp(20.0), l.h + ui.sp(10.0));
        ui.dl.rect(lr, Color::BLACK.alpha(0.6), ui.sp(6.0));
        ui.dl.text_layout(&l, vec2(lr.x0 + ui.sp(10.0), lr.y0 + ui.sp(5.0)), Color::WHITE);
    }
    if animated {
        ui.st.wants_redraw |= false;
    }
    super::marks::flash(ui, w, vp);
    side_buttons(ui, cx, w, vp);
}

/// Which corner handle (0..4, clockwise from top-left) is under `p`.
fn sel_handle(sel: Rect, p: Vec2, tol: f32) -> Option<i32> {
    let corners = [sel.min(), vec2(sel.x1, sel.y0), vec2(sel.x1, sel.y1), vec2(sel.x0, sel.y1)];
    corners.iter().position(|c| (*c - p).len() <= tol.max(1.0)).map(|i| i as i32)
}

// ------------------------------------------------------------------ reading mode

fn page_texture(cx: &mut Cx, path: &std::path::Path) -> Option<Arc<GpuImage>> {
    if let Some((g, used)) = cx.pages.get_mut(path) {
        *used = Instant::now();
        return Some(g.clone());
    }
    match cx.loader.cache.peek(path).cloned() {
        Some(d) if d.gpu.is_some() || d.has_pixels() => {
            let g = match &d.gpu {
                Some(g) => g.clone(),
                None => Arc::new(d.upload(&cx.renderer.up, 0)),
            };
            cx.pages.insert(path.to_path_buf(), (g.clone(), Instant::now()));
            // bound the page cache
            if cx.pages.len() > 24 {
                if let Some(oldest) = cx.pages.iter().min_by_key(|(_, (_, u))| *u).map(|(p, _)| p.clone()) {
                    cx.pages.remove(&oldest);
                }
            }
            Some(g)
        }
        _ => {
            cx.loader.request_decode(path, Stage::Quick, PRIO_PREFETCH + 100);
            None
        }
    }
}

fn reading(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    let layout = cx.config.reading_layout;
    let rtl = cx.config.reading_rtl;
    let resp = ui.interact(r, id("content.reading"));
    let idx = w.tab().nav.index.unwrap_or(0);
    let entries: Vec<(std::path::PathBuf, MediaKind)> = w.tab().nav.entries.iter().map(|e| (e.path.clone(), e.kind)).collect();
    let n = entries.len();
    match layout {
        ReadingLayout::Single | ReadingLayout::Double => {
            let r = r.shrink(ui.sp(10.0));
            let mut pages = vec![idx];
            let cover_single = cx.config.reading_cover_single && idx == 0;
            if layout == ReadingLayout::Double && !cover_single && idx + 1 < n && entries[idx + 1].1.is_image() {
                pages.push(idx + 1);
            }
            let mut texes = Vec::new();
            for &p in &pages {
                let tex = page_texture(cx, &entries[p].0);
                texes.push(tex);
            }
            if rtl {
                texes.reverse();
            }
            let count = texes.len() as f32;
            let total_w: f32 = texes.iter().map(|t| t.as_ref().map(|g| g.width as f32 / g.height as f32).unwrap_or(0.7)).sum();
            let s = (r.h() / 1.0).min(r.w() / total_w.max(0.01));
            let mut x = r.center().x - total_w * s / 2.0;
            for tex in texes {
                let aspect = tex.as_ref().map(|g| g.width as f32 / g.height as f32).unwrap_or(0.7);
                let pw = aspect * s;
                let pr = Rect::from_xywh(x, r.center().y - s / 2.0, pw, s);
                match tex {
                    Some(g) => ui.dl.gpu_image(&g, pr.min(), vec2(pr.w(), 0.0), vec2(0.0, pr.h()), None, false, true, None, None, 1.0),
                    None => spinner(ui, pr.center(), ui.sp(14.0), th.accent),
                }
                x += pw;
            }
            let _ = count;
            // prefetch following pages
            for k in 1..=3 {
                if let Some(e) = entries.get(idx + pages.len() + k - 1) {
                    if e.1.is_image() {
                        cx.loader.request_decode(&e.0, Stage::Quick, PRIO_PREFETCH);
                    }
                }
            }
            let step = pages.len() as i32;
            let go = |cx: &mut Cx, forward: bool| {
                let d = if forward { step } else { -(if layout == ReadingLayout::Double { 2 } else { 1 }) };
                cx.run(move |app, wid| {
                    let Some(w) = app.windows.get(&wid) else { return };
                    let i = w.tab().nav.index.unwrap_or(0) as i32 + d;
                    let n = w.tab().nav.entries.len() as i32;
                    if i >= 0 && i < n {
                        app.navigate_to_index(wid, i as usize);
                    }
                });
            };
            if resp.clicked {
                let left_half = ui.inp.mouse.x < r.center().x;
                go(cx, left_half == rtl);
            }
            if resp.hovered && ui.inp.wheel.y != 0.0 {
                go(cx, ui.inp.wheel.y < 0.0);
            }
            if let (_, Some(forward)) = ui.touch_swipe(r) {
                go(cx, forward != rtl);
            }
            if resp.right_clicked {
                open_context_menu(ui, cx, w);
            }
        }
        ReadingLayout::Vertical => {
            // continuous strip of all images fitted to width
            let colw = r.w().min(r.h() * 1.2).min(ui.sp(1100.0));
            let x0 = r.center().x - colw / 2.0;
            let gap = ui.sp(6.0);
            // page heights (unknown pages use a placeholder ratio)
            let heights: Vec<f32> = entries
                .iter()
                .map(|(p, k)| {
                    if !k.is_image() {
                        return 0.0;
                    }
                    if let Some((g, _)) = cx.pages.get(p) {
                        colw * g.height as f32 / g.width as f32
                    } else if let Some(d) = cx.loader.cache.peek(p) {
                        colw * d.height as f32 / d.width as f32
                    } else {
                        colw * 1.4
                    }
                })
                .collect();
            let total: f32 = heights.iter().map(|h| h + gap).sum();
            let tab = w.tab_mut();
            if resp.hovered && ui.inp.wheel.y != 0.0 {
                tab.reading_scroll -= ui.inp.wheel.y * if ui.inp.wheel_precise { ui.sp(50.0) } else { ui.sp(120.0) };
            }
            if resp.dragging && !resp.pressed {
                tab.reading_scroll -= resp.drag_delta.y;
            }
            tab.reading_scroll -= ui.touch_scroll(r);
            // first frame: scroll to current page
            if tab.reading_scroll == 0.0 && idx > 0 {
                tab.reading_scroll = heights[..idx].iter().map(|h| h + gap).sum::<f32>() + 0.01;
            }
            tab.reading_scroll = tab.reading_scroll.clamp(0.0, (total - r.h()).max(0.0));
            let scroll = tab.reading_scroll;
            let mut y = r.y0 - scroll;
            let mut current = idx;
            for (i, h) in heights.iter().enumerate() {
                if *h <= 0.0 {
                    continue;
                }
                let pr = Rect::from_xywh(x0, y, colw, *h);
                if pr.y1 >= r.y0 - r.h() && pr.y0 <= r.y1 + r.h() {
                    match page_texture(cx, &entries[i].0) {
                        Some(g) => {
                            if pr.intersects(&r) {
                                ui.dl.gpu_image(&g, pr.min(), vec2(pr.w(), 0.0), vec2(0.0, pr.h()), None, false, true, None, None, 1.0)
                            }
                        }
                        None => {
                            if pr.intersects(&r) {
                                ui.dl.rect(pr, th.raised.alpha(0.4), 0.0);
                                spinner(ui, pr.center().max_y(r.y0 + ui.sp(30.0)), ui.sp(14.0), th.accent);
                            }
                        }
                    }
                }
                if pr.y0 <= r.center().y && pr.y1 >= r.center().y {
                    current = i;
                }
                y += h + gap;
            }
            if current != idx {
                let tab = w.tab_mut();
                tab.nav.index = Some(current);
                tab.path = Some(entries[current].0.clone());
                w.filmstrip_target = Some(current);
                cx.run(|app, wid| app.update_title(wid));
            }
            if resp.right_clicked {
                open_context_menu(ui, cx, w);
            }
        }
    }
    // reading badge
    let label = match layout {
        ReadingLayout::Single => t("reading.single"),
        ReadingLayout::Double => t("reading.double"),
        ReadingLayout::Vertical => t("reading.vertical"),
    };
    let label = format!("{label}{}  ·  {} / {}", if rtl { " ←" } else { "" }, w.tab().nav.index.map(|i| i + 1).unwrap_or(0), n);
    let st = ui.font(12.0);
    let l = ui.layout(&label, st);
    let lr = Rect::from_xywh(r.x1 - l.w - ui.sp(28.0), r.y0 + ui.sp(10.0), l.w + ui.sp(16.0), l.h + ui.sp(8.0));
    ui.dl.rect(lr, Color::BLACK.alpha(0.5), ui.sp(6.0));
    ui.dl.text_layout(&l, vec2(lr.x0 + ui.sp(8.0), lr.y0 + ui.sp(4.0)), Color::WHITE.alpha(0.9));
}

// ------------------------------------------------------------------ video / audio

fn media_view(ui: &mut Ui, cx: &mut Cx, w: &mut Win, vp: Rect) {
    let th = ui.th.clone();
    let tab = w.tab_mut();
    let size = tab.display_size();
    let Some(m) = tab.media_mut() else { return };
    let st = m.player.snapshot();
    let kind = m.kind;
    let mut video_rect = None;
    if let Some((vw, vh)) = size.filter(|_| st.has_video) {
        let view = &mut tab.view;
        view.clamp(vw, vh, vp);
        if let Some(p) = ui.touch_pinch(vp) {
            view.pan(p.pan, vw, vh, vp);
            view.zoom_by(p.factor, p.center, vw, vh, vp);
        }
        let (pulled, turn) = if view.can_pan(vw, vh, vp) { (0.0, None) } else { ui.touch_swipe(vp) };
        if let Some(forward) = turn {
            cx.cmd(if forward { Command::Next } else { Command::Prev });
        }
        let r = view.image_rect(vw, vh, vp).translate(vec2(pulled, 0.0));
        let m = tab.media_mut().unwrap();
        // Render at displayed size, capped at native resolution. The graphics
        // card also enlarges, better than stretching the texture would, but
        // not to more than the window when zoomed in.
        let cap = if m.player.on_gpu() { (vp.w() / vw).min(vp.h() / vh).max(1.0) } else { 1.0 };
        let tw = r.w().min(vw * cap).round().max(16.0) as u32;
        let th_ = r.h().min(vh * cap).round().max(16.0) as u32;
        m.player.set_target_size(tw, th_);
        if let Some(tex) = &m.texture {
            let tex = tex.clone();
            ui.dl.texture_ex(&tex, r, 0.0, 1.0, true);
        }
        video_rect = Some(r);
    }
    if !st.has_video || kind == MediaKind::Audio && video_rect.is_none() {
        audio_view(ui, cx, w, vp, &st);
    } else if st.album_art {
        // cover art shown above; add titles below
        if let Some(r) = video_rect {
            let title = if st.title.is_empty() { w.tab().title() } else { st.title.clone() };
            let s = ui.font(15.0).bold().width(vp.w() * 0.8);
            let l = ui.layout(&title, s);
            if r.y1 + l.h + ui.sp(8.0) < vp.y1 {
                ui.dl.text_layout(&l, vec2(vp.center().x - l.w / 2.0, r.y1 + ui.sp(8.0)), th.text);
            }
        }
    }
    if let Some(e) = &st.error {
        let s = ui.font(13.0).wrap(vp.w() * 0.8);
        let l = ui.layout(e, s);
        ui.dl.text_layout(&l, vec2(vp.center().x - l.w / 2.0, vp.y0 + ui.sp(20.0)), th.danger);
    }
    if !st.loaded && st.error.is_none() && w.tab().load_started.elapsed() > Duration::from_millis(250) {
        spinner(ui, vp.center(), ui.sp(18.0), th.accent);
    }

    // interaction
    let resp = ui.interact(vp, id("content.media"));
    if resp.clicked && !resp.double_clicked && video_rect.is_some() {
        cx.cmd(Command::PlayPause);
    }
    if resp.double_clicked && video_rect.is_some() {
        cx.cmd(Command::Fullscreen);
    }
    if resp.hovered && ui.inp.wheel.y != 0.0 {
        if ui.inp.ctrl() {
            if let Some((vw, vh)) = size {
                let f = 1.15f32.powf(ui.inp.wheel.y);
                w.tab_mut().view.zoom_by(f, ui.inp.mouse, vw, vh, vp);
            }
        } else {
            // wheel over video/audio controls the volume
            let step = if ui.inp.wheel_precise { ui.inp.wheel.y * 2.0 } else { ui.inp.wheel.y * 5.0 };
            let v = (cx.config.volume + step as f64).clamp(0.0, 100.0);
            cx.run(move |app, wid| crate::exec::set_volume(app, wid, v));
        }
    }
    if resp.dragging && !resp.pressed {
        if let Some((vw, vh)) = size {
            let tab = w.tab_mut();
            if tab.view.can_pan(vw, vh, vp) {
                tab.view.pan(resp.drag_delta, vw, vh, vp);
            }
        }
    }
    if resp.right_clicked {
        open_context_menu(ui, cx, w);
    }
    // big play glyph while paused
    if st.loaded && st.paused && video_rect.is_some() && !st.album_art {
        let s = ui.sp(64.0);
        let c = vp.center();
        ui.dl.circle(c, s / 2.0, Color::BLACK.alpha(0.45));
        ui.icon(Rect::from_center(c + vec2(ui.sp(2.0), 0.0), s * 0.42, s * 0.42), Icon::Play, Color::WHITE);
    }
    // auto-advance at end of audio
    if st.ended && kind == MediaKind::Audio && cx.config.autoplay_next_audio && !st.loop_file {
        if w.tab().load_started.elapsed() > Duration::from_millis(500) {
            cx.cmd(Command::NextSameType);
        }
    }
    side_buttons(ui, cx, w, vp);
    resume_note(ui, w, vp, st.loaded);
    let _ = ViewState::default;
}

/// "Continued from 12:34" with a way back to the beginning, for some seconds.
fn resume_note(ui: &mut Ui, w: &mut Win, vp: Rect, loaded: bool) {
    let Some(m) = w.tab_mut().media_mut() else { return };
    let Some(from) = m.player.resumed_at.filter(|_| loaded) else { return };
    let shown = m.resume_note.get_or_insert_with(Instant::now).elapsed();
    if shown > RESUME_NOTE {
        m.player.resumed_at = None;
        return;
    }
    let l = ui.layout(&format!("{} {}", t("resume.note"), crate::media::format_time(from)), ui.font(13.0));
    let b = ui.layout(t("resume.restart"), ui.font(13.0));
    let (pad, bw, h) = (ui.sp(12.0), b.w + ui.sp(24.0), ui.sp(40.0));
    let r = Rect::from_xywh(vp.center().x - (l.w + bw + pad * 2.5) / 2.0, vp.y0 + ui.sp(16.0), l.w + bw + pad * 2.5, h);
    ui.dl.rect(r, Color::BLACK.alpha(0.65), ui.sp(8.0));
    ui.dl.text_layout(&l, vec2(r.x0 + pad, r.center().y - l.h / 2.0), Color::WHITE.alpha(0.95));
    let br = Rect::new(r.x1 - bw - pad * 0.5, r.y0 + ui.sp(6.0), r.x1 - pad * 0.5, r.y1 - ui.sp(6.0));
    if ui.button(br, id("resume.restart"), t("resume.restart"), false).clicked {
        m.player.seek_abs(0.0, true);
        m.player.resumed_at = None;
    }
}

pub const RESUME_NOTE: Duration = Duration::from_secs(7);

fn audio_view(ui: &mut Ui, cx: &mut Cx, w: &mut Win, vp: Rect, st: &crate::media::player::PlayerState) {
    let th = ui.th.clone();
    // playlist of audio files in this folder on the right
    let audio: Vec<(usize, String)> =
        w.tab().nav.entries.iter().enumerate().filter(|(_, e)| e.kind == MediaKind::Audio).map(|(i, e)| (i, e.name.clone())).collect();
    let show_list = audio.len() > 1 && vp.w() > ui.sp(640.0);
    let (main, list_r) = if show_list {
        let (a, b) = vp.split_right(ui.sp(300.0).min(vp.w() * 0.4));
        (a, Some(b))
    } else {
        (vp, None)
    };
    let c = main.center();
    let art = ui.sp(150.0).min(main.h() * 0.4);
    let ar = Rect::from_center(vec2(c.x, c.y - art * 0.4), art, art);
    ui.dl.rect(ar, th.accent.alpha(0.14), ui.sp(18.0));
    // animated level ring while playing
    if !st.paused && st.loaded {
        let pulse = (st.time * 2.0).sin().abs() as f32;
        ui.dl.ring(ar.center(), art * 0.36 + pulse * ui.sp(3.0), ui.sp(2.0), th.accent.alpha(0.4));
        ui.st.wants_redraw = true;
    }
    ui.icon(ar.shrink(art * 0.3), Icon::Audio, th.accent);
    let title = if st.title.is_empty() { w.tab().title() } else { st.title.clone() };
    let mut y = ar.y1 + ui.sp(20.0);
    let s = ui.font(18.0).bold().width(main.w() - ui.sp(40.0));
    let l = ui.layout(&title, s);
    ui.dl.text_layout(&l, vec2(c.x - l.w / 2.0, y), th.text);
    y += l.h + ui.sp(6.0);
    let artist = if st.artist.is_empty() { t("player.unknownArtist").to_string() } else { st.artist.clone() };
    let sub = if st.album.is_empty() { artist } else { format!("{artist} — {}", st.album) };
    let s = ui.font(13.0).width(main.w() - ui.sp(40.0));
    let l = ui.layout(&sub, s);
    ui.dl.text_layout(&l, vec2(c.x - l.w / 2.0, y), th.text_dim);

    if let Some(lr) = list_r {
        ui.dl.rect(lr, th.chrome.alpha(0.6), 0.0);
        let hr = Rect::new(lr.x0 + ui.sp(14.0), lr.y0, lr.x1, lr.y0 + ui.sp(36.0));
        ui.text_in(hr, t("player.playlist"), ui.font(12.0).bold(), th.text_faint, Align::Start);
        let body = Rect::new(lr.x0, hr.y1, lr.x1, lr.y1);
        let row = ui.sp(30.0);
        let content_h = row * audio.len() as f32;
        let lresp = ui.interact(body, id("playlist.bg"));
        if lresp.hovered && ui.inp.wheel.y != 0.0 {
            w.audio_list_scroll -= ui.inp.wheel.y * row * 2.0;
        }
        w.audio_list_scroll -= ui.touch_scroll(body);
        w.audio_list_scroll = w.audio_list_scroll.clamp(0.0, (content_h - body.h()).max(0.0));
        ui.dl.push_clip(body);
        let cur = w.tab().nav.index;
        let mut clicked = None;
        for (k, (i, name)) in audio.iter().enumerate() {
            let rr = Rect::from_xywh(body.x0 + ui.sp(6.0), body.y0 + k as f32 * row - w.audio_list_scroll, body.w() - ui.sp(12.0), row);
            if rr.y1 < body.y0 || rr.y0 > body.y1 {
                continue;
            }
            let resp = ui.interact(rr.intersect(&body), id(("pl", *i)));
            let is_cur = cur == Some(*i);
            if is_cur {
                ui.dl.rect(rr, th.accent.alpha(0.18), ui.sp(5.0));
            } else if resp.hovered {
                ui.dl.rect(rr, th.hover, ui.sp(5.0));
            }
            let nr = Rect::new(rr.x0 + ui.sp(10.0), rr.y0, rr.x1 - ui.sp(8.0), rr.y1);
            ui.text_in(nr, name, ui.font(12.5), if is_cur { th.accent } else { th.text }, Align::Start);
            if resp.clicked {
                clicked = Some(*i);
            }
        }
        ui.dl.pop_clip();
        let ns = ui.vscrollbar(body, id("playlist.sb"), w.audio_list_scroll, content_h);
        w.audio_list_scroll = ns;
        if let Some(i) = clicked {
            cx.run(move |app, wid| app.navigate_to_index(wid, i));
        }
    }
}

/// Subtitles, their timing, and audio tracks.
fn open_tracks_menu(app: &mut App, wid: WindowId, pos: Vec2) {
    let k = |c| app.keymap.first_key(c);
    let (open, earlier, later) = (k(Command::OpenSubtitles), k(Command::SubsEarlier), k(Command::SubsLater));
    let Some(w) = app.windows.get_mut(&wid) else { return };
    let Some(m) = w.tab().media() else { return };
    let st = m.player.snapshot();
    let select = |kind, tid| {
        Action::run(move |app: &mut App, wid| {
            if let Some(m) = app.windows.get(&wid).and_then(|w| w.tab().media()) {
                m.player.select_track(kind, tid);
            }
        })
    };
    let of = |kind| st.tracks.iter().filter(move |t| t.kind == kind);
    let mut items = vec![MenuItem::Header(t("subs.title").to_string())];
    if of(TrackKind::Subtitles).next().is_some() {
        items.push(MenuItem::check(t("subs.off"), !of(TrackKind::Subtitles).any(|t| t.selected), select(TrackKind::Subtitles, None)));
        items.extend(of(TrackKind::Subtitles).map(|t| MenuItem::check(short(&t.label()), t.selected, select(TrackKind::Subtitles, Some(t.id)))));
    }
    items.push(MenuItem::cmd(t("subs.open"), open, Some(Icon::Folder), Command::OpenSubtitles));
    if of(TrackKind::Subtitles).any(|t| t.selected) {
        items.push(MenuItem::Separator);
        items.push(MenuItem::cmd(command_name(Command::SubsEarlier), earlier, None, Command::SubsEarlier));
        items.push(MenuItem::cmd(command_name(Command::SubsLater), later, None, Command::SubsLater));
        if st.sub_delay.abs() > 0.01 {
            let reset = Action::run(|app: &mut App, wid| {
                if let Some(m) = app.windows.get(&wid).and_then(|w| w.tab().media()) {
                    m.player.set_sub_delay(0.0);
                }
            });
            items.push(MenuItem::act(tf("subs.resetShift", &[&crate::i18n::decimal(format!("{:+.1}", st.sub_delay))]), None, reset));
        }
    }
    if of(TrackKind::Audio).count() > 1 {
        items.push(MenuItem::Separator);
        items.push(MenuItem::Header(t("tracks.audio").to_string()));
        items.extend(of(TrackKind::Audio).map(|t| MenuItem::check(short(&t.label()), t.selected, select(TrackKind::Audio, Some(t.id)))));
    }
    w.menu = Some(Menu { pos, items, opened: Instant::now(), scroll: 0.0 });
    w.request_redraw();
}

fn open_chapters_menu(app: &mut App, wid: WindowId, pos: Vec2) {
    let Some(w) = app.windows.get_mut(&wid) else { return };
    let Some(m) = w.tab().media() else { return };
    let st = m.player.snapshot();
    let now = chapter_now(&st.chapters, st.time);
    let mut items = vec![MenuItem::Header(t("chapters.title").to_string())];
    for (i, c) in st.chapters.iter().enumerate() {
        let at = c.time;
        let go = Action::run(move |app: &mut App, wid| {
            if let Some(m) = app.windows.get(&wid).and_then(|w| w.tab().media()) {
                m.player.seek_abs(at, true);
            }
        });
        let mut item = MenuItem::check(short(&c.label(i)), now == Some(i), go);
        if let MenuItem::Item { shortcut, .. } = &mut item {
            *shortcut = crate::media::format_time(at);
        }
        items.push(item);
    }
    // the chapter that plays is in sight
    let scroll = now.unwrap_or(0).saturating_sub(5) as f32 * 30.0 * w.scale();
    w.menu = Some(Menu { pos, items, opened: Instant::now(), scroll });
    w.request_redraw();
}

fn short(s: &str) -> String {
    if s.chars().count() <= 60 { s.to_string() } else { s.chars().take(59).chain(['…']).collect() }
}

/// The frame and the time under the mouse, over the timeline.
fn timeline_hint(ui: &mut Ui, cx: &mut Cx, w: &mut Win, tl: Rect, time: f64, chapter: Option<String>) {
    let scrubbing = ui.inp.down[Btn::Left as usize];
    let m = w.tab_mut().media_mut();
    let mut size = None;
    let mut tex = None;
    if let Some(m) = m {
        let st = m.player.snapshot();
        if m.kind == MediaKind::Video && st.has_video && !st.album_art && st.video_w > 0 && st.video_h > 0 {
            let max = (ui.sp(208.0) as u32, ui.sp(150.0) as u32);
            let peek = m.peek.get_or_insert_with(|| crate::media::peek::Peek::new(&m.player.path, cx.loader.sender().1));
            // while dragging the video itself follows
            if !scrubbing {
                peek.ask((time * 20.0).round() / 20.0, max);
            }
            if let Some(f) = peek.take() {
                match &m.peeked {
                    Some(t) if (t.width, t.height) == (f.w, f.h) => cx.renderer.write_texture(t, &f.px, f.w * 4, 0, 0, f.w, f.h),
                    _ => m.peeked = Some(cx.renderer.upload_texture(f.w, f.h, &f.px, false)),
                }
            }
            if !scrubbing {
                size = Some(crate::media::peek::fit((st.video_w, st.video_h), max));
                tex = m.peeked.clone();
            }
        }
    }
    let pad = ui.sp(6.0);
    let l = ui.layout(&crate::media::format_time(time), ui.font(11.5));
    let limit = size.map_or(ui.sp(260.0), |s| (s.0 as f32).max(ui.sp(150.0)));
    let c = chapter.map(|c| ui.layout(&c, ui.font(11.5).width(limit)));
    let text_w = c.as_ref().map_or(l.w, |c| c.w.max(l.w));
    let (iw, ih) = size.map_or((0.0, 0.0), |s| (s.0 as f32, s.1 as f32));
    let text_h = l.h + c.as_ref().map_or(0.0, |c| c.h + ui.sp(1.0));
    let (pw, ph) = (text_w.max(iw) + pad * 2.0, text_h + ui.sp(6.0) + if ih > 0.0 { ih + pad } else { 0.0 });
    let s = ui.screen();
    let x = (ui.inp.mouse.x - pw / 2.0).min(s.x1 - pw - 4.0).max(4.0);
    let r = Rect::from_xywh(x, tl.y0 - ph - ui.sp(2.0), pw, ph).round();
    ui.layer = crate::ui::LAYER_POPUP;
    ui.dl.rect(r, Color::BLACK.alpha(0.8), ui.sp(5.0));
    let mid = r.center().x;
    let mut y = r.y0 + ui.sp(3.0);
    if ih > 0.0 {
        let ir = Rect::from_xywh((mid - iw / 2.0).round(), r.y0 + pad, iw, ih);
        ui.dl.rect(ir, Color::BLACK, ui.sp(3.0));
        if let Some(t) = &tex {
            ui.dl.texture_ex(t, ir, ui.sp(3.0), 1.0, true);
        }
        y = ir.y1 + ui.sp(3.0);
    }
    if let Some(c) = &c {
        ui.dl.text_layout(c, vec2(mid - c.w / 2.0, y), Color::WHITE);
        y += c.h + ui.sp(1.0);
    }
    ui.dl.text_layout(&l, vec2(mid - l.w / 2.0, y), Color::WHITE.alpha(if c.is_some() { 0.75 } else { 1.0 }));
    ui.layer = crate::ui::LAYER_CHROME;
}

/// Transport controls for video/audio (timeline + buttons).
pub fn av_controls(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    let Some(m) = w.tab().media() else { return };
    let st = m.player.snapshot();
    let kind = m.kind;
    let pad = ui.sp(10.0);
    let (tl_r, bar) = if cx.config.timeline { r.split_top(ui.sp(super::TIMELINE_H)) } else { (Rect::ZERO, r) };
    let dur = st.duration.max(0.0);
    let fg = if w.fullscreen { Color::WHITE } else { th.text };
    let dim = if w.fullscreen { Color::WHITE.alpha(0.7) } else { th.text_dim };
    // ---- timeline
    if cx.config.timeline {
        let tr = tl_r.shrink2(pad + ui.sp(4.0), 0.0);
        let track_h = ui.sp(4.0);
        let cy = tr.center().y + ui.sp(3.0);
        let track = Rect::new(tr.x0, cy - track_h / 2.0, tr.x1, cy + track_h / 2.0);
        let hit = Rect::new(tr.x0 - ui.sp(6.0), tl_r.y0, tr.x1 + ui.sp(6.0), tl_r.y1);
        let resp = ui.interact(hit, id("timeline"));
        let to_x = |t: f64| track.x0 + (if dur > 0.0 { (t / dur) as f32 } else { 0.0 }).clamp(0.0, 1.0) * track.w();
        let to_t = |x: f32| (((x - track.x0) / track.w()).clamp(0.0, 1.0) as f64) * dur;
        let hovered = resp.hovered || resp.dragging;
        let grow = ui.animate(id("timeline.grow"), if hovered { 1.0 } else { 0.0 }, 16.0);
        let th_now = track_h * (1.0 + grow * 0.6);
        let track = Rect::new(track.x0, cy - th_now / 2.0, track.x1, cy + th_now / 2.0);
        ui.dl.rect(track, fg.alpha(0.2), th_now);
        let gap = if w.fullscreen { Color::BLACK } else { th.chrome };
        let tab = w.tab_mut();
        // trim region (kept range) and selection
        if let Some((a, b)) = tab.av.trim {
            ui.dl.rect(Rect::new(track.x0, track.y0, to_x(a), track.y1), Color::BLACK.alpha(0.45), 0.0);
            ui.dl.rect(Rect::new(to_x(b), track.y0, track.x1, track.y1), Color::BLACK.alpha(0.45), 0.0);
            ui.dl.rect(Rect::new(to_x(a), track.y0 - ui.sp(3.0), to_x(a) + ui.sp(2.0), track.y1 + ui.sp(3.0)), th.accent, 0.0);
            ui.dl.rect(Rect::new(to_x(b) - ui.sp(2.0), track.y0 - ui.sp(3.0), to_x(b), track.y1 + ui.sp(3.0)), th.accent, 0.0);
        }
        let shown_t = tab.media().and_then(|m| m.scrub).unwrap_or(st.time);
        let px = to_x(shown_t);
        ui.dl.rect(Rect::new(track.x0, track.y0, px, track.y1), th.accent, th_now);
        // a gap where each chapter starts
        for c in st.chapters.iter().filter(|c| c.time > 0.0 && c.time < dur) {
            let x = to_x(c.time).round();
            ui.dl.rect(Rect::new(x - ui.sp(1.0), track.y0 - ui.sp(1.0), x + ui.sp(1.0), track.y1 + ui.sp(1.0)), gap, 0.0);
        }
        if let Some((a, b)) = tab.av.sel {
            let sr = Rect::new(to_x(a), track.y0 - ui.sp(5.0), to_x(b), track.y1 + ui.sp(5.0));
            ui.dl.rect_border(sr, th.selection, ui.sp(3.0), 1.0, th.accent);
        }
        if let Some(mi) = tab.av.mark_in {
            let x = to_x(mi);
            ui.dl.tri(vec2(x - ui.sp(5.0), track.y0 - ui.sp(8.0)), vec2(x + ui.sp(5.0), track.y0 - ui.sp(8.0)), vec2(x, track.y0 - ui.sp(2.0)), th.accent);
        }
        ui.dl.circle(vec2(px, cy), ui.sp(5.0) + grow * ui.sp(2.0), fg);
        // hover time
        if hovered {
            let ht = to_t(ui.inp.mouse.x);
            let chapter = chapter_at(&st.chapters, ht).map(|i| st.chapters[i].label(i));
            timeline_hint(ui, cx, w, tl_r, ht, chapter);
        } else if let Some(m) = w.tab_mut().media_mut() {
            if m.peeked.take().is_some() {
                if let Some(p) = &m.peek {
                    p.rest();
                }
            }
        }
        let shift = ui.inp.shift();
        let tab = w.tab_mut();
        if resp.pressed {
            let t0 = to_t(ui.inp.mouse.x);
            if shift {
                tab.av.sel = Some((t0, t0));
                tab.av.mark_in = Some(t0);
            } else if let Some(m) = tab.media_mut() {
                m.scrub = Some(t0);
                m.player.seek_abs(t0, false);
            }
        } else if resp.dragging {
            let t1 = to_t(ui.inp.mouse.x);
            if shift || tab.av.sel.is_some_and(|s| s.0 == s.1 || tab.av.mark_in == Some(s.0)) && tab.media().is_some_and(|m| m.scrub.is_none()) {
                if let Some(a) = tab.av.mark_in {
                    tab.av.sel = Some((a.min(t1), a.max(t1)));
                }
            } else if let Some(m) = tab.media_mut() {
                if m.scrub.map(|s| (s - t1).abs() > 0.01).unwrap_or(true) {
                    m.scrub = Some(t1);
                    m.player.seek_abs(t1, false);
                }
            }
        }
        if resp.released {
            if let Some(m) = tab.media_mut() {
                if let Some(s) = m.scrub.take() {
                    m.player.seek_abs(s, true);
                }
            }
            if let Some((a, b)) = tab.av.sel {
                if (b - a).abs() < 0.05 {
                    tab.av.sel = None;
                }
            }
        }
        if resp.right_clicked {
            open_context_menu(ui, cx, w);
        }
    }

    // ---- buttons row
    let bs = ui.sp(32.0);
    let cy = bar.center().y;
    let mut x = bar.x0 + pad;
    let mut b = |ui: &mut Ui, icon: Icon, idv: &str, tip: String, active: bool| -> bool {
        let r = Rect::from_xywh(x, cy - bs / 2.0, bs, bs);
        x += bs + ui.sp(2.0);
        ui.icon_button_ex(r, id(idv), icon, &tip, fg, active).clicked
    };
    let playing = st.loaded && !st.paused && !st.ended;
    let tip_play = cx.tip(if playing { t("player.pause") } else { t("player.play") }, Command::PlayPause);
    if b(ui, if playing { Icon::Pause } else { Icon::Play }, "av.play", tip_play, false) {
        cx.cmd(Command::PlayPause);
    }
    if kind == MediaKind::Video {
        let t1 = cx.tip(&crate::i18n::command_name(Command::FrameBack), Command::FrameBack);
        if b(ui, Icon::StepBack, "av.fb", t1, false) {
            cx.cmd(Command::FrameBack);
        }
        let t2 = cx.tip(&crate::i18n::command_name(Command::FrameForward), Command::FrameForward);
        if b(ui, Icon::StepForward, "av.ff", t2, false) {
            cx.cmd(Command::FrameForward);
        }
    } else {
        let t1 = cx.tip(t("tip.prev"), Command::PrevSameType);
        if b(ui, Icon::ChevronLeft, "av.prev", t1, false) {
            cx.cmd(Command::PrevSameType);
        }
        let t2 = cx.tip(t("tip.next"), Command::NextSameType);
        if b(ui, Icon::ChevronRight, "av.next", t2, false) {
            cx.cmd(Command::NextSameType);
        }
    }
    let time_txt = format!("{} / {}", crate::media::format_time(st.time), crate::media::format_time(dur));
    let s = ui.font(12.5);
    let l = ui.text_in(Rect::new(x + ui.sp(6.0), bar.y0, x + ui.sp(200.0), bar.y1), &time_txt, s, fg, Align::Start);
    let after_time = x + l.w + ui.sp(18.0);
    if let Some((a, bnd)) = w.tab().av.sel {
        let s2 = ui.font(12.0);
        let label = format!("[{} – {}]", crate::media::format_time(a), crate::media::format_time(bnd));
        ui.text_in(Rect::new(after_time, bar.y0, after_time + ui.sp(200.0), bar.y1), &label, s2, th.accent, Align::Start);
    }

    // right side
    let mut rx = bar.x1 - pad;
    let mut rb = |ui: &mut Ui, wdt: f32| -> Rect {
        rx -= wdt;
        let r = Rect::from_xywh(rx, cy - bs / 2.0, wdt, bs);
        rx -= ui.sp(2.0);
        r
    };
    let fs_icon = if w.fullscreen { Icon::ExitFullscreen } else { Icon::Fullscreen };
    let r_fs = rb(ui, bs);
    if ui.icon_button_ex(r_fs, id("av.fs"), fs_icon, &cx.tip(t("tip.fullscreen"), Command::Fullscreen), fg, false).clicked {
        cx.cmd(Command::Fullscreen);
    }
    let r_ex = rb(ui, bs);
    if ui.icon_button_ex(r_ex, id("av.export"), Icon::Save, &cx.tip(t("ctx.export"), Command::Export), fg, false).clicked {
        cx.cmd(Command::Export);
    }
    if kind == MediaKind::Video {
        let r_sf = rb(ui, bs);
        if ui.icon_button_ex(r_sf, id("av.frame"), Icon::Camera, &cx.tip(t("ctx.saveFrame"), Command::SaveFrame), fg, false).clicked {
            cx.cmd(Command::SaveFrame);
        }
    }
    let roomy = bar.w() > ui.sp(760.0);
    if kind == MediaKind::Video && roomy {
        let r_sub = rb(ui, bs);
        let on = st.tracks.iter().any(|t| t.kind == TrackKind::Subtitles && t.selected);
        if ui.icon_button_ex(r_sub, id("av.subs"), Icon::Subtitles, &cx.tip(t("subs.title"), Command::CycleSubtitle), fg, on).clicked {
            cx.run(move |app, wid| open_tracks_menu(app, wid, vec2(r_sub.x0, r_sub.y0)));
        }
    }
    let r_trim = rb(ui, bs);
    let has_sel = w.tab().av.sel.is_some();
    if ui.icon_button_ex(r_trim, id("av.trim"), Icon::Scissors, &cx.tip(t("edit.trim"), Command::Crop), if has_sel { fg } else { dim }, w.tab().av.trim.is_some()).clicked {
        cx.cmd(if has_sel { Command::Crop } else { Command::Revert });
    }
    let r_loop = rb(ui, bs);
    if ui.icon_button_ex(r_loop, id("av.loop"), Icon::Loop, &cx.tip(t("player.loop"), Command::ToggleLoop), fg, st.loop_file).clicked {
        cx.cmd(Command::ToggleLoop);
    }
    // speed
    let sp_txt = format!("{:.2}×", st.speed.max(0.01)).replace(".00×", "×");
    let r_sp = rb(ui, ui.sp(52.0));
    let sresp = ui.interact(r_sp, id("av.speed"));
    if sresp.hovered {
        ui.dl.rect(r_sp, th.hover, ui.sp(6.0));
    }
    ui.text_in(r_sp, &sp_txt, ui.font(12.5), if (st.speed - 1.0).abs() > 0.01 { th.accent } else { fg }, Align::Center);
    ui.tooltip(&sresp, &cx.tip(t("player.speed"), Command::SpeedUp));
    if sresp.clicked {
        cx.cmd(if st.speed >= 3.99 { Command::SpeedReset } else { Command::SpeedUp });
    }
    if sresp.right_clicked {
        cx.cmd(Command::SpeedReset);
    }
    if sresp.hovered && ui.inp.wheel.y != 0.0 {
        cx.cmd(if ui.inp.wheel.y > 0.0 { Command::SpeedUp } else { Command::SpeedDown });
    }
    // volume
    let r_vol = rb(ui, ui.sp(90.0));
    let mut v = cx.config.volume as f32;
    if ui.slider(r_vol.shrink2(ui.sp(4.0), 0.0), id("av.vol"), &mut v, 0.0, 100.0) {
        let v = v as f64;
        cx.run(move |app, wid| crate::exec::set_volume(app, wid, v));
    }
    let muted = cx.config.muted || st.muted;
    let vol_icon = if muted || v < 0.5 {
        Icon::Mute
    } else if v < 50.0 {
        Icon::VolumeLow
    } else {
        Icon::Volume
    };
    let r_mute = rb(ui, bs);
    if ui.icon_button_ex(r_mute, id("av.mute"), vol_icon, &cx.tip(t("player.mute"), Command::Mute), fg, false).clicked {
        cx.cmd(Command::Mute);
    }
    if st.gain_db.abs() > 0.01 {
        let r_g = rb(ui, ui.sp(54.0));
        ui.text_in(r_g, &format!("{:+.0} dB", st.gain_db), ui.font(12.0), th.accent, Align::Center);
    }
    // the chapter that plays
    if let Some(i) = chapter_now(&st.chapters, st.time).filter(|_| w.tab().av.sel.is_none()) {
        let free = rb(ui, 0.0).x0 - after_time - ui.sp(8.0);
        let ics = ui.sp(14.0);
        if free > ui.sp(90.0) {
            let l = ui.layout(&st.chapters[i].label(i), ui.font(12.5).width(free - ics - ui.sp(22.0)));
            let cr = Rect::from_xywh(after_time - ui.sp(8.0), cy - bs / 2.0, l.w + ics + ui.sp(22.0), bs);
            let resp = ui.interact(cr, id("av.chapter"));
            if resp.hovered {
                ui.dl.rect(cr, th.hover, ui.sp(6.0));
            }
            ui.icon(Rect::from_xywh(cr.x0 + ui.sp(8.0), cy - ics / 2.0, ics, ics), Icon::Chapters, dim);
            ui.dl.text_layout(&l, vec2(cr.x0 + ics + ui.sp(14.0), cy - l.h / 2.0), dim);
            ui.tooltip(&resp, t("chapters.title"));
            if resp.clicked {
                cx.run(move |app, wid| open_chapters_menu(app, wid, vec2(cr.x0, cr.y0)));
            }
        }
    }
    let _ = (Btn::Left, dim);
}

trait MaxY {
    fn max_y(self, y: f32) -> Self;
}
impl MaxY for Vec2 {
    fn max_y(self, y: f32) -> Vec2 {
        vec2(self.x, self.y.max(y))
    }
}
