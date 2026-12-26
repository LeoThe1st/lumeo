//! Non-destructive editing: an operation list replayed on the original pixels,
//! live colour adjustments, saving with metadata, and media export via mpv.

use crate::gfx::Adjust;
use crate::media::develop::Settings;
use crate::media::decode::{Decoded, Frame, ImageInfo, Pixels};
use image::{ImageBuffer, Primitive, Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum EditOp {
    /// +1 = 90° clockwise, -1 = counter-clockwise.
    Rotate(i32),
    FlipH,
    FlipV,
    Crop { x: u32, y: u32, w: u32, h: u32 },
    Resize { w: u32, h: u32 },
    /// Free rotation in degrees, canvas expanded.
    FreeRotate(f32),
    /// Turned by some degrees and cropped to the largest part of the same
    /// shape without empty corners. One right after another takes its place.
    Straighten(f32),
    /// Tone/colour state (the latest one wins).
    Adjust(Adjust, Vec<(f32, f32)>),
}

impl EditOp {
    pub fn is_geometric(&self) -> bool {
        !matches!(self, EditOp::Adjust(..))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EditMode {
    #[default]
    None,
    Select,
    Adjust,
    Resize,
}

#[derive(Default)]
pub struct EditState {
    pub ops: Vec<EditOp>,
    pub pos: usize,
    pub saved_pos: usize,
    pub mode: EditMode,
    /// Selection rectangle in display-image pixels.
    pub selection: Option<crate::geom::Rect>,
    /// Live (uncommitted) adjustment while a slider is dragged.
    pub live_adjust: Option<Adjust>,
    pub live_curve: Option<Vec<(f32, f32)>>,
    pub serial: u64,
    /// Size of the source the operations were made for.
    pub base: (u32, u32),
    /// The photo is not shown before it is cropped and turned as kept.
    pub hold: bool,
    /// Geometric ops that `display` currently reflects.
    pub applied: Vec<EditOp>,
    pub busy: bool,
    pub free_rotate_drag: Option<f32>,
    /// The angle while straightening, the line being drawn (on screen), and
    /// the angle that is on its way after that.
    pub level: Option<f32>,
    pub level_line: Option<(crate::geom::Vec2, crate::geom::Vec2)>,
    pub level_done: f32,
    pub resize_w: String,
    pub resize_h: String,
    pub resize_keep: bool,
}

pub const IDENTITY_CURVE: [(f32, f32); 2] = [(0.0, 0.0), (1.0, 1.0)];

impl EditState {
    pub fn active(&self) -> &[EditOp] {
        &self.ops[..self.pos]
    }

    pub fn dirty(&self) -> bool {
        self.pos != self.saved_pos && !(self.active().is_empty() && self.saved_pos == 0)
    }

    pub fn push(&mut self, op: EditOp) {
        self.ops.truncate(self.pos);
        if self.saved_pos > self.pos {
            self.saved_pos = usize::MAX; // saved state is no longer reachable
        }
        // merge consecutive adjust ops
        if let (EditOp::Adjust(..), Some(EditOp::Adjust(..))) = (&op, self.ops.last()) {
            if self.saved_pos != self.ops.len() {
                self.ops.pop();
            }
        }
        self.ops.push(op);
        self.pos = self.ops.len();
    }

    pub fn undo(&mut self) -> bool {
        if self.pos > 0 {
            self.pos -= 1;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.pos < self.ops.len() {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub fn geometric(&self) -> Vec<EditOp> {
        let mut out = self.all_geometric();
        if self.level.is_some() && matches!(out.last(), Some(EditOp::Straighten(_))) {
            out.pop();
        }
        out
    }

    fn all_geometric(&self) -> Vec<EditOp> {
        let mut out: Vec<EditOp> = Vec::new();
        for op in self.active().iter().filter(|o| o.is_geometric()) {
            if let EditOp::Straighten(deg) = op {
                if matches!(out.last(), Some(EditOp::Straighten(_))) {
                    out.pop();
                }
                if *deg == 0.0 {
                    continue;
                }
            }
            out.push(op.clone());
        }
        out
    }

    /// The angle that straightening starts from.
    pub fn level_was(&self) -> f32 {
        match self.all_geometric().last() {
            Some(EditOp::Straighten(deg)) => *deg,
            _ => 0.0,
        }
    }

    pub fn adjust(&self) -> (Adjust, Vec<(f32, f32)>) {
        if let Some(a) = self.live_adjust {
            return (a, self.live_curve.clone().unwrap_or_else(|| self.committed_adjust().1));
        }
        if let Some(c) = &self.live_curve {
            return (self.committed_adjust().0, c.clone());
        }
        self.committed_adjust()
    }

    pub fn committed_adjust(&self) -> (Adjust, Vec<(f32, f32)>) {
        for op in self.active().iter().rev() {
            if let EditOp::Adjust(a, c) = op {
                return (*a, c.clone());
            }
        }
        (Adjust::default(), IDENTITY_CURVE.to_vec())
    }

    pub fn reset(&mut self) {
        // work still under way for the old edits must not be taken for new
        *self = EditState { serial: self.serial + 1, ..Default::default() };
    }

    /// What is kept with a RAW file.
    pub fn settings(&self) -> Settings {
        let mut ops: Vec<EditOp> = Vec::new();
        for op in self.all_geometric() {
            match (ops.last_mut(), &op) {
                (Some(EditOp::Rotate(a)), EditOp::Rotate(b)) => {
                    *a = (*a + b).rem_euclid(4);
                    if *a == 0 {
                        ops.pop();
                    }
                }
                (Some(EditOp::FlipH), EditOp::FlipH) | (Some(EditOp::FlipV), EditOp::FlipV) => {
                    ops.pop();
                }
                _ => ops.push(op),
            }
        }
        let (adjust, curve) = self.committed_adjust();
        Settings { size: Some(self.base).filter(|b| b.0 > 0 && b.1 > 0), ops, adjust, curve }
    }

    /// Start from the settings kept with a photo of this size.
    pub fn load(&mut self, s: &Settings, size: (u32, u32)) {
        // the old shape stays only if it has reached the screen
        let applied = if self.busy { Vec::new() } else { std::mem::take(&mut self.applied) };
        self.reset();
        self.base = size;
        self.ops = s.ops_for(size);
        self.hold = !self.ops.is_empty() && applied.is_empty();
        self.applied = applied;
        if s.has_colour() {
            self.ops.push(EditOp::Adjust(s.adjust, s.curve.clone()));
        }
        self.pos = self.ops.len();
        self.saved_pos = self.pos;
    }

    /// The same picture came in another size.
    pub fn rescale(&mut self, size: (u32, u32)) {
        if self.base != size && self.base.0 > 0 {
            self.ops = crate::media::develop::scaled(&self.ops, self.base, size, true);
        }
        self.base = size;
        self.applied.clear();
        self.busy = false;
        self.serial += 1;
    }
}

pub fn curve_is_identity(c: &[(f32, f32)]) -> bool {
    c.len() <= 2 && c.iter().all(|(x, y)| (x - y).abs() < 1e-4) || c.is_empty()
}

/// Monotone cubic interpolation of the curve points into a 256 entry LUT.
pub fn curve_lut(points: &[(f32, f32)]) -> [f32; 256] {
    let mut pts: Vec<(f32, f32)> = points.to_vec();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-5);
    let mut lut = [0f32; 256];
    if pts.len() < 2 {
        for (i, v) in lut.iter_mut().enumerate() {
            *v = i as f32 / 255.0;
        }
        return lut;
    }
    let n = pts.len();
    let mut d = vec![0f32; n - 1];
    let mut m = vec![0f32; n];
    for i in 0..n - 1 {
        d[i] = (pts[i + 1].1 - pts[i].1) / (pts[i + 1].0 - pts[i].0).max(1e-6);
    }
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
    }
    for (i, v) in lut.iter_mut().enumerate() {
        let x = i as f32 / 255.0;
        let y = if x <= pts[0].0 {
            pts[0].1
        } else if x >= pts[n - 1].0 {
            pts[n - 1].1
        } else {
            let k = pts.iter().position(|p| p.0 > x).unwrap_or(n - 1) - 1;
            let (x0, y0) = pts[k];
            let (x1, y1) = pts[k + 1];
            let h = x1 - x0;
            let t = (x - x0) / h;
            let t2 = t * t;
            let t3 = t2 * t;
            (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * h * m[k] + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * h * m[k + 1]
        };
        *v = y.clamp(0.0, 1.0);
    }
    lut
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// CPU twin of `adjust()` in image.wgsl.
pub fn adjust_pixel(c: [f32; 3], a: &Adjust) -> [f32; 3] {
    let lin = |v: f32| v.max(0.0).powf(2.2);
    let gam = |v: f32| v.max(0.0).powf(1.0 / 2.2);
    let e = 2f32.powf(a.exposure);
    let mut r = lin(c[0]) * e * (1.0 + a.temperature * 0.3);
    let mut g = lin(c[1]) * e * (1.0 + a.tint * 0.3);
    let mut b = lin(c[2]) * e * (1.0 - a.temperature * 0.3);
    r = gam(r);
    g = gam(g);
    b = gam(b);
    let l0 = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let sh = a.shadows * (1.0 - smoothstep(0.0, 0.5, l0)) * 0.5;
    let hi = a.highlights * smoothstep(0.5, 1.0, l0) * 0.5;
    r += sh + hi;
    g += sh + hi;
    b += sh + hi;
    let k = 1.0 + a.contrast;
    r = (r - 0.5) * k + 0.5;
    g = (g - 0.5) * k + 0.5;
    b = (b - 0.5) * k + 0.5;
    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let s = 1.0 + a.saturation;
    r = l + (r - l) * s;
    g = l + (g - l) * s;
    b = l + (b - l) * s;
    let ig = 1.0 / a.gamma.max(0.01);
    [r.clamp(0.0, 1.0).powf(ig), g.clamp(0.0, 1.0).powf(ig), b.clamp(0.0, 1.0).powf(ig)]
}

/// A colour channel value: 8 or 16 bits.
pub trait Channel: Primitive + Send + Sync + 'static {
    fn to_unit(self) -> f32;
    fn from_unit(v: f32) -> Self;
}
impl Channel for u8 {
    fn to_unit(self) -> f32 {
        self as f32 / 255.0
    }
    fn from_unit(v: f32) -> u8 {
        (v * 255.0 + 0.5) as u8
    }
}
impl Channel for u16 {
    fn to_unit(self) -> f32 {
        self as f32 / 65535.0
    }
    fn from_unit(v: f32) -> u16 {
        (v * 65535.0 + 0.5) as u16
    }
}

/// Run `f` over matching parts of `src` and `dst` on all cores. Parts start at
/// multiples of `unit`.
pub fn parallel<S: Sync, D: Send>(src: &[S], dst: &mut [D], unit: usize, f: impl Fn(&[S], &mut [D]) + Sync) {
    let part = part_len(src.len(), unit);
    std::thread::scope(|s| {
        for (a, b) in src.chunks(part).zip(dst.chunks_mut(part)) {
            s.spawn(|| f(a, b));
        }
    });
}

fn part_len(len: usize, unit: usize) -> usize {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    (len / unit).div_ceil(threads).max(4096) * unit
}

/// Adjustment and tone curve for one pixel, 0..=1 per channel.
pub fn correct(c: [f32; 3], a: &Adjust, curve: Option<&[f32; 256]>) -> [f32; 3] {
    let c = if a.is_identity() { c } else { adjust_pixel(c, a) };
    let Some(lut) = curve else { return c };
    c.map(|v| {
        let x = v.clamp(0.0, 1.0) * 255.0;
        let i0 = x.floor() as usize;
        let i1 = (i0 + 1).min(255);
        lut[i0] + (lut[i1] - lut[i0]) * (x - i0 as f32)
    })
}

pub fn apply_adjust<T: Channel>(rgba: &mut [T], a: &Adjust, curve: Option<&[f32; 256]>) {
    let part = part_len(rgba.len(), 4);
    std::thread::scope(|s| {
        for chunk in rgba.chunks_mut(part) {
            s.spawn(move || {
                for p in chunk.chunks_exact_mut(4) {
                    let c = correct([p[0].to_unit(), p[1].to_unit(), p[2].to_unit()], a, curve);
                    for k in 0..3 {
                        p[k] = T::from_unit(c[k]);
                    }
                }
            });
        }
    });
}

type Buffer<T> = ImageBuffer<Rgba<T>, Vec<T>>;

fn rotate_free<T: Channel>(img: &Buffer<T>, deg: f32) -> Buffer<T>
where
    Rgba<T>: image::Pixel<Subpixel = T>,
{
    let (w, h) = (img.width() as f32, img.height() as f32);
    let a = deg.to_radians();
    let (s, c) = a.sin_cos();
    let nw = (w * c.abs() + h * s.abs()).ceil() as u32;
    let nh = (w * s.abs() + h * c.abs()).ceil() as u32;
    let mut out = Buffer::<T>::new(nw.max(1), nh.max(1));
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (ncx, ncy) = (nw as f32 / 2.0, nh as f32 / 2.0);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let dx = x as f32 + 0.5 - ncx;
        let dy = y as f32 + 0.5 - ncy;
        let sx = c * dx + s * dy + cx - 0.5;
        let sy = -s * dx + c * dy + cy - 0.5;
        if sx < -1.0 || sy < -1.0 || sx > w || sy > h {
            continue;
        }
        let x0 = sx.floor();
        let y0 = sy.floor();
        let fx = sx - x0;
        let fy = sy - y0;
        let mut acc = [0f32; 4];
        for (ox, oy, wgt) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            let xi = x0 as i64 + ox;
            let yi = y0 as i64 + oy;
            if xi >= 0 && yi >= 0 && (xi as u32) < img.width() && (yi as u32) < img.height() {
                let p = img.get_pixel(xi as u32, yi as u32).0;
                let al = p[3].to_unit();
                for k in 0..3 {
                    acc[k] += p[k].to_unit() * al * wgt;
                }
                acc[3] += al * wgt;
            }
        }
        if acc[3] > 0.0 {
            let c = |v: f32| T::from_unit((v / acc[3]).min(1.0));
            *px = Rgba([c(acc[0]), c(acc[1]), c(acc[2]), T::from_unit(acc[3].min(1.0))]);
        }
    }
    out
}

/// Straightening goes no further than this.
pub const LEVEL_MAX: f32 = 45.0;

/// How much smaller the largest upright part of the same shape is in a picture
/// turned by `deg`.
pub fn level_scale(w: f32, h: f32, deg: f32) -> f32 {
    let (s, c) = deg.to_radians().sin_cos();
    let (s, c) = (s.abs(), c.abs());
    (w / (w * c + h * s)).min(h / (w * s + h * c))
}

fn level_size(w: u32, h: u32, deg: f32) -> (u32, u32) {
    let k = level_scale(w as f32, h as f32, deg);
    let f = |v: u32| ((v as f32 * k).floor() as u32).max(1);
    (f(w), f(h))
}

/// Weights of the four pixels around a place `t` after the second one
/// (Catmull-Rom).
fn cubic(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [-0.5 * t + t2 - 0.5 * t3, 1.0 - 2.5 * t2 + 1.5 * t3, 0.5 * t + 2.0 * t2 - 1.5 * t3, -0.5 * t2 + 0.5 * t3]
}

fn straighten<T: Channel>(img: &Buffer<T>, deg: f32) -> Buffer<T>
where
    Rgba<T>: image::Pixel<Subpixel = T>,
{
    let (w, h) = (img.width() as i64, img.height() as i64);
    let (nw, nh) = level_size(img.width(), img.height(), deg);
    let (s, c) = deg.to_radians().sin_cos();
    let src = img.as_raw();
    let mut out = vec![T::from_unit(0.0); nw as usize * nh as usize * 4];
    let line = nw as usize * 4;
    let rows = (nh as usize).div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get()) * 2);
    std::thread::scope(|sc| {
        for (i, part) in out.chunks_mut(rows * line).enumerate() {
            sc.spawn(move || {
                for (r, row) in part.chunks_exact_mut(line).enumerate() {
                    let dy = (i * rows + r) as f32 + 0.5 - nh as f32 / 2.0;
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        let dx = x as f32 + 0.5 - nw as f32 / 2.0;
                        let sx = c * dx + s * dy + w as f32 / 2.0 - 0.5;
                        let sy = -s * dx + c * dy + h as f32 / 2.0 - 0.5;
                        let (x0, y0) = (sx.floor(), sy.floor());
                        let (wx, wy) = (cubic(sx - x0), cubic(sy - y0));
                        let mut acc = [0f32; 4];
                        for (j, wy) in wy.iter().enumerate() {
                            let yi = (y0 as i64 + j as i64 - 1).clamp(0, h - 1);
                            for (k, wx) in wx.iter().enumerate() {
                                let xi = (x0 as i64 + k as i64 - 1).clamp(0, w - 1);
                                let p = &src[((yi * w + xi) * 4) as usize..][..4];
                                let al = p[3].to_unit() * wx * wy;
                                for q in 0..3 {
                                    acc[q] += p[q].to_unit() * al;
                                }
                                acc[3] += al;
                            }
                        }
                        if acc[3] > 0.0 {
                            for q in 0..3 {
                                px[q] = T::from_unit((acc[q] / acc[3]).clamp(0.0, 1.0));
                            }
                            px[3] = T::from_unit(acc[3].min(1.0));
                        }
                    }
                }
            });
        }
    });
    Buffer::from_raw(nw, nh, out).unwrap()
}

