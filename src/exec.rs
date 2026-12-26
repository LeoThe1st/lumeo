//! Command execution.

use crate::app::{App, OpenTarget};
use crate::commands::Command;
use crate::config::{ReadingLayout as RL, ThemePref};
use crate::edit::{EditMode, EditOp};
use crate::geom::{Rect, vec2};
use crate::media::tracks::{TrackKind, chapter_step, next_track};
use crate::i18n::{t, tf};
use crate::media::folder::{SortKey, SortMode};
use crate::media::loader::{Msg, PRIO_CURRENT};
use crate::media::marks::Change;
use crate::media::{MediaKind, kind_of};
use crate::tab::{Content, ImageContent, Tab};
use crate::window::{
    ConfirmState, ExportState, GalleryState, Overlay, PaletteMode, PaletteState, ShortcutsState, SidePanel,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::window::WindowId;

pub fn media_filter_exts() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = Vec::new();
    v.extend_from_slice(crate::media::IMAGE_EXTS);
    v.extend_from_slice(crate::media::RAW_EXTS);
    v.extend_from_slice(crate::media::VIDEO_EXTS);
    v.extend_from_slice(crate::media::AUDIO_EXTS);
    v
}

pub fn open_palette(app: &mut App, wid: WindowId, mode: PaletteMode) {
    let Some(w) = app.windows.get_mut(&wid) else { return };
    w.open_dialog(Overlay::Palette(PaletteState {
        mode,
        query: String::new(),
        selected: 0,
        scroll: 0.0,
        items: Vec::new(),
        dirty: true,
        pool: Vec::new(),
        pool_serial: 0,
        pool_ready: false,
    }));
    w.ui.focus_requested = Some(crate::ui::id("palette.query"));
    crate::view::palette::start_pool(app, wid);
}

pub fn open_gallery(app: &mut App, wid: WindowId, folder: Option<PathBuf>) {
    let Some(_w) = app.windows.get_mut(&wid) else { return };
    let key = format!("{:?}{}", folder, Instant::now().elapsed().as_nanos());
    // start on the file being viewed when it is in the listed folder
    let current = app.windows.get(&wid).and_then(|w| w.tab().path.clone());
    let selected = match &folder {
        Some(dir) => current.filter(|p| p.parent() == Some(dir.as_path())),
        None => current,
    };
    let mut g = GalleryState {
        folder: folder.clone(),
        query: String::new(),
        scroll: 0.0,
        nav: Default::default(),
        subfolders: Vec::new(),
        loading: true,
        key: key.clone(),
        selected,
        picked: Vec::new(),
    };
    // the same photos as in the tab the gallery is opened from
    if let Some(w) = app.windows.get(&wid).filter(|w| w.tab().nav.dir == folder) {
        g.nav.filter = w.tab().nav.filter;
    }
    match &folder {
        None => {
            let known = app.config.recent.iter().filter(|r| r.path.exists());
            g.nav.all = known.filter_map(|r| crate::media::folder::Entry::from_path(&r.path)).collect();
            g.nav.filter = Default::default();
            g.nav.refresh(false, &app.marks, None);
            app.load_marks(g.nav.all.clone());
            g.loading = false;
        }
        Some(dir) => {
            g.subfolders = crate::media::folder::list_subfolders(dir);
            let dir = dir.clone();
            let sort = app.config.sort;
            let k = key.clone();
            app.sh.as_ref().unwrap().loader.spawn_io(move || {
                let l = crate::media::folder::list_sorted(&dir, sort);
                Some(crate::media::loader::Msg::Gallery { key: k, items: l.entries })
            });
        }
    }
    let w = app.windows.get_mut(&wid).unwrap();
    w.behind = None;
    w.overlay = Overlay::Gallery(g);
    w.request_redraw();
}

fn zoom_to(app: &mut App, wid: WindowId, z: Option<f32>) {
    app.fit_window_to_media(wid, z);
}

fn set_sort(app: &mut App, wid: WindowId, key: Option<SortKey>) {
    match key {
        Some(k) => app.config.sort = SortMode { key: k, desc: app.config.sort.desc && app.config.sort.key == k },
        None => app.config.sort.desc = !app.config.sort.desc,
    }
    app.mark_config();
    // re-sort the current tab
    let sort = app.config.sort;
    let pairs = app.config.pair_raw;
    let Some(w) = app.windows.get_mut(&wid) else { return };
    let tab = w.tab_mut();
    if tab.nav.custom {
        crate::media::folder::sort_entries(&mut tab.nav.all, sort, None);
    } else if let Some(dir) = tab.nav.dir.clone() {
        let l = crate::media::folder::list_sorted(&dir, sort);
        tab.nav.all = l.entries;
        tab.nav.explorer = l.explorer;
    }
    tab.nav.refresh(pairs, &app.marks, tab.path.as_deref());
    w.filmstrip_target = w.tab().nav.index;
    let name = match sort.key {
        SortKey::Explorer => t("sort.explorer"),
        SortKey::Name => t("sort.name"),
        SortKey::Modified => t("sort.modified"),
        SortKey::Created => t("sort.created"),
        SortKey::Size => t("sort.size"),
        SortKey::Type => t("sort.type"),
    };
    let s = if sort.desc { format!("{name} ↓") } else { format!("{name} ↑") };
    w.toast_keyed(s, false, Some("sort"));
    w.request_redraw();
}

