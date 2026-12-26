//! wgpu renderer: device setup, pipelines, per-window surfaces and frame
//! submission of a [`DrawList`].

pub mod draw;
pub mod text;
pub mod texture;
#[cfg(windows)]
pub mod video;

pub use draw::{Adjust, DrawList};

pub use text::{TextLayout, TextStyle, TextSystem};
pub use texture::{GpuImage, GpuTexture, PixelFormat, Uploader};

use crate::config::GpuPref;
use crate::geom::{Color, Rect};
use draw::{Cmd, ShapeInstance};
use crate::color::Profile;
use std::collections::HashMap;
use std::sync::Arc;
use winit::window::Window;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    screen: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ImageUniform {
    origin: [f32; 2],
    axis_x: [f32; 2],
    axis_y: [f32; 2],
    uv0: [f32; 2],
    uv1: [f32; 2],
    size: [f32; 2],
    misc: [f32; 4],
    adj: [f32; 4],
    adj2: [f32; 4],
    detail: [f32; 4],
    curve: [f32; 256],
}

pub struct Renderer {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    shape_pipeline: wgpu::RenderPipeline,
    image_pipeline: wgpu::RenderPipeline,
    globals_bgl: wgpu::BindGroupLayout,
    image_bgl: wgpu::BindGroupLayout,
    cube_bgl: wgpu::BindGroupLayout,
    /// Bound when an image needs no colour conversion.
    no_cube: wgpu::BindGroup,
    /// Conversion tables by (image profile, monitor profile), 0 = sRGB.
    /// `None`: the two look the same, no table needed.
    cubes: HashMap<(u64, u64), Option<wgpu::BindGroup>>,
    /// Convert image colours to the monitor's (user setting).
    pub color_managed: bool,
    /// Texture creation and upload, shared with the background loader.
    pub up: Uploader,
    image_stride: u64,
    glyph_cache: glyphon::Cache,
    atlas: glyphon::TextAtlas,
    /// What the graphics card was chosen by.
    pub gpu_pref: GpuPref,
    pub adapter_name: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FrameStatus {
    Presented,
    /// Nothing shown; try again on the next frame.
    Retry,
    /// The window can't be drawn now (minimised, occluded): wait for an event.
    Hidden,
}

pub struct WindowGfx {
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    shape_buf: wgpu::Buffer,
    shape_cap: u64,
    image_buf: wgpu::Buffer,
    image_bg: wgpu::BindGroup,
    image_cap: u64,
    text_renderers: Vec<glyphon::TextRenderer>,
    viewport: glyphon::Viewport,
    /// Colour profile of the monitor the window is on (`None` = sRGB).
    pub display: Option<Arc<Profile>>,
}

fn premul_blend() -> Option<wgpu::BlendState> {
    Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)
}

