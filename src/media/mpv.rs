//! Minimal libmpv bindings, loaded at runtime so the viewer still works for
//! images when the mpv DLL is missing.

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::OnceLock;

pub type mpv_handle = c_void;
pub type mpv_render_context = c_void;

pub const FORMAT_NONE: c_int = 0;
pub const FORMAT_STRING: c_int = 1;
pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_DOUBLE: c_int = 5;

pub const EVENT_NONE: c_int = 0;
pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_LOG_MESSAGE: c_int = 2;
pub const EVENT_START_FILE: c_int = 6;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_VIDEO_RECONFIG: c_int = 17;
pub const EVENT_AUDIO_RECONFIG: c_int = 18;
pub const EVENT_SEEK: c_int = 20;
pub const EVENT_PLAYBACK_RESTART: c_int = 21;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

pub const END_FILE_REASON_EOF: c_int = 0;
pub const END_FILE_REASON_STOP: c_int = 2;
pub const END_FILE_REASON_QUIT: c_int = 3;
pub const END_FILE_REASON_ERROR: c_int = 4;

pub const RENDER_PARAM_INVALID: c_int = 0;
pub const RENDER_PARAM_API_TYPE: c_int = 1;
pub const RENDER_PARAM_SW_SIZE: c_int = 17;
pub const RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const RENDER_PARAM_SW_POINTER: c_int = 20;
pub const RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const RENDER_PARAM_D3D11_INIT_PARAMS: c_int = 21;
pub const RENDER_PARAM_D3D11_FBO: c_int = 22;
pub const RENDER_UPDATE_FRAME: u64 = 1;

#[repr(C)]
pub struct mpv_event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_event_property {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_event_end_file {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct mpv_event_log_message {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

/// `ID3D11Device*`
#[repr(C)]
pub struct mpv_d3d11_init_params {
    pub device: *mut c_void,
}

/// `ID3D11Texture2D*`
#[repr(C)]
pub struct mpv_d3d11_fbo {
    pub tex: *mut c_void,
}

#[repr(C)]
pub struct mpv_render_param {
    pub kind: c_int,
    pub data: *mut c_void,
}

pub type RenderUpdateFn = unsafe extern "C" fn(ctx: *mut c_void);

pub struct Api {
    _lib: libloading::Library,
    pub client_api_version: unsafe extern "C" fn() -> u64,
    pub create: unsafe extern "C" fn() -> *mut mpv_handle,
    pub initialize: unsafe extern "C" fn(*mut mpv_handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut mpv_handle),
    pub set_option_string: unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
    pub set_property_string: unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
    pub set_property: unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property: unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property_string: unsafe extern "C" fn(*mut mpv_handle, *const c_char) -> *mut c_char,
    pub command: unsafe extern "C" fn(*mut mpv_handle, *mut *const c_char) -> c_int,
    pub command_async: unsafe extern "C" fn(*mut mpv_handle, u64, *mut *const c_char) -> c_int,
    pub observe_property: unsafe extern "C" fn(*mut mpv_handle, u64, *const c_char, c_int) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut mpv_handle, f64) -> *mut mpv_event,
    pub wakeup: unsafe extern "C" fn(*mut mpv_handle),
    pub free: unsafe extern "C" fn(*mut c_void),
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub request_log_messages: unsafe extern "C" fn(*mut mpv_handle, *const c_char) -> c_int,
    pub render_context_create:
        unsafe extern "C" fn(*mut *mut mpv_render_context, *mut mpv_handle, *mut mpv_render_param) -> c_int,
    pub render_context_set_update_callback:
        unsafe extern "C" fn(*mut mpv_render_context, Option<RenderUpdateFn>, *mut c_void),
    pub render_context_update: unsafe extern "C" fn(*mut mpv_render_context) -> u64,
    pub render_context_render: unsafe extern "C" fn(*mut mpv_render_context, *mut mpv_render_param) -> c_int,
    pub render_context_report_swap: unsafe extern "C" fn(*mut mpv_render_context),
    pub render_context_free: unsafe extern "C" fn(*mut mpv_render_context),
}

unsafe impl Send for Api {}
unsafe impl Sync for Api {}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

fn candidates() -> Vec<std::path::PathBuf> {
    let mut names: Vec<&str> = Vec::new();
    if cfg!(windows) {
        names.extend(["libmpv-2.dll", "mpv-2.dll", "mpv-1.dll"]);
    } else if cfg!(target_os = "macos") {
        names.extend(["libmpv.2.dylib", "libmpv.dylib"]);
    } else {
        names.extend(["libmpv.so.2", "libmpv.so.1", "libmpv.so"]);
    }
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("LUMEO_MPV") {
        out.push(p.into());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        for n in &names {
            out.push(dir.join(n));
            out.push(dir.join("mpv").join(n));
        }
    }
    for n in &names {
        out.push(n.into());
    }
    out
}

pub fn api() -> Result<&'static Api, String> {
    API.get_or_init(load).as_ref().map_err(|e| e.clone())
}

pub fn available() -> bool {
    api().is_ok()
}

fn load() -> Result<Api, String> {
    let mut last_err = String::from("libmpv not found");
    for c in candidates() {
        let lib = match unsafe { libloading::Library::new(&c) } {
            Ok(l) => l,
            Err(e) => {
                last_err = format!("{}: {e}", c.display());
                continue;
            }
        };
        macro_rules! sym {
            ($name:literal) => {
                *unsafe { lib.get(concat!($name, "\0").as_bytes()) }.map_err(|e| format!("{}: {e}", $name))?
            };
        }
        let api = Api {
            client_api_version: sym!("mpv_client_api_version"),
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            set_option_string: sym!("mpv_set_option_string"),
            set_property_string: sym!("mpv_set_property_string"),
            set_property: sym!("mpv_set_property"),
            get_property: sym!("mpv_get_property"),
            get_property_string: sym!("mpv_get_property_string"),
            command: sym!("mpv_command"),
            command_async: sym!("mpv_command_async"),
            observe_property: sym!("mpv_observe_property"),
            wait_event: sym!("mpv_wait_event"),
            wakeup: sym!("mpv_wakeup"),
            free: sym!("mpv_free"),
            error_string: sym!("mpv_error_string"),
            request_log_messages: sym!("mpv_request_log_messages"),
            render_context_create: sym!("mpv_render_context_create"),
            render_context_set_update_callback: sym!("mpv_render_context_set_update_callback"),
            render_context_update: sym!("mpv_render_context_update"),
            render_context_render: sym!("mpv_render_context_render"),
            render_context_report_swap: sym!("mpv_render_context_report_swap"),
            render_context_free: sym!("mpv_render_context_free"),
            _lib: lib,
        };
        let v = unsafe { (api.client_api_version)() };
        if (v >> 16) < 2 {
            last_err = format!("libmpv API {}.{} is too old (need 2.x)", v >> 16, v & 0xffff);
            continue;
        }
        log::info!("loaded libmpv from {} (API {}.{})", c.display(), v >> 16, v & 0xffff);
        return Ok(api);
    }
    Err(last_err)
}

/// Thread-safe wrapper around an `mpv_handle` (libmpv's client API is thread-safe).
pub struct Handle {
    pub api: &'static Api,
    pub ptr: *mut mpv_handle,
}

unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

impl Handle {
    pub fn create() -> Result<Handle, String> {
        let api = api()?;
        let ptr = unsafe { (api.create)() };
        if ptr.is_null() {
            return Err("mpv_create failed".into());
        }
        Ok(Handle { api, ptr })
    }

