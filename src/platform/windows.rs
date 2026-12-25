//! Windows-specific integration via COM / Win32.

use crate::media::decode::{Decoded, Frame, ImageInfo, Pixels};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn init_com_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// Background work (decoding, thumbnails, folder scans) must never take CPU
/// time from the UI thread or the rest of the desktop.
pub fn lower_thread_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

pub fn str_cmp_logical(a: &str, b: &str) -> std::cmp::Ordering {
    let (ha, hb) = (HSTRING::from(a), HSTRING::from(b));
    let r = unsafe { StrCmpLogicalW(&ha, &hb) };
    r.cmp(&0)
}

fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    s.trim_end_matches('\\').to_lowercase()
}

pub fn explorer_order(dir: &Path) -> Option<Vec<PathBuf>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let count = shell.Count().ok()?;
        let target = norm(dir);
        for i in 0..count {
            let v = VARIANT::from(i);
            let Ok(disp) = shell.Item(&v) else { continue };
            let Ok(sp) = disp.cast::<windows::Win32::System::Com::IServiceProvider>() else { continue };
            let Ok(browser) = sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else { continue };
            let Ok(view) = browser.QueryActiveShellView() else { continue };
            let Ok(fv) = view.cast::<IFolderView>() else { continue };
            let Ok(pf) = fv.GetFolder::<IPersistFolder2>() else { continue };
            let Ok(pidl) = pf.GetCurFolder() else { continue };
            let mut buf = [0u16; 260];
            let ok = SHGetPathFromIDListW(pidl as *const ITEMIDLIST, &mut buf);
            CoTaskMemFree(Some(pidl as *const _));
            if !ok.as_bool() {
                continue;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
            if norm(&path) != target {
                continue;
            }
            let Ok(items) = fv.Items::<IShellItemArray>(_SVGIO(SVGIO_ALLVIEW.0 | SVGIO_FLAG_VIEWORDER.0)) else { continue };
            let n = items.GetCount().ok()?;
            let mut out = Vec::with_capacity(n as usize);
            for j in 0..n {
                let Ok(item) = items.GetItemAt(j) else { continue };
                if let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    if let Ok(s) = name.to_string() {
                        out.push(PathBuf::from(s));
                    }
                    CoTaskMemFree(Some(name.0 as *const _));
                }
            }
            return Some(out);
        }
        None
    }
}

fn wic_orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    unsafe {
        let Ok(reader) = frame.GetMetadataQueryReader() else { return 1 };
        for q in ["System.Photo.Orientation", "/app1/ifd/{ushort=274}", "/ifd/{ushort=274}"] {
            let mut pv = PROPVARIANT::default();
            let name = HSTRING::from(q);
            if reader.GetMetadataByName(&name, &mut pv).is_ok() {
                let v = u16::try_from(&pv).ok().or_else(|| u32::try_from(&pv).ok().map(|v| v as u16));
                if let Some(v) = v {
                    return v;
                }
            }
        }
        1
    }
}

