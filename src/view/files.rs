//! Dialogs and menus for work on files: renaming, export to JPEG, the menu of
//! the photos selected in the gallery and the progress of background jobs.

use super::overlays::header;
use super::{Cx, clicked_outside, modal_card};
use crate::commands::Command;
use crate::config::Config;
use crate::files::{self, Photo};
use crate::geom::{Rect, Vec2, vec2};
use crate::i18n::{command_name, t, tf};
use crate::media::MediaKind;
use crate::media::folder::file_name;
use crate::ui::{Align, Icon, LAYER_MENU, Ui, id};
use crate::window::{Action, Menu, MenuItem};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

// ---------------------------------------------------------------- rename

pub struct RenameState {
    photos: Vec<Photo>,
    /// The new name, or a pattern for several photos.
    name: String,
    start: String,
    old: Vec<String>,
    names: Vec<String>,
    /// What is in the folders already.
    taken: HashSet<OsString>,
    problem: Option<String>,
}

impl RenameState {
    pub fn new(photos: Vec<Photo>) -> RenameState {
        let old: Vec<String> = photos.iter().map(|p| p.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()).collect();
        let dirs: HashSet<&Path> = photos.iter().filter_map(|p| p.path.parent()).collect();
        let taken = dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| files::key(&e.path())).collect();
        let name = match &old[..] {
            [one] => one.clone(),
            _ => format!("{}_{}", photos[0].path.parent().map(file_name).unwrap_or_default(), "#".repeat(old.len().to_string().len().max(3))),
        };
        let mut s = RenameState { photos, name, start: "1".into(), old, names: Vec::new(), taken, problem: None };
        s.update();
        s
    }

    fn update(&mut self) {
        self.names = if self.photos.len() == 1 {
            vec![self.name.trim().to_string()]
        } else {
            files::pattern_names(&self.name, self.start.parse().unwrap_or(1), &self.old)
        };
        let wrong = if self.name.trim().is_empty() { Some("rename.empty") } else { self.names.iter().find_map(|n| files::check_name(n)) };
        self.problem = wrong.map(|k| t(k).to_string()).or_else(|| {
            let targets = files::rename_targets(&self.photos, &self.names);
            let p = files::rename_conflict(&targets, |p| self.taken.contains(&files::key(p)))?;
            Some(tf("rename.taken", &[&file_name(&p)]))
        });
    }

    fn changes(&self) -> bool {
        self.names != self.old
    }
}

