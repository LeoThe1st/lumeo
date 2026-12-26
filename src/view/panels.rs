//! Right-side panels: file information and colour/tone adjustments.

use super::Cx;
use crate::commands::Command;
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
        SidePanel::Adjust => adjust_panel(ui, cx, w, body, resp.hovered),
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
                let decoder = if matches!(st.hwdec.as_str(), "" | "no") { t("info.decoder.cpu").into() } else { st.hwdec.clone() };
                rows.push((t("info.decoder").into(), decoder));
                rows.push((t("info.output").into(), t(if m.player.on_gpu() { "info.output.gpu" } else { "info.output.memory" }).into()));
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

/// Bring the histogram up to date with the open photo and its corrections.
/// The old one stays on screen until the new one is ready.
fn refresh_histogram(cx: &mut Cx, w: &mut Win) {
    use std::hash::{Hash, Hasher};
    let Some(img) = w.tab().image() else {
        w.histogram = Default::default();
        return;
    };
    let samples = img.display.samples.clone();
    let (adj, curve) = w.tab().edit.adjust();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::sync::Arc::as_ptr(&samples).hash(&mut h);
    w.tab().path.hash(&mut h);
    for v in [adj.exposure, adj.contrast, adj.saturation, adj.gamma, adj.temperature, adj.tint, adj.highlights, adj.shadows] {
        v.to_bits().hash(&mut h);
    }
    curve.iter().for_each(|p| (p.0.to_bits(), p.1.to_bits()).hash(&mut h));
    let key = h.finish();
    let st = &mut w.histogram;
    if st.busy || (st.key == key && st.data.is_some()) {
        return;
    }
    st.busy = true;
    let window = cx.wid;
    cx.loader.spawn_io(move || {
        let data = crate::media::histogram::compute(&samples, &adj, &curve);
        Some(crate::media::loader::Msg::Histogram { window, key, data })
    });
}

fn draw_histogram(ui: &mut Ui, w: &Win, r: Rect) {
    let Some(h) = &w.histogram.data else { return };
    let r = r.round();
    let c = [Color::rgb(0.86, 0.26, 0.24), Color::rgb(0.25, 0.70, 0.32), Color::rgb(0.26, 0.45, 0.95)];
    let n = r.w().max(1.0) as usize;
    for px in 0..n {
        let from = px * 256 / n;
        let to = ((px + 1) * 256).div_ceil(n).clamp(from + 1, 256);
        let top = |k: usize| h.bins[k][from..to].iter().copied().fold(0.0, f32::max);
        // where the channels overlap the colours add up to grey
        let mut v = [(top(0), c[0]), (top(1), c[1]), (top(2), c[2])];
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let two = Color::rgb((v[1].1.r + v[2].1.r) * 0.75, (v[1].1.g + v[2].1.g) * 0.75, (v[1].1.b + v[2].1.b) * 0.75);
        let mut y1 = r.y1;
        for (h, col) in [(v[0].0, Color::rgb(0.62, 0.62, 0.64)), (v[1].0, two), (v[2].0, v[2].1)] {
            let y0 = (r.y1 - h * r.h()).round();
            if y0 < y1 {
                let x = r.x0 + px as f32;
                ui.dl.rect(Rect::new(x, y0, x + 1.0, y1), col.alpha(0.85), 0.0);
                y1 = y0;
            }
        }
    }
}

/// Shares of crushed and blown pixels; a click shows where they are.
fn clipping_row(ui: &mut Ui, cx: &mut Cx, w: &Win, r: Rect) {
    let th = ui.th.clone();
    let Some(h) = &w.histogram.data else { return };
    let sides = [(h.crushed, "histogram.shadows", Color::rgb(0.35, 0.55, 1.0), Align::Start), (h.blown, "histogram.highlights", super::marks::RED, Align::End)];
    for (i, (share, key, col, align)) in sides.into_iter().enumerate() {
        let pc = share * 100.0;
        let text = if pc > 0.0 && pc < 0.1 { format!("{} <0.1%", t(key)) } else { format!("{} {pc:.1}%", t(key)) };
        let l = ui.layout(&text, ui.font(11.5));
        let x = if align == Align::Start { r.x0 } else { r.x1 - l.w - ui.sp(12.0) };
        let br = Rect::from_xywh(x, r.y0, l.w + ui.sp(12.0), r.h());
        let resp = ui.interact(br, id(("hist.clip", i)));
        if w.clipping {
            ui.dl.rect(br, th.accent.alpha(0.18), ui.sp(5.0));
        } else if resp.hovered {
            ui.dl.rect(br, th.hover, ui.sp(5.0));
        }
        ui.text_in(br, &text, ui.font(11.5), if pc >= 0.05 { col } else { th.text_faint }, Align::Center);
        ui.tooltip(&resp, &cx.tip(t("histogram.tip"), Command::Clipping));
        if resp.clicked {
            cx.cmd(Command::Clipping);
        }
    }
}