/// Colour space of a frame: WIC decodes the numbers but doesn't convert them.
/// iPhone photos (HEIC) are Display P3, for example.
fn wic_color(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> (Option<Vec<u8>>, Option<Arc<crate::color::Profile>>) {
    unsafe {
        let mut n = 0u32;
        if frame.GetColorContexts(&mut [], &mut n).is_err() || n == 0 {
            return (None, None);
        }
        let mut list: Vec<Option<IWICColorContext>> = (0..n.min(8)).map(|_| factory.CreateColorContext().ok()).collect();
        if list.iter().any(|c| c.is_none()) || frame.GetColorContexts(&mut list, &mut n).is_err() {
            return (None, None);
        }
        let mut adobe = false;
        for c in list.iter().take(n as usize).flatten() {
            match c.GetType() {
                Ok(t) if t == WICColorContextProfile => {
                    let mut len = 0u32;
                    let _ = c.GetProfileBytes(&mut [], &mut len);
                    let mut data = vec![0u8; len as usize];
                    if len > 0 && c.GetProfileBytes(&mut data, &mut len).is_ok() {
                        if let Some(p) = crate::color::Profile::from_icc(&data) {
                            return (Some(data), Some(p));
                        }
                    }
                }
                Ok(t) if t == WICColorContextExifColorSpace => adobe |= c.GetExifColorSpace() == Ok(2),
                _ => {}
            }
        }
        (None, adobe.then(crate::color::Profile::adobe_rgb))
    }
}

pub fn wic_decode(path: &Path) -> Result<Decoded, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let w = wide(path.as_os_str());
        let decoder = factory
            .CreateDecoderFromFilename(PCWSTR(w.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .map_err(|e| format!("WIC: {e}"))?;
        let frame = decoder.GetFrame(0).map_err(|e| e.to_string())?;
        let orientation = wic_orientation(&frame);
        let conv = factory.CreateFormatConverter().map_err(|e| e.to_string())?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .map_err(|e| e.to_string())?;
        let (mut width, mut height) = (0u32, 0u32);
        conv.GetSize(&mut width, &mut height).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; width as usize * height as usize * 4];
        conv.CopyPixels(std::ptr::null(), width * 4, &mut buf).map_err(|e| e.to_string())?;
        let fmt = decoder
            .GetContainerFormat()
            .map(|g| match g {
                g if g == GUID_ContainerFormatHeif => "HEIF",
                g if g == GUID_ContainerFormatWmp => "JPEG XR",
                g if g == GUID_ContainerFormatJpeg => "JPEG",
                g if g == GUID_ContainerFormatTiff => "TIFF",
                g if g == GUID_ContainerFormatPng => "PNG",
                g if g == GUID_ContainerFormatWebp => "WEBP",
                g if g == GUID_ContainerFormatDds => "DDS",
                g if g == GUID_ContainerFormatRaw => "RAW",
                _ => "WIC",
            })
            .unwrap_or("WIC");
        let ext = crate::media::ext_of(path);
        let format = if ext == "avif" { "AVIF".to_string() } else { fmt.to_string() };
        let (icc, color) = wic_color(&factory, &frame);
        let info = ImageInfo { format, bit_depth: "8 bit".into(), has_alpha: true, icc, color, ..Default::default() };
        let img = image::RgbaImage::from_raw(width, height, buf).ok_or("bad WIC buffer")?;
        let mut dynimg = image::DynamicImage::ImageRgba8(img);
        if let Some(o) = image::metadata::Orientation::from_exif(orientation as u8) {
            dynimg.apply_orientation(o);
        }
        let rgba = dynimg.into_rgba8();
        let (w2, h2) = rgba.dimensions();
        Ok(Decoded::new(w2, h2, vec![Frame { px: Pixels::U8(Arc::new(rgba.into_raw())), delay_ms: 0 }], info, false))
    }
}

pub fn shell_thumbnail(path: &Path, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let w = wide(path.as_os_str());
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let hbmp = factory
            .GetImage(SIZE { cx: size as i32, cy: size as i32 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)
            .ok()?;
        let res = hbitmap_to_rgba(hbmp);
        let _ = DeleteObject(hbmp.into());
        let (bw, bh, rgba) = res?;
        Some(crate::media::decode::downscale(bw, bh, &rgba, size))
    }
}