pub fn rename(ui: &mut Ui, cx: &mut Cx, area: Rect, s: &mut RenameState) -> bool {
    let th = ui.th.clone();
    let one = s.photos.len() == 1;
    let card = modal_card(ui, area, ui.sp(480.0), ui.sp(if one { 210.0 } else { 232.0 + 22.0 * s.photos.len().min(5) as f32 }));
    if clicked_outside(ui, card) {
        return false;
    }
    let title = if one { t("rename.title").to_string() } else { tf("rename.titleMany", &[&s.photos.len().to_string()]) };
    let (body, close) = header(ui, card, &title);
    if close {
        return false;
    }
    let pad = ui.sp(22.0);
    let (x, wdt) = (body.x0 + pad, body.w() - pad * 2.0);
    let mut y = body.y0 + ui.sp(4.0);
    let fh = ui.sp(34.0);
    let gap = ui.sp(12.0);
    let label = |ui: &mut Ui, x: f32, y: f32, w: f32, text: &str| {
        let f = ui.font(12.5);
        ui.text_in(Rect::from_xywh(x, y, w, ui.sp(20.0)), text, f, ui.th.text_dim, Align::Start);
    };
    let mut submitted;
    let cancelled;
    let changed;
    if one {
        let ext = s.photos[0].path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let ew = ui.layout(&ext, ui.font(14.0)).w + ui.sp(8.0);
        let r = ui.text_field(Rect::from_xywh(x, y, wdt - ew, fh), id("rename.name"), &mut s.name, "");
        ui.text_in(Rect::from_xywh(x + wdt - ew + ui.sp(6.0), y, ew, fh), &ext, ui.font(14.0), th.text_dim, Align::Start);
        (submitted, cancelled, changed) = (r.submitted, r.cancelled, r.changed);
        y += fh + ui.sp(8.0);
        if let Some(b) = &s.photos[0].pair {
            label(ui, x, y, wdt, &tf("rename.withPair", &[&file_name(b)]));
        }
    } else {
        let sw = ui.sp(110.0);
        label(ui, x, y, wdt - sw - gap, t("rename.pattern"));
        label(ui, x + wdt - sw, y, sw, t("rename.start"));
        y += ui.sp(24.0);
        let a = ui.text_field(Rect::from_xywh(x, y, wdt - sw - gap, fh), id("rename.name"), &mut s.name, "");
        let b = ui.text_field(Rect::from_xywh(x + wdt - sw, y, sw, fh), id("rename.start"), &mut s.start, "1");
        s.start.retain(|c| c.is_ascii_digit());
        s.start.truncate(8);
        (submitted, cancelled, changed) = (a.submitted || b.submitted, a.cancelled || b.cancelled, a.changed || b.changed);
        y += fh + ui.sp(6.0);
        label(ui, x, y, wdt, t("rename.hint"));
        y += ui.sp(30.0);
        // the first ones and the last
        let n = s.photos.len();
        let lines: Vec<Option<usize>> = if n <= 5 { (0..n).map(Some).collect() } else { vec![Some(0), Some(1), Some(2), None, Some(n - 1)] };
        for i in lines {
            let r = Rect::from_xywh(x, y, wdt, ui.sp(22.0));
            match i {
                Some(i) => {
                    let ext = s.photos[i].path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                    let half = (wdt - ui.sp(30.0)) / 2.0;
                    let (l, m) = (Rect::new(r.x0, r.y0, r.x0 + half, r.y1), Rect::new(r.x0 + half, r.y0, r.x1 - half, r.y1));
                    ui.text_in(l, &file_name(&s.photos[i].path), ui.font(12.5), th.text_dim, Align::Start);
                    ui.text_in(m, "→", ui.font(12.5), th.text_faint, Align::Center);
                    ui.text_in(Rect::new(r.x1 - half, r.y0, r.x1, r.y1), &format!("{}{ext}", s.names[i]), ui.font(12.5), th.text, Align::Start);
                }
                None => {
                    ui.text_in(r, "…", ui.font(12.5), th.text_faint, Align::Start);
                }
            }
            y += ui.sp(22.0);
        }
    }
    if changed {
        s.update();
        // the names above are from before this
        ui.st.wants_redraw = true;
    }
    if cancelled {
        return false;
    }
    let bw = ui.sp(150.0);
    let bh = ui.sp(34.0);
    let br = Rect::from_xywh(card.x1 - bw - pad, card.y1 - bh - ui.sp(20.0), bw, bh);
    if let Some(p) = &s.problem {
        ui.text_in(Rect::new(x, br.y0, br.x0 - gap, br.y1), p, ui.font(12.5), th.danger, Align::Start);
    }
    submitted |= ui.button(br, id("rename.go"), t("rename.go"), s.problem.is_none()).clicked;
    if submitted && s.problem.is_none() {
        if s.changes() {
            let (list, names) = (std::mem::take(&mut s.photos), std::mem::take(&mut s.names));
            cx.run(move |app, wid| app.start_rename(wid, list, names));
        }
        return false;
    }
    true
}

// ---------------------------------------------------------------- export

pub struct JpegState {
    photos: Vec<Photo>,
    dir: PathBuf,
    quality: f32,
    /// Longest side; empty = as it is.
    side: String,
    raw: bool,
    pairs: bool,
    /// One of the photos has unsaved edits.
    edited: bool,
}

const SIDES: [u32; 5] = [0, 4096, 2560, 1920, 1280];

