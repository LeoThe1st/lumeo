//! Looks for a newer release on GitHub. Nothing is installed: the button
//! opens the archive's address in the browser.

use crate::app::App;
use crate::config::now_secs;
use crate::i18n::t;
use crate::media::loader::Msg;
use std::time::{Duration, Instant};
use winit::window::WindowId;

const REPO: &str = "https://github.com/LeoThe1st/lumeo/";
const LATEST: &str = "https://api.github.com/repos/LeoThe1st/lumeo/releases/latest";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub archive: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Unknown,
    Checking,
    Latest,
    Found(Release),
    Failed,
}

pub struct Updates {
    pub status: Status,
    /// Show the notice about the new version.
    pub notice: bool,
    /// When to think about checking next.
    next: Instant,
    /// Tell the outcome even if there is nothing new.
    asked: bool,
}

impl Default for Updates {
    fn default() -> Self {
        // not while the program is busy starting
        Updates { status: Status::Unknown, notice: false, next: Instant::now() + Duration::from_secs(5), asked: false }
    }
}

fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut p = s.trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let v = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(v)
}

/// The release in GitHub's answer if it is newer than `current` and its
/// archive is ready (it appears some minutes after the release).
fn newer(json: &[u8], current: &str) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("no version in the answer")?;
    let latest = parse_version(tag).ok_or_else(|| format!("unknown version {tag:?}"))?;
    if Some(latest) <= parse_version(current) {
        return Ok(None);
    }
    // these go to the browser: only addresses of this project
    let url = |v: &serde_json::Value| v.as_str().filter(|u| u.starts_with(REPO)).map(str::to_string);
    let archive = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["state"] == "uploaded" && a["name"].as_str().is_some_and(|n| n.ends_with("-windows-x64.zip")))
        .find_map(|a| url(&a["browser_download_url"]));
    let (Some(archive), Some(page)) = (archive, url(&v["html_url"])) else { return Ok(None) };
    Ok(Some(Release { version: tag.trim_start_matches('v').to_string(), page, archive }))
}

/// Ask GitHub. Takes a while, not for the UI thread.
pub fn check() -> Result<Option<Release>, String> {
    // for tests
    let url = std::env::var("LUMEO_UPDATE_URL").unwrap_or_else(|_| LATEST.into());
    newer(&crate::platform::http_get(&url, &format!("lumeo/{VERSION}"))?, VERSION)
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
        if self.updates.status == Status::Checking {
            return;
        }
        self.updates.status = Status::Checking;
        let (tx, waker) = self.sh().loader.sender();
        // a thread of its own: a dead network must not hold up anything else
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Update(check()));
            waker();
        });
    }

    /// Check once a day if that is allowed. Returns when to call this again.
    pub fn auto_check_updates(&mut self) -> Option<Instant> {
        if !self.config.check_updates || !self.first_frame_done {
            return None;
        }
        if Instant::now() >= self.updates.next {
            self.updates.next = Instant::now() + Duration::from_secs(60 * 60);
            // a clock that was set back must not stop the checks
            if now_secs().abs_diff(self.config.update_checked) >= DAY {
                self.check_updates(false);
            }
        }
        Some(self.updates.next)
    }

    pub fn update_checked(&mut self, result: Result<Option<Release>, String>) {
        let asked = std::mem::take(&mut self.updates.asked);
        if result.is_ok() {
            self.config.update_checked = now_secs();
            self.mark_config();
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
                self.updates.notice = asked || self.config.update_skipped != r.version;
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
    }

    pub fn download_update(&mut self, wid: WindowId) {
        if let Status::Found(r) = &self.updates.status {
            crate::platform::open_url(&r.archive);
            self.updates.notice = false;
            self.toast(wid, t("update.downloading"), false);
        }
    }

    /// Don't mention this version again until the user asks.
    pub fn skip_update(&mut self) {
        self.updates.notice = false;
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
                { "name": asset, "state": "uploaded", "browser_download_url": format!("{host}releases/download/{tag}/{asset}") },
            ],
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn finds_newer_releases_only() {
        let zip = "lumeo-v0.10.0-windows-x64.zip";
        let r = newer(&answer("v0.10.0", zip, REPO), "0.9.1").unwrap().unwrap();
        assert_eq!(r.version, "0.10.0");
        assert_eq!(r.archive, format!("{REPO}releases/download/v0.10.0/{zip}"));
        assert_eq!(newer(&answer("v0.10.0", zip, REPO), "0.10.0"), Ok(None));
        assert_eq!(newer(&answer("v0.10.0", zip, REPO), "1.0.0"), Ok(None));
        // the archive isn't there yet
        assert_eq!(newer(&answer("v0.10.0", "source.zip", REPO), "0.9.1"), Ok(None));
        // never send the user anywhere else
        assert_eq!(newer(&answer("v0.10.0", zip, "https://example.com/"), "0.9.1"), Ok(None));
        assert!(newer(b"<html>", "0.9.1").is_err());
        assert!(newer(b"{\"message\":\"Not Found\"}", "0.9.1").is_err());
        assert!(parse_version(VERSION).is_some());
    }
}