pub fn close_tab(app: &mut App, wid: WindowId, idx: usize) {
    let Some(w) = app.windows.get_mut(&wid) else { return };
    if idx >= w.tabs.len() {
        return;
    }
    if w.tabs[idx].edit.dirty() {
        let yes = crate::window::Action::run(move |app, wid| {
            if let Some(w) = app.windows.get_mut(&wid) {
                if let Some(t) = w.tabs.get_mut(idx) {
                    t.edit.reset();
                }
            }
            close_tab(app, wid, idx);
        });
        w.overlay = Overlay::Confirm(ConfirmState { text: t("confirm.discard").into(), yes: Some(yes) });
        return;
    }
    let tab = w.tabs.remove(idx);
    if let Some(p) = tab.path {
        app.closed_tabs.push(p);
    }
    let w = app.windows.get_mut(&wid).unwrap();
    if w.tabs.is_empty() {
        w.tabs.push(Tab::new());
        w.active = 0;
        if app.windows.len() > 1 {
            app.quit_window(wid);
            return;
        }
    } else if w.active > idx || w.active >= w.tabs.len() {
        w.active = w.active.saturating_sub(1).min(w.tabs.len() - 1);
    }
    let a = app.windows[&wid].active;
    app.switch_tab(wid, a);
}

fn copy_image(app: &mut App, wid: WindowId) {
    let Some(w) = app.windows.get_mut(&wid) else { return };
    let tab = w.tab();
    if let Some(img) = tab.image() {
        // Pixels may have to be decoded again: do the work off the UI thread.
        let d = img.display.clone();
        let frame = img.frame.min(d.frames.len().saturating_sub(1));
        let (adj, curve) = tab.edit.adjust();
        let sel = tab.edit.selection;
        app.sh().loader.spawn(PRIO_CURRENT, move || {
            let result = d.with_pixels().and_then(|d| {
                let crop = sel.and_then(|s| {
                    let (x, y) = (s.x0.max(0.0) as u32, s.y0.max(0.0) as u32);
                    let (x1, y1) = ((s.x1 as u32).min(d.width), (s.y1 as u32).min(d.height));
                    (x1 > x && y1 > y).then(|| EditOp::Crop { x, y, w: x1 - x, h: y1 - y })
                });
                let one = |px| crate::media::decode::Frame { px, delay_ms: 0 };
                let px = d.frames[frame].px.clone();
                let part = match crop {
                    Some(op) => {
                        let still = crate::media::decode::Decoded::new(d.width, d.height, vec![one(px)], d.info.clone(), false);
                        crate::edit::apply_ops(&still, &[op])?
                    }
                    None => crate::media::decode::Decoded::new(d.width, d.height, vec![one(px)], d.info.clone(), false),
                };
                let (w0, h0) = (part.width, part.height);
                let mut rgba = Arc::unwrap_or_clone(crate::edit::corrected(&part.frames[0].px, w0, &adj, &curve).rgba8());
                // the clipboard carries no profile: others expect sRGB
                if let Some(c) = &d.info.color {
                    crate::color::to_srgb(c, &mut rgba);
                }
                crate::platform::set_clipboard_image(w0, h0, &rgba)
            });
            Some(match result {
                Ok(()) => Msg::Toast { text: t("toast.copied").to_string(), error: false },
                Err(e) => Msg::Toast { text: e, error: true },
            })
        });
    } else if let Some(p) = tab.path.clone() {
        match crate::platform::copy_files(&[p]) {
            Ok(()) => w.toast(t("toast.copied"), false),
            Err(e) => w.toast(e, true),
        }
    }
}

fn paste(app: &mut App, wid: WindowId) {
    let files = crate::platform::clipboard_files();
    if !files.is_empty() {
        app.open_paths(wid, files, OpenTarget::NewTab);
        return;
    }
    if let Some((w0, h0, rgba)) = crate::platform::get_clipboard_image() {
        let d = crate::media::decode::Decoded::new(
            w0,
            h0,
            vec![crate::media::decode::Frame { px: crate::media::decode::Pixels::U8(Arc::new(rgba)), delay_ms: 0 }],
            crate::media::decode::ImageInfo { format: "Clipboard".into(), bit_depth: "8".into(), ..Default::default() },
            false,
        );
        let w = app.windows.get_mut(&wid).unwrap();
        let mut tab = Tab::new();
        tab.kind = Some(MediaKind::Image);
        tab.virtual_name = Some(format!("{} {}", t("toast.pasted"), w0) + &format!("×{h0}"));
        tab.content = Content::Image(ImageContent::new(Arc::new(d)));
        let empty = w.tab().path.is_none() && matches!(w.tab().content, Content::Empty);
        if empty {
            let a = w.active;
            w.tabs[a] = tab;
        } else {
            w.tabs.insert(w.active + 1, tab);
            w.active += 1;
        }
        w.toast(t("toast.pasted"), false);
        app.update_title(wid);
        return;
    }
    if let Some(text) = crate::platform::get_clipboard_text() {
        let p = PathBuf::from(text.trim().trim_matches('"'));
        if p.exists() {
            app.open_paths(wid, vec![p], OpenTarget::NewTab);
        }
    }
}

