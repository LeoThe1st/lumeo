//! Persistent settings (JSON in the user's config directory).

use crate::media::folder::SortMode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePref {
    #[default]
    System,
    Dark,
    Light,
}

/// Which graphics card draws the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GpuPref {
    /// The one Windows assigns to the program.
    #[default]
    Auto,
    Integrated,
    Discrete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LangPref {
    #[default]
    System,
    En,
    Ru,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WheelAction {
    #[default]
    Zoom,
    Navigate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ReadingLayout {
    Single,
    #[default]
    Double,
    Vertical,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecentEntry {
    pub path: PathBuf,
    /// Seconds since the Unix epoch.
    pub time: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct WindowGeom {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub maximized: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemePref,
    pub language: LangPref,
    pub sort: SortMode,
    pub wheel: WheelAction,
    pub volume: f64,
    pub muted: bool,
    pub loop_video: bool,
    pub autoplay_next_audio: bool,
    pub autoplay_video: bool,
    pub filmstrip: bool,
    pub timeline: bool,
    pub wrap_navigation: bool,
    pub slideshow_seconds: f32,
    pub jpeg_quality: u8,
    pub reading_layout: ReadingLayout,
    pub reading_rtl: bool,
    pub reading_cover_single: bool,
    pub smooth_pixels: bool,
    pub color_managed: bool,
    /// Show a RAW file and its JPEG as one photo.
    pub pair_raw: bool,
    /// Go on with long videos where they were left.
    pub resume: bool,
    /// Decode and draw videos on the graphics card.
    pub video_gpu: bool,
    /// Takes effect at the next start.
    pub gpu: GpuPref,
    /// Look for a new version at the start and once a day.
    pub check_updates: bool,
    /// When that was last done (seconds since 1970).
    pub update_checked: u64,
    /// The newer version that was found then.
    pub update_found: Option<crate::update::Release>,
    /// The version not to tell about.
    pub update_skipped: String,
    /// Go to the next photo after rating or flagging one.
    pub mark_advance: bool,
    /// Export of photos: JPEG quality, longest side (0 = as it is) and
    /// whether to take the RAW file of a pair.
    pub export_quality: u8,
    pub export_side: u32,
    pub export_raw: bool,
    /// Where photos were last copied or moved to.
    pub last_target: Option<PathBuf>,
    pub recent: Vec<RecentEntry>,
    pub pinned: Vec<PathBuf>,
    pub window: Option<WindowGeom>,
    /// command id -> chords (overrides defaults)
    pub keybindings: HashMap<String, Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: ThemePref::System,
            language: LangPref::System,
            sort: SortMode::default(),
            wheel: WheelAction::Zoom,
            volume: 80.0,
            muted: false,
            loop_video: false,
            autoplay_next_audio: true,
            autoplay_video: true,
            filmstrip: false,
            timeline: true,
            wrap_navigation: true,
            slideshow_seconds: 4.0,
            jpeg_quality: 92,
            reading_layout: ReadingLayout::Double,
            reading_rtl: false,
            reading_cover_single: true,
            smooth_pixels: false,
            color_managed: true,
            pair_raw: true,
            resume: true,
            video_gpu: true,
            gpu: GpuPref::Auto,
            check_updates: true,
            update_checked: 0,
            update_found: None,
            update_skipped: String::new(),
            mark_advance: false,
            export_quality: 90,
            export_side: 0,
            export_raw: false,
            last_target: None,
            recent: Vec::new(),
            pinned: Vec::new(),
            window: None,
            keybindings: HashMap::new(),
        }
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn config_dir() -> PathBuf {
    if let Ok(p) = std::env::var("LUMEO_CONFIG_DIR") {
        return PathBuf::from(p);
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("lumeo")
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.json")
    }

    pub fn load() -> Config {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(s) = serde_json::to_vec_pretty(self) {
            let tmp = dir.join("config.json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, Self::path());
            }
        }
    }

    pub fn add_recent(&mut self, path: &std::path::Path) {
        self.recent.retain(|r| r.path != path);
        self.recent.insert(0, RecentEntry { path: path.to_path_buf(), time: now_secs() });
        self.recent.truncate(300);
    }

    pub fn toggle_pin(&mut self, dir: &std::path::Path) -> bool {
        if let Some(i) = self.pinned.iter().position(|p| p == dir) {
            self.pinned.remove(i);
            false
        } else {
            self.pinned.push(dir.to_path_buf());
            true
        }
    }
}
