//! Media types, decoding and background loading.

pub mod decode;
pub mod develop;
pub mod folder;
pub mod histogram;
pub mod loader;
pub mod marks;
pub mod mpv;
pub mod peek;
pub mod player;
pub mod raw;
pub mod resume;
pub mod thumbs;
pub mod tracks;
pub mod watch;

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MediaKind {
    Image,
    Raw,
    Video,
    Audio,
}

impl MediaKind {
    pub fn is_image(self) -> bool {
        matches!(self, MediaKind::Image | MediaKind::Raw)
    }
    pub fn is_av(self) -> bool {
        matches!(self, MediaKind::Video | MediaKind::Audio)
    }
    /// Group used by "next of the same type" navigation.
    pub fn group(self) -> u8 {
        match self {
            MediaKind::Image | MediaKind::Raw => 0,
            MediaKind::Video => 1,
            MediaKind::Audio => 2,
        }
    }
}

pub const IMAGE_EXTS: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "dib", "tif", "tiff", "ico", "cur", "avif",
    "heic", "heif", "jxl", "tga", "qoi", "pnm", "pbm", "pgm", "ppm", "pam", "hdr", "exr", "dds", "jxr", "wdp", "ff",
];

pub const RAW_EXTS: &[&str] = &[
    "arw", "srf", "sr2", "cr2", "cr3", "crw", "nef", "nrw", "dng", "raf", "orf", "rw2", "rwl", "pef", "srw", "x3f",
    "3fr", "fff", "iiq", "mos", "mef", "mrw", "kdc", "dcr", "erf", "ari", "raw", "dcs", "k25", "cap", "gpr",
];

pub const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "flv", "mpg", "mpeg", "m2v", "m2ts", "mts", "ts", "3gp", "3g2",
    "ogv", "vob", "rm", "rmvb", "asf", "divx", "f4v", "hevc", "h264", "h265", "y4m", "mxf", "dv",
];

pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "m4b", "aac", "wma", "alac", "aif", "aiff", "aifc", "ape", "wv",
    "mka", "amr", "ac3", "eac3", "dts", "mpc", "tta", "caf", "spx", "mid", "midi",
];

pub fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn kind_of(path: &Path) -> Option<MediaKind> {
    kind_of_ext(&ext_of(path))
}

pub fn kind_of_ext(ext: &str) -> Option<MediaKind> {
    if IMAGE_EXTS.contains(&ext) {
        Some(MediaKind::Image)
    } else if RAW_EXTS.contains(&ext) {
        Some(MediaKind::Raw)
    } else if VIDEO_EXTS.contains(&ext) {
        Some(MediaKind::Video)
    } else if AUDIO_EXTS.contains(&ext) {
        Some(MediaKind::Audio)
    } else {
        None
    }
}

pub fn human_size(bytes: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", U[i]) }
}

pub fn format_time(secs: f64) -> String {
    let s = secs.max(0.0);
    let total = s as u64;
    let h = total / 3600;
    let m = (total / 60) % 60;
    let sec = total % 60;
    if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") }
}

pub fn format_time_precise(secs: f64) -> String {
    let s = secs.max(0.0);
    let total = s as u64;
    let ms = ((s - total as f64) * 1000.0) as u64;
    let h = total / 3600;
    let m = (total / 60) % 60;
    let sec = total % 60;
    if h > 0 { format!("{h}:{m:02}:{sec:02}.{ms:03}") } else { format!("{m}:{sec:02}.{ms:03}") }
}