fn apply_op<T: Channel>(img: Buffer<T>, op: &EditOp) -> Buffer<T>
where
    Rgba<T>: image::Pixel<Subpixel = T>,
{
    use image::imageops;
    match op {
        EditOp::Rotate(d) => match d.rem_euclid(4) {
            1 => imageops::rotate90(&img),
            2 => imageops::rotate180(&img),
            3 => imageops::rotate270(&img),
            _ => img,
        },
        EditOp::FlipH => imageops::flip_horizontal(&img),
        EditOp::FlipV => imageops::flip_vertical(&img),
        EditOp::Crop { x, y, w, h } => {
            let x = (*x).min(img.width().saturating_sub(1));
            let y = (*y).min(img.height().saturating_sub(1));
            let w = (*w).min(img.width() - x).max(1);
            let h = (*h).min(img.height() - y).max(1);
            imageops::crop_imm(&img, x, y, w, h).to_image()
        }
        EditOp::Resize { w, h } => imageops::resize(&img, (*w).max(1), (*h).max(1), imageops::FilterType::Lanczos3),
        EditOp::FreeRotate(deg) => rotate_free(&img, *deg),
        EditOp::Straighten(deg) => straighten(&img, *deg),
        EditOp::Adjust(..) => img,
    }
}

fn apply_geometry<T: Channel>(px: &[T], w: u32, h: u32, ops: &[EditOp]) -> Option<(u32, u32, Vec<T>)>
where
    Rgba<T>: image::Pixel<Subpixel = T>,
{
    let img = Buffer::<T>::from_raw(w, h, px.to_vec())?;
    let img = ops.iter().filter(|o| o.is_geometric()).fold(img, apply_op);
    Some((img.width(), img.height(), img.into_raw()))
}

