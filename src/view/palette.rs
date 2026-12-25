//! Command palette and file/folder search with a small query language:
//! words (all must match), `"quoted phrases"`, `OR`, `-word` / `NOT word`,
//! wildcards `*` `?`, `ext:jpg,png`, `type:image|raw|video|audio`.

use super::Cx;
use super::chrome::kind_icon;
use crate::app::{App, OpenTarget};
use crate::commands::Command;
use crate::geom::{Rect, vec2};
use crate::i18n::t;
use crate::media::MediaKind;
use crate::ui::{Align, Icon, Ui, id};
use crate::window::{Overlay, PaletteItem, PaletteMode, PaletteState, Win};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use winit::window::WindowId;

// ------------------------------------------------------------------ query

#[derive(Debug, Clone)]
enum TermKind {
    Text(String),
    Ext(Vec<String>),
    Type(Vec<MediaKind>),
}

#[derive(Debug, Clone)]
struct Term {
    neg: bool,
    kind: TermKind,
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    groups: Vec<Vec<Term>>,
}

fn tokenize(s: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    for ch in s.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                was_quoted = true;
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push((std::mem::take(&mut cur), was_quoted));
                }
                was_quoted = false;
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push((cur, was_quoted));
    }
    out
}

pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            mark = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

impl Query {
    pub fn parse(s: &str) -> Query {
        let mut groups = vec![Vec::new()];
        let mut neg_next = false;
        for (tok, quoted) in tokenize(s) {
            if !quoted && tok == "OR" {
                groups.push(Vec::new());
                continue;
            }
            if !quoted && tok == "NOT" {
                neg_next = true;
                continue;
            }
            let (neg, body) = if !quoted && tok.len() > 1 && tok.starts_with('-') { (true, tok[1..].to_string()) } else { (neg_next, tok) };
            neg_next = false;
            let lower = body.to_lowercase();
            let kind = if !quoted && lower.starts_with("ext:") {
                TermKind::Ext(lower[4..].split(',').map(|e| e.trim_start_matches('.').to_string()).filter(|e| !e.is_empty()).collect())
            } else if !quoted && lower.starts_with("type:") {
                let kinds = lower[5..]
                    .split([',', '|'])
                    .filter_map(|k| match k {
                        "image" | "img" | "photo" => Some(MediaKind::Image),
                        "raw" => Some(MediaKind::Raw),
                        "video" | "vid" => Some(MediaKind::Video),
                        "audio" | "music" => Some(MediaKind::Audio),
                        _ => None,
                    })
                    .collect();
                TermKind::Type(kinds)
            } else {
                TermKind::Text(lower)
            };
            groups.last_mut().unwrap().push(Term { neg, kind });
        }
        groups.retain(|g| !g.is_empty());
        Query { groups }
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    fn term_matches(term: &Term, path: &Path, name_l: &str, full_l: &str) -> bool {
        let m = match &term.kind {
            TermKind::Text(s) => {
                let hay = if s.contains('\\') || s.contains('/') { full_l } else { name_l };
                if s.contains('*') || s.contains('?') {
                    let pat = format!("{}{}{}", if s.starts_with('*') { "" } else { "*" }, s, if s.ends_with('*') { "" } else { "*" });
                    wildcard(&pat, hay)
                } else {
                    hay.contains(s.as_str())
                }
            }
            TermKind::Ext(exts) => {
                let e = crate::media::ext_of(path);
                exts.iter().any(|x| *x == e)
            }
            TermKind::Type(kinds) => crate::media::kind_of(path).is_some_and(|k| kinds.contains(&k)),
        };
        m != term.neg
    }

    pub fn matches(&self, path: &Path) -> bool {
        if self.groups.is_empty() {
            return true;
        }
        let name_l = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let full_l = path.to_string_lossy().to_lowercase();
        self.groups.iter().any(|g| g.iter().all(|t| Self::term_matches(t, path, &name_l, &full_l)))
    }

    pub fn matches_name(&self, name: &str) -> bool {
        self.matches(Path::new(name))
    }
}

/// Subsequence fuzzy score (higher is better); None when not matching.
pub fn fuzzy(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let tl = text.to_lowercase();
    if let Some(pos) = tl.find(&query.to_lowercase()) {
        return Some(1000 - pos as i32);
    }
    let tc: Vec<char> = tl.chars().collect();
    let mut qi = 0;
    let mut score = 0;
    let mut last = usize::MAX;
    for (i, c) in tc.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            score += if last != usize::MAX && i == last + 1 { 8 } else { 2 };
            if i == 0 || !tc[i - 1].is_alphanumeric() {
                score += 6;
            }
            last = i;
            qi += 1;
        }
    }
    if qi == q.len() { Some(score) } else { None }
}

