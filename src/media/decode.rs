//! Decoding of still and animated images into straight-alpha RGBA8.

use super::{MediaKind, ext_of, kind_of};
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageReader};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Frame {
    pub rgba: Arc<Vec<u8>>,
    pub delay_ms: u32,
}

#[derive(Clone, Default, Debug)]
pub struct ImageInfo {
    pub format: String,
    pub bit_depth: String,
    pub has_alpha: bool,
    pub exif: Option<Vec<u8>>,
    pub icc: Option<Vec<u8>>,
    /// Colour space of the pixels (`None` = sRGB), from `icc` or `exif`.
    pub color: Option<Arc<crate::color::Profile>>,
    /// Human readable metadata (label, value).
    pub props: Vec<(String, String)>,
}

pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
    pub info: ImageInfo,
    /// True for a RAW file's embedded preview (a full develop may follow).
    pub preview: bool,
    /// Texture uploaded by the background loader.
    pub gpu: Option<Arc<crate::gfx::GpuImage>>,
    /// Set when the pixels were released after upload: decoding this file at
    /// this stage again gives them back (see [`Decoded::with_pixels`]).
    pub reload: Option<(PathBuf, Stage)>,
}

impl Decoded {
    pub fn new(width: u32, height: u32, frames: Vec<Frame>, mut info: ImageInfo, preview: bool) -> Decoded {
        if info.color.is_none() {
            info.color = crate::color::image_profile(info.icc.as_deref(), info.exif.as_deref());
        }
        Decoded { width, height, frames, info, preview, gpu: None, reload: None }
    }
    /// Bytes of pixel data held in RAM.
    pub fn bytes(&self) -> u64 {
        self.frames.iter().map(|f| f.rgba.len() as u64).sum()
    }
    /// Bytes of texture memory held on the GPU.
    pub fn gpu_bytes(&self) -> u64 {
        self.gpu.as_ref().map_or(0, |g| g.bytes())
    }
    pub fn has_pixels(&self) -> bool {
        !self.frames.is_empty() && self.frames.iter().all(|f| !f.rgba.is_empty())
    }
    /// Upload one frame, tagged with this image's colour space.
    pub fn upload(&self, up: &crate::gfx::Uploader, frame: usize) -> crate::gfx::GpuImage {
        let mut g = up.upload_image(self.width, self.height, &self.frames[frame].rgba, true);
        g.color = self.info.color.clone();
        g
    }
    /// Upload a still image to the GPU and drop its pixels from RAM; they are
    /// decoded again only when an edit, save or copy needs them.
    pub fn upload_and_release(&mut self, up: &crate::gfx::Uploader, path: &Path, stage: Stage) {
        if self.frames.len() != 1 || !self.has_pixels() {
            return;
        }
        self.gpu = Some(Arc::new(self.upload(up, 0)));
        self.frames[0].rgba = Arc::new(Vec::new());
        self.reload = Some((path.to_path_buf(), stage));
    }
    /// This image with its pixels in RAM, decoding the file again if they
    /// were released. Slow for large files: call it from a worker thread.
    pub fn with_pixels(self: &Arc<Self>) -> Result<Arc<Decoded>, String> {
        if self.has_pixels() {
            return Ok(self.clone());
        }
        let Some((path, stage)) = &self.reload else { return Err("image data is not available".into()) };
        let mut d = decode(path, *stage)?;
        if (d.width, d.height) != (self.width, self.height) {
            return Err("the file changed on disk".into());
        }
        d.gpu = self.gpu.clone();
        Ok(Arc::new(d))
    }
    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }
    pub fn from_dynamic(img: DynamicImage, info: ImageInfo, preview: bool) -> Decoded {
        let rgba = img.into_rgba8();
        let (w, h) = rgba.dimensions();
        Decoded::new(w, h, vec![Frame { rgba: Arc::new(rgba.into_raw()), delay_ms: 0 }], info, preview)
    }
    pub fn first(&self) -> &Arc<Vec<u8>> {
        &self.frames[0].rgba
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Fastest acceptable result (RAW: embedded preview).
    Quick,
    /// Full quality (RAW: demosaiced develop).
    Full,
}

const ANIM_BUDGET: u64 = 1_500_000_000;

pub fn decode(path: &Path, stage: Stage) -> Result<Decoded, String> {
    let ext = ext_of(path);
    match kind_of(path) {
        Some(MediaKind::Raw) => {
            return match stage {
                Stage::Quick => super::raw::decode_preview(path).or_else(|_| super::raw::decode_full(path)),
                Stage::Full => super::raw::decode_full(path),
            };
        }
        Some(MediaKind::Video) | Some(MediaKind::Audio) => return Err("not an image".into()),
        _ => {}
    }
    if ext == "jxl" {
        return decode_jxl(path);
    }
    if matches!(ext.as_str(), "heic" | "heif" | "avif" | "jxr" | "wdp") {
        return crate::platform::wic_decode(path).map_err(|e| format!("{e} (install the Windows codec extension for .{ext})"));
    }
    match decode_with_image(path) {
        Ok(d) => Ok(d),
        Err(e) => crate::platform::wic_decode(path).map_err(|_| e),
    }
}