/// Apply geometric ops to every frame of `src`.
pub fn apply_ops(src: &Decoded, ops: &[EditOp]) -> Result<Decoded, String> {
    let mut frames = Vec::with_capacity(src.frames.len());
    let (mut w, mut h) = (src.width, src.height);
    for f in &src.frames {
        let (sw, sh) = (src.width, src.height);
        let px = match &f.px {
            Pixels::U8(v) => apply_geometry(v, sw, sh, ops).map(|(nw, nh, v)| (nw, nh, Pixels::U8(Arc::new(v)))),
            Pixels::U16(v) => apply_geometry(v, sw, sh, ops).map(|(nw, nh, v)| (nw, nh, Pixels::U16(Arc::new(v)))),
        };
        let (nw, nh, px) = px.ok_or("bad frame")?;
        (w, h) = (nw, nh);
        frames.push(Frame { px, delay_ms: f.delay_ms });
    }
    Ok(Decoded::new(w, h, frames, src.info.clone(), false))
}

/// Size after applying geometric ops, without touching pixels.
pub fn size_after(mut w: u32, mut h: u32, ops: &[EditOp]) -> (u32, u32) {
    for op in ops {
        match op {
            EditOp::Rotate(d) if d.rem_euclid(2) == 1 => std::mem::swap(&mut w, &mut h),
            EditOp::Crop { w: cw, h: ch, .. } => {
                w = (*cw).min(w);
                h = (*ch).min(h);
            }
            EditOp::Resize { w: rw, h: rh } => {
                w = *rw;
                h = *rh;
            }
            EditOp::Straighten(deg) => (w, h) = level_size(w, h, *deg),
            EditOp::FreeRotate(deg) => {
                let a = deg.to_radians();
                let (s, c) = (a.sin().abs(), a.cos().abs());
                let nw = (w as f32 * c + h as f32 * s).ceil() as u32;
                let nh = (w as f32 * s + h as f32 * c).ceil() as u32;
                w = nw;
                h = nh;
            }
            _ => {}
        }
    }
    (w, h)
}

