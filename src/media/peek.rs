//! Small frames for the timeline: what the video shows at the time under the
//! mouse. A second mpv decodes them, so playback isn't disturbed; it goes away
//! when the timeline is left alone for a while.

use super::loader::Waker;
use super::mpv::{self, Handle};
use super::player::{FramePixels, Output, create_context, free_context};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long the second mpv is kept without being asked for anything.
const IDLE: Duration = Duration::from_secs(15);
/// A keyframe comes first; the exact frame when the mouse rests this long.
const REST: Duration = Duration::from_millis(120);

pub struct PeekFrame {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

#[derive(Default)]
struct Req {
    want: Option<f64>,
    asked: Option<f64>,
    max: (u32, u32),
    out: Option<PeekFrame>,
    running: bool,
    quit: bool,
    failed: bool,
}

struct Shared {
    req: Mutex<Req>,
    cv: Condvar,
}

pub struct Peek {
    shared: Arc<Shared>,
    path: PathBuf,
    waker: Waker,
}

impl Peek {
    pub fn new(path: &Path, waker: Waker) -> Peek {
        Peek { shared: Arc::new(Shared { req: Mutex::default(), cv: Condvar::new() }), path: path.to_path_buf(), waker }
    }

    /// Ask for the frame at `t` seconds that fits into `max` pixels. Frames
    /// asked for before are dropped if they are not under way yet.
    pub fn ask(&self, t: f64, max: (u32, u32)) {
        let mut r = self.shared.req.lock().unwrap();
        if r.failed || r.asked == Some(t) && r.max == max {
            return;
        }
        r.asked = Some(t);
        r.want = Some(t);
        r.max = max;
        self.shared.cv.notify_one();
        if !r.running {
            r.running = true;
            let (shared, path, waker) = (self.shared.clone(), self.path.clone(), self.waker.clone());
            let spawned = std::thread::Builder::new().name("mpv-peek".into()).spawn(move || {
                if let Err(e) = run(&shared, &path, &waker) {
                    log::warn!("timeline frames of {}: {e}", path.display());
                    let mut r = shared.req.lock().unwrap();
                    r.failed = true;
                    r.running = false;
                }
            });
            r.failed = spawned.is_err();
        }
    }

    pub fn take(&self) -> Option<PeekFrame> {
        self.shared.req.lock().unwrap().out.take()
    }

    /// The mouse has left: what is under way is of no use any more.
    pub fn rest(&self) {
        let mut r = self.shared.req.lock().unwrap();
        r.want = None;
        r.asked = None;
        r.out = None;
    }
}

impl Drop for Peek {
    fn drop(&mut self) {
        self.shared.req.lock().unwrap().quit = true;
        self.shared.cv.notify_one();
    }
}

struct Decoder {
    out: Output,
    // after `out`: its context is freed first
    handle: Handle,
    /// Before turning; told by mpv after the first frame is drawn. Asking for
    /// it while a frame waits to be drawn would block both for 200 ms.
    size: (u32, u32),
    rotate: i64,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        free_context(&self.handle, self.out.ctx());
    }
}

fn open(path: &Path) -> Result<Decoder, String> {
    let handle = Handle::create()?;
    for (k, v) in [
        ("vo", "libmpv"),
        ("pause", "yes"),
        ("keep-open", "yes"),
        ("idle", "yes"),
        ("aid", "no"),
        ("sid", "no"),
        ("sub-auto", "no"),
        ("audio-file-auto", "no"),
        ("hwdec", "no"),
        ("input-default-bindings", "no"),
        ("osc", "no"),
        ("osd-level", "0"),
        ("terminal", "no"),
        ("config", "no"),
        ("load-scripts", "no"),
        ("ytdl", "no"),
        ("sws-scaler", "bilinear"),
        ("sws-fast", "yes"),
        ("vd-lavc-fast", "yes"),
        ("vd-lavc-skiploopfilter", "all"),
        ("vd-lavc-threads", "4"),
        ("cache", "no"),
        ("demuxer-max-bytes", "16MiB"),
        ("demuxer-max-back-bytes", "0"),
        ("demuxer-readahead-secs", "0"),
        // `Output` turns the picture itself
        ("video-rotate", "no"),
    ] {
        let _ = handle.set_option(k, v);
    }
    handle.initialize()?;
    let ctx = create_context(&handle, None, c"sw", None)?;
    let d = Decoder { out: Output::Memory { ctx, buf: Vec::new(), turned: Vec::new(), block: 0 }, handle, size: (0, 0), rotate: 0 };
    d.handle.observe(1, "dwidth", mpv::FORMAT_INT64);
    d.handle.observe(2, "dheight", mpv::FORMAT_INT64);
    d.handle.observe(3, "current-tracks/video/demux-rotation", mpv::FORMAT_INT64);
    d.handle.command(&["loadfile", &path.to_string_lossy(), "replace"])?;
    Ok(d)
}

impl Decoder {
    fn has_frame(&self) -> bool {
        let flags = unsafe { (self.handle.api.render_context_update)(self.out.ctx()) };
        flags & mpv::RENDER_UPDATE_FRAME != 0
    }