impl JpegState {
    pub fn new(photos: Vec<Photo>, c: &Config, edited: bool) -> JpegState {
        let raw = |p: &PathBuf| crate::media::kind_of(p) == Some(MediaKind::Raw);
        JpegState {
            // beside the photos, so they don't mix with them
            dir: photos[0].path.parent().unwrap_or(Path::new("")).join("JPEG"),
            quality: c.export_quality.clamp(40, 100) as f32,
            side: if c.export_side == 0 { String::new() } else { c.export_side.to_string() },
            raw: c.export_raw,
            pairs: photos.iter().any(|p| !raw(&p.path) && p.pair.as_ref().is_some_and(raw)),
            edited,
            photos,
        }
    }
}

pub fn jpeg(ui: &mut Ui, cx: &mut Cx, area: Rect, s: &mut JpegState) -> bool {
    let th = ui.th.clone();
    let extra = if s.pairs { 38.0 } else { 0.0 } + if s.edited { 26.0 } else { 0.0 };
    let card = modal_card(ui, area, ui.sp(520.0), ui.sp(342.0 + extra));
    if clicked_outside(ui, card) {
        return false;
    }
    let title = match &s.photos[..] {
        [one] => tf("jpeg.titleOne", &[&file_name(&one.path)]),
        list => tf("jpeg.title", &[&list.len().to_string()]),
    };
    let (body, close) = header(ui, card, &title);
    if close {
        return false;
    }
    let pad = ui.sp(22.0);
    let (x, wdt) = (body.x0 + pad, body.w() - pad * 2.0);
    let mut y = body.y0 + ui.sp(4.0);
    let line = ui.sp(20.0);
    // size
    ui.text_in(Rect::from_xywh(x, y, wdt, line), t("jpeg.side"), ui.font(12.5), th.text_dim, Align::Start);
    y += ui.sp(24.0);
    let fw = ui.sp(100.0);
    let h = ui.sp(32.0);
    let now: u32 = s.side.parse().unwrap_or(0);
    let labels: Vec<String> = SIDES.iter().map(|v| if *v == 0 { t("jpeg.original").to_string() } else { v.to_string() }).collect();
    let labels: Vec<&str> = labels.iter().map(|l| l.as_str()).collect();
    let current = SIDES.iter().position(|v| *v == now).unwrap_or(usize::MAX);
    if let Some(i) = ui.segmented(Rect::from_xywh(x, y, wdt - fw - ui.sp(10.0), h), id("jpeg.sides"), &labels, current) {
        s.side = if SIDES[i] == 0 { String::new() } else { SIDES[i].to_string() };
    }
    let f = ui.text_field(Rect::from_xywh(x + wdt - fw, y, fw, h), id("jpeg.side"), &mut s.side, t("jpeg.custom"));
    s.side.retain(|c| c.is_ascii_digit());
    s.side.truncate(5);
    if f.cancelled {
        return false;
    }
    y += h + ui.sp(16.0);
    // quality
    ui.text_in(Rect::from_xywh(x, y, wdt, line), &format!("{}: {:.0}", t("jpeg.quality"), s.quality), ui.font(12.5), th.text_dim, Align::Start);
    y += ui.sp(22.0);
    ui.slider(Rect::from_xywh(x, y, wdt, ui.sp(24.0)), id("jpeg.quality"), &mut s.quality, 40.0, 100.0);
    s.quality = s.quality.round();
    y += ui.sp(38.0);
    if s.pairs {
        ui.toggle(Rect::from_xywh(x, y, wdt, ui.sp(30.0)), id("jpeg.raw"), &mut s.raw, t("jpeg.raw"));
        y += ui.sp(38.0);
    }
    // where to
    let pick = t("jpeg.change");
    let pw = ui.layout(pick, ui.font(13.0)).w + ui.sp(28.0);
    ui.text_in(Rect::from_xywh(x, y, wdt, line), t("jpeg.folder"), ui.font(12.5), th.text_dim, Align::Start);
    y += ui.sp(22.0);
    let dr = Rect::from_xywh(x, y, wdt - pw - ui.sp(10.0), h);
    let path = shorten(ui, &s.dir.to_string_lossy(), dr.w());
    ui.text_in(dr, &path, ui.font(13.5), th.text, Align::Start);
    if ui.button(Rect::from_xywh(x + wdt - pw, y, pw, h), id("jpeg.change"), pick, false).clicked {
        let start = s.dir.ancestors().find(|d| d.is_dir()).map(|d| d.to_path_buf());
        if let Some(d) = crate::batch::pick_folder(t("jpeg.folder"), start) {
            s.dir = d;
        }
    }
    y += h + ui.sp(8.0);
    if s.edited {
        ui.text_in(Rect::from_xywh(x, y, wdt, line), t("jpeg.edited"), ui.font(12.5), th.danger, Align::Start);
    }
    let bw = ui.sp(150.0);
    let bh = ui.sp(34.0);
    let br = Rect::from_xywh(card.x1 - bw - pad, card.y1 - bh - ui.sp(20.0), bw, bh);
    if ui.button(br, id("jpeg.go"), t("export.start"), true).clicked || f.submitted {
        let side = s.side.parse().unwrap_or(0);
        cx.config.export_quality = s.quality as u8;
        cx.config.export_side = side;
        if s.pairs {
            cx.config.export_raw = s.raw;
        }
        cx.config_changed = true;
        let (list, dir, q, raw) = (std::mem::take(&mut s.photos), s.dir.clone(), s.quality as u8, s.raw);
        cx.run(move |app, wid| app.start_export(wid, list, dir, q, Some(side).filter(|v| *v > 0), raw));
        return false;
    }
    true
}