// ---------------------------------------------------------------- saving

pub const SAVE_FORMATS: &[(&str, &[&str])] = &[
    ("JPEG", &["jpg", "jpeg"]),
    ("PNG", &["png"]),
    ("WebP (lossless)", &["webp"]),
    ("AVIF", &["avif"]),
    ("TIFF", &["tif", "tiff"]),
    ("BMP", &["bmp"]),
    ("GIF", &["gif"]),
    ("QOI", &["qoi"]),
    ("TGA", &["tga"]),
    ("ICO", &["ico"]),
];

pub fn can_write(ext: &str) -> bool {
    SAVE_FORMATS.iter().any(|(_, e)| e.contains(&ext))
}

/// Reset the EXIF orientation tag (pixels are saved upright).
pub fn patch_exif_orientation(exif: &mut [u8]) {
    let base = if exif.starts_with(b"Exif\0\0") { 6 } else { 0 };
    let d = &mut exif[base..];
    if d.len() < 8 {
        return;
    }
    let le = &d[0..2] == b"II";
    let rd16 = |b: &[u8], o: usize| if le { u16::from_le_bytes([b[o], b[o + 1]]) } else { u16::from_be_bytes([b[o], b[o + 1]]) };
    let rd32 = |b: &[u8], o: usize| {
        if le {
            u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
        } else {
            u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
        }
    };
    let ifd = rd32(d, 4) as usize;
    if ifd + 2 > d.len() {
        return;
    }
    let n = rd16(d, ifd) as usize;
    for i in 0..n {
        let e = ifd + 2 + i * 12;
        if e + 12 > d.len() {
            return;
        }
        if rd16(d, e) == 0x0112 {
            let v: [u8; 2] = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
            d[e + 8] = v[0];
            d[e + 9] = v[1];
            return;
        }
    }
}

