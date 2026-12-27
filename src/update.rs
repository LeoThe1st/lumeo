//! Looks for a newer release on GitHub and, when asked to, downloads and
//! installs it (see `install`). Where that isn't possible the button opens
//! the archive's address in the browser.

use crate::app::App;
use crate::config::now_secs;
use crate::i18n::t;
use crate::media::loader::Msg;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use winit::window::WindowId;

const REPO: &str = "https://github.com/LeoThe1st/lumeo/";
const LATEST: &str = "https://api.github.com/repos/LeoThe1st/lumeo/releases/latest";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 24 * 60 * 60;
/// Opening one photo after another starts the program again and again.
const PAUSE: u64 = 5 * 60;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub archive: String,
    pub size: u64,
    /// GitHub's checksum of the archive.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Unknown,
    Checking,
    Latest,
    Found(Release),
    Loading(Release, f32),
    /// Unpacked; the files are replaced when the program ends.
    Ready(Release),
    Failed,
}

pub struct Updates {
    pub status: Status,
    /// Show the notice about the new version.
    pub notice: bool,
    /// When to think about checking next; nothing before the first time.
    next: Option<Instant>,
    cancel: Arc<AtomicBool>,
    /// Installing failed: leave it to the browser.
    by_hand: bool,
    /// This is the first start after an update.
    pub installed: bool,
    /// Tell the outcome even if there is nothing new.
    asked: bool,
}

impl Default for Updates {
    fn default() -> Self {
        Updates { status: Status::Unknown, notice: false, next: None, cancel: Default::default(), by_hand: false, installed: false, asked: false }
    }
}

impl Updates {
    /// The version to put in place at the end.
    pub fn ready(&self) -> Option<&str> {
        if let Status::Ready(r) = &self.status { Some(&r.version) } else { None }
    }

    /// Can the program install this release by itself?
    pub fn automatic(&self, r: &Release) -> bool {
        !self.by_hand && r.sha256.is_some() && crate::install::supported()
    }
}

fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut p = s.trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let v = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(v)
}

/// The release in GitHub's answer if it is newer than `current` and its
/// archive is ready (it appears some minutes after the release).
fn newer(json: &[u8], current: &str, homes: &[&str]) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("no version in the answer")?;
    let latest = parse_version(tag).ok_or_else(|| format!("unknown version {tag:?}"))?;
    if Some(latest) <= parse_version(current) {
        return Ok(None);
    }
    // these go to the browser: only addresses of this project
    let url = |v: &serde_json::Value| v.as_str().filter(|u| homes.iter().any(|h| u.starts_with(h))).map(str::to_string);
    let archive = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["state"] == "uploaded" && a["name"].as_str().is_some_and(|n| n.ends_with("-windows-x64.zip")))
        .find_map(|a| Some((url(&a["browser_download_url"])?, a)));
    let (Some((archive, asset)), Some(page)) = (archive, url(&v["html_url"])) else { return Ok(None) };
    let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64).map(str::to_lowercase);
    let size = asset["size"].as_u64().unwrap_or(0);
    Ok(Some(Release { version: tag.trim_start_matches('v').to_string(), page, archive, size, sha256 }))
}

/// A release found earlier, if it is still news: the program may have been
/// updated since, and the file it was kept in may say anything.
fn still_newer(r: &Release, current: &str, homes: &[&str]) -> bool {
    parse_version(&r.version) > parse_version(current) && [&r.page, &r.archive].iter().all(|u| homes.iter().any(|h| u.starts_with(h)))
}

/// Is it time to ask again? A clock that was set back must not stop that.
fn due(now: u64, checked: u64, starting: bool) -> bool {
    now.abs_diff(checked) >= if starting { PAUSE } else { DAY }
}

/// Ask GitHub. Takes a while, not for the UI thread.
pub fn check() -> Result<Option<Release>, String> {
    // for tests: another server, which then also has the archive
    match std::env::var("LUMEO_UPDATE_URL") {
        Ok(url) => {
            let home = url.rsplit_once('/').map_or(REPO, |(h, _)| h);
            newer(&crate::platform::http_get(&url)?, VERSION, &[REPO, home])
        }
        Err(_) => newer(&crate::platform::http_get(LATEST)?, VERSION, &[REPO]),
    }
}

/// `lumeo --check-update`
pub fn print() -> bool {
    match check() {
        Ok(None) => println!("lumeo {VERSION} is the latest version"),
        Ok(Some(r)) => println!("lumeo {} is available: {}", r.version, r.archive),
        Err(e) => {
            println!("update check failed: {e}");
            return false;
        }
    }
    true
}