    pub fn err(&self, code: c_int) -> String {
        unsafe { CStr::from_ptr((self.api.error_string)(code)) }.to_string_lossy().into_owned()
    }

    pub fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let (n, v) = (cstr(name), cstr(value));
        let r = unsafe { (self.api.set_option_string)(self.ptr, n.as_ptr(), v.as_ptr()) };
        if r < 0 { Err(format!("{name}={value}: {}", self.err(r))) } else { Ok(()) }
    }

    pub fn initialize(&self) -> Result<(), String> {
        let r = unsafe { (self.api.initialize)(self.ptr) };
        if r < 0 { Err(self.err(r)) } else { Ok(()) }
    }

    pub fn set_str(&self, name: &str, value: &str) -> Result<(), String> {
        let (n, v) = (cstr(name), cstr(value));
        let r = unsafe { (self.api.set_property_string)(self.ptr, n.as_ptr(), v.as_ptr()) };
        if r < 0 { Err(format!("{name}: {}", self.err(r))) } else { Ok(()) }
    }

    pub fn set_f64(&self, name: &str, mut v: f64) {
        let n = cstr(name);
        unsafe { (self.api.set_property)(self.ptr, n.as_ptr(), FORMAT_DOUBLE, &mut v as *mut f64 as *mut c_void) };
    }

    pub fn set_flag(&self, name: &str, v: bool) {
        let n = cstr(name);
        let mut f: c_int = v as c_int;
        unsafe { (self.api.set_property)(self.ptr, n.as_ptr(), FORMAT_FLAG, &mut f as *mut c_int as *mut c_void) };
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let n = cstr(name);
        let mut v: f64 = 0.0;
        let r = unsafe { (self.api.get_property)(self.ptr, n.as_ptr(), FORMAT_DOUBLE, &mut v as *mut f64 as *mut c_void) };
        (r >= 0).then_some(v)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let n = cstr(name);
        let mut v: i64 = 0;
        let r = unsafe { (self.api.get_property)(self.ptr, n.as_ptr(), FORMAT_INT64, &mut v as *mut i64 as *mut c_void) };
        (r >= 0).then_some(v)
    }

    pub fn get_str(&self, name: &str) -> Option<String> {
        let n = cstr(name);
        let p = unsafe { (self.api.get_property_string)(self.ptr, n.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { (self.api.free)(p as *mut c_void) };
        Some(s)
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let cs: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = cs.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let r = unsafe { (self.api.command)(self.ptr, ptrs.as_mut_ptr()) };
        if r < 0 { Err(format!("{}: {}", args.first().unwrap_or(&""), self.err(r))) } else { Ok(()) }
    }

    pub fn command_async(&self, args: &[&str]) {
        let cs: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = cs.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { (self.api.command_async)(self.ptr, 0, ptrs.as_mut_ptr()) };
    }

    pub fn observe(&self, id: u64, name: &str, format: c_int) {
        let n = cstr(name);
        unsafe { (self.api.observe_property)(self.ptr, id, n.as_ptr(), format) };
    }

    pub fn wakeup(&self) {
        unsafe { (self.api.wakeup)(self.ptr) };
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { (self.api.terminate_destroy)(self.ptr) };
    }
}

pub unsafe fn cstr_to_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