pub struct SaveJob {
    pub image: Arc<Decoded>,
    pub adjust: Adjust,
    pub curve: Vec<(f32, f32)>,
    pub info: ImageInfo,
    pub quality: u8,
    pub path: PathBuf,
}

/// Formats whose EXIF and ICC profile survive saving.
fn keeps_metadata(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "png" | "webp")
}

/// Formats that are saved with 16 bits per channel when the picture has them.
pub fn keeps_depth(ext: &str) -> bool {
    matches!(ext, "png" | "tif" | "tiff")
}

/// `px` (`w` pixels wide) with the correction applied.
pub fn corrected(px: &Pixels, w: u32, a: &Adjust, curve: &[(f32, f32)]) -> Pixels {
    fn one<T: Channel>(v: &[T], w: u32, a: &Adjust, lut: Option<&[f32; 256]>) -> Arc<Vec<T>> {
        let mut v = if a.has_detail() { crate::detail::apply(v, w as usize, a.sharpness, a.noise) } else { v.to_vec() };
        let a = a.without_detail();
        if !a.is_identity() || lut.is_some() {
            apply_adjust(&mut v, &a, lut);
        }
        Arc::new(v)
    }
    let lut = (!curve_is_identity(curve)).then(|| curve_lut(curve));
    if a.is_identity() && lut.is_none() {
        return px.clone();
    }
    match px {
        Pixels::U8(v) => Pixels::U8(one(v, w, a, lut.as_ref())),
        Pixels::U16(v) => Pixels::U16(one(v, w, a, lut.as_ref())),
    }
}

pub fn save_image(job: SaveJob) -> Result<(), String> {
    let path = job.path.clone();
    write_atomic(&path, &encode_image(job)?)
}

