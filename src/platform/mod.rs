//! OS integration. Windows gets the real implementations (Explorer order,
//! shell thumbnails, WIC codecs, clipboard file lists, file associations);
//! other platforms get portable fallbacks so the app can be developed and
//! tested anywhere.

#[cfg(windows)]
mod windows;

use crate::media::decode::Decoded;
use std::path::{Path, PathBuf};

pub fn set_clipboard_text(s: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(s.to_string());
    }
}

pub fn get_clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

pub fn set_clipboard_image(w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: rgba.into() })
        .map_err(|e| e.to_string())
}

pub fn get_clipboard_image() -> Option<(u32, u32, Vec<u8>)> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let img = cb.get_image().ok()?;
    Some((img.width as u32, img.height as u32, img.bytes.into_owned()))
}

/// Called at the start of every worker thread.
pub fn init_worker_thread() {
    #[cfg(windows)]
    {
        windows::init_com_mta();
        windows::lower_thread_priority();
    }
}

#[cfg(windows)]
pub fn str_cmp_logical(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    Some(windows::str_cmp_logical(a, b))
}

/// File order of an open Explorer window that shows `dir`.
#[allow(unused_variables)]
pub fn explorer_order(dir: &Path) -> Option<Vec<PathBuf>> {
    #[cfg(windows)]
    {
        windows::explorer_order(dir)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Decode through Windows Imaging Component (HEIC, AVIF, JXR, RAW codecs, ...).
#[allow(unused_variables)]
pub fn wic_decode(path: &Path) -> Result<Decoded, String> {
    #[cfg(windows)]
    {
        windows::wic_decode(path)
    }
    #[cfg(not(windows))]
    {
        Err("this format needs Windows Imaging Component".into())
    }
}

#[allow(unused_variables)]
pub fn shell_thumbnail(path: &Path, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(windows)]
    {
        windows::shell_thumbnail(path, size)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn reveal_in_file_manager(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = path.parent().unwrap_or(path);
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

pub fn open_with_default(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(path).spawn();
    }
}

/// Open a web page in the browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    windows::open_url(url);
    #[cfg(not(windows))]
    open_with_default(Path::new(url));
}

/// Fetch a small file from the web.
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    http_fetch(url, &mut |data| {
        out.extend_from_slice(data);
        if out.len() > 1 << 20 { Err("the answer is too long".into()) } else { Ok(()) }
    })?;
    Ok(out)
}

/// Fetch something from the web piece by piece; an error from `sink` stops.
pub fn http_fetch(url: &str, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let agent = concat!("lumeo/", env!("CARGO_PKG_VERSION"));
    #[cfg(windows)]
    {
        windows::http_fetch(url, agent, sink)
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        let mut child = std::process::Command::new("curl")
            .args(["-fsSL", "--connect-timeout", "10", "--speed-time", "15", "--speed-limit", "1", "-A", agent, "--", url])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("curl: {e}"))?;
        let mut out = child.stdout.take().ok_or("curl")?;
        let mut buf = vec![0u8; 64 * 1024];
        let r = loop {
            match out.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    if let Err(e) = sink(&buf[..n]) {
                        break Err(e);
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        };
        if r.is_err() {
            let _ = child.kill();
        }
        drop(out);
        let o = child.wait_with_output().map_err(|e| e.to_string())?;
        r?;
        if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
    }
}

/// Lets the installer see that the program is running.
pub fn announce_running() {
    #[cfg(windows)]
    windows::announce_running();
}

/// Wait until another process has ended.
pub fn wait_for_exit(pid: u32, at_most: std::time::Duration) {
    #[cfg(windows)]
    windows::wait_for_exit(pid, at_most);
    #[cfg(not(windows))]
    {
        let end = std::time::Instant::now() + at_most;
        while Path::new(&format!("/proc/{pid}")).exists() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// Tell the list of installed programs, if the installer put this one there.
#[allow(unused_variables)]
pub fn set_installed_version(home: &Path, version: &str) {
    #[cfg(windows)]
    windows::set_installed_version(home, version);
}

#[allow(unused_variables)]
pub fn show_properties(path: &Path) -> bool {
    #[cfg(windows)]
    {
        windows::show_properties(path)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Put files on the clipboard so they can be pasted in a file manager.
#[allow(unused_variables)]
pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::copy_files(paths)
    }
    #[cfg(not(windows))]
    {
        let uris: Vec<String> = paths.iter().map(|p| format!("file://{}", p.display())).collect();
        set_clipboard_text(&uris.join("\n"));
        Ok(())
    }
}

/// Files currently on the clipboard (copied in a file manager).
pub fn clipboard_files() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        windows::clipboard_files()
    }
    #[cfg(not(windows))]
    {
        get_clipboard_text()
            .map(|t| {
                t.lines()
                    .filter_map(|l| l.trim().strip_prefix("file://").map(PathBuf::from))
                    .filter(|p| p.exists())
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub fn move_to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

/// Register lumeo for its file types (per user, no admin needed).
pub fn register_file_associations() -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::register_associations(true)
    }
    #[cfg(not(windows))]
    {
        Err("file associations are only supported on Windows".into())
    }
}

pub fn unregister_file_associations() -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::register_associations(false)
    }
    #[cfg(not(windows))]
    {
        Err("file associations are only supported on Windows".into())
    }
}

pub fn open_default_apps_settings() {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg("ms-settings:defaultapps").spawn();
    }
}