unsafe fn hbitmap_to_rgba(hbmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(hbmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight.unsigned_abs());
        if w == 0 || h == 0 {
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let hdc = GetDC(None);
        let lines = GetDIBits(hdc, hbmp, 0, h, Some(buf.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        if lines == 0 {
            return None;
        }
        let any_alpha = buf.chunks_exact(4).any(|p| p[3] != 0);
        for p in buf.chunks_exact_mut(4) {
            p.swap(0, 2);
            if !any_alpha {
                p[3] = 255;
            } else if p[3] > 0 && p[3] < 255 {
                let a = p[3] as f32 / 255.0;
                for c in &mut p[..3] {
                    *c = ((*c as f32 / a).min(255.0)) as u8;
                }
            }
        }
        Some((w, h, buf))
    }
}

pub fn show_properties(path: &Path) -> bool {
    unsafe {
        let w = wide(path.as_os_str());
        SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(w.as_ptr()), PCWSTR::null()).as_bool()
    }
}

pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
    unsafe {
        let mut list: Vec<u16> = Vec::new();
        for p in paths {
            list.extend(p.as_os_str().encode_wide());
            list.push(0);
        }
        list.push(0);
        let header = std::mem::size_of::<DROPFILES>();
        let total = header + list.len() * 2;
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock failed".into());
        }
        let df = ptr as *mut DROPFILES;
        (*df).pFiles = header as u32;
        (*df).fWide = BOOL(1);
        std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, ptr.add(header), list.len() * 2);
        let _ = GlobalUnlock(hmem);
        OpenClipboard(None).map_err(|e| e.to_string())?;
        let _ = EmptyClipboard();
        let r = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0)));
        let _ = CloseClipboard();
        r.map(|_| ()).map_err(|e| e.to_string())
    }
}

pub fn clipboard_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    unsafe {
        if OpenClipboard(None).is_err() {
            return out;
        }
        if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) {
            let hdrop = HDROP(h.0);
            let n = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
            }
        }
        let _ = CloseClipboard();
    }
    out
}

fn reg_set(root: HKEY, sub: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    unsafe {
        let mut key = HKEY::default();
        let subw = HSTRING::from(sub);
        let r = RegCreateKeyExW(root, &subw, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None);
        if r != ERROR_SUCCESS {
            return Err(format!("registry {sub}: {r:?}"));
        }
        let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
        let r = match name {
            Some(n) => RegSetValueExW(key, &HSTRING::from(n), None, REG_SZ, Some(bytes)),
            None => RegSetValueExW(key, PCWSTR::null(), None, REG_SZ, Some(bytes)),
        };
        let _ = RegCloseKey(key);
        if r != ERROR_SUCCESS { Err(format!("registry value {sub}: {r:?}")) } else { Ok(()) }
    }
}

fn reg_delete_tree(root: HKEY, sub: &str) {
    unsafe {
        let _ = RegDeleteTreeW(root, &HSTRING::from(sub));
    }
}