    /// Wait for the frame of a seek (or of opening the file). `Ok(None)`: none
    /// came, or `stop` said not to bother.
    fn frame(&mut self, max: (u32, u32), wait: Duration, stop: impl Fn() -> bool) -> Result<Option<PeekFrame>, String> {
        let end = Instant::now() + wait;
        let mut shown = None;
        // set when mpv says that the seek is done
        let mut done: Option<Instant> = None;
        loop {
            let ev = unsafe { &*(self.handle.api.wait_event)(self.handle.ptr, 0.005) };
            match ev.event_id {
                mpv::EVENT_PLAYBACK_RESTART => done = Some(Instant::now()),
                mpv::EVENT_PROPERTY_CHANGE => {
                    let p = unsafe { &*(ev.data as *const mpv::mpv_event_property) };
                    let v = if p.format == mpv::FORMAT_INT64 && !p.data.is_null() { unsafe { *(p.data as *const i64) } } else { 0 };
                    match ev.reply_userdata {
                        1 => self.size.0 = v.max(0) as u32,
                        2 => self.size.1 = v.max(0) as u32,
                        _ => self.rotate = v.rem_euclid(360),
                    }
                }
                mpv::EVENT_SHUTDOWN => return Err("mpv has quit".into()),
                mpv::EVENT_END_FILE => {
                    let ef = unsafe { &*(ev.data as *const mpv::mpv_event_end_file) };
                    if ef.reason == mpv::END_FILE_REASON_ERROR {
                        return Err(self.handle.err(ef.error));
                    }
                }
                _ => {}
            }
            // take every frame: mpv waits for that
            if self.has_frame() {
                shown = self.draw(max)?.or(shown);
                if done.is_some() {
                    return Ok(shown);
                }
            }
            // the frame can come a little before the event, or after it
            let late = done.is_some_and(|d| d.elapsed() > Duration::from_millis(if shown.is_some() { 10 } else { 250 }));
            if late || Instant::now() > end || stop() {
                return Ok(shown.filter(|_| done.is_some()));
            }
        }
    }

    fn draw(&mut self, max: (u32, u32)) -> Result<Option<PeekFrame>, String> {
        let (w, h) = if self.size.0 > 0 && self.size.1 > 0 { self.size } else { (16, 16) };
        let (w, h) = fit(if self.rotate % 180 == 90 { (h, w) } else { (w, h) }, max);
        let px = self.out.render(&self.handle, w, h, self.rotate)?;
        // without this mpv waits 200 ms for the frame to appear on a screen
        unsafe { (self.handle.api.render_context_report_swap)(self.out.ctx()) };
        match px {
            Some(FramePixels::Memory(px)) => Ok(Some(PeekFrame { w, h, px })),
            _ => Ok(None),
        }
    }
}

/// The largest size of the same shape that fits, without enlarging.
pub fn fit((w, h): (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let s = (max.0 as f64 / w.max(1) as f64).min(max.1 as f64 / h.max(1) as f64).min(1.0);
    let f = |v: u32| ((v as f64 * s).round() as u32).max(2);
    (f(w), f(h))
}

fn run(shared: &Shared, path: &Path, waker: &Waker) -> Result<(), String> {
    let mut d = open(path)?;
    let quit = || shared.req.lock().unwrap().quit;
    // opening shows the first frame
    if d.frame((16, 16), Duration::from_secs(10), quit)?.is_none() && !quit() {
        return Err("no picture".into());
    }
    let begun = Instant::now();
    while (d.size.0 == 0 || d.size.1 == 0) && begun.elapsed() < Duration::from_secs(1) {
        d.frame((16, 16), Duration::from_millis(5), quit)?;
    }
    loop {
        let (t, max) = {
            let r = shared.req.lock().unwrap();
            let (mut r, _) = shared.cv.wait_timeout_while(r, IDLE, |r| r.want.is_none() && !r.quit).unwrap();
            match r.want.take() {
                Some(t) if !r.quit => (t, r.max),
                _ => {
                    r.running = false;
                    return Ok(());
                }
            }
        };
        let at = format!("{t:.3}");
        for exact in [false, true] {
            if exact {
                let r = shared.req.lock().unwrap();
                let (r, _) = shared.cv.wait_timeout_while(r, REST, |r| r.want.is_none() && !r.quit).unwrap();
                if r.want.is_some() || r.quit || r.asked != Some(t) {
                    break;
                }
            }
            if d.handle.command(&["seek", &at, if exact { "absolute+exact" } else { "absolute+keyframes" }]).is_err() {
                break;
            }
            // a keyframe is always worth showing, the exact one only here
            let stop = || {
                let r = shared.req.lock().unwrap();
                r.quit || exact && r.want.is_some()
            };
            let start = Instant::now();
            let f = d.frame(max, Duration::from_secs(5), stop)?;
            log::debug!("timeline frame at {at}, exact {exact}: {} in {:?}", f.is_some(), start.elapsed());
            let mut r = shared.req.lock().unwrap();
            if let Some(f) = f.filter(|_| r.asked.is_some()) {
                r.out = Some(f);
                drop(r);
                waker();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits() {
        assert_eq!(fit((1920, 1080), (208, 156)), (208, 117));
        assert_eq!(fit((1080, 1920), (208, 156)), (88, 156));
        assert_eq!(fit((64, 48), (208, 156)), (64, 48));
    }

    /// Red for 4 s, green, blue. Needs libmpv, so it does nothing without it.
    #[test]
    fn shows_the_frame_asked_for() {
        if !mpv::available() {
            return;
        }
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media/chapters.mkv");
        let p = Peek::new(&file, Arc::new(|| {}));
        for (t, channel) in [(9.0, 2), (1.0, 0), (6.0, 1), (11.9, 2)] {
            p.ask(t, (160, 120));
            let end = Instant::now() + Duration::from_secs(10);
            let f = loop {
                if let Some(f) = p.take() {
                    break f;
                }
                assert!(Instant::now() < end, "no frame at {t}");
                std::thread::sleep(Duration::from_millis(5));
            };
            assert_eq!((f.w, f.h), (160, 90));
            let mid = &f.px[(45 * 160 + 80) * 4..][..3];
            let brightest = (0..3).max_by_key(|c| mid[*c]).unwrap();
            assert!(brightest == channel && mid[channel] > 150, "{t}: {mid:?}");
        }
    }
}
