//! Log file and crash reports. The release build has no console, so without a
//! file there would be no trace of what went wrong on someone else's machine.

use std::io::Write;
use std::path::PathBuf;

/// A full log is moved to `lumeo.old.log`, so the two never exceed twice this.
const MAX_LOG: u64 = 1 << 20;

pub fn log_path() -> PathBuf {
    crate::config::config_dir().join("lumeo.log")
}

fn open_log() -> Option<std::fs::File> {
    let p = log_path();
    std::fs::create_dir_all(p.parent()?).ok()?;
    std::fs::OpenOptions::new().create(true).append(true).open(p).ok()
}

/// Writes to stderr (for a console, or `2> file`) and to the log file.
struct Tee {
    file: Option<std::fs::File>,
    size: u64,
}

impl Tee {
    fn new() -> Tee {
        let file = open_log();
        let size = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        Tee { file, size }
    }
}

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        if self.size > MAX_LOG {
            self.file = None;
            let p = log_path();
            let _ = std::fs::rename(&p, p.with_file_name("lumeo.old.log"));
            *self = Tee::new();
        }
        if let Some(f) = &mut self.file {
            if f.write_all(buf).is_ok() {
                self.size += buf.len() as u64;
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn init() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,lumeo=info"))
        .target(env_logger::Target::Pipe(Box::new(Tee::new())))
        .init();
    log::info!("---- lumeo {} on {} (pid {})", env!("CARGO_PKG_VERSION"), crate::platform::os_version(), std::process::id());
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "?".into());
        let at = info.location().map(|l| l.to_string()).unwrap_or_default();
        log::error!("panic in thread '{}' at {at}: {msg}\n{}", thread.name().unwrap_or("?"), stack());
    }));
    crate::platform::install_crash_handler();
}

/// Call stack. Windows release builds carry no symbols, so addresses are
/// written as module+offset, to be looked up in the .pdb the build keeps.
fn stack() -> String {
    #[cfg(windows)]
    {
        crate::platform::raw_stack()
    }
    #[cfg(not(windows))]
    {
        std::backtrace::Backtrace::force_capture().to_string()
    }
}

/// Append a line without going through the logger: inside a crash handler its
/// lock may be held by the thread that crashed.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn append_raw(text: &str) {
    if let Some(mut f) = open_log() {
        let _ = f.write_all(text.as_bytes());
        let _ = f.sync_all();
    }
}

/// `LUMEO_TEST_CRASH=panic|native`: crash on purpose, to check that crashes
/// end up in the log (used by CI).
pub fn crash_test() {
    match std::env::var("LUMEO_TEST_CRASH").as_deref() {
        Ok("panic") => panic!("crash test"),
        // SAFETY: none, the access violation is the point
        Ok("native") => unsafe { std::ptr::null_mut::<u8>().wrapping_add(8).write_volatile(1) },
        _ => {}
    }
}