/// The file for `job.path`, not written yet.
pub fn encode_image(mut job: SaveJob) -> Result<Vec<u8>, String> {
    let ext = crate::media::ext_of(&job.path);
    if !can_write(&ext) {
        return Err(format!("can't write .{ext} files"));
    }
    job.image = job.image.with_pixels()?;
    let (w, h) = (job.image.width, job.image.height);
    let mut deep: Option<Vec<u16>> = None;
    let mut frames: Vec<Vec<u8>> = Vec::new();
    for f in &job.image.frames {
        // correct first, then drop to 8 bits if the format needs that
        let px = corrected(&f.px, w, &job.adjust, &job.curve);
        // formats that can't carry the profile get sRGB pixels
        let to_srgb = job.info.color.as_ref().filter(|_| !keeps_metadata(&ext));
        match px {
            Pixels::U16(v) if keeps_depth(&ext) => {
                let mut v = Arc::unwrap_or_clone(v);
                if let Some(c) = to_srgb {
                    crate::color::to_srgb16(c, &mut v);
                }
                deep = Some(v);
                break; // neither format is animated
            }
            px => {
                let mut v = Arc::unwrap_or_clone(px.rgba8());
                drop(px);
                if let Some(c) = to_srgb {
                    crate::color::to_srgb(c, &mut v);
                }
                frames.push(v);
            }
        }
    }
    let mut out: Vec<u8> = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    let rgba = || RgbaImage::from_raw(w, h, frames[0].clone()).ok_or_else(|| "bad buffer".to_string());
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let mut img = rgba()?;
            if job.info.has_alpha {
                // JPEG has no transparency: put the picture on white
                for p in img.pixels_mut().filter(|p| p.0[3] < 255) {
                    let a = p.0[3] as u32;
                    for c in &mut p.0[..3] {
                        *c = ((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
                    }
                }
            }
            let rgb = image::DynamicImage::ImageRgba8(img).into_rgb8();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cursor, job.quality.clamp(1, 100));
            rgb.write_with_encoder(enc).map_err(|e| e.to_string())?;
        }
        "gif" => {
            let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut cursor, 10);
            enc.set_repeat(image::codecs::gif::Repeat::Infinite).map_err(|e| e.to_string())?;
            for (i, px) in frames.iter().enumerate() {
                let img = RgbaImage::from_raw(w, h, px.clone()).ok_or("bad frame")?;
                let delay = job.image.frames[i].delay_ms.max(20);
                let frame = image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(delay, 1));
                enc.encode_frame(frame).map_err(|e| e.to_string())?;
            }
        }
        "avif" => {
            let enc = image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut cursor, 6, job.quality.clamp(1, 100));
            rgba()?.write_with_encoder(enc).map_err(|e| e.to_string())?;
        }
        "webp" => {
            let enc = image::codecs::webp::WebPEncoder::new_lossless(&mut cursor);
            rgba()?.write_with_encoder(enc).map_err(|e| e.to_string())?;
        }
        "bmp" | "ico" | "tga" => {
            let fmt = image::ImageFormat::from_extension(&ext).unwrap();
            let img = image::DynamicImage::ImageRgba8(rgba()?);
            let img = if ext == "ico" { img.thumbnail(256, 256) } else { img };
            img.write_to(&mut cursor, fmt).map_err(|e| e.to_string())?;
        }
        _ if deep.is_some() => {
            let fmt = image::ImageFormat::from_extension(&ext).ok_or("unknown format")?;
            let img = Buffer::<u16>::from_raw(w, h, deep.take().unwrap()).ok_or("bad buffer")?;
            let opaque = img.pixels().all(|p| p.0[3] == u16::MAX);
            let img = image::DynamicImage::ImageRgba16(img);
            let img = if opaque { image::DynamicImage::ImageRgb16(img.into_rgb16()) } else { img };
            img.write_to(&mut cursor, fmt).map_err(|e| e.to_string())?;
        }
        _ => {
            let fmt = image::ImageFormat::from_extension(&ext).ok_or("unknown format")?;
            rgba()?.write_to(&mut cursor, fmt).map_err(|e| e.to_string())?;
        }
    }
    // carry metadata over
    if keeps_metadata(&ext) && (job.info.exif.is_some() || job.info.icc.is_some()) {
        use img_parts::{ImageEXIF, ImageICC};
        if let Ok(Some(mut dyn_img)) = img_parts::DynImage::from_bytes(img_parts::Bytes::from(out.clone())) {
            if let Some(mut exif) = job.info.exif.clone() {
                patch_exif_orientation(&mut exif);
                let exif = if exif.starts_with(b"Exif\0\0") { exif[6..].to_vec() } else { exif };
                dyn_img.set_exif(Some(exif.into()));
            }
            if let Some(icc) = job.info.icc.clone() {
                dyn_img.set_icc_profile(Some(icc.into()));
            }
            out = dyn_img.encoder().bytes().to_vec();
        }
    }
    Ok(out)
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("no parent folder")?;
    let tmp = dir.join(format!(".{}.lumeo-tmp", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

// ---------------------------------------------------------------- audio / video

#[derive(Default, Clone)]
pub struct AvEdit {
    /// Selection on the timeline (seconds).
    pub sel: Option<(f64, f64)>,
    pub mark_in: Option<f64>,
    /// Range kept by "crop" (Ctrl+Y).
    pub trim: Option<(f64, f64)>,
    pub undo: Vec<Option<(f64, f64)>>,
    pub redo: Vec<Option<(f64, f64)>>,
}

impl AvEdit {
    pub fn set_trim(&mut self, t: Option<(f64, f64)>) {
        self.undo.push(self.trim);
        self.redo.clear();
        self.trim = t;
    }
    pub fn undo(&mut self) -> bool {
        if let Some(t) = self.undo.pop() {
            self.redo.push(self.trim);
            self.trim = t;
            true
        } else {
            false
        }
    }
    pub fn redo(&mut self) -> bool {
        if let Some(t) = self.redo.pop() {
            self.undo.push(self.trim);
            self.trim = t;
            true
        } else {
            false
        }
    }
}

pub struct ExportJob {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub range: Option<(f64, f64)>,
    pub speed: f64,
    pub gain_db: f64,
    pub audio_only: bool,
}

pub const VIDEO_EXPORT: &[(&str, &str)] = &[("MP4 (H.264)", "mp4"), ("WebM (VP9)", "webm"), ("MKV (H.264)", "mkv")];
pub const AUDIO_EXPORT: &[(&str, &str)] =
    &[("MP3", "mp3"), ("FLAC", "flac"), ("WAV", "wav"), ("Opus", "opus"), ("M4A (AAC)", "m4a")];

/// Encode with libmpv's encoding mode. Calls `progress` with 0..1.
pub fn export_media(job: &ExportJob, progress: &dyn Fn(f32)) -> Result<(), String> {
    use crate::media::mpv::{self, Handle};
    let h = Handle::create()?;
    let ext = crate::media::ext_of(&job.dst);
    let dst = job.dst.to_string_lossy().into_owned();
    h.set_option("o", &dst)?;
    let _ = h.set_option("terminal", "no");
    let _ = h.set_option("config", "no");
    let _ = h.set_option("audio-display", "no");
    let (ovc, ovcopts, oac, oacopts) = match ext.as_str() {
        "webm" => ("libvpx-vp9", "crf=31,b=0,row-mt=1,deadline=good,cpu-used=2", "libopus", "b=160k"),
        "mp4" | "mkv" | "mov" => ("libx264", "crf=20,preset=medium", "aac", "b=192k"),
        "mp3" => ("", "", "libmp3lame", "b=256k"),
        "flac" => ("", "", "flac", ""),
        "wav" => ("", "", "pcm_s16le", ""),
        "opus" | "ogg" => ("", "", "libopus", "b=160k"),
        "m4a" | "aac" => ("", "", "aac", "b=256k"),
        _ => return Err(format!("unsupported export format .{ext}")),
    };
    let audio_only = job.audio_only || ovc.is_empty();
    if audio_only {
        h.set_option("vid", "no")?;
    } else {
        h.set_option("ovc", ovc)?;
        if !ovcopts.is_empty() {
            let _ = h.set_option("ovcopts", ovcopts);
        }
    }
    h.set_option("oac", oac)?;
    if !oacopts.is_empty() {
        let _ = h.set_option("oacopts", oacopts);
    }
    if let Some((a, b)) = job.range {
        // With speed filters mpv compares `end` on the retimed timeline
        // (offset from `start`), so the source range shrinks by the speed.
        let end = a + (b - a) / job.speed.max(0.01);
        h.set_option("start", &format!("{a:.3}"))?;
        h.set_option("end", &format!("{end:.3}"))?;
    }
    let mut af: Vec<String> = Vec::new();
    if (job.speed - 1.0).abs() > 1e-3 {
        if !audio_only {
            h.set_option("vf", &format!("lavfi=[setpts=PTS/{:.4}]", job.speed))?;
        }
        af.push(format!("lavfi=[atempo={:.4}]", job.speed.clamp(0.5, 100.0)));
    }
    if job.gain_db.abs() > 0.01 {
        af.push(format!("lavfi=[volume={:.2}dB]", job.gain_db));
    }
    if !af.is_empty() {
        h.set_option("af", &af.join(","))?;
    }
    h.initialize()?;
    h.observe(1, "time-pos", mpv::FORMAT_DOUBLE);
    let src = job.src.to_string_lossy().into_owned();
    h.command(&["loadfile", &src])?;
    let (start, end) = job.range.unwrap_or((0.0, 0.0));
    let mut duration = end - start;
    loop {
        let ev = unsafe { &*(h.api.wait_event)(h.ptr, 1.0) };
        match ev.event_id {
            mpv::EVENT_FILE_LOADED => {
                if duration <= 0.0 {
                    duration = h.get_f64("duration").unwrap_or(0.0);
                }
            }
            mpv::EVENT_PROPERTY_CHANGE => {
                let p = unsafe { &*(ev.data as *const mpv::mpv_event_property) };
                if p.format == mpv::FORMAT_DOUBLE && !p.data.is_null() && duration > 0.0 {
                    let t = unsafe { *(p.data as *const f64) };
                    progress((((t - start) / duration) as f32).clamp(0.0, 1.0));
                }
            }
            mpv::EVENT_END_FILE => {
                let ef = unsafe { &*(ev.data as *const mpv::mpv_event_end_file) };
                if ef.reason == mpv::END_FILE_REASON_ERROR {
                    return Err(h.err(ef.error));
                }
                break;
            }
            mpv::EVENT_SHUTDOWN => break,
            _ => {}
        }
    }
    drop(h);
    let ok = std::fs::metadata(&job.dst).map(|m| m.len() > 0).unwrap_or(false);
    if ok { Ok(()) } else { Err("encoder produced no output (is this libmpv build missing the encoder?)".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs libmpv; run with `LUMEO_TEST_MEDIA=<clip.mp4> cargo test export -- --ignored`.
    #[test]
    fn saving_keeps_colours() {
        let icc = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let info = crate::media::decode::ImageInfo { icc: Some(icc.clone()), ..Default::default() };
        let px = [200u8, 60, 40, 255].repeat(16);
        let image = Arc::new(Decoded::new(4, 4, vec![Frame { px: Pixels::U8(Arc::new(px)), delay_ms: 0 }], info.clone(), false));
        let save = |ext: &str| {
            let path = std::env::temp_dir().join(format!("lumeo-save-{}.{ext}", std::process::id()));
            save_image(SaveJob {
                image: image.clone(),
                adjust: Default::default(),
                curve: vec![(0.0, 0.0), (1.0, 1.0)],
                info: image.info.clone(),
                quality: 90,
                path: path.clone(),
            })
            .unwrap();
            let d = crate::media::decode::decode(&path, crate::media::decode::Stage::Full).unwrap();
            let _ = std::fs::remove_file(&path);
            d
        };
        // PNG carries the profile: same numbers, same profile
        let png = save("png");
        assert_eq!(&png.first()[..3], &[200, 60, 40]);
        assert_eq!(png.info.icc.as_ref(), Some(&icc));
        // BMP can't: the numbers become sRGB (P3 red is redder)
        let bmp = save("bmp");
        assert!(bmp.info.color.is_none());
        assert!(bmp.first()[0] > 210 && bmp.first()[1] < 50, "{:?}", &bmp.first()[..3]);
    }

    #[test]
    #[ignore]
    fn export_trimmed_clip() {
        let Ok(src) = std::env::var("LUMEO_TEST_MEDIA") else { return };
        let dir = std::env::temp_dir();
        for (ext, audio_only, speed) in [("mp4", false, 2.0), ("mp3", true, 0.5), ("mkv", false, 1.0)] {
            let dst = dir.join(format!("lumeo_export_test.{ext}"));
            let _ = std::fs::remove_file(&dst);
            let job = ExportJob { src: src.clone().into(), dst: dst.clone(), range: Some((1.0, 3.0)), speed, gain_db: -3.0, audio_only };
            export_media(&job, &|_| {}).unwrap();
            assert!(std::fs::metadata(&dst).unwrap().len() > 1000);
            eprintln!("exported {}", dst.display());
        }
    }

    /// A dark ramp lifted by four stops keeps its steps only in 16 bits.
    #[test]
    fn deep_pixels_survive_correction_and_saving() {
        let ramp: Vec<u16> = (0..1024u16).flat_map(|i| [i * 4, i * 4, i * 4, 0xffff]).collect();
        let image = Arc::new(Decoded::new(1024, 1, vec![Frame { px: Pixels::U16(Arc::new(ramp)), delay_ms: 0 }], Default::default(), false));
        let adjust = Adjust { exposure: 4.0, ..Default::default() };
        for ext in ["png", "tif"] {
            let path = std::env::temp_dir().join(format!("lumeo-deep-{}.{ext}", std::process::id()));
            let curve = IDENTITY_CURVE.to_vec();
            save_image(SaveJob { image: image.clone(), adjust, curve, info: Default::default(), quality: 90, path: path.clone() }).unwrap();
            let d = crate::media::decode::decode(&path, crate::media::decode::Stage::Full).unwrap();
            let _ = std::fs::remove_file(&path);
            let Pixels::U16(v) = &d.frames[0].px else { panic!("{ext} was saved in 8 bits") };
            let mut levels: Vec<u16> = v.chunks_exact(4).map(|p| p[0]).collect();
            levels.dedup();
            assert!(levels.len() > 1000, "{ext}: {} levels", levels.len());
        }
        let turned = apply_ops(&image, &[EditOp::Rotate(1), EditOp::FreeRotate(10.0)]).unwrap();
        assert!(matches!(turned.frames[0].px, Pixels::U16(_)));
    }

    #[test]
    fn identity_curve_lut() {
        let lut = curve_lut(&IDENTITY_CURVE);
        for (i, v) in lut.iter().enumerate() {
            assert!((v - i as f32 / 255.0).abs() < 1e-3);
        }
    }

    #[test]
    fn adjust_identity_is_noop() {
        let a = Adjust::default();
        let c = adjust_pixel([0.2, 0.5, 0.9], &a);
        assert!((c[0] - 0.2).abs() < 1e-3 && (c[1] - 0.5).abs() < 1e-3 && (c[2] - 0.9).abs() < 1e-3);
    }

    #[test]
    fn sizes_follow_ops() {
        let ops = vec![EditOp::Rotate(1), EditOp::Crop { x: 0, y: 0, w: 10, h: 20 }];
        assert_eq!(size_after(100, 50, &ops), (10, 20));
    }

    #[test]
    fn exif_orientation_patch() {
        // little endian TIFF with one IFD entry: orientation = 6
        let mut e = vec![b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0];
        patch_exif_orientation(&mut e);
        assert_eq!(e[18], 1);
    }

    #[test]
    fn straightening_leaves_no_empty_corners() {
        // white above a slanted line, black below; no transparent pixels after
        let (w, h) = (300u32, 200u32);
        let slope = 5f32.to_radians().tan();
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = if (y as f32) < 100.0 + (x as f32 - 150.0) * slope { 255 } else { 0 };
                px.extend([v, v, v, 255]);
            }
        }
        let img = Decoded::new(w, h, vec![Frame { px: Pixels::U8(Arc::new(px)), delay_ms: 0 }], ImageInfo::default(), false);
        let ops = [EditOp::Straighten(-5.0)];
        let out = apply_ops(&img, &ops).unwrap();
        assert_eq!((out.width, out.height), size_after(w, h, &ops));
        assert!(out.width > 240 && (out.width as f32 / out.height as f32 - 1.5).abs() < 0.02);
        let v = out.frames[0].px.rgba8();
        assert!(v.chunks(4).all(|p| p[3] == 255));
        // the line is level now: the same height on the left and on the right
        let edge = |x: u32| (0..out.height).find(|y| v[((y * out.width + x) * 4) as usize] < 128).unwrap();
        assert!(edge(5).abs_diff(edge(out.width - 6)) <= 1, "{} {}", edge(5), edge(out.width - 6));
    }

    #[test]
    fn straightening_again_starts_over() {
        let mut e = EditState::default();
        e.push(EditOp::Rotate(1));
        e.push(EditOp::Straighten(2.0));
        e.push(EditOp::Straighten(3.5));
        assert_eq!((e.geometric(), e.level_was()), (vec![EditOp::Rotate(1), EditOp::Straighten(3.5)], 3.5));
        // the photo is shown without it while it is being changed, not kept so
        e.level = Some(3.5);
        assert_eq!(e.geometric(), [EditOp::Rotate(1)]);
        assert_eq!(e.settings().ops.len(), 2);
        e.level = None;
        e.push(EditOp::Straighten(0.0));
        assert_eq!((e.geometric(), e.level_was()), (vec![EditOp::Rotate(1)], 0.0));
        e.undo();
        assert_eq!(e.level_was(), 3.5);
        e.push(EditOp::FlipH);
        e.push(EditOp::Straighten(1.0));
        assert_eq!(e.geometric().len(), 4);
    }
}