fn read_meta<D: ImageDecoder>(dec: &mut D, info: &mut ImageInfo) {
    info.icc = dec.icc_profile().ok().flatten();
    info.exif = dec.exif_metadata().ok().flatten();
    let ct = dec.color_type();
    info.has_alpha = ct.has_alpha();
    info.bit_depth = format!("{} bit", ct.bits_per_pixel() / ct.channel_count() as u16);
}

fn decode_with_image(path: &Path) -> Result<Decoded, String> {
    let reader = ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let format = reader.format().ok_or_else(|| "unknown image format".to_string())?;
    let mut info = ImageInfo { format: format!("{format:?}").to_uppercase(), ..Default::default() };
    let file = || -> Result<BufReader<std::fs::File>, String> {
        Ok(BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?))
    };

    // Animated formats
    match format {
        image::ImageFormat::Gif => {
            let mut dec = image::codecs::gif::GifDecoder::new(file()?).map_err(|e| e.to_string())?;
            read_meta(&mut dec, &mut info);
            info.has_alpha = true;
            return collect_frames(dec.into_frames(), info);
        }
        image::ImageFormat::Png => {
            let mut dec = image::codecs::png::PngDecoder::new(file()?).map_err(|e| e.to_string())?;
            if dec.is_apng().unwrap_or(false) {
                read_meta(&mut dec, &mut info);
                info.format = "APNG".into();
                let apng = dec.apng().map_err(|e| e.to_string())?;
                return collect_frames(apng.into_frames(), info);
            }
        }
        image::ImageFormat::WebP => {
            let mut dec = image::codecs::webp::WebPDecoder::new(file()?).map_err(|e| e.to_string())?;
            if dec.has_animation() {
                read_meta(&mut dec, &mut info);
                return collect_frames(dec.into_frames(), info);
            }
        }
        _ => {}
    }

    let mut reader = ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    reader.no_limits();
    let mut dec = reader.into_decoder().map_err(|e| e.to_string())?;
    read_meta(&mut dec, &mut info);
    let orientation = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    if let Some(exif) = &info.exif {
        info.props = exif_props(exif);
    }
    Ok(Decoded::from_dynamic(img, info, false))
}

fn collect_frames(frames: image::Frames, info: ImageInfo) -> Result<Decoded, String> {
    let mut out = Vec::new();
    let mut total = 0u64;
    let (mut w, mut h) = (0, 0);
    for f in frames {
        let f = match f {
            Ok(f) => f,
            Err(e) => {
                if out.is_empty() {
                    return Err(e.to_string());
                }
                break;
            }
        };
        let (n, d) = f.delay().numer_denom_ms();
        let mut delay = if d == 0 { 100 } else { n / d };
        if delay < 20 {
            delay = 100; // browsers treat tiny delays as 100ms
        }
        let buf = f.into_buffer();
        w = buf.width();
        h = buf.height();
        total += buf.len() as u64;
        out.push(Frame { rgba: Arc::new(buf.into_raw()), delay_ms: delay });
        if total > ANIM_BUDGET {
            log::warn!("animation truncated at {} frames (memory budget)", out.len());
            break;
        }
    }
    if out.is_empty() {
        return Err("no frames".into());
    }
    Ok(Decoded::new(w, h, out, info, false))
}

fn decode_jxl(path: &Path) -> Result<Decoded, String> {
    let image = jxl_oxide::JxlImage::builder().open(path).map_err(|e| e.to_string())?;
    let mut info = ImageInfo { format: "JPEG XL".into(), ..Default::default() };
    // the decoder converts to its own output space: that is what the pixels are in
    info.icc = Some(image.rendered_icc()).filter(|v| !v.is_empty());
    let n = image.num_loaded_keyframes().max(1);
    let (tps_num, tps_den) = image
        .image_header()
        .metadata
        .animation
        .as_ref()
        .map(|a| (a.tps_numerator as u64, a.tps_denominator as u64))
        .unwrap_or((1000, 1));
    let mut frames = Vec::new();
    let (mut w, mut h) = (image.width(), image.height());
    let mut total = 0u64;
    for k in 0..n {
        let render = image.render_frame(k).map_err(|e| e.to_string())?;
        let mut stream = render.stream();
        w = stream.width();
        h = stream.height();
        let ch = stream.channels() as usize;
        let mut buf = vec![0u8; w as usize * h as usize * ch];
        stream.write_to_buffer(&mut buf);
        let rgba = expand_to_rgba(&buf, ch);
        info.has_alpha = ch == 2 || ch == 4;
        let delay = if n > 1 { ((render.duration() as u64 * 1000 * tps_den) / tps_num.max(1)).max(20) as u32 } else { 0 };
        total += rgba.len() as u64;
        frames.push(Frame { rgba: Arc::new(rgba), delay_ms: delay });
        if total > ANIM_BUDGET {
            break;
        }
    }
    info.bit_depth = "8 bit".into();
    Ok(Decoded::new(w, h, frames, info, false))
}