// ------------------------------------------------------------------ pool

pub fn start_pool(app: &mut App, wid: WindowId) {
    app.search_serial += 1;
    let serial = app.search_serial;
    let Some(w) = app.windows.get(&wid) else { return };
    let Overlay::Palette(p) = &w.overlay else { return };
    let mode = p.mode;
    let dir = w.tab().nav.dir.clone();
    let mut pool: Vec<PathBuf> = Vec::new();
    let mut ready = true;
    match mode {
        PaletteMode::Commands => {}
        PaletteMode::Files => {
            let mut seen = HashSet::new();
            for r in &app.config.recent {
                if seen.insert(r.path.clone()) {
                    pool.push(r.path.clone());
                }
            }
            for e in &w.tab().nav.entries {
                if seen.insert(e.path.clone()) {
                    pool.push(e.path.clone());
                }
            }
        }
        PaletteMode::Folders => {
            let mut seen = HashSet::new();
            for p in &app.config.pinned {
                if seen.insert(p.clone()) {
                    pool.push(p.clone());
                }
            }
            if let Some(d) = &dir {
                if seen.insert(d.clone()) {
                    pool.push(d.clone());
                }
                for s in crate::media::folder::list_subfolders(d) {
                    if seen.insert(s.clone()) {
                        pool.push(s);
                    }
                }
                if let Some(parent) = d.parent() {
                    for s in crate::media::folder::list_subfolders(parent) {
                        if seen.insert(s.clone()) {
                            pool.push(s);
                        }
                    }
                }
            }
            for r in &app.config.recent {
                if let Some(pd) = r.path.parent() {
                    if seen.insert(pd.to_path_buf()) {
                        pool.push(pd.to_path_buf());
                    }
                }
            }
        }
        PaletteMode::Current => {
            pool = w.tab().nav.entries.iter().map(|e| e.path.clone()).collect();
        }
        PaletteMode::Subfolders => {
            if let Some(d) = dir {
                ready = false;
                app.sh().loader.spawn_io(move || {
                    let mut out = Vec::new();
                    walk(&d, 0, &mut out);
                    Some(crate::media::loader::Msg::Search { serial, items: out })
                });
            }
        }
    }
    if let Some(w) = app.windows.get_mut(&wid) {
        if let Overlay::Palette(p) = &mut w.overlay {
            p.pool = pool;
            p.pool_serial = serial;
            p.pool_ready = ready;
            p.dirty = true;
        }
    }
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 || out.len() > 100_000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut subdirs = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            let hidden = p.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(false);
            if !hidden {
                subdirs.push(p);
            }
        } else if crate::media::kind_of(&p).is_some() {
            out.push(p);
        }
    }
    subdirs.sort_by(|a, b| crate::media::folder::natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    for s in subdirs {
        walk(&s, depth + 1, out);
    }
}

