//! Video/audio playback on top of libmpv's render API.
//!
//! On Windows mpv decodes and draws on the graphics card, into textures the
//! UI shows as they are (see `gfx::video`). Where that doesn't work, mpv
//! scales frames in memory to the size they are displayed at, and the UI
//! thread uploads them. Either way a render thread does the waiting.

use super::loader::Waker;
use super::mpv::{self, Handle};
use super::tracks::{self, Chapter, Track, TrackKind};
use crate::gfx::{GpuTexture, Uploader};
use std::ffi::{c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    pub loaded: bool,
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    pub eof: bool,
    pub ended: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub video_w: u32,
    pub video_h: u32,
    /// Size before turning, and the turn (degrees, clockwise): phones store
    /// upright videos lying down.
    stored: (u32, u32),
    rotate: i64,
    pub has_video: bool,
    pub album_art: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub error: Option<String>,
    pub seeking: bool,
    pub fps: f64,
    pub info: Vec<(String, String)>,
    pub ab_loop: Option<(f64, f64)>,
    pub loop_file: bool,
    pub gain_db: f64,
    /// Hardware decoder in use; empty or "no" when the processor decodes.
    pub hwdec: String,
    pub tracks: Arc<Vec<Track>>,
    pub chapters: Arc<Vec<Chapter>>,
    /// Seconds that subtitles come later.
    pub sub_delay: f64,
    /// Subtitle files to add once the video is open.
    waiting_subs: Vec<String>,
}

impl PlayerState {
    fn turn(&mut self) {
        let (w, h) = self.stored;
        (self.video_w, self.video_h) = if self.rotate % 180 == 90 { (h, w) } else { (w, h) };
    }
}

/// Turn a picture (four bytes per pixel) clockwise; `w` and `h` are its size
/// before that.
fn turn_pixels(src: &[u8], w: usize, h: usize, degrees: i64, out: &mut Vec<u8>) {
    out.resize(w * h * 4, 0);
    let (src, _) = src.as_chunks::<4>();
    let (dst, _) = out.as_chunks_mut::<4>();
    if degrees == 180 {
        for (d, s) in dst.iter_mut().zip(src[..w * h].iter().rev()) {
            *d = *s;
        }
        return;
    }
    // in blocks, to stay within the processor's cache
    const B: usize = 32;
    for by in (0..h).step_by(B) {
        for bx in (0..w).step_by(B) {
            for y in by..(by + B).min(h) {
                for x in bx..(bx + B).min(w) {
                    let (dx, dy) = if degrees == 90 { (h - 1 - y, x) } else { (y, w - 1 - x) };
                    dst[dy * h + dx] = src[y * w + x];
                }
            }
        }
    }
}

pub enum FramePixels {
    Memory(Vec<u8>),
    /// Already on the graphics card. Give it back when nothing draws it.
    Texture(Arc<GpuTexture>),
}

pub struct VideoFrame {
    pub w: u32,
    pub h: u32,
    pub px: FramePixels,
    pub serial: u64,
}

#[derive(Default)]
struct RenderReq {
    target: (u32, u32),
    update_pending: bool,
    resized: bool,
    quit: bool,
    frame: Option<VideoFrame>,
    serial: u64,
}

pub(super) struct RenderShared {
    req: Mutex<RenderReq>,
    cv: Condvar,
    /// Frames are drawn on the graphics card.
    gpu: AtomicBool,
}

/// How frames are made. Belongs to the render thread.
pub(super) enum Output {
    /// `block`: wait until it is time for the frame to be seen.
    Memory { ctx: *mut c_void, buf: Vec<u8>, turned: Vec<u8>, block: c_int },
    #[cfg(windows)]
    Gpu { ctx: *mut c_void, gpu: crate::gfx::video::VideoGpu },
}
unsafe impl Send for Output {}

pub struct Options<'a> {
    pub volume: f64,
    pub muted: bool,
    pub start_paused: bool,
    /// Go on where the file was left, and remember where it is left now.
    pub resume: bool,
    /// Draw on the graphics card through this device.
    pub gpu: Option<&'a Uploader>,
}