pub fn expand_to_rgba(buf: &[u8], ch: usize) -> Vec<u8> {
    match ch {
        4 => buf.to_vec(),
        3 => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        2 => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        1 => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => Vec::new(),
    }
}

/// Decode a small thumbnail with longest side <= `max`.
pub fn decode_thumbnail(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    if kind_of(path) == Some(MediaKind::Raw) {
        if let Ok(t) = super::raw::thumbnail(path, max) {
            return Ok(t);
        }
    }
    if ext_of(path) == "jpg" || ext_of(path) == "jpeg" {
        if let Some(t) = exif_thumbnail(path, max) {
            return Ok(t);
        }
    }
    let d = decode(path, Stage::Quick)?;
    let (w, h, mut px) = downscale(d.width, d.height, d.first(), max);
    if let Some(c) = &d.info.color {
        crate::color::to_srgb(c, &mut px);
    }
    Ok((w, h, px))
}

pub fn downscale(w: u32, h: u32, rgba: &[u8], max: u32) -> (u32, u32, Vec<u8>) {
    if w <= max && h <= max {
        return (w, h, rgba.to_vec());
    }
    let s = max as f32 / w.max(h) as f32;
    let nw = ((w as f32 * s).round() as u32).max(1);
    let nh = ((h as f32 * s).round() as u32).max(1);
    let Some(img) = image::RgbaImage::from_raw(w, h, rgba.to_vec()) else { return (w, h, rgba.to_vec()) };
    let out = image::imageops::thumbnail(&img, nw, nh);
    (nw, nh, out.into_raw())
}

/// Use the EXIF-embedded JPEG thumbnail when it is big enough (fast path for huge photos).
fn exif_thumbnail(path: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let file = std::fs::File::open(path).ok()?;
    let mut r = BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut r).ok()?;
    let off = exif.get_field(exif::Tag::JPEGInterchangeFormat, exif::In::THUMBNAIL)?.value.get_uint(0)? as usize;
    let len = exif.get_field(exif::Tag::JPEGInterchangeFormatLength, exif::In::THUMBNAIL)?.value.get_uint(0)? as usize;
    let buf = exif.buf();
    let data = buf.get(off..off + len)?;
    let mut img = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg).ok()?;
    if img.width().max(img.height()) < max.min(160) {
        return None;
    }
    let orient = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|v| image::metadata::Orientation::from_exif(v as u8))
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    img.apply_orientation(orient);
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    Some(downscale(w, h, rgba.as_raw(), max))
}

/// Extract a few human readable EXIF properties.
pub fn exif_props(raw: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(ex) = exif::Reader::new().read_raw(raw.to_vec()) else { return out };
    let get = |t: exif::Tag| ex.get_field(t, exif::In::PRIMARY).map(|f| f.display_value().with_unit(&ex).to_string());
    let make = get(exif::Tag::Make).unwrap_or_default().trim_matches('"').trim().to_string();
    let model = get(exif::Tag::Model).unwrap_or_default().trim_matches('"').trim().to_string();
    let camera = if model.starts_with(&make) || make.is_empty() { model } else { format!("{make} {model}") };
    if !camera.trim().is_empty() {
        out.push(("camera".into(), camera.replace('"', "")));
    }
    if let Some(v) = get(exif::Tag::LensModel) {
        out.push(("lens".into(), v.replace('"', "")));
    }
    if let Some(v) = get(exif::Tag::ExposureTime) {
        out.push(("exposure".into(), v));
    }
    if let Some(v) = get(exif::Tag::FNumber) {
        out.push(("aperture".into(), v));
    }
    if let Some(v) = get(exif::Tag::PhotographicSensitivity) {
        out.push(("iso".into(), v));
    }
    if let Some(v) = get(exif::Tag::FocalLength) {
        out.push(("focal".into(), v));
    }
    if let Some(v) = get(exif::Tag::DateTimeOriginal) {
        out.push(("taken".into(), v));
    }
    out
}