/// Histogram with the clipping row under it. Returns the rest of `r`.
fn histogram(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect) -> Rect {
    let th = ui.th.clone();
    refresh_histogram(cx, w);
    let (top, rest) = r.split_top(ui.sp(122.0));
    let inner = top.shrink2(ui.sp(16.0), ui.sp(2.0));
    let (hr, row) = inner.split_top(ui.sp(88.0));
    ui.dl.rect_border(hr, th.canvas.alpha(0.6), ui.sp(6.0), 1.0, th.border);
    draw_histogram(ui, w, hr.shrink(ui.sp(4.0)));
    clipping_row(ui, cx, w, Rect::from_xywh(row.x0, row.y0 + ui.sp(4.0), row.w(), ui.sp(20.0)));
    rest
}

fn info_panel(ui: &mut Ui, cx: &mut Cx, w: &mut Win, mut r: Rect, hovered: bool) {
    let th = ui.th.clone();
    if w.tab().image().is_some() && r.h() > ui.sp(260.0) {
        r = histogram(ui, cx, w, r);
    }
    if let Some(p) = w.tab().path.clone().filter(|p| crate::media::marks::supported(p)) {
        let (row, rest) = r.split_top(ui.sp(34.0));
        r = rest;
        if let Some(c) = super::marks::bar(ui, cx, row.x0 + ui.sp(13.0), row.center().y, ("info.mark", 0), super::marks::current(cx, w, &p), false) {
            cx.run(move |app, wid| app.mark_selected(wid, c));
        }
    }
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
    scroll -= ui.touch_scroll(r);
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
    SliderDef { key: "edit.sharpness", min: 0.0, max: 1.0, get: |a| a.sharpness, set: |a, v| a.sharpness = v, default: 0.0 },
    SliderDef { key: "edit.noise", min: 0.0, max: 1.0, get: |a| a.noise, set: |a, v| a.noise = v, default: 0.0 },
];