fn rebuild_items(cx: &Cx, p: &mut PaletteState) {
    p.items.clear();
    p.selected = 0;
    p.scroll = 0.0;
    match p.mode {
        PaletteMode::Commands => {
            let mut scored: Vec<(i32, Command)> = Command::ALL
                .iter()
                .copied()
                .filter(|c| *c != Command::Escape)
                .filter_map(|c| {
                    let name = crate::i18n::command_name(c);
                    fuzzy(&p.query, &name).or_else(|| fuzzy(&p.query, c.id()).map(|s| s - 50)).map(|s| (s, c))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, c) in scored {
                p.items.push(PaletteItem {
                    label: crate::i18n::command_name(c),
                    detail: c.id().to_string(),
                    icon: Icon::Keyboard,
                    shortcut: cx.key(c),
                    path: None,
                    command: Some(c),
                    is_dir: false,
                });
            }
        }
        mode => {
            let q = Query::parse(&p.query);
            let is_dir = mode == PaletteMode::Folders;
            for path in &p.pool {
                if p.items.len() >= 500 {
                    break;
                }
                let ok = if is_dir { q.matches_name(&crate::media::folder::file_name(path)) || q.matches(path) } else { q.matches(path) };
                if !ok {
                    continue;
                }
                let label = crate::media::folder::file_name(path);
                let detail = path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                p.items.push(PaletteItem {
                    label,
                    detail,
                    icon: if is_dir { Icon::Folder } else { kind_icon(crate::media::kind_of(path)) },
                    shortcut: String::new(),
                    path: Some(path.clone()),
                    command: None,
                    is_dir,
                });
            }
        }
    }
}

// ------------------------------------------------------------------ view

pub fn palette(ui: &mut Ui, cx: &mut Cx, w: &mut Win, area: Rect, p: &mut PaletteState) -> bool {
    let th = ui.th.clone();
    ui.layer = crate::ui::LAYER_MODAL;
    ui.dl.rect(area, th.shadow.alpha(0.25), 0.0);
    ui.block(area);
    let width = ui.sp(660.0).min(area.w() - ui.sp(24.0));
    let row = ui.sp(40.0);
    let max_rows = 11usize;
    let visible = p.items.len().min(max_rows).max(1);
    let tabs_h = ui.sp(40.0);
    let field_h = ui.sp(44.0);
    let height = tabs_h + field_h + ui.sp(12.0) + visible as f32 * row + ui.sp(10.0);
    let card = Rect::from_xywh(area.center().x - width / 2.0, area.y0 + ui.sp(14.0), width, height).round();
    ui.dl.shadow(card.translate(vec2(0.0, ui.sp(6.0))), ui.sp(12.0), ui.sp(26.0), th.shadow);
    ui.dl.rect_border(card, th.surface, ui.sp(12.0), 1.0, th.border);
    if super::clicked_outside(ui, card) {
        return false;
    }
    // mode tabs
    let modes = [
        (PaletteMode::Commands, t("palette.commands")),
        (PaletteMode::Files, t("palette.files")),
        (PaletteMode::Folders, t("palette.folders")),
        (PaletteMode::Current, t("palette.current")),
        (PaletteMode::Subfolders, t("palette.subfolders")),
    ];
    let names: Vec<&str> = modes.iter().map(|m| m.1).collect();
    let sel = modes.iter().position(|m| m.0 == p.mode).unwrap_or(0);
    let tr = Rect::from_xywh(card.x0 + ui.sp(10.0), card.y0 + ui.sp(10.0), card.w() - ui.sp(20.0), tabs_h - ui.sp(6.0));
    if let Some(i) = ui.segmented(tr, id("pal.modes"), &names, sel) {
        let mode = modes[i].0;
        cx.run(move |app, wid| {
            let q = match &app.windows[&wid].overlay {
                Overlay::Palette(p) => p.query.clone(),
                _ => String::new(),
            };
            crate::exec::open_palette(app, wid, mode);
            if let Some(w) = app.windows.get_mut(&wid) {
                if let Overlay::Palette(p) = &mut w.overlay {
                    p.query = q;
                }
            }
        });
    }
    let fr = Rect::from_xywh(card.x0 + ui.sp(10.0), tr.y1 + ui.sp(8.0), card.w() - ui.sp(20.0), field_h - ui.sp(6.0));
    let placeholder = match p.mode {
        PaletteMode::Commands => t("palette.commands"),
        _ => t("gallery.search"),
    };
    let f = ui.text_field(fr, id("palette.query"), &mut p.query, placeholder);
    if ui.st.focus.is_none() {
        ui.st.focus = Some(id("palette.query"));
        ui.st.focus_alive = true;
    }
    if f.changed {
        p.dirty = true;
    }
    if p.dirty {
        rebuild_items(cx, p);
        p.dirty = false;
    }
    if f.cancelled {
        return false;
    }
    let n = p.items.len();
    // Tab cycles modes like in the reference app
    for k in &ui.inp.keys {
        if k.named == Some(winit::keyboard::NamedKey::Tab) {
            let next = if k.mods.shift_key() { (sel + modes.len() - 1) % modes.len() } else { (sel + 1) % modes.len() };
            let mode = modes[next].0;
            let q = p.query.clone();
            cx.run(move |app, wid| {
                crate::exec::open_palette(app, wid, mode);
                if let Some(w) = app.windows.get_mut(&wid) {
                    if let Overlay::Palette(p) = &mut w.overlay {
                        p.query = q;
                        p.dirty = true;
                    }
                }
            });
        }
        if k.named == Some(winit::keyboard::NamedKey::PageDown) && n > 0 {
            p.selected = (p.selected + max_rows).min(n - 1);
        }
        if k.named == Some(winit::keyboard::NamedKey::PageUp) {
            p.selected = p.selected.saturating_sub(max_rows);
        }
    }
    if f.down && n > 0 {
        p.selected = (p.selected + 1) % n;
    }
    if f.up && n > 0 {
        p.selected = (p.selected + n - 1) % n;
    }
    // list
    let lr = Rect::new(card.x0 + ui.sp(6.0), fr.y1 + ui.sp(8.0), card.x1 - ui.sp(6.0), card.y1 - ui.sp(6.0));
    let sel_y = p.selected as f32 * row;
    if sel_y < p.scroll {
        p.scroll = sel_y;
    }
    if sel_y + row > p.scroll + lr.h() {
        p.scroll = sel_y + row - lr.h();
    }
    let resp = ui.interact(lr, id("pal.list"));
    if resp.hovered && ui.inp.wheel.y != 0.0 {
        p.scroll -= ui.inp.wheel.y * row * 2.0;
    }
    let pulled = ui.touch_scroll(lr);
    if pulled != 0.0 && n > 0 {
        // the list follows the selection, so take that along
        p.scroll = (p.scroll - pulled).clamp(0.0, (n as f32 * row - lr.h()).max(0.0));
        let first = (p.scroll / row).ceil() as usize;
        let last = (((p.scroll + lr.h()) / row).floor() as usize).saturating_sub(1).max(first);
        p.selected = p.selected.clamp(first, last).min(n - 1);
    }
    p.scroll = p.scroll.clamp(0.0, (n as f32 * row - lr.h()).max(0.0));
    ui.dl.push_clip(lr);
    let mut chosen: Option<(usize, bool)> = None;
    if n == 0 {
        let msg = if !p.pool_ready { t("loading") } else { t("palette.none") };
        ui.text_in(lr, msg, ui.font(13.0), th.text_faint, Align::Center);
        if !p.pool_ready {
            ui.st.wants_redraw = false;
        }
    }
    let first = (p.scroll / row).floor() as usize;
    for i in first..(first + max_rows + 2).min(n) {
        let rr = Rect::from_xywh(lr.x0, lr.y0 + i as f32 * row - p.scroll, lr.w(), row);
        let it = &p.items[i];
        let r2 = ui.interact(rr.intersect(&lr), id(("pal.item", i)));
        if i == p.selected {
            ui.dl.rect(rr, th.accent.alpha(0.2), ui.sp(6.0));
        } else if r2.hovered {
            ui.dl.rect(rr, th.hover, ui.sp(6.0));
        }
        if r2.hovered && ui.inp.mouse_delta != crate::geom::Vec2::ZERO {
            p.selected = i;
        }
        let s = ui.sp(15.0);
        ui.icon(Rect::from_xywh(rr.x0 + ui.sp(12.0), rr.center().y - s / 2.0, s, s), it.icon, th.text_dim);
        let tx = rr.x0 + ui.sp(38.0);
        let right = if it.shortcut.is_empty() { rr.x1 - ui.sp(10.0) } else { rr.x1 - ui.sp(150.0) };
        let l = ui.text_in(Rect::new(tx, rr.y0, right, rr.y1), &it.label, ui.font(13.5), th.text, Align::Start);
        if !it.detail.is_empty() {
            let dx = tx + l.w + ui.sp(12.0);
            if dx < right - ui.sp(30.0) {
                ui.text_in(Rect::new(dx, rr.y0, right, rr.y1), &it.detail, ui.font(12.0), th.text_faint, Align::Start);
            }
        }
        if !it.shortcut.is_empty() {
            let sr = Rect::new(right, rr.y0, rr.x1 - ui.sp(12.0), rr.y1);
            ui.text_in(sr, &it.shortcut, ui.font(12.0), th.text_dim, Align::End);
        }
        if r2.clicked {
            chosen = Some((i, ui.inp.ctrl()));
        }
    }
    ui.dl.pop_clip();
    if f.submitted && n > 0 {
        chosen = Some((p.selected.min(n - 1), ui.inp.ctrl()));
    }
    if let Some((i, ctrl)) = chosen {
        let it = &p.items[i];
        if let Some(c) = it.command {
            cx.run(move |app, wid| {
                let w = app.windows.get_mut(&wid).unwrap();
                // the gallery under the palette may be back by now
                let for_gallery = matches!(w.overlay, Overlay::Gallery(_)) && (c.on_selection() || c.above_dialogs());
                if !for_gallery {
                    w.overlay = Overlay::None;
                    w.behind = None;
                }
                app.exec(wid, c);
            });
        } else if let Some(path) = it.path.clone() {
            let target = if ctrl { OpenTarget::NewTab } else { OpenTarget::Replace };
            cx.run(move |app, wid| {
                let w = app.windows.get_mut(&wid).unwrap();
                w.overlay = Overlay::None;
                w.behind = None;
                app.open_paths(wid, vec![path], target);
            });
        }
        return false;
    }
    let _ = w;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_language() {
        let q = Query::parse("cat -dog");
        assert!(q.matches(Path::new("/a/cat1.jpg")));
        assert!(!q.matches(Path::new("/a/cat dog.jpg")));
        let q = Query::parse("cat OR dog");
        assert!(q.matches(Path::new("/x/dog.png")));
        let q = Query::parse("ext:arw,cr3");
        assert!(q.matches(Path::new("/x/DSC0001.ARW")));
        assert!(!q.matches(Path::new("/x/DSC0001.jpg")));
        let q = Query::parse("type:video");
        assert!(q.matches(Path::new("/x/clip.mp4")));
        let q = Query::parse("img_*_2024");
        assert!(q.matches(Path::new("/x/IMG_01_2024.jpg")));
        let q = Query::parse("\"two words\"");
        assert!(q.matches(Path::new("/x/has two words.png")));
        assert!(!q.matches(Path::new("/x/two.png")));
        let q = Query::parse("NOT png");
        assert!(!q.matches(Path::new("/x/a.png")));
    }

    #[test]
    fn fuzzy_scores() {
        assert!(fuzzy("zi", "Zoom in").is_some());
        assert!(fuzzy("xyz", "Zoom in").is_none());
        assert!(fuzzy("zoom", "Zoom in").unwrap() > fuzzy("zn", "Zoom in").unwrap());
    }
}