fn history(app: &mut App, wid: WindowId, delta: i32) {
    let Some(w) = app.windows.get_mut(&wid) else { return };
    let idx = w.active;
    let tab = &mut w.tabs[idx];
    let np = tab.hist_pos as i64 + delta as i64;
    if np < 0 || np as usize >= tab.history.len() {
        return;
    }
    tab.hist_pos = np as usize;
    let p = tab.history[tab.hist_pos].clone();
    let relist = tab.nav.entries.iter().all(|e| e.path != p);
    // load_into_tab pushes history; keep position
    let saved = (tab.history.clone(), tab.hist_pos);
    app.load_into_tab(wid, idx, p, relist);
    if let Some(w) = app.windows.get_mut(&wid) {
        let tab = &mut w.tabs[idx];
        tab.history = saved.0;
        tab.hist_pos = saved.1;
    }
}

fn media_toast(app: &mut App, wid: WindowId, key: &str, text: String) {
    if let Some(w) = app.windows.get_mut(&wid) {
        w.toast_keyed(text, false, Some(key));
        w.request_redraw();
    }
}

fn speed_step(cur: f64, up: bool) -> f64 {
    const STEPS: &[f64] = &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];
    if up {
        STEPS.iter().copied().find(|s| *s > cur + 1e-6).unwrap_or(4.0)
    } else {
        STEPS.iter().rev().copied().find(|s| *s < cur - 1e-6).unwrap_or(0.25)
    }
}

