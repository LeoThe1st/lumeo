//! Video frames that never leave the graphics card: mpv renders them with
//! Direct3D 11 into textures shared with wgpu's Direct3D 12 device.

use super::{GpuTexture, Uploader};
use std::ffi::c_void;
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4, IDXGIResource1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

type Dx12 = wgpu::hal::api::Dx12;

/// One texture, seen by both devices.
struct Slot {
    tex11: ID3D11Texture2D,
    /// Free again when nobody else holds it.
    tex: Arc<GpuTexture>,
}

/// One on screen, one still being drawn from, one waiting, one in work, and
/// two spare for a GPU that lags behind.
const MAX_SLOTS: usize = 6;

pub struct VideoGpu {
    up: Uploader,
    device12: ID3D12Device,
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    fence_value: u64,
    event: HANDLE,
    slots: Vec<Slot>,
}

// The immediate context is used by the render thread only; mpv's decoder
// thread is kept out by the multithread protection switched on below.
unsafe impl Send for VideoGpu {}

fn err(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

impl VideoGpu {
    pub fn new(up: &Uploader) -> Result<VideoGpu, String> {
        unsafe {
            // wgpu has its own version of the `windows` crate: the interfaces
            // are the same pointers, only the types differ
            let device12: ID3D12Device = {
                let hal = up.device.as_hal::<Dx12>().ok_or("the renderer doesn't use Direct3D 12")?;
                let raw = hal.raw_device();
                let p: *mut c_void = std::mem::transmute_copy(raw);
                ID3D12Device::from_raw_borrowed(&p).ok_or("no Direct3D 12 device")?.clone()
            };
            // textures can be shared only within one graphics card
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(err("DXGI"))?;
            let adapter: IDXGIAdapter = factory.EnumAdapterByLuid(device12.GetAdapterLuid()).map_err(err("adapter"))?;
            let (mut device, mut context) = (None, None);
            let create = |flags, device: &mut Option<ID3D11Device>, context: &mut Option<ID3D11DeviceContext>| {
                D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(device), None, Some(context))
            };
            // video support is missing from software adapters
            create(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, &mut device, &mut context)
                .or_else(|_| create(D3D11_CREATE_DEVICE_BGRA_SUPPORT, &mut device, &mut context))
                .map_err(err("Direct3D 11"))?;
            let device: ID3D11Device5 = device.ok_or("no device")?.cast().map_err(err("Direct3D 11.4"))?;
            let context: ID3D11DeviceContext4 = context.ok_or("no context")?.cast().map_err(err("Direct3D 11.4"))?;
            let mt: ID3D11Multithread = context.cast().map_err(err("multithread"))?;
            let _ = mt.SetMultithreadProtected(true);
            let mut fence: Option<ID3D11Fence> = None;
            device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence).map_err(err("fence"))?;
            let event = CreateEventW(None, false, false, None).map_err(err("event"))?;
            let mut v = VideoGpu {
                up: up.clone(),
                device12,
                device,
                context,
                fence: fence.ok_or("no fence")?,
                fence_value: 0,
                event,
                slots: Vec::new(),
            };
            // find out now, not at the first frame, whether sharing works
            v.make_slot(64, 64)?;
            v.slots.clear();
            Ok(v)
        }
    }

    /// `ID3D11Device*` for mpv.
    pub fn device_ptr(&self) -> *mut c_void {
        self.device.as_raw()
    }

    fn make_slot(&mut self, w: u32, h: u32) -> Result<(), String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
        };
        unsafe {
            let mut tex11 = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut tex11)).map_err(err("video texture"))?;
            let tex11: ID3D11Texture2D = tex11.ok_or("no video texture")?;
            let res: IDXGIResource1 = tex11.cast().map_err(err("video texture"))?;
            let handle = res.CreateSharedHandle(None, GENERIC_ALL.0, None).map_err(err("share texture"))?;
            let mut tex12: Option<ID3D12Resource> = None;
            let opened = self.device12.OpenSharedHandle(handle, &mut tex12);
            let _ = CloseHandle(handle);
            opened.map_err(err("open shared texture"))?;
            let raw = tex12.ok_or("no shared texture")?.into_raw();

            let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let hal = wgpu::hal::dx12::Device::texture_from_raw(std::mem::transmute(raw), format, wgpu::TextureDimension::D2, size, 1, 1);
            let texture = self.up.device.create_texture_from_hal::<Dx12>(
                hal,
                &wgpu::TextureDescriptor {
                    label: Some("video"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                // shared textures are always in the common state, which
                // Direct3D 12 promotes by itself when a shader reads them:
                // tell wgpu no transition is needed
                wgpu::TextureUses::RESOURCE,
            );
            self.slots.push(Slot { tex11, tex: self.up.wrap_texture(texture, w, h, 1) });
        }
        Ok(())
    }

    /// A texture of this size that isn't in use: the pointer for mpv and what
    /// to show once [`VideoGpu::finish`] returns. `None` if all are busy.
    pub fn target(&mut self, w: u32, h: u32) -> Result<Option<(*mut c_void, Arc<GpuTexture>)>, String> {
        let idle = |s: &Slot| Arc::strong_count(&s.tex) == 1;
        // the window was resized
        self.slots.retain(|s| (s.tex.width, s.tex.height) == (w, h) || !idle(s));
        let fits = |s: &Slot| (s.tex.width, s.tex.height) == (w, h) && idle(s);
        for _ in 0..20 {
            if let Some(s) = self.slots.iter().find(|s| fits(s)) {
                return Ok(Some((s.tex11.as_raw(), s.tex.clone())));
            }
            if self.slots.len() < MAX_SLOTS {
                self.make_slot(w, h)?;
            } else {
                // textures come back when wgpu notices that drawing is done
                let _ = self.up.device.poll(wgpu::PollType::Poll);
                std::thread::sleep(std::time::Duration::from_millis(5));
                self.slots.retain(|s| (s.tex.width, s.tex.height) == (w, h) || !idle(s));
            }
        }
        Ok(None)
    }

    /// Wait (without using the processor) until the frame is really drawn.
    pub fn finish(&mut self) -> Result<(), String> {
        unsafe {
            self.fence_value += 1;
            self.context.Signal(&self.fence, self.fence_value).map_err(err("signal"))?;
            self.context.Flush();
            self.fence.SetEventOnCompletion(self.fence_value, self.event).map_err(err("wait"))?;
            if WaitForSingleObject(self.event, 2000) != WAIT_OBJECT_0 {
                return Err("the graphics card doesn't respond".into());
            }
            // a lost device finishes everything at once
            self.device.GetDeviceRemovedReason().map_err(err("device lost"))
        }
    }
}

impl Drop for VideoGpu {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}