impl App {
    /// `asked`: by the user, who is waiting for an answer.
    pub fn check_updates(&mut self, asked: bool) {
        self.updates.asked |= asked;
        if matches!(self.updates.status, Status::Checking | Status::Loading(..) | Status::Ready(_)) {
            // the notice tells how far it is
            self.updates.notice |= asked;
            return;
        }
        // what is known stays on screen while looking for something newer
        if asked || !matches!(self.updates.status, Status::Found(_)) {
            self.updates.status = Status::Checking;
        }
        let (tx, waker) = self.sh().loader.sender();
        // a thread of its own: a dead network must not hold up anything else
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Update(check()));
            waker();
        });
    }

    /// Check at the start and then once a day if that is allowed. Returns when
    /// to call this again.
    pub fn auto_check_updates(&mut self) -> Option<Instant> {
        if !self.config.check_updates || !self.first_frame_done {
            return None;
        }
        let starting = self.updates.next.is_none();
        if self.updates.next.is_none_or(|t| Instant::now() >= t) {
            self.updates.next = Some(Instant::now() + Duration::from_secs(60 * 60));
            if starting && self.updates.status == Status::Unknown {
                self.recall_update();
            }
            if due(now_secs(), self.config.update_checked, starting) {
                self.check_updates(false);
            }
        }
        self.updates.next
    }

    /// Tell about the version found the last time, without waiting for GitHub.
    fn recall_update(&mut self) {
        let Some(r) = self.config.update_found.clone() else { return };
        let test = std::env::var("LUMEO_UPDATE_URL").ok();
        let home = test.as_deref().and_then(|u| u.rsplit_once('/')).map_or(REPO, |(h, _)| h);
        if !still_newer(&r, VERSION, &[REPO, home]) {
            self.config.update_found = None;
            self.mark_config();
            return;
        }
        self.updates.notice = self.config.update_skipped != r.version;
        self.updates.status = Status::Found(r);
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
    }

    pub fn update_checked(&mut self, result: Result<Option<Release>, String>) {
        let asked = std::mem::take(&mut self.updates.asked);
        if let Ok(found) = &result {
            self.config.update_checked = now_secs();
            self.config.update_found = found.clone();
            self.mark_config();
        }
        let known = match &self.updates.status {
            // under way since: not to be disturbed
            Status::Loading(..) | Status::Ready(_) => return,
            Status::Found(r) => Some(r.version.clone()),
            _ => None,
        };
        if !asked && known.is_some() && result.is_err() {
            return;
        }
        let mut say = None;
        self.updates.status = match result {
            Ok(None) => {
                self.updates.notice = false;
                say = Some((t("update.latest"), false));
                Status::Latest
            }
            Ok(Some(r)) => {
                log::info!("version {} is available", r.version);
                // the notice may have been closed while this was on its way
                if asked || known.as_ref() != Some(&r.version) {
                    self.updates.notice = asked || self.config.update_skipped != r.version;
                }
                Status::Found(r)
            }
            Err(e) => {
                log::info!("update check: {e}");
                say = Some((t("update.failed"), true));
                Status::Failed
            }
        };
        if let (true, Some((text, error)), Some(id)) = (asked, say, self.target_window()) {
            self.toast(id, text, error);
        }
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
        self.test_update();
    }

    /// Install the new version, or let the browser download it.
    pub fn get_update(&mut self, wid: WindowId) {
        let Status::Found(r) = &self.updates.status else { return };
        let r = r.clone();
        if !self.updates.automatic(&r) {
            crate::platform::open_url(&r.archive);
            self.updates.notice = false;
            self.toast(wid, t("update.downloading"), false);
            return;
        }
        self.updates.notice = true;
        self.updates.cancel = Default::default();
        self.updates.status = Status::Loading(r.clone(), 0.0);
        let cancel = self.updates.cancel.clone();
        let (tx, waker) = self.sh().loader.sender();
        std::thread::spawn(move || {
            let last = std::cell::Cell::new(0.0f32);
            let result = crate::install::prepare(&r, &cancel, |p| {
                if p - last.get() >= 0.01 {
                    last.set(p);
                    let _ = tx.send(Msg::UpdateProgress(p));
                    waker();
                }
            });
            let _ = tx.send(Msg::UpdateReady(result));
            waker();
        });
    }

    pub fn cancel_update(&mut self) {
        self.updates.cancel.store(true, Ordering::Relaxed);
    }

    pub fn update_progress(&mut self, p: f32) {
        if let Status::Loading(_, at) = &mut self.updates.status {
            *at = p;
            for w in self.windows.values_mut() {
                w.request_redraw();
            }
        }
    }

    pub fn update_ready(&mut self, result: Result<(), String>) {
        let Status::Loading(r, _) = std::mem::take(&mut self.updates.status) else { return };
        match result {
            Ok(()) => {
                log::info!("version {} is ready to be installed", r.version);
                self.updates.status = Status::Ready(r);
                self.updates.notice = true;
            }
            Err(e) => {
                self.updates.status = Status::Found(r);
                if !self.updates.cancel.load(Ordering::Relaxed) {
                    log::warn!("update: {e}");
                    self.updates.by_hand = true;
                    if let Some(id) = self.target_window() {
                        self.toast(id, crate::i18n::tf("update.byHand", &[&e]), true);
                    }
                }
            }
        }
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
        self.test_update();
    }

    /// End, put an update in place if there is one, and start again with the
    /// same tabs.
    pub fn restart_asking(&mut self, wid: WindowId) {
        if let Some(w) = self.windows.values_mut().find(|w| w.tabs.iter().any(|t| t.edit.dirty())) {
            let yes = crate::window::Action::run(|app, _| app.restart_now());
            w.open_dialog(crate::window::Overlay::Confirm(crate::window::ConfirmState { text: t("confirm.discard").into(), yes: Some(yes) }));
            w.window.focus_window();
            w.request_redraw();
            return;
        }
        let _ = wid;
        self.restart_now();
    }

    fn restart_now(&mut self) {
        let mut windows: Vec<_> = self.windows.iter().collect();
        // the window in front comes last, on top
        windows.sort_by_key(|(id, _)| self.last_active == Some(**id));
        let list = windows.into_iter().map(|(_, w)| {
            let files: Vec<_> = w.tabs.iter().enumerate().filter_map(|(i, t)| Some((i, t.path.clone()?))).collect();
            let shown = files.iter().position(|(i, _)| *i == w.active).unwrap_or(0);
            (files.into_iter().map(|(_, p)| p).collect(), shown)
        });
        crate::install::Session { windows: list.collect() }.save();
        self.restart = true;
        // asked before
        self.discard = true;
        self.quit = true;
    }

    /// For tests (`LUMEO_TEST_UPDATE`): press the buttons.
    fn test_update(&mut self) {
        if std::env::var_os("LUMEO_TEST_UPDATE").is_none() {
            return;
        }
        let Some(id) = self.target_window() else { return };
        match self.updates.status {
            Status::Found(_) if !self.updates.by_hand => self.get_update(id),
            Status::Ready(_) => self.restart_asking(id),
            _ => {}
        }
    }

    pub fn close_notice(&mut self) {
        self.updates.notice = false;
        for w in self.windows.values_mut() {
            w.request_redraw();
        }
    }

    /// Don't mention this version again until the user asks.
    pub fn skip_update(&mut self) {
        self.close_notice();
        if let Status::Found(r) = &self.updates.status {
            self.config.update_skipped = r.version.clone();
            self.mark_config();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, asset: &str, host: &str) -> Vec<u8> {
        serde_json::json!({
            "tag_name": tag,
            "html_url": format!("{host}releases/tag/{tag}"),
            "assets": [
                { "name": "notes.txt", "state": "uploaded", "browser_download_url": format!("{host}x") },
                { "name": asset, "state": "uploaded", "size": 5, "digest": format!("sha256:{}", "Ab".repeat(32)), "browser_download_url": format!("{host}releases/download/{tag}/{asset}") },
            ],
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn finds_newer_releases_only() {
        let zip = "lumeo-v0.10.0-windows-x64.zip";
        let r = newer(&answer("v0.10.0", zip, REPO), "0.9.1", &[REPO]).unwrap().unwrap();
        assert_eq!(r.version, "0.10.0");
        assert_eq!((r.size, r.sha256), (5, Some("ab".repeat(32))));
        assert_eq!(r.archive, format!("{REPO}releases/download/v0.10.0/{zip}"));
        assert_eq!(newer(&answer("v0.10.0", zip, REPO), "0.10.0", &[REPO]), Ok(None));
        assert_eq!(newer(&answer("v0.10.0", zip, REPO), "1.0.0", &[REPO]), Ok(None));
        // the archive isn't there yet
        assert_eq!(newer(&answer("v0.10.0", "source.zip", REPO), "0.9.1", &[REPO]), Ok(None));
        // never send the user anywhere else
        assert_eq!(newer(&answer("v0.10.0", zip, "https://example.com/"), "0.9.1", &[REPO]), Ok(None));
        assert!(newer(b"<html>", "0.9.1", &[REPO]).is_err());
        assert!(newer(b"{\"message\":\"Not Found\"}", "0.9.1", &[REPO]).is_err());
        assert!(parse_version(VERSION).is_some());
    }

    #[test]
    fn remembers_a_release_until_it_is_old() {
        let zip = "lumeo-v0.10.0-windows-x64.zip";
        let r = newer(&answer("v0.10.0", zip, REPO), "0.9.1", &[REPO]).unwrap().unwrap();
        assert!(still_newer(&r, "0.9.1", &[REPO]));
        assert!(!still_newer(&r, "0.10.0", &[REPO]));
        assert!(!still_newer(&r, "0.11.0", &[REPO]));
        assert!(!still_newer(&Release { archive: "https://example.com/a.zip".into(), ..r.clone() }, "0.9.1", &[REPO]));
        assert!(!still_newer(&Release { version: "?".into(), ..r }, "0.9.1", &[REPO]));
    }

    #[test]
    fn asks_at_every_start_but_not_too_often() {
        let now = 1_800_000_000;
        assert!(due(now, 0, true) && due(now, 0, false));
        assert!(due(now, now - 3600, true) && !due(now, now - 3600, false));
        assert!(!due(now, now - 60, true));
        assert!(due(now, now - DAY, false));
        assert!(due(now, now + DAY, true));
    }
}