/// A path that doesn't fit loses its beginning.
fn shorten(ui: &mut Ui, s: &str, width: f32) -> String {
    let st = ui.font(13.5);
    let mut from = 0;
    loop {
        let text = if from == 0 { s.to_string() } else { format!("…{}", s.chars().skip(from).collect::<String>()) };
        if ui.layout(&text, st).w <= width || from + 8 >= s.chars().count() {
            return text;
        }
        from += 4;
    }
}

// ---------------------------------------------------------------- menu

/// What can be done with the photos selected in the gallery.
pub fn open_selection_menu(app: &mut crate::app::App, wid: winit::window::WindowId, pos: Vec2) {
    let list = app.selection(wid);
    let rejected = !app.rejected(wid).is_empty();
    let keymap = &app.keymap;
    let k = |c| keymap.first_key(c);
    let item = |c: Command, icon: Option<Icon>| MenuItem::cmd(command_name(c), k(c), icon, c);
    let mut items = Vec::new();
    if !list.is_empty() {
        let photos = list.iter().any(|p| crate::media::marks::supported(&p.path));
        items.push(MenuItem::Header(match &list[..] {
            [one] => file_name(&one.path),
            _ => tf("files.selected", &[&list.len().to_string()]),
        }));
        if let [one] = &list[..] {
            let p = one.path.clone();
            items.push(MenuItem::act(t("files.open"), Some(Icon::Image), Action::run(move |app, wid| app.open_from_gallery(wid, p, crate::app::OpenTarget::Replace))));
            let p = one.path.clone();
            items.push(MenuItem::act(t("ctx.reveal"), Some(Icon::Folder), Action::run(move |_, _| crate::platform::reveal_in_file_manager(&p))));
        } else if photos {
            items.push(item(Command::Compare, Some(Icon::Compare)));
        }
        if photos {
            items.push(MenuItem::Separator);
            items.push(item(Command::Pick, Some(Icon::Flag)));
            items.push(item(Command::Reject, Some(Icon::FlagX)));
            items.push(item(Command::Unflag, None));
            items.push(MenuItem::Separator);
            items.push(item(Command::CopyAdjust, Some(Icon::Sliders)));
            if app.copied.is_some() {
                items.push(item(Command::PasteAdjust, None));
            }
            if list.iter().any(|p| p.files().any(|f| app.marks.get(f).edits)) {
                items.push(item(Command::ResetAdjust, None));
            }
        }
        items.push(MenuItem::Separator);
        let all: Vec<PathBuf> = list.iter().flat_map(|p| p.files().cloned()).collect();
        items.push(MenuItem::act(
            t(if all.len() == 1 { "ctx.copyFile" } else { "files.toClipboard" }),
            Some(Icon::Copy),
            Action::run(move |app, wid| match crate::platform::copy_files(&all) {
                Ok(()) => app.toast(wid, t("toast.copied"), false),
                Err(e) => app.toast(wid, e, true),
            }),
        ));
        file_items(&mut items, photos, &k);
        items.push(MenuItem::Separator);
    }
    if !list.is_empty() {
        items.push(MenuItem::cmd(t("ctx.delete"), k(Command::Delete), Some(Icon::Trash), Command::Delete));
    }
    if rejected {
        items.push(item(Command::DeleteRejected, Some(Icon::Trash)));
    }
    if !list.is_empty() || rejected {
        items.push(MenuItem::Separator);
    }
    items.push(item(Command::SelectAll, None));
    let Some(w) = app.windows.get_mut(&wid) else { return };
    w.menu = Some(Menu { pos, items, opened: Instant::now(), scroll: 0.0 });
    w.request_redraw();
}

