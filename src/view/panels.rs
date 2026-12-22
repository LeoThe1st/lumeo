//! Right-side panels: file information and colour/tone adjustments.

use super::Cx;
use crate::edit::{EditOp, IDENTITY_CURVE};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::gfx::Adjust;
use crate::i18n::t;
use crate::tab::Content;
use crate::ui::{Align, Btn, Icon, Ui, id};
use crate::window::{SidePanel, Win};

pub fn side_panel(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    ui.dl.rect(r, th.chrome, 0.0);
    ui.dl.rect(Rect::new(r.x0, r.y0, r.x0 + 1.0, r.y1), th.border, 0.0);
    let (head, body) = r.split_top(ui.sp(44.0));
    let title = match w.side {
        SidePanel::Info => t("info.title"),
        SidePanel::Adjust => t("edit.title"),
        SidePanel::None => "",
    };
    ui.text_in(head.shrink2(ui.sp(16.0), 0.0), title, ui.font(14.0).bold(), th.text, Align::Start);
    let cb = ui.sp(28.0);
    let cr = Rect::from_xywh(head.x1 - cb - ui.sp(10.0), head.center().y - cb / 2.0, cb, cb);
    if ui.icon_button(cr, id("side.close"), Icon::Close, t("tip.close")).clicked {
        w.side = SidePanel::None;
        let tab = w.tab_mut();
        tab.edit.live_adjust = None;
        tab.edit.live_curve = None;
        return;
    }
    // swallow wheel / clicks on the panel
    let resp = ui.interact(body, id("side.bg"));
    match w.side {
        SidePanel::Info => info_panel(ui, cx, w, body, resp.hovered),
        SidePanel::Adjust => adjust_panel(ui, cx, w, body),
        SidePanel::None => {}
    }
}

fn info_rows(w: &Win) -> Vec<(String, String)> {
    let tab = w.tab();
    let mut rows: Vec<(String, String)> = Vec::new();
    if let Some(p) = &tab.path {
        rows.push((t("info.name").into(), crate::media::folder::file_name(p)));
        if let Some(d) = p.parent() {
            rows.push((t("info.folder").into(), d.to_string_lossy().into_owned()));
        }
        if let Ok(md) = std::fs::metadata(p) {
            rows.push((t("info.size").into(), format!("{} ({} B)", crate::media::human_size(md.len()), md.len())));
            if let Ok(m) = md.modified() {
                rows.push((t("info.modified").into(), format_system_time(m)));
            }
        }
    } else if let Some(n) = &tab.virtual_name {
        rows.push((t("info.name").into(), n.clone()));
    }
    match &tab.content {
        Content::Image(img) => {
            let d = &img.source;
            rows.push((t("info.dimensions").into(), format!("{} × {}", d.width, d.height)));
            if img.display.width != d.width || img.display.height != d.height {
                rows.push((format!("{} ✎", t("info.dimensions")), format!("{} × {}", img.display.width, img.display.height)));
            }
            let mp = d.width as f64 * d.height as f64 / 1e6;
            rows.push(("MP".into(), format!("{mp:.1}")));
            if !d.info.format.is_empty() {
                rows.push((t("info.format").into(), d.info.format.clone()));
            }
            if !d.info.bit_depth.is_empty() {
                rows.push((t("info.depth").into(), d.info.bit_depth.clone()));
            }
            if d.frames.len() > 1 {
                rows.push((t("info.frames").into(), d.frames.len().to_string()));
            }
            if let Some(c) = &d.info.color {
                rows.push((t("info.color").into(), c.name.clone()));
            }
            for (k, v) in &d.info.props {
                rows.push((k.clone(), v.clone()));
            }
        }
        Content::Media(m) => {
            let st = m.player.snapshot();
            rows.push((t("info.duration").into(), crate::media::format_time_precise(st.duration)));
            if st.has_video && !st.album_art {
                rows.push((t("info.resolution").into(), format!("{} × {}", st.video_w, st.video_h)));
                if st.fps > 0.0 {
                    rows.push(("FPS".into(), format!("{:.3}", st.fps)));
                }
            }
            if !st.title.is_empty() {
                rows.push(("Title".into(), st.title.clone()));
            }
            if !st.artist.is_empty() {
                rows.push(("Artist".into(), st.artist.clone()));
            }
            if !st.album.is_empty() {
                rows.push(("Album".into(), st.album.clone()));
            }
            for (k, v) in &st.info {
                rows.push((k.clone(), v.clone()));
            }
        }
        _ => {}
    }
    rows
}

