//! Windows-specific integration via COM / Win32.

use crate::media::decode::{Decoded, Frame, ImageInfo};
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
        let info = ImageInfo { format, bit_depth: "8 bit".into(), has_alpha: true, ..Default::default() };
        let img = image::RgbaImage::from_raw(width, height, buf).ok_or("bad WIC buffer")?;
        let mut dynimg = image::DynamicImage::ImageRgba8(img);
        if let Some(o) = image::metadata::Orientation::from_exif(orientation as u8) {
            dynimg.apply_orientation(o);
        }
        let rgba = dynimg.into_rgba8();
        let (w2, h2) = rgba.dimensions();
        Ok(Decoded::new(w2, h2, vec![Frame { rgba: Arc::new(rgba.into_raw()), delay_ms: 0 }], info, false))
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