pub struct Player {
    pub handle: Arc<Handle>,
    pub state: Arc<Mutex<PlayerState>>,
    render: Arc<RenderShared>,
    render_thread: Option<JoinHandle<()>>,
    event_thread: Option<JoinHandle<()>>,
    quit_events: Arc<AtomicBool>,
    pub path: PathBuf,
    resume: bool,
    /// Where playback started, if not at the beginning.
    pub resumed_at: Option<f64>,
    last_serial: u64,
}

unsafe extern "C" fn on_render_update(ctx: *mut c_void) {
    let shared = unsafe { &*(ctx as *const RenderShared) };
    let mut r = shared.req.lock().unwrap();
    r.update_pending = true;
    shared.cv.notify_one();
}

const OBS_TIME: u64 = 1;
const OBS_DURATION: u64 = 2;
const OBS_PAUSE: u64 = 3;
const OBS_EOF: u64 = 4;
const OBS_VOLUME: u64 = 5;
const OBS_MUTE: u64 = 6;
const OBS_SPEED: u64 = 7;
const OBS_DW: u64 = 8;
const OBS_DH: u64 = 9;
const OBS_TITLE: u64 = 10;
const OBS_METADATA: u64 = 11;
const OBS_VID: u64 = 12;
const OBS_SEEKING: u64 = 13;
const OBS_FPS: u64 = 14;
const OBS_ALBUMART: u64 = 15;
const OBS_HWDEC: u64 = 16;
const OBS_ROTATE: u64 = 17;
const OBS_TRACKS: u64 = 18;
const OBS_CHAPTERS: u64 = 19;
const OBS_SUB_DELAY: u64 = 20;