/// Per-user registration: ProgIDs, OpenWithProgids, "Open in new lumeo window"
/// verb and Default Apps capabilities.
pub fn register_associations(register: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_s = exe.to_string_lossy().to_string();
    let hk = HKEY_CURRENT_USER;
    let groups: [(&str, &str, &[&str]); 4] = [
        ("Lumeo.Image", "Image", crate::media::IMAGE_EXTS),
        ("Lumeo.Raw", "Camera RAW", crate::media::RAW_EXTS),
        ("Lumeo.Video", "Video", crate::media::VIDEO_EXTS),
        ("Lumeo.Audio", "Audio", crate::media::AUDIO_EXTS),
    ];
    if !register {
        for (progid, _, exts) in groups {
            reg_delete_tree(hk, &format!("Software\\Classes\\{progid}"));
            for e in exts {
                unsafe {
                    let k = HSTRING::from(format!("Software\\Classes\\.{e}\\OpenWithProgids"));
                    let mut key = HKEY::default();
                    if RegOpenKeyExW(hk, &k, None, KEY_WRITE, &mut key) == ERROR_SUCCESS {
                        let _ = RegDeleteValueW(key, &HSTRING::from(progid));
                        let _ = RegCloseKey(key);
                    }
                }
            }
        }
        reg_delete_tree(hk, "Software\\Lumeo\\Capabilities");
        unsafe {
            let k = HSTRING::from("Software\\RegisteredApplications");
            let mut key = HKEY::default();
            if RegOpenKeyExW(hk, &k, None, KEY_WRITE, &mut key) == ERROR_SUCCESS {
                let _ = RegDeleteValueW(key, &HSTRING::from("Lumeo"));
                let _ = RegCloseKey(key);
            }
        }
        reg_delete_tree(hk, "Software\\Classes\\Applications\\lumeo.exe");
        notify_assoc_changed();
        return Ok(());
    }
    let open_cmd = format!("\"{exe_s}\" \"%1\"");
    let new_win_cmd = format!("\"{exe_s}\" --new-window \"%1\"");
    reg_set(hk, "Software\\Lumeo\\Capabilities", Some("ApplicationName"), "Lumeo")?;
    reg_set(hk, "Software\\Lumeo\\Capabilities", Some("ApplicationDescription"), "Fast, minimal media viewer")?;
    reg_set(hk, "Software\\RegisteredApplications", Some("Lumeo"), "Software\\Lumeo\\Capabilities")?;
    for (progid, desc, exts) in groups {
        let base = format!("Software\\Classes\\{progid}");
        reg_set(hk, &base, None, &format!("Lumeo {desc}"))?;
        reg_set(hk, &format!("{base}\\DefaultIcon"), None, &format!("\"{exe_s}\",0"))?;
        reg_set(hk, &format!("{base}\\shell\\open\\command"), None, &open_cmd)?;
        reg_set(hk, &format!("{base}\\shell\\lumeo.newwindow"), None, "Open in new Lumeo window")?;
        reg_set(hk, &format!("{base}\\shell\\lumeo.newwindow\\command"), None, &new_win_cmd)?;
        for e in exts {
            reg_set(hk, &format!("Software\\Classes\\.{e}\\OpenWithProgids"), Some(progid), "")?;
            reg_set(hk, "Software\\Lumeo\\Capabilities\\FileAssociations", Some(&format!(".{e}")), progid)?;
        }
    }
    let app = "Software\\Classes\\Applications\\lumeo.exe";
    reg_set(hk, &format!("{app}\\shell\\open\\command"), None, &open_cmd)?;
    reg_set(hk, app, Some("FriendlyAppName"), "Lumeo")?;
    notify_assoc_changed();
    Ok(())
}

fn notify_assoc_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

pub fn allow_set_foreground() {
    unsafe {
        let _ = AllowSetForegroundWindow(u32::MAX);
    }
}

pub fn set_wallpaper(path: &Path) -> Result<(), String> {
    unsafe {
        let mut w = wide(path.as_os_str());
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(w.as_mut_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .map_err(|e| e.to_string())
    }
}

pub fn apps_use_dark_theme() -> Option<bool> {
    unsafe {
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            &HSTRING::from("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        );
        if r == ERROR_SUCCESS { Some(data == 0) } else { None }
    }
}

#[allow(dead_code)]
fn _unused(_: PWSTR) {}

pub fn memory_usage() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
        GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut _, c.cb).ok()?;
        Some(c.PrivateWorkingSetSize as u64)
    }
}

pub fn keep_awake(a: super::Awake) {
    use windows::Win32::System::Power::*;
    let flags = match a {
        super::Awake::Normal => ES_CONTINUOUS,
        super::Awake::System => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
        super::Awake::Display => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
    };
    if unsafe { SetThreadExecutionState(flags) }.0 == 0 {
        log::warn!("SetThreadExecutionState failed");
    }
}

pub fn is_removable(dir: &Path) -> bool {
    use std::path::{Component, Prefix};
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_CDROM: u32 = 5;
    let Some(Component::Prefix(p)) = dir.components().next() else { return false };
    let (Prefix::Disk(d) | Prefix::VerbatimDisk(d)) = p.kind() else { return false };
    let root = HSTRING::from(format!("{}:\\", d as char));
    let t = unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(&root) };
    t == DRIVE_REMOVABLE || t == DRIVE_CDROM
}