pub fn format_system_time(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    // civil-from-days (UTC)
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

fn info_panel(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect, hovered: bool) {
    let th = ui.th.clone();
    let rows = info_rows(w);
    let pad = ui.sp(16.0);
    let inner = r.shrink2(pad, 0.0);
    let key_w = inner.w() * 0.36;
    let val_w = inner.w() - key_w - ui.sp(8.0);
    // measure rows
    let mut layouts = Vec::new();
    let mut total = ui.sp(8.0);
    for (k, v) in &rows {
        let kl = ui.layout(k, ui.font(12.0).wrap(key_w));
        let vl = ui.layout(v, ui.font(12.5).wrap(val_w));
        let h = kl.h.max(vl.h) + ui.sp(10.0);
        total += h;
        layouts.push((kl, vl, h));
    }
    let scroll_id = id("info.scroll");
    let mut scroll = *ui.st.anim.get(&scroll_id).unwrap_or(&0.0);
    if hovered && ui.inp.wheel.y != 0.0 {
        scroll -= ui.inp.wheel.y * ui.sp(40.0);
    }
    scroll = scroll.clamp(0.0, (total - r.h()).max(0.0));
    ui.dl.push_clip(r);
    let mut y = r.y0 + ui.sp(4.0) - scroll;
    for (i, (kl, vl, h)) in layouts.iter().enumerate() {
        if y + h >= r.y0 && y <= r.y1 {
            ui.dl.text_layout(kl, vec2(inner.x0, y + ui.sp(5.0)), th.text_dim);
            ui.dl.text_layout(vl, vec2(inner.x0 + key_w + ui.sp(8.0), y + ui.sp(5.0)), th.text);
            // click a value to copy it
            let rr = Rect::new(inner.x0 + key_w, y, inner.x1, y + h);
            let resp = ui.interact(rr.intersect(&r), id(("info.row", i)));
            if resp.hovered {
                ui.dl.rect(rr, th.hover.alpha(0.5), ui.sp(4.0));
            }
            if resp.clicked {
                let v = rows[i].1.clone();
                cx.run(move |app, wid| {
                    crate::platform::set_clipboard_text(&v);
                    app.toast(wid, t("toast.copied"), false);
                });
            }
        }
        y += h;
    }
    ui.dl.pop_clip();
    let ns = ui.vscrollbar(r, id("info.sb"), scroll, total);
    ui.st.anim.insert(scroll_id, ns);
}

struct SliderDef {
    key: &'static str,
    min: f32,
    max: f32,
    get: fn(&Adjust) -> f32,
    set: fn(&mut Adjust, f32),
    default: f32,
}

const SLIDERS: &[SliderDef] = &[
    SliderDef { key: "edit.exposure", min: -3.0, max: 3.0, get: |a| a.exposure, set: |a, v| a.exposure = v, default: 0.0 },
    SliderDef { key: "edit.contrast", min: -1.0, max: 1.0, get: |a| a.contrast, set: |a, v| a.contrast = v, default: 0.0 },
    SliderDef { key: "edit.highlights", min: -1.0, max: 1.0, get: |a| a.highlights, set: |a, v| a.highlights = v, default: 0.0 },
    SliderDef { key: "edit.shadows", min: -1.0, max: 1.0, get: |a| a.shadows, set: |a, v| a.shadows = v, default: 0.0 },
    SliderDef { key: "edit.saturation", min: -1.0, max: 1.0, get: |a| a.saturation, set: |a, v| a.saturation = v, default: 0.0 },
    SliderDef { key: "edit.temperature", min: -1.0, max: 1.0, get: |a| a.temperature, set: |a, v| a.temperature = v, default: 0.0 },
    SliderDef { key: "edit.tint", min: -1.0, max: 1.0, get: |a| a.tint, set: |a, v| a.tint = v, default: 0.0 },
    SliderDef { key: "edit.gamma", min: 0.3, max: 3.0, get: |a| a.gamma, set: |a, v| a.gamma = v, default: 1.0 },
];

fn adjust_panel(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    if w.tab().image().is_none() {
        ui.text_in(r.shrink(ui.sp(16.0)), t("edit.adjustHdrOnly"), ui.font(12.5), th.text_dim, Align::Start);
        return;
    }
    let pad = ui.sp(16.0);
    let inner = r.shrink2(pad, 0.0);
    let mut y = r.y0 + ui.sp(6.0);
    let tab = w.tab_mut();
    let (mut adj, curve) = tab.edit.adjust();
    let mut commit = false;
    let mut live = false;
    for (i, s) in SLIDERS.iter().enumerate() {
        let label_r = Rect::from_xywh(inner.x0, y, inner.w(), ui.sp(20.0));
        let mut v = (s.get)(&adj);
        ui.text_in(label_r, t(s.key), ui.font(12.5), th.text_dim, Align::Start);
        ui.text_in(label_r, &format!("{v:+.2}"), ui.font(12.0), th.text_faint, Align::End);
        y += ui.sp(17.0);
        let sr = Rect::from_xywh(inner.x0 + ui.sp(4.0), y, inner.w() - ui.sp(8.0), ui.sp(20.0));
        let sid = id(("adj", i));
        let changed = ui.slider(sr, sid, &mut v, s.min, s.max);
        let dragging = ui.st.active == Some(sid);
        if changed {
            if ui.inp.double_click {
                v = s.default;
                commit = true;
            }
            (s.set)(&mut adj, v);
            live = true;
        }
        if ui.inp.released(Btn::Left) && ui.st.hot == Some(sid) && !dragging {
            commit = true;
        }
        if dragging {
            live = true;
        }
        y += ui.sp(24.0);
    }
    let tab = w.tab_mut();
    if live && !commit {
        tab.edit.live_adjust = Some(adj);
    }
    // committing on release (slider no longer active, live value pending)
    let any_active = (0..SLIDERS.len()).any(|i| ui.st.active == Some(id(("adj", i))));
    if (tab.edit.live_adjust.is_some() && !any_active) || commit {
        let a = if commit { adj } else { tab.edit.live_adjust.unwrap() };
        tab.edit.live_adjust = None;
        let c = curve.clone();
        if a != tab.edit.committed_adjust().0 {
            cx.run(move |app, wid| app.edit_push(wid, EditOp::Adjust(a, c)));
        }
    }

    // ---- curve editor
    y += ui.sp(6.0);
    ui.text_in(Rect::from_xywh(inner.x0, y, inner.w(), ui.sp(20.0)), t("edit.curve"), ui.font(12.5), th.text_dim, Align::Start);
    y += ui.sp(24.0);
    let side = inner.w().min(r.y1 - y - ui.sp(96.0)).max(ui.sp(60.0));
    let cr = Rect::from_xywh(inner.x0, y, side, side);
    curve_editor(ui, cx, w, cr);
    y = cr.y1 + ui.sp(6.0);
    ui.text_in(Rect::from_xywh(inner.x0, y, inner.w(), ui.sp(18.0)), t("edit.curveHint"), ui.font(11.0), th.text_faint, Align::Start);
    y += ui.sp(28.0);

    // buttons
    let bw = (inner.w() - ui.sp(8.0)) / 2.0;
    let bh = ui.sp(32.0);
    if ui.button(Rect::from_xywh(inner.x0, y, bw, bh), id("adj.reset"), t("edit.reset"), false).clicked {
        let tab = w.tab_mut();
        let (a, c) = tab.edit.committed_adjust();
        if !a.is_identity() || !crate::edit::curve_is_identity(&c) {
            cx.run(|app, wid| app.edit_push(wid, EditOp::Adjust(Adjust::default(), IDENTITY_CURVE.to_vec())));
        }
    }
    if ui.button(Rect::from_xywh(inner.x0 + bw + ui.sp(8.0), y, bw, bh), id("adj.done"), t("edit.done"), true).clicked {
        w.side = SidePanel::None;
    }
}

fn curve_editor(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) {
    let th = ui.th.clone();
    ui.dl.rect_border(r, th.canvas.alpha(0.6), ui.sp(6.0), 1.0, th.border);
    for i in 1..4 {
        let f = i as f32 / 4.0;
        ui.dl.line(vec2(r.x0 + r.w() * f, r.y0), vec2(r.x0 + r.w() * f, r.y1), 1.0, th.border);
        ui.dl.line(vec2(r.x0, r.y0 + r.h() * f), vec2(r.x1, r.y0 + r.h() * f), 1.0, th.border);
    }
    ui.dl.line(vec2(r.x0, r.y1), vec2(r.x1, r.y0), 1.0, th.text_faint.alpha(0.5));
    let tab = w.tab_mut();
    let (adj, committed_curve) = tab.edit.adjust();
    let mut pts = tab.edit.live_curve.clone().unwrap_or(committed_curve.clone());
    let to_s = |p: (f32, f32)| vec2(r.x0 + p.0 * r.w(), r.y1 - p.1 * r.h());
    let to_p = |v: Vec2| (((v.x - r.x0) / r.w()).clamp(0.0, 1.0), ((r.y1 - v.y) / r.h()).clamp(0.0, 1.0));
    // curve
    let lut = crate::edit::curve_lut(&pts);
    let mut poly = Vec::with_capacity(65);
    for i in 0..=64 {
        let x = i as f32 / 64.0;
        let yv = lut[((x * 255.0).round() as usize).min(255)];
        poly.push(to_s((x, yv)));
    }
    ui.dl.polyline(&poly, ui.sp(2.0), th.accent);
    let resp = ui.interact(r, id("curve"));
    let drag_key = id("curve.drag");
    let mut drag = ui.st.anim.get(&drag_key).map(|v| *v as i32).unwrap_or(-1);
    let m = ui.inp.mouse;
    let hit = pts.iter().position(|p| (to_s(*p) - m).len() < ui.sp(9.0));
    let mut changed = false;
    if resp.pressed {
        match hit {
            Some(i) => drag = i as i32,
            None => {
                let p = to_p(m);
                let idx = pts.iter().position(|q| q.0 > p.0).unwrap_or(pts.len());
                pts.insert(idx, p);
                drag = idx as i32;
                changed = true;
            }
        }
    }
    if resp.right_clicked || (resp.double_clicked && hit.is_some()) {
        if let Some(i) = hit {
            if i != 0 && i != pts.len() - 1 {
                pts.remove(i);
                drag = -1;
                changed = true;
            }
        }
    }
    if resp.dragging && drag >= 0 && (drag as usize) < pts.len() {
        let i = drag as usize;
        let mut p = to_p(m);
        let lo = if i > 0 { pts[i - 1].0 + 0.01 } else { 0.0 };
        let hi = if i + 1 < pts.len() { pts[i + 1].0 - 0.01 } else { 1.0 };
        if i == 0 {
            p.0 = 0.0_f32.max(p.0.min(hi));
        }
        if i == pts.len() - 1 {
            p.0 = p.0.max(lo).min(1.0);
        }
        p.0 = p.0.clamp(lo.min(hi), hi.max(lo));
        if pts[i] != p {
            pts[i] = p;
            changed = true;
        }
    }
    for (i, p) in pts.iter().enumerate() {
        let c = to_s(*p);
        let active = drag == i as i32;
        ui.dl.circle(c, if active { ui.sp(6.0) } else { ui.sp(5.0) }, th.accent);
        ui.dl.circle(c, ui.sp(3.0), Color::WHITE);
    }
    let tab = w.tab_mut();
    if changed {
        tab.edit.live_curve = Some(pts.clone());
    }
    let released = resp.released || (!ui.inp.down(Btn::Left) && tab.edit.live_curve.is_some() && ui.st.active != Some(id("curve")));
    if released {
        drag = -1;
        if let Some(c) = tab.edit.live_curve.take() {
            if c != committed_curve {
                let a = tab.edit.live_adjust.unwrap_or(adj);
                cx.run(move |app, wid| app.edit_push(wid, EditOp::Adjust(a, c)));
            }
        }
    }
    ui.st.anim.insert(drag_key, drag as f32);
}
