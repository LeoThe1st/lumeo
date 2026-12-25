//! A tab: what is shown, where it came from, how it is viewed and edited.

use crate::edit::{AvEdit, EditState};
use crate::geom::{Rect, Vec2, vec2};
use crate::gfx::GpuImage;
use crate::media::MediaKind;
use crate::media::decode::Decoded;
use crate::media::folder::Navigator;
use crate::media::player::Player;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static NEXT_TAB: AtomicU64 = AtomicU64::new(1);

pub struct ImageContent {
    /// Decoded original.
    pub source: Arc<Decoded>,
    /// After geometric edits (same Arc as `source` when unedited).
    pub display: Arc<Decoded>,
    pub gpu: Option<GpuImage>,
    pub gpu_frame: usize,
    pub frame: usize,
    pub next_frame_at: Option<Instant>,
    pub playing: bool,
}

impl ImageContent {
    pub fn new(d: Arc<Decoded>) -> Self {
        ImageContent { source: d.clone(), display: d, gpu: None, gpu_frame: usize::MAX, frame: 0, next_frame_at: None, playing: true }
    }
    pub fn size(&self) -> (u32, u32) {
        (self.display.width, self.display.height)
    }
}

pub struct MediaContent {
    pub player: Player,
    pub texture: Option<Arc<crate::gfx::GpuTexture>>,
    pub tex_size: (u32, u32),
    /// `texture` belongs to mpv.
    pub shared: bool,
    pub kind: MediaKind,
    pub scrub: Option<f64>,
    pub hover_time: Option<f64>,
    /// When the note "playback went on from ..." appeared.
    pub resume_note: Option<Instant>,
}

pub enum Content {
    Empty,
    Loading,
    Image(ImageContent),
    Media(Box<MediaContent>),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewState {
    pub fit: bool,
    pub zoom: f32,
    /// Image-space point shown at the viewport centre.
    pub center: Vec2,
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState { fit: true, zoom: 1.0, center: Vec2::ZERO }
    }
}

pub const ZOOM_STEPS: &[f32] = &[
    0.02, 0.03, 0.05, 0.0625, 0.08, 0.1, 0.125, 0.15, 0.2, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0,
    5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 25.0, 32.0, 40.0, 50.0, 64.0,
];

impl ViewState {
    pub fn fit_zoom(img_w: f32, img_h: f32, vp: Rect) -> f32 {
        crate::geom::fit_scale(img_w, img_h, vp.w(), vp.h()).min(1.0)
    }

    /// Effective zoom (screen px per image px).
    pub fn effective(&self, img_w: f32, img_h: f32, vp: Rect) -> f32 {
        if self.fit { Self::fit_zoom(img_w, img_h, vp) } else { self.zoom }
    }

    /// Screen rect of the image.
    pub fn image_rect(&self, img_w: f32, img_h: f32, vp: Rect) -> Rect {
        let z = self.effective(img_w, img_h, vp);
        let c = if self.fit { vec2(img_w / 2.0, img_h / 2.0) } else { self.center };
        let vc = vp.center();
        let x0 = vc.x - c.x * z;
        let y0 = vc.y - c.y * z;
        Rect::new(x0, y0, x0 + img_w * z, y0 + img_h * z)
    }

    pub fn screen_to_image(&self, p: Vec2, img_w: f32, img_h: f32, vp: Rect) -> Vec2 {
        let r = self.image_rect(img_w, img_h, vp);
        let z = self.effective(img_w, img_h, vp);
        vec2((p.x - r.x0) / z, (p.y - r.y0) / z)
    }

    pub fn set_zoom_at(&mut self, new_zoom: f32, anchor: Vec2, img_w: f32, img_h: f32, vp: Rect) {
        let old = self.effective(img_w, img_h, vp);
        let ip = self.screen_to_image(anchor, img_w, img_h, vp);
        let nz = new_zoom.clamp(0.01, 64.0);
        let vc = vp.center();
        self.fit = false;
        self.zoom = nz;
        self.center = vec2(ip.x - (anchor.x - vc.x) / nz, ip.y - (anchor.y - vc.y) / nz);
        let _ = old;
        self.clamp(img_w, img_h, vp);
    }

    pub fn step_zoom(&mut self, dir: i32, anchor: Vec2, img_w: f32, img_h: f32, vp: Rect) {
        let cur = self.effective(img_w, img_h, vp);
        let fit = Self::fit_zoom(img_w, img_h, vp);
        let next = if dir > 0 {
            ZOOM_STEPS.iter().copied().find(|&z| z > cur * 1.001).unwrap_or(64.0)
        } else {
            ZOOM_STEPS.iter().rev().copied().find(|&z| z < cur * 0.999).unwrap_or(0.01)
        };
        // snap to fit when crossing it
        let crosses = (cur < fit && next > fit) || (cur > fit && next < fit);
        if crosses && (fit - cur).abs() > 0.001 {
            self.set_zoom_at(fit, anchor, img_w, img_h, vp);
            self.fit = true;
            return;
        }
        self.set_zoom_at(next, anchor, img_w, img_h, vp);
    }