/// Allow the already running instance to take focus (called by a second instance).
pub fn allow_foreground_switch() {
    #[cfg(windows)]
    windows::allow_set_foreground();
}

#[allow(unused_variables)]
pub fn set_wallpaper(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set_wallpaper(path)
    }
    #[cfg(not(windows))]
    {
        Err("not supported on this platform".into())
    }
}

pub fn system_dark_mode() -> Option<bool> {
    #[cfg(windows)]
    {
        windows::apps_use_dark_theme()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Private memory of this process in bytes: the private working set on
/// Windows (what Task Manager shows), anonymous resident memory elsewhere.
pub fn memory_usage() -> Option<u64> {
    #[cfg(windows)]
    {
        windows::memory_usage()
    }
    #[cfg(not(windows))]
    {
        let s = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = s.lines().find(|l| l.starts_with("RssAnon:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    }
}

/// What has to stay on while media plays.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Awake {
    #[default]
    Normal,
    /// No sleep, but the screen may turn off (music).
    System,
    /// The screen stays on (video, slideshow).
    Display,
}

/// Lasts until the next call. Call it from the UI thread only: Windows ties
/// the request to the thread.
pub fn keep_awake(a: Awake) {
    log::info!("keep awake: {a:?}");
    #[cfg(windows)]
    windows::keep_awake(a);
}

/// ICC profile of the monitor called `name` (as winit names it). `None` means
/// sRGB, which is also right when Windows itself converts colours (HDR and
/// automatic colour management).
#[allow(unused_variables)]
pub fn monitor_icc(name: &str) -> Option<Vec<u8>> {
    if let Some(p) = std::env::var_os("LUMEO_MONITOR_ICC") {
        return std::fs::read(p).ok();
    }
    #[cfg(windows)]
    {
        windows::monitor_icc(name)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Memory cards and USB sticks.
#[allow(unused_variables)]
pub fn is_removable(dir: &Path) -> bool {
    #[cfg(windows)]
    {
        windows::is_removable(dir)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn os_version() -> String {
    #[cfg(windows)]
    {
        windows::os_version()
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_string()
    }
}

/// Log crashes that aren't Rust panics (drivers, codecs, libmpv).
pub fn install_crash_handler() {
    #[cfg(windows)]
    windows::install_crash_handler();
}

#[cfg(windows)]
pub fn raw_stack() -> String {
    windows::raw_stack()
}