pub fn os_version() -> String {
    let mut buf = [0u16; 32];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            &HSTRING::from("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if r == ERROR_SUCCESS { format!("Windows build {}", String::from_utf16_lossy(&buf[..n])) } else { "Windows".into() }
}

// --------------------------------------------------------------- monitor colours

/// Windows converts sRGB windows to the display's colours itself: HDR or
/// automatic colour management is on.
fn system_converts_colors(device: &[u16]) -> Option<bool> {
    use windows::Win32::Devices::Display::*;
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) != ERROR_SUCCESS {
            return None;
        }
        for p in paths.iter().take(np as usize) {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src.header.size = std::mem::size_of_val(&src) as u32;
            src.header.adapterId = p.sourceInfo.adapterId;
            src.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let len = src.viewGdiDeviceName.iter().position(|&c| c == 0).unwrap_or(32);
            if src.viewGdiDeviceName[..len] != device[..device.len() - 1] {
                continue;
            }
            let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
            info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
            info.header.size = std::mem::size_of_val(&info) as u32;
            info.header.adapterId = p.targetInfo.adapterId;
            info.header.id = p.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut info.header) != 0 {
                return None;
            }
            // bit 1: advancedColorEnabled
            return Some(info.Anonymous.value & 2 != 0);
        }
        None
    }
}

pub fn monitor_icc(name: &str) -> Option<Vec<u8>> {
    use windows::Win32::UI::ColorSystem::GetICMProfileW;
    let device = wide(std::ffi::OsStr::new(name));
    if system_converts_colors(&device) == Some(true) {
        log::info!("monitor colours: converted by Windows (HDR or automatic colour management)");
        return None;
    }
    let path = unsafe {
        let hdc = CreateDCW(PCWSTR(device.as_ptr()), PCWSTR(device.as_ptr()), PCWSTR::null(), None);
        if hdc.is_invalid() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = GetICMProfileW(hdc, &mut len, Some(PWSTR(buf.as_mut_ptr()))).as_bool();
        let _ = DeleteDC(hdc);
        if !ok {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
        PathBuf::from(String::from_utf16_lossy(&buf[..n]))
    };
    log::info!("monitor colours: {}", path.display());
    std::fs::read(path).ok()
}

// --------------------------------------------------------------- crash reports

/// `module.dll+0x1234` for an address: enough to find the line in the .pdb.
fn describe_address(addr: *const std::ffi::c_void) -> String {
    use windows::Win32::System::LibraryLoader::*;
    unsafe {
        let mut h = HMODULE::default();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags, PCWSTR(addr as *const u16), &mut h).is_err() {
            return format!("{addr:p}");
        }
        let mut buf = [0u16; 260];
        let n = GetModuleFileNameW(Some(h), &mut buf) as usize;
        let name = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        let file = name.rsplit('\\').next().unwrap_or("?");
        format!("{file}+{:#x}", addr as usize - h.0 as usize)
    }
}

pub fn raw_stack() -> String {
    use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut(); 48];
    let n = unsafe { RtlCaptureStackBackTrace(1, &mut frames, None) } as usize;
    frames[..n].iter().map(|f| format!("    {}\n", describe_address(*f))).collect()
}

unsafe extern "system" fn on_crash(info: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    unsafe {
        let text = match info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
            Some(r) => format!("crash: exception {:#010x} at {}", r.ExceptionCode.0, describe_address(r.ExceptionAddress)),
            None => "crash".to_string(),
        };
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        crate::logging::append_raw(&format!("{text} in thread '{thread}'\n{}", raw_stack()));
    }
    0 // EXCEPTION_CONTINUE_SEARCH: let Windows report the crash as usual
}