    /// Smooth zoom for wheel/trackpad: multiply by `factor`.
    pub fn zoom_by(&mut self, factor: f32, anchor: Vec2, img_w: f32, img_h: f32, vp: Rect) {
        let cur = self.effective(img_w, img_h, vp);
        let fit = Self::fit_zoom(img_w, img_h, vp);
        let mut next = cur * factor;
        if (cur < fit && next >= fit) || (cur > fit && next <= fit) {
            next = fit;
        }
        self.set_zoom_at(next, anchor, img_w, img_h, vp);
        if (next - fit).abs() < 1e-4 {
            self.fit = true;
        }
    }

    pub fn pan(&mut self, d: Vec2, img_w: f32, img_h: f32, vp: Rect) {
        if self.fit {
            let z = self.effective(img_w, img_h, vp);
            let fits = img_w * z <= vp.w() + 0.5 && img_h * z <= vp.h() + 0.5;
            if fits {
                return;
            }
            self.zoom = z;
            self.center = vec2(img_w / 2.0, img_h / 2.0);
            self.fit = false;
        }
        self.center = self.center - d * (1.0 / self.zoom);
        self.clamp(img_w, img_h, vp);
    }

    pub fn clamp(&mut self, img_w: f32, img_h: f32, vp: Rect) {
        if self.fit {
            return;
        }
        let z = self.zoom;
        let half_w = vp.w() / 2.0 / z;
        let half_h = vp.h() / 2.0 / z;
        self.center.x = if img_w <= half_w * 2.0 { img_w / 2.0 } else { self.center.x.clamp(half_w, img_w - half_w) };
        self.center.y = if img_h <= half_h * 2.0 { img_h / 2.0 } else { self.center.y.clamp(half_h, img_h - half_h) };
    }

    pub fn can_pan(&self, img_w: f32, img_h: f32, vp: Rect) -> bool {
        let z = self.effective(img_w, img_h, vp);
        img_w * z > vp.w() + 0.5 || img_h * z > vp.h() + 0.5
    }
}

pub struct Tab {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub kind: Option<MediaKind>,
    pub nav: Navigator,
    pub history: Vec<PathBuf>,
    pub hist_pos: usize,
    pub content: Content,
    pub view: ViewState,
    pub edit: EditState,
    pub av: AvEdit,
    /// Name for content without a file (pasted image).
    pub virtual_name: Option<String>,
    pub load_started: Instant,
    pub reading_scroll: f32,
    pub raw_full_requested: bool,
    /// The file changed on disk: show the next decode in place of this one.
    pub reload: bool,
}

impl Tab {
    pub fn new() -> Tab {
        Tab {
            id: NEXT_TAB.fetch_add(1, Ordering::Relaxed),
            path: None,
            kind: None,
            nav: Navigator::default(),
            history: Vec::new(),
            hist_pos: 0,
            content: Content::Empty,
            view: ViewState::default(),
            edit: EditState::default(),
            av: AvEdit::default(),
            virtual_name: None,
            load_started: Instant::now(),
            reading_scroll: 0.0,
            raw_full_requested: false,
            reload: false,
        }
    }

    pub fn title(&self) -> String {
        if let Some(n) = &self.virtual_name {
            return n.clone();
        }
        match &self.path {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned()),
            None => crate::i18n::t("tab.new").to_string(),
        }
    }

    pub fn is_image(&self) -> bool {
        matches!(self.content, Content::Image(_)) || self.kind.is_some_and(|k| k.is_image())
    }

    pub fn is_av(&self) -> bool {
        matches!(self.content, Content::Media(_))
    }

    pub fn image(&self) -> Option<&ImageContent> {
        match &self.content {
            Content::Image(i) => Some(i),
            _ => None,
        }
    }

    pub fn image_mut(&mut self) -> Option<&mut ImageContent> {
        match &mut self.content {
            Content::Image(i) => Some(i),
            _ => None,
        }
    }

    pub fn media(&self) -> Option<&MediaContent> {
        match &self.content {
            Content::Media(m) => Some(m),
            _ => None,
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut MediaContent> {
        match &mut self.content {
            Content::Media(m) => Some(m),
            _ => None,
        }
    }

    /// Size of what is displayed (after edits), in pixels.
    pub fn display_size(&self) -> Option<(f32, f32)> {
        match &self.content {
            Content::Image(i) => Some((i.display.width as f32, i.display.height as f32)),
            Content::Media(m) => {
                let st = m.player.state.lock().unwrap();
                if st.video_w > 0 && st.video_h > 0 && st.has_video {
                    Some((st.video_w as f32, st.video_h as f32))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn push_history(&mut self, p: &std::path::Path) {
        if self.history.get(self.hist_pos).map(|h| h.as_path()) == Some(p) {
            return;
        }
        if !self.history.is_empty() {
            self.history.truncate(self.hist_pos + 1);
        }
        self.history.push(p.to_path_buf());
        self.hist_pos = self.history.len() - 1;
    }
}