fn adjust_panel(ui: &mut Ui, cx: &mut Cx, w: &mut Win, r: Rect, hovered: bool) {
    let th = ui.th.clone();
    if w.tab().image().is_none() {
        ui.text_in(r.shrink(ui.sp(16.0)), t("edit.adjustHdrOnly"), ui.font(12.5), th.text_dim, Align::Start);
        return;
    }
    // in a low window the histogram goes next to the curve or behind it
    let roomy = r.h() > ui.sp(777.0);
    let r = if roomy { histogram(ui, cx, w, r) } else { r };
    // in a very low one everything scrolls
    let total = ui.sp(if w.tab().is_raw() { 548.0 } else { 532.0 });
    let scroll_id = id("adj.scroll");
    let mut scroll = 0.0;
    let low = total > r.h();
    let shown = r;
    if low {
        scroll = *ui.st.anim.get(&scroll_id).unwrap_or(&0.0);
        if hovered {
            scroll -= ui.inp.wheel.y * ui.sp(40.0);
        }
        scroll = scroll.clamp(0.0, total - r.h());
    }
    let r = Rect::from_xywh(r.x0, r.y0 - scroll, r.w(), r.h().max(total));
    ui.dl.push_clip(shown);
    ui.limit = Some(shown);
    let pad = ui.sp(16.0);
    let inner = r.shrink2(pad, 0.0);
    let mut y = r.y0 + ui.sp(6.0);
    let tab = w.tab_mut();
    let (mut adj, curve) = tab.edit.adjust();
    let mut commit = false;
    let mut live = false;
    let pitch = ui.sp(if roomy { 41.0 } else { 36.0 });
    // the last two, sharpness and noise, share a row
    let col = (inner.w() - ui.sp(16.0)) / 2.0;
    for (i, s) in SLIDERS.iter().enumerate() {
        let pair = (i + 2).checked_sub(SLIDERS.len());
        let (x, width) = pair.map_or((inner.x0, inner.w()), |c| (inner.x0 + c as f32 * (col + ui.sp(16.0)), col));
        let label_r = Rect::from_xywh(x, y, width, ui.sp(20.0));
        let mut v = (s.get)(&adj);
        ui.text_in(label_r, t(s.key), ui.font(12.5), th.text_dim, Align::Start);
        ui.text_in(label_r, &if s.min < 0.0 { format!("{v:+.2}") } else { format!("{v:.2}") }, ui.font(12.0), th.text_faint, Align::End);
        let sr = Rect::from_xywh(x + ui.sp(4.0), y + ui.sp(if roomy { 17.0 } else { 15.0 }), width - ui.sp(8.0), ui.sp(20.0));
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
        if pair != Some(0) {
            y += pitch;
        }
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
    let raw = w.tab().is_raw();
    let below = if raw { 150.0 } else { 134.0 };
    let side = inner.w().min(r.y1 - y - ui.sp(below)).max(ui.sp(60.0));
    let cr = Rect::from_xywh(inner.x0, y, side, side);
    if !roomy {
        refresh_histogram(cx, w);
        let beside = Rect::new(cr.x1 + ui.sp(10.0), cr.y0, inner.x1, cr.y1);
        if beside.w() > ui.sp(150.0) {
            let hr = Rect::new(beside.x0, beside.y0, beside.x1, beside.y1 - ui.sp(24.0));
            ui.dl.rect_border(hr, th.canvas.alpha(0.6), ui.sp(6.0), 1.0, th.border);
            draw_histogram(ui, w, hr.shrink(ui.sp(3.0)));
            clipping_row(ui, cx, w, Rect::new(beside.x0, beside.y1 - ui.sp(20.0), beside.x1, beside.y1));
        } else {
            draw_histogram(ui, w, cr.shrink(ui.sp(2.0)));
        }
    }
    curve_editor(ui, cx, w, cr);
    // too small on screen to tell
    let tab = w.tab();
    let unseen = adj.has_detail() && tab.display_size().is_some_and(|(iw, ih)| tab.view.effective(iw, ih, w.content_rect) < 0.7);
    y = cr.y1 + ui.sp(6.0);
    ui.text_in(Rect::from_xywh(inner.x0, y, inner.w(), ui.sp(18.0)), t(if unseen { "edit.detailHint" } else { "edit.curveHint" }), ui.font(11.0), if unseen { th.accent } else { th.text_faint }, Align::Start);
    if raw {
        y += ui.sp(16.0);
        ui.text_in(Rect::from_xywh(inner.x0, y, inner.w(), ui.sp(18.0)), t("edit.kept"), ui.font(11.0), th.text_faint, Align::Start);
    }
    y += ui.sp(26.0);

    // buttons
    let bw = (inner.w() - ui.sp(8.0)) / 2.0;
    let bh = ui.sp(32.0);
    for (i, (key, c)) in [("adjust.copy", Command::CopyAdjust), ("adjust.paste", Command::PasteAdjust)].into_iter().enumerate() {
        let br = Rect::from_xywh(inner.x0 + i as f32 * (bw + ui.sp(8.0)), y, bw, bh);
        let resp = ui.button(br, id(("adj.carry", i)), t(key), false);
        ui.tooltip(&resp, &cx.tip(&crate::i18n::command_name(c), c));
        if resp.clicked {
            cx.cmd(c);
        }
    }
    y += bh + ui.sp(8.0);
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
    ui.limit = None;
    ui.dl.pop_clip();
    if low {
        let to = ui.vscrollbar(shown, id("adj.sb"), scroll, total);
        ui.st.anim.insert(scroll_id, to);
        if to != scroll {
            ui.st.wants_redraw = true;
        }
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