impl Player {
    pub fn open(path: &Path, opts: Options, waker: Waker) -> Result<Player, String> {
        let Options { volume, muted, start_paused, resume, gpu } = opts;
        let handle = Handle::create()?;
        let _ = handle.set_option("vo", "libmpv");
        let _ = handle.set_option("keep-open", "yes");
        let _ = handle.set_option("audio-fallback-to-null", "yes");
        let _ = handle.set_option("idle", "yes");
        let _ = handle.set_option("input-default-bindings", "no");
        let _ = handle.set_option("input-vo-keyboard", "no");
        let _ = handle.set_option("osc", "no");
        let _ = handle.set_option("osd-level", "0");
        let _ = handle.set_option("terminal", "no");
        let _ = handle.set_option("config", "no");
        let _ = handle.set_option("load-scripts", "no");
        let _ = handle.set_option("ytdl", "no");
        let _ = handle.set_option("sub-auto", "fuzzy");
        let _ = handle.set_option("sub-file-paths", if cfg!(windows) { "subs;subtitles" } else { "subs:subtitles:Subs:Subtitles" });
        let _ = handle.set_option("audio-display", "embedded-first");
        let _ = handle.set_option("image-display-duration", "inf");
        let _ = handle.set_option("hr-seek", "yes");
        let _ = handle.set_option("hr-seek-framedrop", "no");
        let _ = handle.set_option("sws-scaler", "bilinear");
        let _ = handle.set_option("sws-fast", "yes");
        let _ = handle.set_option("zimg-threads", "auto");
        let _ = handle.set_option("demuxer-max-bytes", "150MiB");
        let _ = handle.set_option("volume", &format!("{}", volume.clamp(0.0, 130.0)));
        let _ = handle.set_option("mute", if muted { "yes" } else { "no" });
        if start_paused {
            let _ = handle.set_option("pause", "yes");
        }
        handle.initialize()?;
        unsafe {
            let lvl = std::ffi::CString::new("warn").unwrap();
            (handle.api.request_log_messages)(handle.ptr, lvl.as_ptr());
        }

        let render = Arc::new(RenderShared { req: Mutex::new(RenderReq::default()), cv: Condvar::new(), gpu: AtomicBool::new(false) });
        let output = match gpu.map(|up| gpu_output(&handle, &render, up)) {
            Some(Ok(o)) => o,
            other => {
                if let Some(Err(e)) = other {
                    log::warn!("video on the graphics card: {e}");
                }
                memory_output(&handle, &render)?
            }
        };

        let handle = Arc::new(handle);
        let state = Arc::new(Mutex::new(PlayerState { volume, muted, speed: 1.0, paused: start_paused, ..Default::default() }));

        for (id, name, fmt) in [
            (OBS_TIME, "time-pos", mpv::FORMAT_DOUBLE),
            (OBS_DURATION, "duration", mpv::FORMAT_DOUBLE),
            (OBS_PAUSE, "pause", mpv::FORMAT_FLAG),
            (OBS_EOF, "eof-reached", mpv::FORMAT_FLAG),
            (OBS_VOLUME, "volume", mpv::FORMAT_DOUBLE),
            (OBS_MUTE, "mute", mpv::FORMAT_FLAG),
            (OBS_SPEED, "speed", mpv::FORMAT_DOUBLE),
            (OBS_DW, "dwidth", mpv::FORMAT_INT64),
            (OBS_DH, "dheight", mpv::FORMAT_INT64),
            (OBS_TITLE, "media-title", mpv::FORMAT_STRING),
            (OBS_METADATA, "metadata", mpv::FORMAT_NONE),
            (OBS_VID, "vid", mpv::FORMAT_STRING),
            (OBS_SEEKING, "seeking", mpv::FORMAT_FLAG),
            (OBS_FPS, "container-fps", mpv::FORMAT_DOUBLE),
            (OBS_ALBUMART, "current-tracks/video/albumart", mpv::FORMAT_FLAG),
            (OBS_ROTATE, "current-tracks/video/demux-rotation", mpv::FORMAT_INT64),
            (OBS_HWDEC, "hwdec-current", mpv::FORMAT_STRING),
            (OBS_TRACKS, "track-list", mpv::FORMAT_NONE),
            (OBS_CHAPTERS, "chapter-list", mpv::FORMAT_NONE),
            (OBS_SUB_DELAY, "sub-delay", mpv::FORMAT_DOUBLE),
        ] {
            handle.observe(id, name, fmt);
        }

        // render thread
        let render_thread = {
            let render = render.clone();
            let handle = handle.clone();
            let state = state.clone();
            let waker = waker.clone();
            std::thread::Builder::new()
                .name("mpv-render".into())
                .spawn(move || render_loop(handle, output, render, state, waker))
                .map_err(|e| e.to_string())?
        };

        // event thread
        let quit_events = Arc::new(AtomicBool::new(false));
        let event_thread = {
            let handle = handle.clone();
            let state = state.clone();
            let waker = waker.clone();
            let quit = quit_events.clone();
            let render = render.clone();
            let remember = resume.then(|| path.to_path_buf());
            std::thread::Builder::new()
                .name("mpv-events".into())
                .spawn(move || event_loop(handle, state, render, waker, quit, remember))
                .map_err(|e| e.to_string())?
        };

        let resumed_at = if resume { super::resume::position(path) } else { None };
        if let Some(t) = resumed_at {
            let _ = handle.set_str("start", &format!("{t:.3}"));
        }
        let p = path.to_string_lossy().into_owned();
        handle.command(&["loadfile", &p, "replace"])?;

        Ok(Player {
            handle,
            state,
            render,
            render_thread: Some(render_thread),
            event_thread: Some(event_thread),
            quit_events,
            path: path.to_path_buf(),
            resume,
            resumed_at,
            last_serial: 0,
        })
    }

    pub fn snapshot(&self) -> PlayerState {
        self.state.lock().unwrap().clone()
    }

    /// Note where playback is, to go on from there next time.
    pub fn remember(&self) {
        let st = self.snapshot();
        // closed before it got to the place it goes on from
        let started = st.time > 0.0 || self.resumed_at.is_none();
        if self.resume && st.loaded && st.duration > 0.0 && started {
            let at = if st.ended || st.eof { st.duration } else { st.time };
            super::resume::remember(&self.path, at, st.duration);
        }
    }

    /// Frames are drawn on the graphics card, so scaling costs next to nothing.
    pub fn on_gpu(&self) -> bool {
        self.render.gpu.load(Ordering::Relaxed)
    }

    /// Size (physical px) at which frames should be rendered. 0 means native size.
    pub fn set_target_size(&self, w: u32, h: u32) {
        let mut r = self.render.req.lock().unwrap();
        if r.target != (w, h) {
            r.target = (w, h);
            r.resized = true;
            self.render.cv.notify_one();
        }
    }

    /// Take the newest frame if one arrived since the last call.
    pub fn take_frame(&mut self) -> Option<VideoFrame> {
        let mut r = self.render.req.lock().unwrap();
        let f = r.frame.take()?;
        if f.serial == self.last_serial {
            return None;
        }
        self.last_serial = f.serial;
        Some(f)
    }

