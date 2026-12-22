//! GPU textures. Large images are split into tiles that fit the device's maximum
//! texture size; every tile gets a full mip chain for smooth downscaling.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEX_ID: AtomicU64 = AtomicU64::new(1);

/// How the pixels of a texture are stored. Both take four bytes per pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8,
    /// Ten bits per colour channel, for opaque pictures deeper than 8 bits.
    Rgb10,
}

impl PixelFormat {
    pub(crate) fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            PixelFormat::Rgba8 => wgpu::TextureFormat::Rgba8Unorm,
            PixelFormat::Rgb10 => wgpu::TextureFormat::Rgb10a2Unorm,
        }
    }
}

pub struct GpuTexture {
    pub id: u64,
    pub texture: wgpu::Texture,
    pub bind_linear: wgpu::BindGroup,
    pub bind_nearest: wgpu::BindGroup,
    pub width: u32,
    pub height: u32,
    pub mips: u32,
}

impl GpuTexture {
    pub fn bytes(&self) -> u64 {
        let base = self.width as u64 * self.height as u64 * 4;
        if self.mips > 1 { base * 4 / 3 } else { base }
    }
}

#[derive(Clone)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub tex: Arc<GpuTexture>,
}

#[derive(Clone)]
pub struct GpuImage {
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<Tile>,
    /// Colour space of the pixels (`None` = sRGB).
    pub color: Option<Arc<crate::color::Profile>>,
}

impl GpuImage {
    pub fn bytes(&self) -> u64 {
        self.tiles.iter().map(|t| t.tex.bytes()).sum()
    }
}

fn mip_count(w: u32, h: u32) -> u32 {
    32 - w.max(h).max(1).leading_zeros()
}

/// Everything needed to create and fill textures. Cheap to clone and usable
/// from worker threads, so large images are uploaded off the UI thread.
#[derive(Clone)]
pub struct Uploader {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub max_texture: u32,
    pub(crate) texture_bgl: wgpu::BindGroupLayout,
    pub(crate) mip_bgl: wgpu::BindGroupLayout,
    pub(crate) mip_pipeline: wgpu::RenderPipeline,
    pub(crate) mip_pipeline10: wgpu::RenderPipeline,
    pub(crate) sampler_linear: wgpu::Sampler,
    pub(crate) sampler_nearest: wgpu::Sampler,
    pub(crate) sampler_mip: wgpu::Sampler,
}

impl Uploader {
    pub fn create_texture(&self, w: u32, h: u32, format: PixelFormat, mips: bool, label: &str) -> Arc<GpuTexture> {
        let mip_level_count = if mips { mip_count(w, h) } else { 1 };
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if mip_level_count > 1 {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: format.wgpu(),
            usage,
            view_formats: &[],
        });
        self.wrap_texture(texture, w.max(1), h.max(1), mip_level_count)
    }

    /// Make a texture drawable.
    pub(crate) fn wrap_texture(&self, texture: wgpu::Texture, width: u32, height: u32, mips: u32) -> Arc<GpuTexture> {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mk = |sampler: &wgpu::Sampler| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tex bg"),
                layout: &self.texture_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                ],
            })
        };
        Arc::new(GpuTexture {
            id: NEXT_TEX_ID.fetch_add(1, Ordering::Relaxed),
            bind_linear: mk(&self.sampler_linear),
            bind_nearest: mk(&self.sampler_nearest),
            texture,
            width,
            height,
            mips,
        })
    }

    /// Write pixels (four bytes each) into mip 0 of `tex`. `stride` is in bytes.
    pub fn write_texture(&self, tex: &GpuTexture, data: &[u8], stride: u32, x: u32, y: u32, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }

    /// Upload straight-alpha pixels as a (tiled) image with mipmaps.
    pub fn upload_image(&self, w: u32, h: u32, rgba: &[u8], format: PixelFormat, mips: bool) -> GpuImage {
        let max = self.max_texture.max(256);
        let mut tiles = Vec::new();
        let stride = w * 4;
        let mut ty = 0;
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("mips") });
        let mut any_mips = false;
        while ty < h {
            let th = (h - ty).min(max);
            let mut tx = 0;
            while tx < w {
                let tw = (w - tx).min(max);
                let tex = self.create_texture(tw, th, format, mips, "image tile");
                let off = (ty as usize * stride as usize) + tx as usize * 4;
                let end = off + (th as usize - 1) * stride as usize + tw as usize * 4;
                if end <= rgba.len() {
                    self.write_texture(&tex, &rgba[off..end], stride, 0, 0, tw, th);
                }
                if tex.mips > 1 {
                    self.encode_mips(&mut encoder, &tex);
                    any_mips = true;
                }
                tiles.push(Tile { x: tx, y: ty, w: tw, h: th, tex });
                tx += tw;
            }
            ty += th;
        }
        if any_mips {
            self.queue.submit(Some(encoder.finish()));
        }
        GpuImage { width: w, height: h, tiles, color: None }
    }

    /// Single-texture upload without tiling (thumbnails, video frames).
    pub fn upload_texture(&self, w: u32, h: u32, rgba: &[u8], mips: bool) -> Arc<GpuTexture> {
        let tex = self.create_texture(w, h, PixelFormat::Rgba8, mips, "texture");
        self.write_texture(&tex, rgba, w * 4, 0, 0, w, h);
        if tex.mips > 1 {
            let mut encoder =
                self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("mips") });
            self.encode_mips(&mut encoder, &tex);
            self.queue.submit(Some(encoder.finish()));
        }
        tex
    }

    fn encode_mips(&self, encoder: &mut wgpu::CommandEncoder, tex: &GpuTexture) {
        for level in 1..tex.mips {
            let src = tex.texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level - 1,
                mip_level_count: Some(1),
                ..Default::default()
            });
            let dst = tex.texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mip bg"),
                layout: &self.mip_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler_mip) },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mip pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &dst,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let deep = tex.texture.format() == PixelFormat::Rgb10.wgpu();
            pass.set_pipeline(if deep { &self.mip_pipeline10 } else { &self.mip_pipeline });
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