impl Renderer {
    /// Create the device using the first window's surface for adapter selection.
    pub fn new(window: Arc<Window>, display: winit::event_loop::OwnedDisplayHandle, gpu_pref: GpuPref) -> anyhow_lite::Result<(Renderer, WindowGfx)> {
        // The GPU Windows assigns to the app (the one driving the display, or
        // the per-app choice in Settings > Graphics) unless our settings or
        // LUMEO_GPU say otherwise. Forcing the discrete GPU on hybrid laptops costs memory
        // and power, and copying frames between adapters makes moving the
        // window stutter.
        let power_preference = match std::env::var("LUMEO_GPU").as_deref() {
            Ok("high") => wgpu::PowerPreference::HighPerformance,
            Ok("low") => wgpu::PowerPreference::LowPower,
            _ => match gpu_pref {
                GpuPref::Auto => wgpu::PowerPreference::None,
                GpuPref::Integrated => wgpu::PowerPreference::LowPower,
                GpuPref::Discrete => wgpu::PowerPreference::HighPerformance,
            },
        };
        // One backend at a time: initialising Vulkan next to DX12 loads a
        // second driver stack for nothing.
        let attempts: Vec<Option<wgpu::Backends>> = if std::env::var("WGPU_BACKEND").is_ok() {
            vec![None]
        } else if cfg!(windows) {
            vec![Some(wgpu::Backends::DX12), Some(wgpu::Backends::VULKAN | wgpu::Backends::GL)]
        } else {
            vec![Some(wgpu::Backends::VULKAN | wgpu::Backends::GL | wgpu::Backends::METAL)]
        };
        let mut found = None;
        let mut last_err = String::from("no GPU adapter");
        for backends in attempts {
            let mut desc = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(display.clone()));
            if let Some(b) = backends {
                desc.backends = b;
            }
            let instance = wgpu::Instance::new(desc);
            let surface = match instance.create_surface(window.clone()) {
                Ok(s) => s,
                Err(e) => {
                    last_err = format!("surface: {e}");
                    continue;
                }
            };
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                ..Default::default()
            })) {
                Ok(adapter) => {
                    found = Some((instance, surface, adapter));
                    break;
                }
                Err(e) => last_err = format!("no GPU adapter: {e}"),
            }
        }
        let (instance, surface, adapter) = found.ok_or(last_err)?;
        crate::startup_mark("gpu adapter");
        let adapter_name = format!("{} ({:?})", adapter.get_info().name, adapter.get_info().backend);
        log::info!("adapter: {adapter_name}");
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("lumeo"),
            required_features: wgpu::Features::empty(),
            required_limits: limits.clone(),
            // smaller allocator blocks: less memory committed up front
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| format!("device: {e}"))?;
        device.on_uncaptured_error(Arc::new(|e| log::error!("wgpu: {e}")));
        crate::startup_mark("gpu device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .unwrap_or(caps.formats[0]);

        let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let image_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image uniform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<ImageUniform>() as u64),
                },
                count: None,
            }],
        });
        let tex_entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ];
        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &tex_entries,
        });
        let cube_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("colour table"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D3,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                tex_entries[1],
            ],
        });
        let mip_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mip"),
            entries: &tex_entries,
        });

        let shapes_sh = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shapes"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shapes.wgsl").into()),
        });
        let image_sh = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("image"),
            source: wgpu::ShaderSource::Wgsl(include_str!("image.wgsl").into()),
        });
        let mip_sh = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mip"),
            source: wgpu::ShaderSource::Wgsl(include_str!("mip.wgsl").into()),
        });

        let shape_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shapes"),
            bind_group_layouts: &[Some(&globals_bgl)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4];
        let shape_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shapes"),
            layout: Some(&shape_layout),
            vertex: wgpu::VertexState {
                module: &shapes_sh,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ShapeInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shapes_sh,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: premul_blend(),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        });

        let image_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("image"),
            bind_group_layouts: &[Some(&globals_bgl), Some(&image_bgl), Some(&texture_bgl), Some(&cube_bgl)],
            immediate_size: 0,
        });
        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image"),
            layout: Some(&image_layout),
            vertex: wgpu::VertexState {
                module: &image_sh,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &image_sh,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: premul_blend(),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        });

        let mip_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mip"),
            bind_group_layouts: &[Some(&mip_bgl)],
            immediate_size: 0,
        });
        let mip_pipeline = |format: PixelFormat| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mip"),
            layout: Some(&mip_layout),
            vertex: wgpu::VertexState {
                module: &mip_sh,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &mip_sh,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: format.wgpu(),
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        });

        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 1,
            ..Default::default()
        });
        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let sampler_mip = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mip"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let align = limits.min_uniform_buffer_offset_alignment.max(16) as u64;
        let size = std::mem::size_of::<ImageUniform>() as u64;
        let image_stride = size.div_ceil(align) * align;

        crate::startup_mark("pipelines");
        let glyph_cache = glyphon::Cache::new(&device);
        let atlas = glyphon::TextAtlas::with_color_mode(&device, &queue, &glyph_cache, format, glyphon::ColorMode::Web);

        let no_cube = cube_bind_group(&device, &queue, &cube_bgl, &sampler_linear, 1, &[[0.0; 3]]);
        let max_texture = limits.max_texture_dimension_2d.min(16384);
        let mut r = Renderer {
            instance,
            adapter,
            device: device.clone(),
            queue: queue.clone(),
            format,
            shape_pipeline,
            image_pipeline,
            globals_bgl,
            image_bgl,
            cube_bgl,
            no_cube,
            cubes: HashMap::new(),
            color_managed: true,
            up: Uploader {
                device: device.clone(),
                queue: queue.clone(),
                max_texture,
                texture_bgl,
                mip_bgl,
                mip_pipeline: mip_pipeline(PixelFormat::Rgba8),
                mip_pipeline10: mip_pipeline(PixelFormat::Rgb10),
                sampler_linear,
                sampler_nearest,
                sampler_mip,
            },
            image_stride,
            glyph_cache,
            atlas,
            gpu_pref,
            adapter_name,
        };
        let wg = r.make_window_gfx(window, surface);
        Ok((r, wg))
    }

    pub fn create_window_gfx(&mut self, window: Arc<Window>) -> anyhow_lite::Result<WindowGfx> {
        let surface = self.instance.create_surface(window.clone()).map_err(|e| format!("surface: {e}"))?;
        Ok(self.make_window_gfx(window, surface))
    }

    fn make_window_gfx(&mut self, window: Arc<Window>, surface: wgpu::Surface<'static>) -> WindowGfx {
        let size = window.inner_size();
        let caps = surface.get_capabilities(&self.adapter);
        // Frames are drawn on demand and paced by the app (see App::redraw),
        // so present without waiting for vsync where possible: a UI thread
        // blocked in present makes window moves, resizes and input lag.
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let alpha_mode = caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Opaque);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: self.format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&self.device, &config);
        let globals_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &self.globals_bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals_buf.as_entire_binding() }],
        });
        let shape_cap = 1024;
        let shape_buf = self.make_shape_buf(shape_cap);
        let image_cap = 64;
        let (image_buf, image_bg) = self.make_image_buf(image_cap);
        let viewport = glyphon::Viewport::new(&self.device, &self.glyph_cache);
        WindowGfx {
            surface,
            config,
            globals_buf,
            globals_bg,
            shape_buf,
            shape_cap,
            image_buf,
            image_bg,
            image_cap,
            text_renderers: Vec::new(),
            viewport,
            display: None,
        }
    }

    fn make_shape_buf(&self, cap: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shapes"),
            size: cap * std::mem::size_of::<ShapeInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn make_image_buf(&self, cap: u64) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("image uniforms"),
            size: cap * self.image_stride,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image uniforms"),
            layout: &self.image_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<ImageUniform>() as u64),
                }),
            }],
        });
        (buf, bg)
    }

    /// Make sure the colour table for this conversion exists. Returns its key,
    /// or `None` when the image can be drawn as it is.
    fn prepare_cube(&mut self, src: Option<&Arc<Profile>>, dst: Option<&Arc<Profile>>) -> Option<(u64, u64)> {
        let key = (src.map_or(0, |p| p.id), dst.map_or(0, |p| p.id));
        if !self.color_managed || key.0 == key.1 {
            return None;
        }
        if !self.cubes.contains_key(&key) {
            let t0 = std::time::Instant::now();
            let bg = crate::color::build_cube(src.map(|p| &**p), dst.map(|p| &**p)).map(|c| {
                cube_bind_group(&self.device, &self.queue, &self.cube_bgl, &self.up.sampler_linear, crate::color::CUBE as u32, &c)
            });
            log::info!(
                "colour: {} -> {}: {} ({:.1} ms)",
                src.map_or("sRGB", |p| &p.name),
                dst.map_or("sRGB", |p| &p.name),
                if bg.is_some() { "converted" } else { "same" },
                t0.elapsed().as_secs_f64() * 1000.0
            );
            self.cubes.insert(key, bg);
        }
        self.cubes[&key].is_some().then_some(key)
    }

    pub fn resize(&self, wg: &mut WindowGfx, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        wg.config.width = w;
        wg.config.height = h;
        wg.surface.configure(&self.device, &wg.config);
    }

    /// Render one frame. Returns false if the frame was skipped.
    pub fn render(&mut self, wg: &mut WindowGfx, window: &Arc<Window>, dl: &DrawList, text: &mut TextSystem, clear: Color) -> FrameStatus {
        let frame = match wg.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                drop(f);
                wg.surface.configure(&self.device, &wg.config);
                return FrameStatus::Retry;
            }
            wgpu::CurrentSurfaceTexture::Timeout => return FrameStatus::Retry,
            // minimised or covered: wait for the window to come back
            wgpu::CurrentSurfaceTexture::Occluded => return FrameStatus::Hidden,
            wgpu::CurrentSurfaceTexture::Outdated => {
                wg.surface.configure(&self.device, &wg.config);
                return FrameStatus::Retry;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                if let Ok(s) = self.instance.create_surface(window.clone()) {
                    wg.surface = s;
                    wg.surface.configure(&self.device, &wg.config);
                }
                return FrameStatus::Retry;
            }
            wgpu::CurrentSurfaceTexture::Validation => return FrameStatus::Hidden,
        };
        let (sw, sh) = (wg.config.width, wg.config.height);
        self.queue.write_buffer(
            &wg.globals_buf,
            0,
            bytemuck::bytes_of(&Globals { screen: [sw as f32, sh as f32], _pad: [0.0; 2] }),
        );

        // shapes
        if dl.shapes.len() as u64 > wg.shape_cap {
            wg.shape_cap = (dl.shapes.len() as u64).next_power_of_two();
            wg.shape_buf = self.make_shape_buf(wg.shape_cap);
        }
        if !dl.shapes.is_empty() {
            self.queue.write_buffer(&wg.shape_buf, 0, bytemuck::cast_slice(&dl.shapes));
        }

        // colour tables; 2 MB each, so start over rather than collect them forever
        if self.cubes.len() > 24 {
            self.cubes.clear();
        }
        let mut cubes: Vec<Option<(u64, u64)>> = Vec::with_capacity(dl.images.len());
        for d in &dl.images {
            cubes.push(self.prepare_cube(d.color.as_ref(), wg.display.as_ref()));
        }

        // image uniforms
        if dl.images.len() as u64 > wg.image_cap {
            wg.image_cap = (dl.images.len() as u64).next_power_of_two();
            let (b, g) = self.make_image_buf(wg.image_cap);
            wg.image_buf = b;
            wg.image_bg = g;
        }
        if !dl.images.is_empty() {
            let stride = self.image_stride as usize;
            let mut bytes = vec![0u8; dl.images.len() * stride];
            for (i, d) in dl.images.iter().enumerate() {
                let mut flags = 0u32;
                if d.opaque {
                    flags |= 1;
                }
                let adj = d.adjust.unwrap_or_default();
                if !adj.without_detail().is_identity() {
                    flags |= 2;
                }
                if adj.has_detail() {
                    flags |= 32;
                }
                let (rl, rc) = crate::detail::ranges(adj.noise);
                let mut curve = [0f32; 256];
                if let Some(c) = &d.curve {
                    flags |= 4;
                    curve = **c;
                }
                if cubes[i].is_some() {
                    flags |= 8;
                }
                if d.clipping {
                    flags |= 16;
                }
                let u = ImageUniform {
                    origin: [d.origin.x, d.origin.y],
                    axis_x: [d.axis_x.x, d.axis_x.y],
                    axis_y: [d.axis_y.x, d.axis_y.y],
                    uv0: [d.uv0.x, d.uv0.y],
                    uv1: [d.uv1.x, d.uv1.y],
                    size: [d.axis_x.len(), d.axis_y.len()],
                    misc: [d.radius, d.opacity, flags as f32, 0.0],
                    adj: [adj.exposure, adj.contrast, adj.saturation, adj.gamma],
                    adj2: [adj.temperature, adj.tint, adj.highlights, adj.shadows],
                    detail: [adj.sharpness, adj.noise, rl, rc],
                    curve,
                };
                let b = bytemuck::bytes_of(&u);
                bytes[i * stride..i * stride + b.len()].copy_from_slice(b);
            }
            self.queue.write_buffer(&wg.image_buf, 0, &bytes);
        }

        // text
        wg.viewport.update(&self.queue, glyphon::Resolution { width: sw, height: sh });
        let mut text_batch = 0usize;
        let (fs, sw_cache, buffers) = text.split();
        for cmd in &dl.cmds {
            if let Cmd::Texts { start, end } = cmd {
                if wg.text_renderers.len() <= text_batch {
                    wg.text_renderers.push(glyphon::TextRenderer::new(
                        &mut self.atlas,
                        &self.device,
                        wgpu::MultisampleState::default(),
                        None,
                    ));
                }
                let areas: Vec<glyphon::TextArea> = dl.texts[*start..*end]
                    .iter()
                    .filter_map(|t| {
                        let buffer = buffers.get(t.key)?;
                        let c = t.clip.intersect(&Rect::new(0.0, 0.0, sw as f32, sh as f32));
                        Some(glyphon::TextArea {
                            buffer,
                            left: t.pos.x.round(),
                            top: t.pos.y.round(),
                            scale: 1.0,
                            bounds: glyphon::TextBounds {
                                left: c.x0.floor() as i32,
                                top: c.y0.floor() as i32,
                                right: c.x1.ceil() as i32,
                                bottom: c.y1.ceil() as i32,
                            },
                            default_color: glyphon::Color::rgba(
                                (t.color.r * 255.0) as u8,
                                (t.color.g * 255.0) as u8,
                                (t.color.b * 255.0) as u8,
                                (t.color.a * 255.0) as u8,
                            ),
                            custom_glyphs: &[],
                        })
                    })
                    .collect();
                if let Err(e) = wg.text_renderers[text_batch].prepare(
                    &self.device,
                    &self.queue,
                    &mut *fs,
                    &mut self.atlas,
                    &wg.viewport,
                    areas,
                    &mut *sw_cache,
                ) {
                    log::warn!("text prepare: {e:?}");
                }
                text_batch += 1;
            }
        }

        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear.r as f64,
                            g: clear.g as f64,
                            b: clear.b as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let screen = Rect::new(0.0, 0.0, sw as f32, sh as f32);
            let set_scissor = |pass: &mut wgpu::RenderPass, clip: &Rect| -> bool {
                let c = clip.intersect(&screen);
                let x0 = c.x0.floor().max(0.0) as u32;
                let y0 = c.y0.floor().max(0.0) as u32;
                let x1 = (c.x1.ceil() as u32).min(sw);
                let y1 = (c.y1.ceil() as u32).min(sh);
                if x1 <= x0 || y1 <= y0 {
                    return false;
                }
                pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                true
            };
            let mut text_batch = 0usize;
            for cmd in &dl.cmds {
                match cmd {
                    Cmd::Shapes { start, end, clip } => {
                        if !set_scissor(&mut pass, clip) {
                            continue;
                        }
                        pass.set_pipeline(&self.shape_pipeline);
                        pass.set_bind_group(0, &wg.globals_bg, &[]);
                        pass.set_vertex_buffer(0, wg.shape_buf.slice(..));
                        pass.draw(0..4, *start..*end);
                    }
                    Cmd::Image { idx, clip } => {
                        if !set_scissor(&mut pass, clip) {
                            continue;
                        }
                        let d = &dl.images[*idx];
                        pass.set_pipeline(&self.image_pipeline);
                        pass.set_bind_group(0, &wg.globals_bg, &[]);
                        pass.set_bind_group(1, &wg.image_bg, &[(*idx as u64 * self.image_stride) as u32]);
                        pass.set_bind_group(2, if d.nearest { &d.tex.bind_nearest } else { &d.tex.bind_linear }, &[]);
                        let cube = cubes[*idx].and_then(|k| self.cubes.get(&k)?.as_ref()).unwrap_or(&self.no_cube);
                        pass.set_bind_group(3, cube, &[]);
                        pass.draw(0..4, 0..1);
                    }
                    Cmd::Texts { .. } => {
                        pass.set_scissor_rect(0, 0, sw, sh);
                        if let Err(e) = wg.text_renderers[text_batch].render(&self.atlas, &wg.viewport, &mut pass) {
                            log::warn!("text render: {e:?}");
                        }
                        text_batch += 1;
                    }
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        window.pre_present_notify();
        self.queue.present(frame);
        self.atlas.trim();
        FrameStatus::Presented
    }
}

fn cube_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    n: u32,
    points: &[[f32; 3]],
) -> wgpu::BindGroup {
    use crate::color::half;
    let texels: Vec<[u16; 4]> = points.iter().map(|p| [half(p[0]), half(p[1]), half(p[2]), half(1.0)]).collect();
    let size = wgpu::Extent3d { width: n, height: n, depth_or_array_layers: n };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("colour table"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&texels),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 8), rows_per_image: Some(n) },
        size,
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("colour table"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&texture.create_view(&wgpu::TextureViewDescriptor::default())),
            },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

impl std::ops::Deref for Renderer {
    type Target = Uploader;
    fn deref(&self) -> &Uploader {
        &self.up
    }
}

/// Minimal error plumbing without pulling in anyhow.
pub mod anyhow_lite {
    pub type Result<T> = std::result::Result<T, String>;
}