    pub fn toggle_pause(&self) {
        let st = self.snapshot();
        if st.eof || st.ended {
            let _ = self.handle.command(&["seek", "0", "absolute+exact"]);
            self.handle.set_flag("pause", false);
            return;
        }
        let _ = self.handle.command(&["cycle", "pause"]);
    }

    pub fn set_pause(&self, p: bool) {
        self.handle.set_flag("pause", p);
    }

    pub fn seek_abs(&self, t: f64, exact: bool) {
        let s = format!("{:.3}", t.max(0.0));
        self.handle.command_async(&["seek", &s, if exact { "absolute+exact" } else { "absolute+keyframes" }]);
    }

    pub fn seek_rel(&self, dt: f64) {
        let s = format!("{dt:.3}");
        self.handle.command_async(&["seek", &s, "relative+exact"]);
    }

    pub fn frame_step(&self, forward: bool) {
        self.handle.command_async(&[if forward { "frame-step" } else { "frame-back-step" }]);
    }

    pub fn set_volume(&self, v: f64) {
        self.handle.set_f64("volume", v.clamp(0.0, 130.0));
    }

    pub fn set_mute(&self, m: bool) {
        self.handle.set_flag("mute", m);
    }

    pub fn set_speed(&self, s: f64) {
        self.handle.set_f64("speed", s.clamp(0.1, 8.0));
    }

    pub fn set_gain_db(&self, db: f64) {
        if self.handle.set_str("volume-gain", &format!("{db:.2}")).is_err() {
            let af = if db.abs() < 0.01 { String::new() } else { format!("lavfi=[volume={db:.2}dB]") };
            let _ = self.handle.set_str("af", &af);
        }
        self.state.lock().unwrap().gain_db = db;
    }

    pub fn set_loop(&self, on: bool) {
        let _ = self.handle.set_str("loop-file", if on { "inf" } else { "no" });
        self.state.lock().unwrap().loop_file = on;
    }

    pub fn set_ab_loop(&self, ab: Option<(f64, f64)>) {
        match ab {
            Some((a, b)) => {
                let _ = self.handle.set_str("ab-loop-a", &format!("{a:.3}"));
                let _ = self.handle.set_str("ab-loop-b", &format!("{b:.3}"));
            }
            None => {
                let _ = self.handle.set_str("ab-loop-a", "no");
                let _ = self.handle.set_str("ab-loop-b", "no");
            }
        }
        self.state.lock().unwrap().ab_loop = ab;
    }

    pub fn screenshot(&self, path: &Path) -> Result<(), String> {
        let p = path.to_string_lossy().into_owned();
        self.handle.command(&["screenshot-to-file", &p, "video"])
    }

    /// Show subtitles from a file.
    pub fn add_subtitles(&self, file: &Path) -> Result<(), String> {
        let f = file.to_string_lossy().into_owned();
        {
            let mut st = self.state.lock().unwrap();
            if !st.loaded {
                st.waiting_subs.push(f);
                return Ok(());
            }
        }
        self.handle.command(&["sub-add", &f, "select"])
    }

    /// `None` turns subtitles off.
    pub fn select_track(&self, kind: TrackKind, id: Option<i64>) {
        let prop = if kind == TrackKind::Audio { "aid" } else { "sid" };
        let _ = self.handle.set_str(prop, &id.map_or("no".into(), |i| i.to_string()));
    }

    pub fn set_sub_delay(&self, s: f64) {
        self.handle.set_f64("sub-delay", s);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.remember();
        {
            let mut r = self.render.req.lock().unwrap();
            r.quit = true;
            self.render.cv.notify_one();
        }
        let rt = self.render_thread.take();
        let et = self.event_thread.take();
        let handle = self.handle.clone();
        let quit = self.quit_events.clone();
        let render = self.render.clone();
        // Tear down off the UI thread; mpv shutdown can take a moment.
        std::thread::spawn(move || {
            let _ = handle.command(&["stop"]);
            if let Some(t) = rt {
                let _ = t.join();
            }
            quit.store(true, Ordering::SeqCst);
            handle.wakeup();
            if let Some(t) = et {
                let _ = t.join();
            }
            drop(render);
            drop(handle);
            super::resume::save();
        });
    }
}

