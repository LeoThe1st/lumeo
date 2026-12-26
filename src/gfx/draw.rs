//! Painter's-order draw list. Consecutive primitives of the same type and clip
//! are batched into one draw call when rendered.

use super::texture::{GpuImage, GpuTexture};
use super::text::{TextKey, TextLayout};
use crate::geom::{Color, Rect, Vec2, vec2};
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShapeInstance {
    pub bounds: [f32; 4],
    pub color: [f32; 4],
    pub color2: [f32; 4],
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub params: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjust {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    pub temperature: f32,
    pub tint: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub sharpness: f32,
    /// Noise reduction.
    pub noise: f32,
}

impl Default for Adjust {
    fn default() -> Self {
        Adjust {
            exposure: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            gamma: 1.0,
            temperature: 0.0,
            tint: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            sharpness: 0.0,
            noise: 0.0,
        }
    }
}

impl Adjust {
    pub fn is_identity(&self) -> bool {
        *self == Adjust::default()
    }

    pub fn has_detail(&self) -> bool {
        self.sharpness > 0.0 || self.noise > 0.0
    }

    /// Tone and colour only.
    pub fn without_detail(self) -> Adjust {
        Adjust { sharpness: 0.0, noise: 0.0, ..self }
    }
}

#[derive(Clone)]
pub struct ImageDraw {
    pub tex: Arc<GpuTexture>,
    pub origin: Vec2,
    pub axis_x: Vec2,
    pub axis_y: Vec2,
    pub uv0: Vec2,
    pub uv1: Vec2,
    pub radius: f32,
    pub opacity: f32,
    pub opaque: bool,
    pub nearest: bool,
    pub adjust: Option<Adjust>,
    pub curve: Option<Arc<[f32; 256]>>,
    /// Colour space of the texture (`None` = sRGB).
    pub color: Option<Arc<crate::color::Profile>>,
    /// Paint blown highlights red and crushed shadows blue.
    pub clipping: bool,
}

#[derive(Clone)]
pub struct TextDraw {
    pub key: TextKey,
    pub pos: Vec2,
    pub color: Color,
    pub clip: Rect,
}

pub enum Cmd {
    Shapes { start: u32, end: u32, clip: Rect },
    Image { idx: usize, clip: Rect },
    Texts { start: usize, end: usize },
}

#[derive(Default)]
pub struct DrawList {
    pub cmds: Vec<Cmd>,
    pub shapes: Vec<ShapeInstance>,
    pub images: Vec<ImageDraw>,
    pub texts: Vec<TextDraw>,
    clip_stack: Vec<Rect>,
    /// Applied to pictures drawn with `gpu_image` while it is set.
    pub clipping: bool,
}

const AA: f32 = 1.5;

impl DrawList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clip(&self) -> Rect {
        *self.clip_stack.last().unwrap_or(&Rect::EVERYTHING)
    }

    pub fn push_clip(&mut self, r: Rect) {
        let c = self.clip().intersect(&r);
        self.clip_stack.push(c);
    }

    pub fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    fn push_shape(&mut self, s: ShapeInstance) {
        let clip = self.clip();
        let b = Rect::new(s.bounds[0], s.bounds[1], s.bounds[2], s.bounds[3]);
        if !b.intersects(&clip) {
            return;
        }
        let idx = self.shapes.len() as u32;
        self.shapes.push(s);
        if let Some(Cmd::Shapes { end, clip: c, .. }) = self.cmds.last_mut() {
            if *c == clip {
                *end = idx + 1;
                return;
            }
        }
        self.cmds.push(Cmd::Shapes { start: idx, end: idx + 1, clip });
    }

    pub fn rect(&mut self, r: Rect, color: Color, radius: f32) {
        if color.a <= 0.0 {
            return;
        }
        self.rect_ex(r, color, radius, 0.0, Color::TRANSPARENT, 0.0);
    }

    pub fn rect_border(&mut self, r: Rect, fill: Color, radius: f32, width: f32, border: Color) {
        self.rect_ex(r, fill, radius, width, border, 0.0);
    }

    pub fn rect_ex(&mut self, r: Rect, fill: Color, radius: f32, bw: f32, border: Color, soft: f32) {
        let m = AA + soft;
        self.push_shape(ShapeInstance {
            bounds: [r.x0 - m, r.y0 - m, r.x1 + m, r.y1 + m],
            color: fill.to_array(),
            color2: border.to_array(),
            a: [r.x0, r.y0, r.x1, r.y1],
            b: [0.0; 4],
            params: [0.0, radius, bw, soft],
        });
    }

    pub fn shadow(&mut self, r: Rect, radius: f32, blur: f32, color: Color) {
        self.rect_ex(r, color, radius, 0.0, Color::TRANSPARENT, blur);
    }

    pub fn line(&mut self, a: Vec2, b: Vec2, width: f32, color: Color) {
        let m = width * 0.5 + AA;
        self.push_shape(ShapeInstance {
            bounds: [a.x.min(b.x) - m, a.y.min(b.y) - m, a.x.max(b.x) + m, a.y.max(b.y) + m],
            color: color.to_array(),
            color2: [0.0; 4],
            a: [a.x, a.y, b.x, b.y],
            b: [0.0; 4],
            params: [1.0, width, 0.0, 0.0],
        });
    }

    pub fn polyline(&mut self, pts: &[Vec2], width: f32, color: Color) {
        for w in pts.windows(2) {
            self.line(w[0], w[1], width, color);
        }
    }

    pub fn tri(&mut self, p0: Vec2, p1: Vec2, p2: Vec2, color: Color) {
        let m = AA;
        self.push_shape(ShapeInstance {
            bounds: [
                p0.x.min(p1.x).min(p2.x) - m,
                p0.y.min(p1.y).min(p2.y) - m,
                p0.x.max(p1.x).max(p2.x) + m,
                p0.y.max(p1.y).max(p2.y) + m,
            ],
            color: color.to_array(),
            color2: [0.0; 4],
            a: [p0.x, p0.y, p1.x, p1.y],
            b: [p2.x, p2.y, 0.0, 0.0],
            params: [2.0, 0.0, 0.0, 0.0],
        });
    }

    pub fn circle(&mut self, c: Vec2, r: f32, color: Color) {
        let m = r + AA;
        self.push_shape(ShapeInstance {
            bounds: [c.x - m, c.y - m, c.x + m, c.y + m],
            color: color.to_array(),
            color2: [0.0; 4],
            a: [c.x, c.y, r, 0.0],
            b: [0.0; 4],
            params: [5.0, 0.0, 0.0, 0.0],
        });
    }

    pub fn ring(&mut self, c: Vec2, r: f32, thickness: f32, color: Color) {
        self.arc(c, r, thickness, 0.0, std::f32::consts::TAU, color);
    }

    pub fn arc(&mut self, c: Vec2, r: f32, thickness: f32, start: f32, sweep: f32, color: Color) {
        let m = r + thickness + AA;
        self.push_shape(ShapeInstance {
            bounds: [c.x - m, c.y - m, c.x + m, c.y + m],
            color: color.to_array(),
            color2: [0.0; 4],
            a: [c.x, c.y, r, 0.0],
            b: [start, sweep, 0.0, 0.0],
            params: [3.0, thickness, 0.0, 0.0],
        });
    }

    pub fn checker(&mut self, r: Rect, cell: f32, c1: Color, c2: Color, radius: f32) {
        self.push_shape(ShapeInstance {
            bounds: [r.x0 - AA, r.y0 - AA, r.x1 + AA, r.y1 + AA],
            color: c1.to_array(),
            color2: c2.to_array(),
            a: [r.x0, r.y0, r.x1, r.y1],
            b: [0.0; 4],
            params: [4.0, cell, radius, 0.0],
        });
    }

    pub fn image(&mut self, d: ImageDraw) {
        let clip = self.clip();
        // Rough culling by the parallelogram's bounding box.
        let pts = [d.origin, d.origin + d.axis_x, d.origin + d.axis_y, d.origin + d.axis_x + d.axis_y];
        let mut bb = Rect::new(pts[0].x, pts[0].y, pts[0].x, pts[0].y);
        for p in &pts[1..] {
            bb = bb.union(&Rect::new(p.x, p.y, p.x, p.y));
        }
        if !bb.expand(1.0).intersects(&clip) {
            return;
        }
        let idx = self.images.len();
        self.images.push(d);
        self.cmds.push(Cmd::Image { idx, clip });
    }

    /// Draw a simple axis-aligned texture into `dst`.
    pub fn texture(&mut self, tex: &Arc<GpuTexture>, dst: Rect, radius: f32, opacity: f32) {
        self.texture_ex(tex, dst, radius, opacity, false);
    }

    /// Like `texture`; `opaque` ignores the texture's alpha channel (video frames).
    pub fn texture_ex(&mut self, tex: &Arc<GpuTexture>, dst: Rect, radius: f32, opacity: f32, opaque: bool) {
        self.image(ImageDraw {
            tex: tex.clone(),
            origin: dst.min(),
            axis_x: vec2(dst.w(), 0.0),
            axis_y: vec2(0.0, dst.h()),
            uv0: vec2(0.0, 0.0),
            uv1: vec2(1.0, 1.0),
            radius,
            opacity,
            opaque,
            nearest: false,
            adjust: None,
            curve: None,
            color: None,
            clipping: false,
        });
    }

    /// Draw a (possibly tiled) image. `origin`, `ax`, `ay` describe where the
    /// full image's (0,0), (W,0) and (0,H) corners land on screen.
    #[allow(clippy::too_many_arguments)]
    pub fn gpu_image(
        &mut self,
        img: &GpuImage,
        origin: Vec2,
        ax: Vec2,
        ay: Vec2,
        crop: Option<Rect>,
        nearest: bool,
        opaque: bool,
        adjust: Option<Adjust>,
        curve: Option<Arc<[f32; 256]>>,
        opacity: f32,
    ) {
        let (w, h) = (img.width as f32, img.height as f32);
        let crop = crop.unwrap_or(Rect::new(0.0, 0.0, w, h));
        for t in &img.tiles {
            let tr = Rect::new(t.x as f32, t.y as f32, (t.x + t.w) as f32, (t.y + t.h) as f32);
            let vis = tr.intersect(&crop);
            if vis.is_empty() {
                continue;
            }
            // position of the visible part, relative to the crop rect, in crop-normalized units
            let fx0 = (vis.x0 - crop.x0) / crop.w();
            let fy0 = (vis.y0 - crop.y0) / crop.h();
            let fx1 = (vis.x1 - crop.x0) / crop.w();
            let fy1 = (vis.y1 - crop.y0) / crop.h();
            let o = origin + ax * fx0 + ay * fy0;
            let axx = ax * (fx1 - fx0);
            let ayy = ay * (fy1 - fy0);
            let uv0 = vec2((vis.x0 - tr.x0) / t.w as f32, (vis.y0 - tr.y0) / t.h as f32);
            let uv1 = vec2((vis.x1 - tr.x0) / t.w as f32, (vis.y1 - tr.y0) / t.h as f32);
            self.image(ImageDraw {
                tex: t.tex.clone(),
                origin: o,
                axis_x: axx,
                axis_y: ayy,
                uv0,
                uv1,
                radius: 0.0,
                opacity,
                opaque,
                nearest,
                adjust,
                curve: curve.clone(),
                color: img.color.clone(),
                clipping: self.clipping,
            });
        }
    }

    pub fn text_layout(&mut self, layout: &TextLayout, pos: Vec2, color: Color) {
        if color.a <= 0.0 {
            return;
        }
        let clip = self.clip();
        let r = Rect::from_xywh(pos.x, pos.y, layout.w, layout.h);
        if !r.intersects(&clip) {
            return;
        }
        let idx = self.texts.len();
        self.texts.push(TextDraw { key: layout.key, pos, color, clip });
        if let Some(Cmd::Texts { end, .. }) = self.cmds.last_mut() {
            *end = idx + 1;
            return;
        }
        self.cmds.push(Cmd::Texts { start: idx, end: idx + 1 });
    }
}