pub fn exec(app: &mut App, wid: WindowId, c: Command) {
    // the photo is shown without its angle now: not to be saved like that
    if matches!(c, Save | SaveAs | CopyImage | Crop | CropMode | SelectAll) && app.windows.get(&wid).is_some_and(|w| w.tab().edit.level.is_some()) {
        app.toast(wid, t("level.first"), false);
        return;
    }
    if !app.windows.contains_key(&wid) {
        return;
    }
    let vp = app.content_viewport(wid);
    app.windows.get_mut(&wid).unwrap().back_to_gallery();
    use Command::*;
    match c {
        OpenFile => {
            let dir = app.windows[&wid].tab().path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
            let mut dlg = rfd::FileDialog::new().set_title(t("dialog.open")).add_filter(t("dialog.media"), &media_filter_exts()).add_filter(t("dialog.all"), &["*"]);
            if let Some(d) = dir {
                dlg = dlg.set_directory(d);
            }
            if let Some(files) = dlg.pick_files() {
                app.open_paths(wid, files, OpenTarget::Replace);
            }
        }
        OpenFolder => {
            if let Some(d) = rfd::FileDialog::new().set_title(t("dialog.open")).pick_folder() {
                app.open_paths(wid, vec![d], OpenTarget::Replace);
            }
        }
        Save => app.save_current(wid, false),
        SaveAs => app.save_current(wid, true),
        SaveFrame => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab();
            let (Some(m), Some(p)) = (tab.media(), tab.path.clone()) else { return };
            let st = m.player.snapshot();
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let time = crate::media::format_time_precise(st.time).replace([':', '.'], "-");
            let dst = p.with_file_name(format!("{stem}_{time}.png"));
            match m.player.screenshot(&dst) {
                Ok(()) => {
                    let n = dst.file_name().unwrap().to_string_lossy().into_owned();
                    w.toast(tf("toast.frameSaved", &[&n]), false)
                }
                Err(e) => w.toast(e, true),
            }
        }
        Delete => app.delete_selected(wid),
        DeleteRejected => app.delete_rejected(wid),
        CopyTo => app.transfer_selected(wid, false),
        MoveTo => app.transfer_selected(wid, true),
        Rename => app.rename_selected(wid),
        Reveal => {
            if let Some(p) = app.windows[&wid].tab().path.clone() {
                crate::platform::reveal_in_file_manager(&p);
            }
        }
        Properties => {
            if let Some(p) = app.windows[&wid].tab().path.clone() {
                if !crate::platform::show_properties(&p) {
                    app.windows.get_mut(&wid).unwrap().side = SidePanel::Info;
                }
            }
        }
        CopyImage => copy_image(app, wid),
        CopyPath => {
            if let Some(p) = app.windows[&wid].tab().path.clone() {
                crate::platform::set_clipboard_text(&p.to_string_lossy());
                app.toast(wid, t("toast.copiedPath"), false);
            }
        }
        Paste => paste(app, wid),
        SetWallpaper => {
            if let Some(p) = app.windows[&wid].tab().path.clone() {
                match crate::platform::set_wallpaper(&p) {
                    Ok(()) => app.toast(wid, t("toast.wallpaper"), false),
                    Err(e) => app.toast(wid, e, true),
                }
            }
        }
        OpenExternal => {
            if let Some(p) = app.windows[&wid].tab().path.clone() {
                crate::platform::open_with_default(&p);
            }
        }
        Next | NextImage => app.navigate(wid, 1, false),
        Prev | PrevImage => app.navigate(wid, -1, false),
        NextSameType => app.navigate(wid, 1, true),
        PrevSameType => app.navigate(wid, -1, true),
        First | Last => {
            let n = app.windows[&wid].tab().nav.entries.len();
            if n > 0 {
                app.navigate_to_index(wid, if c == First { 0 } else { n - 1 });
            }
        }
        Back => history(app, wid, -1),
        Forward => history(app, wid, 1),
        ZoomIn | ZoomOut | ZoomFit | Zoom25 | Zoom50 | Zoom100 | Zoom200 | Loupe if app.windows[&wid].compare.is_some() => {
            let w = app.windows.get_mut(&wid).unwrap();
            crate::view::compare::zoom_command(w, c);
        }
        ZoomIn | ZoomOut | ZoomFit => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            let Some((iw, ih)) = tab.display_size() else { return };
            match c {
                ZoomFit => {
                    tab.view.fit = true;
                }
                _ => tab.view.step_zoom(if c == ZoomIn { 1 } else { -1 }, vp.center(), iw, ih, vp),
            }
            let z = tab.view.effective(iw, ih, vp);
            w.toast_keyed(tf("toast.zoom", &[&format!("{:.0}", z * 100.0)]), false, Some("zoom"));
            w.request_redraw();
        }
        Loupe => {
            let w = app.windows.get_mut(&wid).unwrap();
            w.reading = false;
            let m = w.input.mouse;
            let tab = w.tab_mut();
            let Some((iw, ih)) = tab.display_size().filter(|_| tab.image().is_some()) else { return };
            if tab.loupe.take().is_some() {
                tab.view.fit = true;
            } else {
                let at = if vp.contains(m) { m } else { vp.center() };
                let spot = tab.view.screen_to_image(at, iw, ih, vp);
                tab.view.set_zoom_at(1.0, at, iw, ih, vp);
                tab.loupe = Some((vec2((spot.x / iw).clamp(0.0, 1.0), (spot.y / ih).clamp(0.0, 1.0)), 1.0));
                w.toast_keyed(t("toast.loupe"), false, Some("zoom"));
            }
            w.request_redraw();
        }
        Zoom25 => zoom_to(app, wid, Some(0.25)),
        Zoom50 => zoom_to(app, wid, Some(0.5)),
        Zoom100 => {
            let w = app.windows.get_mut(&wid).unwrap();
            if c == Zoom100 && w.input.ctrl() {
                // Ctrl+1: 100% without resizing the window
                let tab = w.tab_mut();
                if let Some((iw, ih)) = tab.display_size() {
                    tab.view.set_zoom_at(1.0, vp.center(), iw, ih, vp);
                }
                w.request_redraw();
            } else {
                zoom_to(app, wid, Some(1.0));
            }
        }
        Zoom200 => zoom_to(app, wid, Some(2.0)),
        FitWindow => zoom_to(app, wid, None),
        Fullscreen => app.toggle_fullscreen(wid),
        ToggleFilmstrip => {
            app.config.filmstrip = !app.config.filmstrip;
            app.mark_config();
        }
        Gallery => {
            let w = &app.windows[&wid];
            if matches!(w.overlay, Overlay::Gallery(_)) {
                app.windows.get_mut(&wid).unwrap().overlay = Overlay::None;
            } else {
                let dir = w.tab().nav.dir.clone();
                open_gallery(app, wid, dir);
            }
        }
        Reading => {
            let w = app.windows.get_mut(&wid).unwrap();
            w.reading = !w.reading;
            w.compare = None;
            if w.reading {
                w.tab_mut().reading_scroll = 0.0;
            }
        }
        ReadingLayout => {
            app.config.reading_layout = match app.config.reading_layout {
                RL::Single => RL::Double,
                RL::Double => RL::Vertical,
                RL::Vertical => RL::Single,
            };
            app.mark_config();
            let name = match app.config.reading_layout {
                RL::Single => t("reading.single"),
                RL::Double => t("reading.double"),
                RL::Vertical => t("reading.vertical"),
            }
            .to_string();
            let w = app.windows.get_mut(&wid).unwrap();
            w.reading = true;
            w.compare = None;
            w.toast_keyed(tf("toast.readingLayout", &[&name]), false, Some("reading"));
        }
        ReadingDirection => {
            app.config.reading_rtl = !app.config.reading_rtl;
            app.mark_config();
            let s = if app.config.reading_rtl { t("toast.readingRtl") } else { t("toast.readingLtr") };
            app.windows.get_mut(&wid).unwrap().toast_keyed(s, false, Some("reading"));
        }
        ToggleTimeline => {
            app.config.timeline = !app.config.timeline;
            app.mark_config();
        }
        Info => {
            let w = app.windows.get_mut(&wid).unwrap();
            w.side = if w.side == SidePanel::Info { SidePanel::None } else { SidePanel::Info };
        }
        Slideshow => {
            let secs = app.config.slideshow_seconds.max(0.5);
            let w = app.windows.get_mut(&wid).unwrap();
            if w.slideshow.is_some() {
                w.slideshow = None;
                w.toast(t("toast.slideshowOff"), false);
            } else {
                w.slideshow = Some(Instant::now() + Duration::from_secs_f32(secs));
                w.toast(t("toast.slideshowOn"), false);
            }
        }
        ToggleTheme => {
            let dark = app.sh.as_ref().map(|s| s.theme.dark).unwrap_or(true);
            app.set_theme(if dark { ThemePref::Light } else { ThemePref::Dark });
        }
        CloseTab => {
            let a = app.windows[&wid].active;
            close_tab(app, wid, a);
        }
        NextTab | PrevTab => {
            let w = &app.windows[&wid];
            let n = w.tabs.len();
            let i = if c == NextTab { (w.active + 1) % n } else { (w.active + n - 1) % n };
            app.switch_tab(wid, i);
        }
        ReopenTab => {
            if let Some(p) = app.closed_tabs.pop() {
                app.open_paths(wid, vec![p], OpenTarget::NewTab);
            }
        }
        DuplicateTab => {
            if let Some(p) = app.windows[&wid].tab().path.clone() {
                app.open_paths(wid, vec![p], OpenTarget::NewTab);
            }
        }
        NewWindow => app.new_windows.push((None, Vec::new())),
        MoveTabToNewWindow => {
            let w = app.windows.get_mut(&wid).unwrap();
            if w.tabs.len() < 2 {
                return;
            }
            let a = w.active;
            let tab = w.tabs.remove(a);
            w.active = a.min(w.tabs.len() - 1);
            app.new_windows.push((Some(tab), Vec::new()));
            let a = app.windows[&wid].active;
            app.switch_tab(wid, a);
        }
        Palette => open_palette(app, wid, PaletteMode::Commands),
        QuickOpen => open_palette(app, wid, PaletteMode::Files),
        SearchFolders => open_palette(app, wid, PaletteMode::Folders),
        SearchCurrent => open_palette(app, wid, PaletteMode::Current),
        SearchSubfolders => open_palette(app, wid, PaletteMode::Subfolders),
        Undo | Redo => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            if tab.is_av() {
                let ok = if c == Undo { tab.av.undo() } else { tab.av.redo() };
                if ok {
                    let trim = tab.av.trim;
                    if let Some(m) = tab.media() {
                        m.player.set_ab_loop(trim);
                    }
                }
                w.request_redraw();
            } else {
                let ok = if c == Undo { tab.edit.undo() } else { tab.edit.redo() };
                if ok {
                    tab.edit.live_adjust = None;
                    tab.edit.live_curve = None;
                    app.edits_changed(wid);
                }
            }
        }
        Crop => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            if tab.is_av() {
                let sel = tab.av.sel.take();
                match sel {
                    Some((a, b)) if b - a > 0.05 => {
                        tab.av.set_trim(Some((a, b)));
                        if let Some(m) = tab.media() {
                            m.player.set_ab_loop(Some((a, b)));
                            m.player.seek_abs(a, true);
                        }
                    }
                    _ => w.toast(t("toast.noSelection"), false),
                }
                w.request_redraw();
            } else if let Some(sel) = tab.edit.selection {
                let Some((iw, ih)) = tab.display_size() else { return };
                let x0 = sel.x0.clamp(0.0, iw).round() as u32;
                let y0 = sel.y0.clamp(0.0, ih).round() as u32;
                let x1 = sel.x1.clamp(0.0, iw).round() as u32;
                let y1 = sel.y1.clamp(0.0, ih).round() as u32;
                if x1 > x0 + 1 && y1 > y0 + 1 {
                    tab.edit.mode = EditMode::None;
                    tab.view.fit = true;
                    app.edit_push(wid, EditOp::Crop { x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
                }
            } else {
                tab.edit.mode = EditMode::Select;
                w.toast(t("edit.cropHint"), false);
            }
        }
        RotateLeft => app.edit_push(wid, EditOp::Rotate(-1)),
        RotateRight => app.edit_push(wid, EditOp::Rotate(1)),
        FlipH => app.edit_push(wid, EditOp::FlipH),
        FlipV => app.edit_push(wid, EditOp::FlipV),
        Resize => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            let Some((iw, ih)) = tab.display_size() else { return };
            if tab.image().is_none() {
                return;
            }
            tab.edit.resize_w = format!("{}", iw as u32);
            tab.edit.resize_h = format!("{}", ih as u32);
            tab.edit.resize_keep = true;
            w.overlay = Overlay::Resize;
            w.ui.focus_requested = Some(crate::ui::id("resize.w"));
        }
        Adjust => {
            let w = app.windows.get_mut(&wid).unwrap();
            if w.tab().image().is_none() {
                return;
            }
            w.side = if w.side == SidePanel::Adjust { SidePanel::None } else { SidePanel::Adjust };
        }
        CopyAdjust => app.copy_adjust(wid),
        PasteAdjust => app.paste_adjust(wid),
        ResetAdjust => app.reset_adjust(wid),
        CropMode => {
            let w = app.windows.get_mut(&wid).unwrap();
            w.compare = None;
            let tab = w.tab_mut();
            if tab.image().is_none() {
                return;
            }
            tab.edit.mode = if tab.edit.mode == EditMode::Select { EditMode::None } else { EditMode::Select };
            if tab.edit.mode == EditMode::None {
                tab.edit.selection = None;
            } else {
                w.toast(t("edit.cropHint"), false);
            }
        }
        Straighten => app.toggle_level(wid),
        Rate1 => app.mark_selected(wid, Change::Rating(1)),
        Rate2 => app.mark_selected(wid, Change::Rating(2)),
        Rate3 => app.mark_selected(wid, Change::Rating(3)),
        Rate4 => app.mark_selected(wid, Change::Rating(4)),
        Rate5 => app.mark_selected(wid, Change::Rating(5)),
        RateNone => app.mark_selected(wid, Change::Rating(0)),
        Pick => app.mark_selected(wid, Change::Pick(1)),
        Reject => app.mark_selected(wid, Change::Pick(-1)),
        Unflag => app.mark_selected(wid, Change::Pick(0)),
        Filter => {
            let w = app.windows.get_mut(&wid).unwrap();
            crate::view::marks::open_filter_menu(w, None);
        }
        SwitchPair => app.switch_pair(wid),
        Compare => app.toggle_compare(wid),
        Clipping => {
            let w = app.windows.get_mut(&wid).unwrap();
            w.clipping = !w.clipping;
            w.toast_keyed(if w.clipping { t("toast.clippingOn") } else { t("toast.clippingOff") }, false, Some("clipping"));
        }
        Revert => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            if tab.is_av() {
                tab.av.set_trim(None);
                if let Some(m) = tab.media() {
                    m.player.set_ab_loop(None);
                    m.player.set_speed(1.0);
                    m.player.set_gain_db(0.0);
                }
            } else if !tab.edit.active().is_empty() {
                // revert = push the inverse? simpler: reset to original but keep undo by
                // walking back to position 0.
                tab.edit.pos = 0;
                tab.edit.live_adjust = None;
                tab.edit.live_curve = None;
                app.edits_changed(wid);
            }
        }
        SelectAll => {
            let w = app.windows.get_mut(&wid).unwrap();
            if let Overlay::Gallery(g) = &mut w.overlay {
                let q = crate::view::palette::Query::parse(&g.query);
                g.picked = g.nav.entries.iter().filter(|e| q.matches(&e.path)).map(|e| e.path.clone()).collect();
                w.request_redraw();
                return;
            }
            let tab = w.tab_mut();
            if let Some(m) = tab.media() {
                let d = m.player.snapshot().duration;
                if d > 0.0 {
                    tab.av.sel = Some((0.0, d));
                }
            } else if let Some((iw, ih)) = tab.display_size() {
                tab.edit.selection = Some(Rect::new(0.0, 0.0, iw, ih));
            }
            w.request_redraw();
        }
        ClearSelection => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            tab.edit.selection = None;
            tab.av.sel = None;
            w.request_redraw();
        }
        PlayPause => {
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(m) = w.tab().media() {
                m.player.toggle_pause();
            } else if let Some(img) = w.tab_mut().image_mut() {
                img.playing = !img.playing;
                img.next_frame_at = None;
            }
        }
        SeekBack | SeekForward | SeekBackLong | SeekForwardLong => {
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(m) = w.tab().media() {
                let dt = match c {
                    SeekBack => -5.0,
                    SeekForward => 5.0,
                    SeekBackLong => -30.0,
                    _ => 30.0,
                };
                m.player.seek_rel(dt);
            }
        }
        FrameBack | FrameForward => {
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(m) = w.tab().media() {
                m.player.frame_step(c == FrameForward);
            } else if let Some(img) = w.tab_mut().image_mut() {
                let n = img.display.frames.len();
                if n > 1 {
                    img.playing = false;
                    img.frame = if c == FrameForward { (img.frame + 1) % n } else { (img.frame + n - 1) % n };
                }
            }
        }
        SpeedDown | SpeedUp | SpeedReset => {
            let w = app.windows.get_mut(&wid).unwrap();
            let Some(m) = w.tab().media() else { return };
            let cur = m.player.snapshot().speed.max(0.01);
            let s = match c {
                SpeedReset => 1.0,
                _ => speed_step(cur, c == SpeedUp),
            };
            m.player.set_speed(s);
            media_toast(app, wid, "speed", tf("toast.speed", &[&format!("{s:.2}×")]));
        }
        Mute => {
            app.config.muted = !app.config.muted;
            app.mark_config();
            let m = app.config.muted;
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(md) = w.tab().media() {
                md.player.set_mute(m);
            }
        }
        VolumeUp | VolumeDown => {
            let v = (app.config.volume + if c == VolumeUp { 5.0 } else { -5.0 }).clamp(0.0, 100.0);
            set_volume(app, wid, v);
        }
        GainUp | GainDown => {
            let w = app.windows.get_mut(&wid).unwrap();
            let Some(m) = w.tab().media() else { return };
            let g = (m.player.snapshot().gain_db + if c == GainUp { 1.0 } else { -1.0 }).clamp(-30.0, 30.0);
            m.player.set_gain_db(g);
            media_toast(app, wid, "gain", tf("toast.gain", &[&format!("{g:+.0}")]));
        }
        MarkIn | MarkOut => {
            let w = app.windows.get_mut(&wid).unwrap();
            let tab = w.tab_mut();
            let Some(m) = tab.media() else { return };
            let st = m.player.snapshot();
            if c == MarkIn {
                tab.av.mark_in = Some(st.time);
                let end = tab.av.sel.map(|s| s.1).filter(|e| *e > st.time).unwrap_or(st.duration);
                tab.av.sel = Some((st.time, end));
            } else {
                let start = tab.av.mark_in.or(tab.av.sel.map(|s| s.0)).filter(|s| *s < st.time).unwrap_or(0.0);
                tab.av.sel = Some((start, st.time));
            }
            w.request_redraw();
        }
        ToggleLoop => {
            app.config.loop_video = !app.config.loop_video;
            app.mark_config();
            let on = app.config.loop_video;
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(m) = w.tab().media() {
                m.player.set_loop(on);
            }
            w.toast_keyed(if on { t("toast.loopOn") } else { t("toast.loopOff") }, false, Some("loop"));
        }
        CycleAudio => {
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(m) = w.tab().media() {
                let st = m.player.snapshot();
                if let Some(tr) = next_track(&st.tracks, TrackKind::Audio) {
                    m.player.select_track(TrackKind::Audio, Some(tr.id));
                    w.toast_keyed(tf("toast.audioTrack", &[&tr.label()]), false, Some("track"));
                }
            }
        }
        CycleSubtitle => {
            let w = app.windows.get_mut(&wid).unwrap();
            if let Some(m) = w.tab().media() {
                if m.kind != crate::media::MediaKind::Video {
                    return;
                }
                let st = m.player.snapshot();
                if !st.tracks.iter().any(|t| t.kind == TrackKind::Subtitles) {
                    w.toast_keyed(t("subs.none"), false, Some("track"));
                    return;
                }
                let tr = next_track(&st.tracks, TrackKind::Subtitles);
                m.player.select_track(TrackKind::Subtitles, tr.map(|t| t.id));
                w.toast_keyed(tf("toast.subtitle", &[&tr.map_or(t("subs.off").to_string(), |t| t.label())]), false, Some("track"));
            }
        }
        OpenSubtitles => {
            let Some(p) = app.windows[&wid].tab().path.clone().filter(|_| app.windows[&wid].tab().media().is_some_and(|m| m.kind == crate::media::MediaKind::Video)) else { return };
            let mut dlg = rfd::FileDialog::new().set_title(t("subs.open")).add_filter(t("subs.title"), crate::media::tracks::SUBTITLE_EXTS);
            if let Some(d) = p.parent() {
                dlg = dlg.set_directory(d);
            }
            if let Some(files) = dlg.pick_files() {
                app.open_paths(wid, files, OpenTarget::Replace);
            }
        }
        SubsEarlier | SubsLater => {
            let w = app.windows.get_mut(&wid).unwrap();
            let Some(m) = w.tab().media().filter(|m| m.kind == crate::media::MediaKind::Video) else { return };
            let st = m.player.snapshot();
            if !st.tracks.iter().any(|t| t.kind == TrackKind::Subtitles && t.selected) {
                w.toast_keyed(t("subs.none"), false, Some("track"));
                return;
            }
            let d = ((st.sub_delay * 10.0).round() + if c == SubsLater { 1.0 } else { -1.0 }) / 10.0;
            m.player.set_sub_delay(d);
            media_toast(app, wid, "track", tf("subs.shift", &[&crate::i18n::decimal(format!("{d:+.1}"))]));
        }
        PrevChapter | NextChapter => {
            let w = app.windows.get_mut(&wid).unwrap();
            let Some(m) = w.tab().media() else { return };
            let st = m.player.snapshot();
            let text = if st.chapters.is_empty() {
                t("chapters.none").to_string()
            } else {
                let Some(i) = chapter_step(&st.chapters, st.time, c == NextChapter) else { return };
                m.player.seek_abs(st.chapters[i].time, true);
                st.chapters[i].label(i)
            };
            media_toast(app, wid, "chapter", text);
        }
        Export => {
            let w = app.windows.get_mut(&wid).unwrap();
            if matches!(w.overlay, Overlay::Gallery(_)) || w.tab().is_image() {
                app.export_selected(wid);
                return;
            }
            let Some(m) = w.tab().media() else { return };
            let audio_only = m.kind == MediaKind::Audio;
            let use_trim = w.tab().av.trim.is_some() || w.tab().av.sel.is_some();
            w.overlay = Overlay::Export(ExportState { audio_only, format: 0, use_trim });
        }
        Settings => app.windows.get_mut(&wid).unwrap().open_dialog(Overlay::Settings { scroll: 0.0 }),
        Keybindings => {
            app.windows.get_mut(&wid).unwrap().open_dialog(Overlay::Shortcuts(ShortcutsState { filter: String::new(), scroll: 0.0, capturing: None }));
            app.windows.get_mut(&wid).unwrap().ui.focus_requested = Some(crate::ui::id("shortcuts.filter"));
        }
        About => app.windows.get_mut(&wid).unwrap().open_dialog(Overlay::About),
        Quit => app.quit = true,
        PinFolder => {
            let dir = app.windows[&wid].tab().nav.dir.clone().or_else(|| match &app.windows[&wid].overlay {
                Overlay::Gallery(g) => g.folder.clone(),
                _ => None,
            });
            if let Some(d) = dir {
                let pinned = app.config.toggle_pin(&d);
                app.mark_config();
                app.toast(wid, if pinned { t("toast.pinned") } else { t("toast.unpinned") }, false);
            }
        }
        SortName => set_sort(app, wid, Some(SortKey::Name)),
        SortModified => set_sort(app, wid, Some(SortKey::Modified)),
        SortSize => set_sort(app, wid, Some(SortKey::Size)),
        SortType => set_sort(app, wid, Some(SortKey::Type)),
        SortExplorer => set_sort(app, wid, Some(SortKey::Explorer)),
        SortReverse => set_sort(app, wid, None),
        CheckUpdates => app.check_updates(true),
        OpenLog => crate::platform::reveal_in_file_manager(&crate::logging::log_path()),
        RegisterAssoc => match crate::platform::register_file_associations() {
            Ok(()) => {
                app.toast(wid, t("toast.assocDone"), false);
                crate::platform::open_default_apps_settings();
            }
            Err(e) => app.toast(wid, e, true),
        },
        Escape => {
            let w = app.windows.get_mut(&wid).unwrap();
            if w.menu.is_some() {
                w.menu = None;
            } else if !w.overlay.is_none() {
                w.overlay = Overlay::None;
            } else if w.tab().edit.level.is_some() {
                app.toggle_level(wid);
            } else if w.tab().edit.mode != EditMode::None || w.tab().edit.selection.is_some() || w.tab().av.sel.is_some() {
                let tab = w.tab_mut();
                tab.edit.mode = EditMode::None;
                tab.edit.selection = None;
                tab.av.sel = None;
            } else if w.compare.is_some() {
                w.compare = None;
            } else if w.side != SidePanel::None {
                w.side = SidePanel::None;
            } else if w.slideshow.is_some() {
                w.slideshow = None;
            } else if w.reading {
                w.reading = false;
            } else if w.fullscreen {
                app.toggle_fullscreen(wid);
            }
        }
    }
    let _ = (vec2(0.0, 0.0), kind_of(std::path::Path::new("")));
    if let Some(w) = app.windows.get_mut(&wid) {
        w.request_redraw();
    }
    app.update_title(wid);
}

pub fn set_volume(app: &mut App, wid: WindowId, v: f64) {
    app.config.volume = v;
    app.config.muted = false;
    app.mark_config();
    let w = app.windows.get_mut(&wid).unwrap();
    if let Some(m) = w.tab().media() {
        m.player.set_volume(v);
        m.player.set_mute(false);
    }
    w.toast_keyed(tf("toast.volume", &[&format!("{v:.0}")]), false, Some("volume"));
}

impl App {
    pub fn quit_window(&mut self, wid: WindowId) {
        if let Some(w) = self.windows.get_mut(&wid) {
            w.closing = true;
        }
    }
}