pub(super) fn create_context(handle: &Handle, render: Option<&Arc<RenderShared>>, api_type: &std::ffi::CStr, extra: Option<mpv::mpv_render_param>) -> Result<*mut c_void, String> {
    let end = || mpv::mpv_render_param { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() };
    let mut params = [
        mpv::mpv_render_param { kind: mpv::RENDER_PARAM_API_TYPE, data: api_type.as_ptr() as *mut c_void },
        extra.unwrap_or_else(end),
        end(),
    ];
    let mut ctx: *mut c_void = std::ptr::null_mut();
    let r = unsafe { (handle.api.render_context_create)(&mut ctx, handle.ptr, params.as_mut_ptr()) };
    if r < 0 {
        return Err(format!("mpv render context: {}", handle.err(r)));
    }
    if let Some(render) = render {
        unsafe { (handle.api.render_context_set_update_callback)(ctx, Some(on_render_update), Arc::as_ptr(render) as *mut c_void) };
    }
    Ok(ctx)
}

pub(super) fn free_context(handle: &Handle, ctx: *mut c_void) {
    unsafe {
        (handle.api.render_context_set_update_callback)(ctx, None, std::ptr::null_mut());
        (handle.api.render_context_free)(ctx);
    }
}

fn memory_output(handle: &Handle, render: &Arc<RenderShared>) -> Result<Output, String> {
    let _ = handle.set_str("hwdec", "auto-copy-safe");
    // turning is up to us here: mpv wouldn't, and older ones even crash
    let _ = handle.set_str("video-rotate", "no");
    let ctx = create_context(handle, Some(render), c"sw", None)?;
    render.gpu.store(false, Ordering::Relaxed);
    Ok(Output::Memory { ctx, buf: Vec::new(), turned: Vec::new(), block: 1 })
}

#[cfg(windows)]
fn gpu_output(handle: &Handle, render: &Arc<RenderShared>, up: &Uploader) -> Result<Output, String> {
    let gpu = crate::gfx::video::VideoGpu::new(up)?;
    let mut init = mpv::mpv_d3d11_init_params { device: gpu.device_ptr() };
    let param = mpv::mpv_render_param { kind: mpv::RENDER_PARAM_D3D11_INIT_PARAMS, data: &mut init as *mut _ as *mut c_void };
    // fails with an older libmpv
    let ctx = create_context(handle, Some(render), c"d3d11", Some(param))?;
    let _ = handle.set_str("hwdec", "auto-safe");
    // the texture already has the shape of the video
    let _ = handle.set_str("keepaspect", "no");
    render.gpu.store(true, Ordering::Relaxed);
    log::info!("video is drawn on the graphics card (Direct3D 11)");
    Ok(Output::Gpu { ctx, gpu })
}

#[cfg(not(windows))]
fn gpu_output(_: &Handle, _: &Arc<RenderShared>, _: &Uploader) -> Result<Output, String> {
    Err("only on Windows".into())
}

impl Output {
    pub(super) fn ctx(&self) -> *mut c_void {
        match self {
            Output::Memory { ctx, .. } => *ctx,
            #[cfg(windows)]
            Output::Gpu { ctx, .. } => *ctx,
        }
    }

