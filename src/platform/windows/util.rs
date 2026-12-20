//! Shared Win32 helpers: UTF-16 conversion, icon loading, shell launch, DWM styling.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::{
    SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, LoadIconW,
    LoadImageW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW, SM_CXICON, SM_CXSMICON,
    SW_SHOWNORMAL,
};
use windows::core::{PCSTR, PCWSTR};

pub fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn wide_slice_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub fn current_module() -> HMODULE {
    unsafe { GetModuleHandleW(None).unwrap_or_default() }
}

const fn make_int_resource(id: u16) -> PCWSTR {
    PCWSTR(std::ptr::without_provenance(id as usize))
}

/// Loads the embedded PicoPin icon (resource ID 1) at the exact system DPI metric size
/// (`SM_CXSMICON` for tray/titlebar small icon, `SM_CXICON` for large app icon).
pub fn load_app_icon(small: bool) -> HICON {
    let hinst = current_module();
    let size = unsafe {
        let metric = if small { SM_CXSMICON } else { SM_CXICON };
        GetSystemMetrics(metric).max(if small { 16 } else { 32 })
    };
    let res = unsafe {
        LoadImageW(
            hinst,
            make_int_resource(1),
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        )
    };
    if let Ok(handle) = res
        && !handle.is_invalid()
    {
        return HICON(handle.0);
    }
    let fallback = unsafe {
        LoadImageW(
            hinst,
            make_int_resource(1),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
    };
    if let Ok(handle) = fallback
        && !handle.is_invalid()
    {
        return HICON(handle.0);
    }
    unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() }
}

/// Opens a file (e.g., `picopin.toml`) with the system's default associated application.
pub fn open_path_in_shell(path: &Path) {
    let verb = to_wide_null("open");
    let target = to_wide_null(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn show_info_box(owner: HWND, title: &str, body: &str) {
    let title_w = to_wide_null(title);
    let body_w = to_wide_null(body);
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR(body_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub fn show_error_box(owner: HWND, title: &str, body: &str) {
    let title_w = to_wide_null(title);
    let body_w = to_wide_null(body);
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR(body_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Detects whether the current host OS is Windows 11 (`dwBuildNumber >= 22000`) via `ntdll!RtlGetVersion`
/// (immune to application manifest version shims).
pub fn is_windows_11() -> bool {
    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }
    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

    static IS_WIN11: OnceLock<bool> = OnceLock::new();
    *IS_WIN11.get_or_init(|| {
        let dll = to_wide_null("ntdll.dll");
        unsafe {
            let Ok(module) = LoadLibraryW(PCWSTR(dll.as_ptr())) else {
                return false;
            };
            let Some(proc) = GetProcAddress(module, PCSTR(c"RtlGetVersion".as_ptr().cast())) else {
                return false;
            };
            let func: RtlGetVersionFn = std::mem::transmute(proc);
            let mut info = RtlOsVersionInfoW {
                dw_os_version_info_size: std::mem::size_of::<RtlOsVersionInfoW>() as u32,
                dw_major_version: 0,
                dw_minor_version: 0,
                dw_build_number: 0,
                dw_platform_id: 0,
                sz_csd_version: [0; 128],
            };
            if func(&mut info) == 0 {
                info.dw_major_version > 10
                    || (info.dw_major_version == 10 && info.dw_build_number >= 22000)
            } else {
                false
            }
        }
    })
}

/// Returns the OS-native screenshot corner radius in physical pixels (`8epx` rounded on Windows 11,
/// `0.0` sharp right-angle on Windows 10).
pub fn screenshot_corner_radius(dpi: u32) -> f32 {
    if is_windows_11() {
        (8.0 * (dpi.max(96) as f32) / 96.0).round()
    } else {
        0.0
    }
}

/// Broadcasts a shell notification so Windows Explorer refreshes any cached `.exe` icon for PicoPin.
pub fn notify_shell_icon_refresh() {
    unsafe {
        if let Ok(exe) = std::env::current_exe() {
            let wide = to_wide_null(&exe.to_string_lossy());
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                Some(wide.as_ptr().cast()),
                None,
            );
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

/// Enables Windows 11 rounded corners and configures immersive light/dark titlebar (best-effort).
pub fn style_modern_window(hwnd: HWND, dark_titlebar: bool, rounded: bool) {
    unsafe {
        let enabled: i32 = if dark_titlebar { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&enabled as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        if rounded {
            let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }
    }
}