/// Copy, move, rename and export, for every menu about photos.
pub fn file_items(items: &mut Vec<MenuItem>, photos: bool, k: &dyn Fn(Command) -> String) {
    let mut add = |c: Command, icon| items.push(MenuItem::cmd(command_name(c), k(c), icon, c));
    add(Command::CopyTo, None);
    add(Command::MoveTo, None);
    add(Command::Rename, None);
    if photos {
        add(Command::Export, Some(Icon::Save));
    }
}

// ---------------------------------------------------------------- progress

/// The job in work, in a corner of the window.
pub fn job_notice(ui: &mut Ui, cx: &mut Cx, area: Rect) {
    let Some(j) = cx.jobs.first() else { return };
    let since = j.started.elapsed();
    if since < crate::batch::SHOW_AFTER {
        let at = j.started + crate::batch::SHOW_AFTER;
        ui.st.wake_at = Some(ui.st.wake_at.map_or(at, |t| t.min(at)));
        return;
    }
    let th = ui.th.clone();
    ui.layer = LAYER_MENU;
    let pad = ui.sp(14.0);
    let text = tf("job.progress", &[t(crate::batch::title(j.what)), &j.done.to_string(), &j.total.to_string()]);
    let stop = t("update.cancel");
    let bw = ui.layout(stop, ui.font(13.0)).w + ui.sp(26.0);
    let wdt = (ui.layout(&text, ui.font(13.5).bold()).w + pad * 2.0).max(ui.sp(280.0));
    let r = Rect::from_xywh(area.x1 - wdt - pad, area.y1 - ui.sp(92.0) - pad, wdt, ui.sp(92.0)).round();
    ui.block(r);
    ui.dl.shadow(r.translate(vec2(0.0, 2.0)), ui.sp(10.0), ui.sp(18.0), th.shadow.alpha(0.6));
    ui.dl.rect_border(r, th.surface, ui.sp(10.0), 1.0, th.border);
    ui.text_in(Rect::new(r.x0 + pad, r.y0 + pad, r.x1 - pad, r.y0 + pad + ui.sp(20.0)), &text, ui.font(13.5).bold(), th.text, Align::Start);
    let bh = ui.sp(30.0);
    let b = Rect::from_xywh(r.x1 - pad - bw, r.y1 - pad - bh, bw, bh);
    // renaming is all or nothing
    let whole = j.what == files::What::Rename;
    let stopping = j.cancel.load(std::sync::atomic::Ordering::Relaxed);
    if !whole && !stopping && ui.button(b, id("job.stop"), stop, false).clicked {
        cx.run(|app, _| {
            if let Some(j) = app.jobs.first() {
                j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }
    let bar = Rect::new(r.x0 + pad, b.center().y - ui.sp(2.0), b.x0 - pad, b.center().y + ui.sp(2.0));
    ui.dl.rect(bar, th.border, ui.sp(2.0));
    ui.dl.rect(Rect::new(bar.x0, bar.y0, bar.x0 + bar.w() * j.done as f32 / j.total.max(1) as f32, bar.y1), th.accent, ui.sp(2.0));
}