    /// Draw the current frame, `w` x `h` as shown. `Ok(None)`: this one is
    /// dropped.
    pub(super) fn render(&mut self, handle: &Handle, w: u32, h: u32, rotate: i64) -> Result<Option<FramePixels>, String> {
        let api = handle.api;
        let end = mpv::mpv_render_param { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() };
        match self {
            Output::Memory { ctx, buf, turned, block } => {
                let (w, h) = if rotate % 180 == 90 { (h, w) } else { (w, h) };
                let mut stride = w as usize * 4;
                buf.resize(stride * h as usize, 0);
                let mut size: [c_int; 2] = [w as c_int, h as c_int];
                let mut params = [
                    mpv::mpv_render_param { kind: mpv::RENDER_PARAM_SW_SIZE, data: size.as_mut_ptr() as *mut c_void },
                    mpv::mpv_render_param { kind: mpv::RENDER_PARAM_SW_FORMAT, data: c"rgb0".as_ptr() as *mut c_void },
                    mpv::mpv_render_param { kind: mpv::RENDER_PARAM_SW_STRIDE, data: &mut stride as *mut usize as *mut c_void },
                    mpv::mpv_render_param { kind: mpv::RENDER_PARAM_SW_POINTER, data: buf.as_mut_ptr() as *mut c_void },
                    mpv::mpv_render_param { kind: mpv::RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: block as *mut c_int as *mut c_void },
                    end,
                ];
                let r = unsafe { (api.render_context_render)(*ctx, params.as_mut_ptr()) };
                if r < 0 {
                    return Err(handle.err(r));
                }
                if matches!(rotate, 90 | 180 | 270) {
                    turn_pixels(buf, w as usize, h as usize, rotate, turned);
                    return Ok(Some(FramePixels::Memory(std::mem::take(turned))));
                }
                Ok(Some(FramePixels::Memory(std::mem::take(buf))))
            }
            #[cfg(windows)]
            Output::Gpu { ctx, gpu } => {
                let Some((ptr, tex)) = gpu.target(w, h)? else { return Ok(None) };
                let mut fbo = mpv::mpv_d3d11_fbo { tex: ptr };
                let mut params = [mpv::mpv_render_param { kind: mpv::RENDER_PARAM_D3D11_FBO, data: &mut fbo as *mut _ as *mut c_void }, end];
                let r = unsafe { (api.render_context_render)(*ctx, params.as_mut_ptr()) };
                if r < 0 {
                    return Err(handle.err(r));
                }
                gpu.finish()?;
                Ok(Some(FramePixels::Texture(tex)))
            }
        }
    }

    /// Use the memory of a frame nobody has looked at.
    fn recycle(&mut self, old: FramePixels) {
        if let (Output::Memory { buf, turned, .. }, FramePixels::Memory(data)) = (self, old) {
            *(if buf.capacity() == 0 { buf } else { turned }) = data;
        }
    }
}

fn render_loop(handle: Arc<Handle>, mut out: Output, shared: Arc<RenderShared>, state: Arc<Mutex<PlayerState>>, waker: Waker) {
    let api = handle.api;
    let mut failed = 0;
    // for tests: the graphics card gives up after a while
    let mut give_up = std::env::var("LUMEO_TEST_VIDEO").is_ok_and(|v| v == "fail").then_some(10);
    loop {
        let (target, resized) = {
            let mut r = shared.req.lock().unwrap();
            while !r.update_pending && !r.resized && !r.quit {
                r = shared.cv.wait(r).unwrap();
            }
            if r.quit {
                break;
            }
            let resized = r.resized;
            r.update_pending = false;
            r.resized = false;
            (r.target, resized)
        };
        let flags = unsafe { (api.render_context_update)(out.ctx()) };
        if flags & mpv::RENDER_UPDATE_FRAME == 0 && !resized {
            continue;
        }
        // asking mpv while a frame waits to be drawn blocks both for 200 ms
        let (dw, dh, rotate) = {
            let st = state.lock().unwrap();
            (st.video_w, st.video_h, st.rotate.rem_euclid(360))
        };
        if dw == 0 || dh == 0 {
            // mpv tells the size once the first frame is drawn; it is drawn
            // again then
            if out.render(&handle, 16, 16, 0).is_ok() {
                unsafe { (api.render_context_report_swap)(out.ctx()) };
            }
            continue;
        }
        let gpu = shared.gpu.load(Ordering::Relaxed);
        let (mut w, mut h) = target;
        if w == 0 || h == 0 || !gpu && (w >= dw || h >= dh) {
            w = dw;
            h = dh;
        } else {
            // keep aspect of the video exactly
            let s = (w as f64 / dw as f64).min(h as f64 / dh as f64);
            w = ((dw as f64 * s).round() as u32).max(2);
            h = ((dh as f64 * s).round() as u32).max(2);
        }
        let mut result = out.render(&handle, w, h, rotate);
        if gpu && give_up.as_mut().is_some_and(|n| { *n -= 1; *n < 0 }) {
            result = Err("test".into());
        }
        let px = match result {
            Ok(Some(px)) => {
                failed = 0;
                px
            }
            Ok(None) => continue,
            Err(e) => {
                failed += 1;
                if failed <= 3 {
                    log::warn!("mpv render: {e}");
                }
                if gpu && failed >= 3 {
                    // the driver crashed or was updated: go on without it
                    log::warn!("video goes on without the graphics card");
                    let vid = handle.get_str("vid").unwrap_or_else(|| "auto".into());
                    let _ = handle.set_str("vid", "no");
                    free_context(&handle, out.ctx());
                    match memory_output(&handle, &shared) {
                        Ok(o) => out = o,
                        Err(e) => {
                            log::error!("video: {e}");
                            return;
                        }
                    }
                    let _ = handle.set_str("vid", &vid);
                    failed = 0;
                }
                continue;
            }
        };
        {
            let mut req = shared.req.lock().unwrap();
            req.serial += 1;
            let serial = req.serial;
            if let Some(old) = req.frame.replace(VideoFrame { w, h, px, serial }) {
                out.recycle(old.px);
            }
        }
        unsafe { (api.render_context_report_swap)(out.ctx()) };
        waker();
    }
    free_context(&handle, out.ctx());
}

