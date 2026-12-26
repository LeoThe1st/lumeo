//! Subtitle and audio tracks, and chapters of a video.

use super::mpv::Handle;
use super::{VIDEO_EXTS, ext_of};
use std::path::{Path, PathBuf};

pub const SUBTITLE_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi", "ttml"];

pub fn is_subtitles(p: &Path) -> bool {
    SUBTITLE_EXTS.contains(&ext_of(p).as_str())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Subtitles,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    pub id: i64,
    pub title: String,
    pub lang: String,
    pub selected: bool,
}

impl Track {
    pub fn label(&self) -> String {
        match (self.title.trim(), self.lang.trim()) {
            ("", "") => crate::i18n::tf("tracks.number", &[&self.id.to_string()]),
            ("", l) => l.to_string(),
            (t, l) if l.is_empty() || t.to_lowercase().contains(&l.to_lowercase()) => t.to_string(),
            (t, l) => format!("{t} ({l})"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub time: f64,
    pub title: String,
}

impl Chapter {
    pub fn label(&self, i: usize) -> String {
        if self.title.trim().is_empty() { crate::i18n::tf("chapters.number", &[&(i + 1).to_string()]) } else { self.title.trim().to_string() }
    }
}

pub fn read_tracks(h: &Handle) -> Vec<Track> {
    let n = h.get_i64("track-list/count").unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..n {
        let get = |k: &str| h.get_str(&format!("track-list/{i}/{k}")).unwrap_or_default();
        let kind = match get("type").as_str() {
            "audio" => TrackKind::Audio,
            "sub" => TrackKind::Subtitles,
            _ => continue,
        };
        let Some(id) = h.get_i64(&format!("track-list/{i}/id")) else { continue };
        let mut title = get("title");
        if title.is_empty() && get("external") == "yes" {
            title = super::folder::file_name(Path::new(&get("external-filename")));
        }
        out.push(Track { kind, id, title, lang: get("lang"), selected: get("selected") == "yes" });
    }
    out
}

pub fn read_chapters(h: &Handle) -> Vec<Chapter> {
    let n = h.get_i64("chapter-list/count").unwrap_or(0);
    let one = |i| Some(Chapter { time: h.get_f64(&format!("chapter-list/{i}/time"))?, title: h.get_str(&format!("chapter-list/{i}/title")).unwrap_or_default() });
    (0..n).filter_map(one).collect()
}

/// The chapter at `t`.
pub fn chapter_at(list: &[Chapter], t: f64) -> Option<usize> {
    list.iter().rposition(|c| c.time <= t)
}

/// The chapter playing now. After a jump to its start the time told by mpv can
/// be a little before it: with sound, by what is still to be heard.
pub fn chapter_now(list: &[Chapter], t: f64) -> Option<usize> {
    chapter_at(list, t + 0.25)
}

/// Where to go from `t` for the next or the previous chapter. Back means the
/// start of this one first, unless it has only just begun.
pub fn chapter_step(list: &[Chapter], t: f64, forward: bool) -> Option<usize> {
    let now = chapter_now(list, t);
    if forward {
        let next = now.map_or(0, |i| i + 1);
        return (next < list.len()).then_some(next);
    }
    let i = now?;
    if t - list[i].time > 3.0 { Some(i) } else { Some(i.saturating_sub(1)) }
}

/// The track after the selected one; `None` is "off". Subtitles can be off,
/// sound can't.
pub fn next_track(list: &[Track], kind: TrackKind) -> Option<&Track> {
    let of: Vec<&Track> = list.iter().filter(|t| t.kind == kind).collect();
    match of.iter().position(|t| t.selected) {
        Some(i) if i + 1 < of.len() => Some(of[i + 1]),
        Some(_) if kind == TrackKind::Subtitles => None,
        _ => of.first().copied(),
    }
}

/// The video that subtitles lie next to: `film.mkv` for `film.ru.srt`.
pub fn video_of(sub: &Path) -> Option<PathBuf> {
    let name = sub.file_stem()?.to_str()?.to_lowercase();
    let mut best: Option<(usize, PathBuf)> = None;
    for e in std::fs::read_dir(sub.parent()?).ok()?.flatten() {
        let p = e.path();
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()).map(|s| s.to_lowercase()) else { continue };
        let fits = name == stem || name.strip_prefix(&stem).is_some_and(|r| r.starts_with(['.', '_', '-', ' ']));
        if fits && VIDEO_EXTS.contains(&ext_of(&p).as_str()) && best.as_ref().is_none_or(|b| b.0 < stem.len()) {
            best = Some((stem.len(), p));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_through_chapters() {
        let list: Vec<Chapter> = [0.0, 60.0, 120.0].iter().map(|t| Chapter { time: *t, title: String::new() }).collect();
        assert_eq!(chapter_at(&list, 59.0), Some(0));
        assert_eq!((chapter_at(&list, 59.8), chapter_now(&list, 59.8)), (Some(0), Some(1)));
        // stands just before the chapter it has jumped to: goes on from there
        assert_eq!(chapter_step(&list, 59.8, true), Some(2));
        assert_eq!(chapter_step(&list, 30.0, true), Some(1));
        assert_eq!(chapter_step(&list, 130.0, true), None);
        assert_eq!(chapter_step(&list, 70.0, false), Some(1));
        assert_eq!(chapter_step(&list, 61.0, false), Some(0));
        assert_eq!(chapter_step(&list, 1.0, false), Some(0));
        assert_eq!(chapter_step(&[], 1.0, false), None);
        // the first chapter may start later than the video
        assert_eq!((chapter_at(&list[1..], 5.0), chapter_step(&list[1..], 5.0, true)), (None, Some(0)));
    }

    #[test]
    fn goes_round_the_tracks() {
        let track = |kind, id, selected| Track { kind, id, title: String::new(), lang: String::new(), selected };
        use TrackKind::*;
        let mut l = vec![track(Audio, 1, true), track(Subtitles, 1, false), track(Audio, 2, false), track(Subtitles, 2, false)];
        assert_eq!(next_track(&l, Audio).map(|t| t.id), Some(2));
        assert_eq!(next_track(&l, Subtitles).map(|t| t.id), Some(1));
        l[3].selected = true;
        assert_eq!(next_track(&l, Subtitles), None);
        (l[0].selected, l[2].selected) = (false, true);
        assert_eq!(next_track(&l, Audio).map(|t| t.id), Some(1));
        assert_eq!(next_track(&[], Audio), None);
    }

    #[test]
    fn finds_the_video_of_subtitles() {
        let d = std::env::temp_dir().join(format!("lumeo-subs-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Film.mkv", "Film.extra.mp4", "Film.jpg", "Film 2.mkv"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let of = |s: &str| video_of(&d.join(s)).map(|p| super::super::folder::file_name(&p));
        assert_eq!(of("film.srt").as_deref(), Some("Film.mkv"));
        assert_eq!(of("Film.ru.srt").as_deref(), Some("Film.mkv"));
        assert_eq!(of("Film.extra.en.ass").as_deref(), Some("Film.extra.mp4"));
        assert_eq!(of("Films.srt"), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