pub fn install_crash_handler() {
    unsafe {
        windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(Some(on_crash));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wic_reads_the_colour_profile() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let icc = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let path = std::env::temp_dir().join(format!("lumeo-wic-{}.png", std::process::id()));
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 60, 40, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut parts = img_parts::DynImage::from_bytes(png.into()).unwrap().unwrap();
        img_parts::ImageICC::set_icc_profile(&mut parts, Some(icc.clone().into()));
        std::fs::write(&path, parts.encoder().bytes()).unwrap();
        let d = wic_decode(&path);
        let _ = std::fs::remove_file(&path);
        let d = d.unwrap();
        assert_eq!(&d.first()[..4], &[200, 60, 40, 255], "WIC must not convert the pixels");
        assert_eq!(d.info.icc.as_deref(), Some(&icc[..]));
        assert!(d.info.color.is_some());
    }

    #[test]
    fn describes_code_addresses() {
        let s = describe_address(describes_code_addresses as *const std::ffi::c_void);
        assert!(s.contains("+0x"), "{s}");
        assert!(raw_stack().contains("+0x"));
        assert!(os_version().starts_with("Windows build "));
        assert!(!is_removable(Path::new("C:\\Windows")));
    }
}

pub fn open_url(url: &str) {
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Fetch a file with the system's proxy settings and certificates.
pub fn http_fetch(url: &str, agent: &str, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    use windows::Win32::Networking::WinHttp::*;
    struct Handle(*mut core::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
    let open = |h: *mut core::ffi::c_void| if h.is_null() { Err(windows::core::Error::from_thread().to_string()) } else { Ok(Handle(h)) };
    let e = |e: windows::core::Error| e.to_string();

    let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(r), _) => (true, r),
        (_, Some(r)) => (false, r),
        _ => return Err("bad address".into()),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match host.split_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| "bad port")?),
        None => (host, if secure { 443 } else { 80 }),
    };
    unsafe {
        let session = open(WinHttpOpen(&HSTRING::from(agent), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 15_000).map_err(e)?;
        let conn = open(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let path = HSTRING::from(format!("/{path}"));
        let req = open(WinHttpOpenRequest(conn.0, windows::core::w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(e)?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(e)?;
        let (mut status, mut len) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(req.0, what, PCWSTR::null(), Some(&mut status as *mut u32 as *mut _), &mut len, std::ptr::null_mut()).map_err(e)?;
        if status != 200 {
            return Err(format!("the server answered {status}"));
        }
        let mut got = 0u64;
        let mut size = [0u16; 32];
        let mut len = std::mem::size_of_val(&size) as u32;
        let want = WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CONTENT_LENGTH, PCWSTR::null(), Some(size.as_mut_ptr() as *mut _), &mut len, std::ptr::null_mut())
            .ok()
            .and_then(|_| String::from_utf16_lossy(&size[..len as usize / 2]).trim_end_matches('\0').parse::<u64>().ok());
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n).map_err(e)?;
            if n == 0 {
                break;
            }
            got += n as u64;
            sink(&buf[..n as usize])?;
        }
        // a connection that broke off looks like the end
        if want.is_some_and(|w| w != got) {
            return Err("the connection was lost".into());
        }
        Ok(())
    }
}

pub fn wait_for_exit(pid: u32, at_most: std::time::Duration) {
    use windows::Win32::System::Threading::*;
    unsafe {
        // no such process: it has ended already
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, at_most.as_millis() as u32);
            let _ = CloseHandle(h);
        }
    }
}

/// Key of the uninstaller, see installer/lumeo.iss.
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6B0C6E5B-6E0A-4E0B-9C57-1F6E5D0B7A41}_is1";

pub fn set_installed_version(home: &Path, version: &str) {
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL), windows::core::w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
    };
    if r != ERROR_SUCCESS {
        return;
    }
    let at = String::from_utf16_lossy(&buf[..len as usize / 2]);
    let same = |a: &Path, b: &Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b);
    if same(Path::new(at.trim_end_matches('\0')), home) {
        let _ = reg_set(HKEY_CURRENT_USER, UNINSTALL, Some("DisplayVersion"), version);
        let _ = reg_set(HKEY_CURRENT_USER, UNINSTALL, Some("DisplayName"), &format!("Lumeo {version}"));
    }
}

/// Lets the installer see that the program is running (see installer/lumeo.iss).
pub fn announce_running() {
    unsafe {
        // kept until the process ends
        let _ = windows::Win32::System::Threading::CreateMutexW(None, false, windows::core::w!("LumeoRunning"));
    }
}