fn event_loop(handle: Arc<Handle>, state: Arc<Mutex<PlayerState>>, render: Arc<RenderShared>, waker: Waker, quit: Arc<AtomicBool>, remember: Option<PathBuf>) {
    let api = handle.api;
    let mut noted = 0.0f64;
    let mut drawn = (0, 0, 0);
    loop {
        if quit.load(Ordering::SeqCst) {
            break;
        }
        let ev = unsafe { &*(api.wait_event)(handle.ptr, 0.5) };
        let mut changed = true;
        match ev.event_id {
            mpv::EVENT_NONE => changed = false,
            mpv::EVENT_SHUTDOWN => break,
            mpv::EVENT_LOG_MESSAGE => {
                let m = unsafe { &*(ev.data as *const mpv::mpv_event_log_message) };
                let text = unsafe { mpv::cstr_to_string(m.text) };
                let prefix = unsafe { mpv::cstr_to_string(m.prefix) };
                log::warn!("mpv[{prefix}] {}", text.trim_end());
                changed = false;
            }
            mpv::EVENT_PLAYBACK_RESTART => {
                // `start` has done its job; a loop goes back to the beginning
                let _ = handle.set_str("start", "none");
            }
            mpv::EVENT_FILE_LOADED => {
                let mut info = Vec::new();
                let q = |k: &str| handle.get_str(k).filter(|s| !s.is_empty());
                if let Some(v) = q("file-format") {
                    info.push(("container".to_string(), v));
                }
                if let Some(v) = q("video-codec") {
                    info.push(("video".to_string(), v));
                }
                if let (Some(w), Some(h)) = (handle.get_i64("width"), handle.get_i64("height")) {
                    info.push(("resolution".to_string(), format!("{w} × {h}")));
                }
                if let Some(v) = q("audio-codec") {
                    info.push(("audio".to_string(), v));
                }
                if let Some(v) = q("audio-params/samplerate") {
                    let ch = q("audio-params/channel-count").unwrap_or_default();
                    info.push(("samplerate".to_string(), format!("{v} Hz, {ch} ch")));
                }
                if let Some(v) = handle.get_i64("video-bitrate").or_else(|| handle.get_i64("audio-bitrate")) {
                    info.push(("bitrate".to_string(), format!("{} kbps", v / 1000)));
                }
                let mut st = state.lock().unwrap();
                st.loaded = true;
                st.error = None;
                st.ended = false;
                st.info = info;
                let subs = std::mem::take(&mut st.waiting_subs);
                drop(st);
                for f in subs {
                    if let Err(e) = handle.command(&["sub-add", &f, "select"]) {
                        log::warn!("subtitles {f}: {e}");
                    }
                }
            }
            mpv::EVENT_END_FILE => {
                let ef = unsafe { &*(ev.data as *const mpv::mpv_event_end_file) };
                let mut st = state.lock().unwrap();
                if ef.reason == mpv::END_FILE_REASON_ERROR {
                    st.error = Some(handle.err(ef.error));
                } else if ef.reason == mpv::END_FILE_REASON_EOF {
                    st.ended = true;
                }
            }
            mpv::EVENT_PROPERTY_CHANGE => {
                let p = unsafe { &*(ev.data as *const mpv::mpv_event_property) };
                let mut st = state.lock().unwrap();
                let f64v = || if p.format == mpv::FORMAT_DOUBLE && !p.data.is_null() { Some(unsafe { *(p.data as *const f64) }) } else { None };
                let flag = || if p.format == mpv::FORMAT_FLAG && !p.data.is_null() { Some(unsafe { *(p.data as *const c_int) } != 0) } else { None };
                let i64v = || if p.format == mpv::FORMAT_INT64 && !p.data.is_null() { Some(unsafe { *(p.data as *const i64) }) } else { None };
                let strv = || {
                    if p.format == mpv::FORMAT_STRING && !p.data.is_null() {
                        Some(unsafe { mpv::cstr_to_string(*(p.data as *const *const std::ffi::c_char)) })
                    } else {
                        None
                    }
                };
                match ev.reply_userdata {
                    OBS_TIME => {
                        if let Some(v) = f64v() {
                            st.time = v;
                            let duration = st.duration;
                            if let Some(p) = remember.as_ref().filter(|_| (v - noted).abs() >= 5.0 && duration > 0.0) {
                                drop(st);
                                noted = v;
                                super::resume::remember(p, v, duration);
                                super::resume::save_sometimes();
                            }
                        }
                    }
                    OBS_DURATION => st.duration = f64v().unwrap_or(0.0),
                    OBS_PAUSE => st.paused = flag().unwrap_or(false),
                    OBS_EOF => {
                        st.eof = flag().unwrap_or(false);
                        if st.eof {
                            st.ended = true;
                        } else {
                            st.ended = false;
                        }
                    }
                    OBS_VOLUME => st.volume = f64v().unwrap_or(st.volume),
                    OBS_MUTE => st.muted = flag().unwrap_or(false),
                    OBS_SPEED => st.speed = f64v().unwrap_or(1.0),
                    OBS_DW => {
                        st.stored.0 = i64v().unwrap_or(0) as u32;
                        st.turn();
                    }
                    OBS_DH => {
                        st.stored.1 = i64v().unwrap_or(0) as u32;
                        st.turn();
                    }
                    OBS_ROTATE => {
                        st.rotate = i64v().unwrap_or(0);
                        st.turn();
                    }
                    OBS_TITLE => st.title = strv().unwrap_or_default(),
                    OBS_VID => {
                        let v = strv().unwrap_or_default();
                        st.has_video = !v.is_empty() && v != "no";
                    }
                    OBS_SEEKING => st.seeking = flag().unwrap_or(false),
                    OBS_FPS => st.fps = f64v().unwrap_or(0.0),
                    OBS_HWDEC => st.hwdec = strv().unwrap_or_default(),
                    OBS_SUB_DELAY => st.sub_delay = f64v().unwrap_or(0.0),
                    OBS_TRACKS => {
                        drop(st);
                        let list = Arc::new(tracks::read_tracks(&handle));
                        state.lock().unwrap().tracks = list;
                    }
                    OBS_CHAPTERS => {
                        drop(st);
                        let list = Arc::new(tracks::read_chapters(&handle));
                        state.lock().unwrap().chapters = list;
                    }
                    OBS_ALBUMART => st.album_art = flag().unwrap_or(false),
                    OBS_METADATA => {
                        drop(st);
                        let get = |k: &str| {
                            handle
                                .get_str(&format!("metadata/by-key/{k}"))
                                .or_else(|| handle.get_str(&format!("metadata/by-key/{}", k.to_uppercase())))
                                .unwrap_or_default()
                        };
                        let (artist, album) = (get("artist"), get("album"));
                        let mut st = state.lock().unwrap();
                        st.artist = artist;
                        st.album = album;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        // the frame on screen may have been drawn before this was known
        let shape = {
            let st = state.lock().unwrap();
            (st.video_w, st.video_h, st.rotate)
        };
        if shape != drawn {
            drawn = shape;
            render.req.lock().unwrap().resized = true;
            render.cv.notify_one();
        }
        if changed {
            waker();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_pictures() {
        // 1 2 3
        // 4 5 6
        let src: Vec<u8> = (1..=6u8).flat_map(|v| [v; 4]).collect();
        let turn = |d| {
            let mut out = Vec::new();
            turn_pixels(&src, 3, 2, d, &mut out);
            out.chunks(4).map(|p| p[0]).collect::<Vec<_>>()
        };
        assert_eq!(turn(90), [4, 1, 5, 2, 6, 3]);
        assert_eq!(turn(180), [6, 5, 4, 3, 2, 1]);
        assert_eq!(turn(270), [3, 6, 2, 5, 1, 4]);
    }
}
