//! Two to four photos side by side, zoomed and moved together.

use super::{Cx, chrome, content, marks};
use crate::commands::Command;
use crate::config::WheelAction;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::gfx::GpuImage;
use crate::i18n::t;
use crate::photo::{COMPARE_MAX, panes};
use crate::ui::{Align, Icon, Ui, id};
use crate::window::Win;
use std::sync::Arc;
use winit::window::CursorIcon;

pub fn compare_view(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    let photo = w.tab().path.clone().filter(|p| crate::media::kind_of(p).is_some_and(|k| k.is_image()));
    let (Some(mut c), Some(path)) = (w.compare.take(), photo) else { return };
    c.follow(&path);

    // ---- bar
    let (bar, area) = r.split_top(ui.sp(40.0));
    ui.dl.rect(bar, th.chrome, 0.0);
    let x = bar.x0 + ui.sp(14.0);
    let l = ui.text_in(Rect::new(x, bar.y0, bar.x1, bar.y1), t("compare.title"), ui.font(13.0).bold(), th.text, Align::Start);
    let photos = w.tab().nav.entries.iter().filter(|e| e.kind.is_image()).count().clamp(2, COMPARE_MAX).max(c.shots.len());
    let labels = &["2", "3", "4"][..photos - 1];
    if labels.len() > 1 {
        let sr = Rect::from_xywh(x + l.w + ui.sp(16.0), bar.center().y - ui.sp(14.0), ui.sp(40.0) * labels.len() as f32, ui.sp(28.0));
        if let Some(i) = ui.segmented(sr, id("cmp.count"), labels, c.shots.len() - 2) {
            cx.run(move |app, wid| app.compare_count(wid, i + 2));
        }
    }
    let bs = ui.sp(30.0);
    let close = Rect::from_xywh(bar.x1 - bs - ui.sp(8.0), bar.center().y - bs / 2.0, bs, bs);
    let closed = ui.icon_button(close, id("cmp.close"), Icon::Close, &cx.tip(t("compare.close"), Command::Compare)).clicked;

    // ---- photos
    if let Some(up) = cx.loader.uploader.clone() {
        for s in &mut c.shots {
            s.load(cx.loader, &up);
        }
    }
    let n = c.shots.len();
    let mut aspect: Vec<f32> = c.shots.iter().filter_map(|s| s.image.as_ref()).map(|d| d.width as f32 / d.height.max(1) as f32).collect();
    aspect.sort_by(f32::total_cmp);
    let aspect = aspect.get(aspect.len() / 2).copied().unwrap_or(1.5);
    let gap = ui.sp(3.0);
    let rects = panes(area, n, aspect, gap);
    let dirty = w.tab().edit.dirty();
    let edits = !w.tab().edit.active().is_empty() && !w.tab().edit.hold;
    let mut change = None;
    c.under = None;
    for (i, pane) in rects.into_iter().enumerate() {
        let active = i == c.active;
        // the open photo is shown with its edits
        let edited = w.tab().image().filter(|_| active && (edits || w.tab().edit.live_adjust.is_some() || w.tab().edit.live_curve.is_some()));
        let shot = &c.shots[i];
        let (adj, curve) = match (&edited, &shot.look) {
            (Some(_), _) => w.tab().edit.adjust(),
            (None, Some(s)) => (s.adjust, s.curve.clone()),
            _ => Default::default(),
        };
        let adj = Some(adj).filter(|a| !a.is_identity());
        let curve = (!crate::edit::curve_is_identity(&curve)).then(|| Arc::new(crate::edit::curve_lut(&curve)));
        let shown: Option<(Arc<GpuImage>, Vec2, bool)> = match (edited, &shot.image) {
            (Some(img), _) if img.gpu.is_some() => {
                let d = &img.display;
                Some((Arc::new(img.gpu.clone().unwrap()), vec2(d.width as f32, d.height as f32), d.info.has_alpha))
            }
            (_, Some(d)) => shot.gpu.clone().map(|g| (g, vec2(d.width as f32, d.height as f32), d.info.has_alpha)),
            _ => None,
        };
        let loading = shot.image.as_ref().is_none_or(|d| d.preview) && !shot.failed;
        let failed = shot.failed && shot.image.is_none();
        let path = shot.path.clone();
        let entry = w.tab().nav.entries.iter().find(|e| e.path == path);
        let name = entry.map(|e| e.name.clone()).unwrap_or_else(|| crate::media::folder::file_name(&path));

        ui.dl.push_clip(pane);
        ui.dl.rect(pane, th.canvas, 0.0);
        let resp = ui.interact(pane, id(("cmp.pane", i)));
        if let Some((g, size, alpha)) = &shown {
            let m = ui.inp.mouse;
            if resp.hovered && ui.inp.wheel.y != 0.0 {
                if (cx.config.wheel == WheelAction::Zoom) != ui.inp.ctrl() {
                    let f = if ui.inp.wheel_precise { 1.0018f32.powf(ui.inp.wheel.y * 50.0) } else { 1.15f32.powf(ui.inp.wheel.y) };
                    c.zoom_at(c.zoom * f, m, *size, pane);
                } else {
                    cx.cmd(if ui.inp.wheel.y > 0.0 { Command::Prev } else { Command::Next });
                }
            }
            if let Some(p) = ui.touch_pinch(pane) {
                if c.zoom > 1.001 {
                    c.pan(p.pan, *size, pane);
                }
                c.zoom_at(c.zoom * p.factor, p.center, *size, pane);
            }
            if resp.pressed && resp.double_clicked {
                let to = if c.zoom > 1.001 { 1.0 } else { c.actual_size(*size, pane).max(1.0) };
                c.zoom_at(to, m, *size, pane);
            } else if resp.dragging && !resp.pressed && c.zoom > 1.001 {
                c.pan(resp.drag_delta, *size, pane);
            }
            if resp.hovered {
                c.under = Some((*size, pane));
            }
            if resp.hovered && c.zoom > 1.001 {
                ui.st.cursor = if resp.dragging { CursorIcon::Grabbing } else { CursorIcon::Grab };
            }
            let mut ir = c.place(*size, pane);
            // at 100% pixels fall on pixels
            if (ir.w() - size.x).abs() < 0.05 {
                ir = Rect::from_xywh(ir.x0.round(), ir.y0.round(), size.x, size.y);
            }
            if active {
                c.last = Some((*size, pane));
            }
            if *alpha {
                ui.dl.checker(ir.intersect(&pane), ui.sp(8.0), th.checker1, th.checker2, 0.0);
            }
            let nearest = ir.w() / size.x > 1.5 && !cx.config.smooth_pixels;
            ui.dl.clipping = w.clipping;
            ui.dl.gpu_image(g, ir.min(), vec2(ir.w(), 0.0), vec2(0.0, ir.h()), None, nearest, !alpha, adj, curve, 1.0);
            ui.dl.clipping = false;
        } else if failed {
            ui.text_in(pane, t("compare.failed"), ui.font(13.0), th.text_dim, Align::Center);
        }
        if loading {
            chrome::spinner(ui, vec2(pane.x0 + ui.sp(20.0), pane.y0 + ui.sp(20.0)), ui.sp(7.0), th.accent);
        }
        let moved = (ui.inp.mouse - ui.st.press_pos).len() > ui.sp(4.0);
        if !active && ((resp.clicked && !moved) || resp.right_clicked) {
            let p = path.clone();
            cx.run(move |app, wid| app.go_to(wid, p));
        } else if resp.right_clicked {
            content::open_context_menu(ui, cx, w);
        }

        // ---- caption: name and marks
        let m = marks::current(cx, w, &path);
        let h = ui.sp(30.0);
        let mw = marks::bar_width(ui);
        let lw = ui.layout(&name, ui.font(12.5)).w.min((pane.w() - mw - ui.sp(44.0)).max(0.0));
        let cap = Rect::from_xywh(pane.x0 + ui.sp(8.0), pane.y1 - h - ui.sp(8.0), lw + mw + ui.sp(26.0), h);
        ui.block(cap);
        ui.dl.rect(cap, Color::BLACK.alpha(0.6), ui.sp(7.0));
        ui.text_in(Rect::new(cap.x0 + ui.sp(10.0), cap.y0, cap.x0 + ui.sp(12.0) + lw, cap.y1), &name, ui.font(12.5), Color::WHITE, Align::Start);
        if let Some(ch) = marks::bar(ui, cx, cap.x0 + ui.sp(18.0) + lw, cap.center().y, ("cmp.mark", i), m, true) {
            change = Some((path.clone(), ch));
        }
        // ---- take it off the screen
        if n > 2 && ui.mouse_over(pane) && !(active && dirty) {
            let s = ui.sp(26.0);
            let xr = Rect::from_xywh(pane.x1 - s - ui.sp(8.0), pane.y0 + ui.sp(8.0), s, s);
            ui.dl.rect(xr, Color::BLACK.alpha(0.55), ui.sp(6.0));
            if ui.icon_button_ex(xr, id(("cmp.drop", i)), Icon::Close, t("compare.drop"), Color::WHITE, false).clicked {
                let p = path.clone();
                cx.run(move |app, wid| {
                    let Some(w) = app.windows.get_mut(&wid) else { return };
                    w.drop_compared(&p);
                    if let Some(next) = w.compare.as_ref().map(|c| c.shots[c.active].path.clone()) {
                        app.go_to(wid, next);
                    }
                });
            }
        }
        if active {
            ui.dl.rect_border(pane, Color::TRANSPARENT, 0.0, ui.sp(2.0), th.accent);
        }
        ui.dl.pop_clip();
    }
    if let Some((p, ch)) = change {
        cx.run(move |app, wid| {
            app.mark_files(wid, vec![p], ch);
        });
    }
    if !closed {
        w.compare = Some(c);
    } else {
        ui.st.wants_redraw = true;
    }
}

/// Zoom shown in the bottom bar: screen pixels per pixel of the open photo.
pub fn scale(w: &Win) -> Option<f32> {
    let c = w.compare.as_ref()?;
    let (size, pane) = c.last?;
    Some(c.zoom / c.actual_size(size, pane))
}

pub fn zoom_command(w: &mut Win, cmd: Command) {
    let m = w.input.mouse;
    let Some(c) = &mut w.compare else { return };
    let under = c.under.filter(|u| cmd == Command::Loupe && u.1.contains(m));
    let Some((size, pane)) = under.or(c.last) else { return };
    let full = c.actual_size(size, pane);
    let to = match cmd {
        Command::ZoomIn => c.zoom * 1.25,
        Command::ZoomOut => c.zoom / 1.25,
        Command::Zoom25 => full * 0.25,
        Command::Zoom50 => full * 0.5,
        Command::Zoom100 => full,
        Command::Zoom200 => full * 2.0,
        // the same key goes back and forth, as with one photo
        _ if c.zoom <= 1.001 => full,
        _ => 1.0,
    };
    c.zoom_at(to, if under.is_some() { m } else { pane.center() }, size, pane);
    w.request_redraw();
}
