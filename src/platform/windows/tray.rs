//! Native Win32 system tray icon and popup context menu.

use super::util::{load_app_icon, to_wide_null};
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    PostMessageW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_NULL,
};
use windows::core::PCWSTR;

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
const TRAY_UID: u32 = 1001;

pub const MENU_CAPTURE: usize = 2001;
pub const MENU_PIN_CLIPBOARD: usize = 2002;
pub const MENU_HISTORY: usize = 2007;
pub const MENU_CLOSE_ALL_PINS: usize = 2003;
pub const MENU_SETTINGS: usize = 2008;
pub const MENU_OPEN_CONFIG: usize = 2004;
pub const MENU_MEMORY_STATS: usize = 2005;
pub const MENU_EXIT: usize = 2006;

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

/// Registers the Windows system broadcast message sent whenever `explorer.exe` restarts the taskbar.
pub fn register_taskbar_created_msg() -> u32 {
    let name = to_wide_null("TaskbarCreated");
    unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
}

impl TrayIcon {
    pub fn create(hwnd: HWND, capture_key: &str, pin_key: &str) -> Result<Self, String> {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: load_app_icon(true),
            ..Default::default()
        };

        let tip = format!("PicoPin ({capture_key} 截屏 / {pin_key} 贴图)");
        copy_wide_into(&tip, &mut nid.szTip);

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if !ok.as_bool() {
            return Err("Shell_NotifyIconW(NIM_ADD) failed".to_string());
        }

        Ok(Self { hwnd, added: true })
    }

    /// Re-adds the tray icon after Windows `explorer.exe` restarts (`TaskbarCreated` broadcast).
    pub fn recreate(&mut self, capture_key: &str, pin_key: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: load_app_icon(true),
            ..Default::default()
        };
        let tip = format!("PicoPin ({capture_key} 截屏 / {pin_key} 贴图)");
        copy_wide_into(&tip, &mut nid.szTip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
    }

    pub fn update_tooltip(&self, capture_key: &str, pin_key: &str) {
        if !self.added {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        let tip = format!("PicoPin ({capture_key} 截屏 / {pin_key} 贴图)");
        copy_wide_into(&tip, &mut nid.szTip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_balloon(&self, title: &str, message: &str) {
        if !self.added {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy_wide_into(title, &mut nid.szInfoTitle);
        copy_wide_into(message, &mut nid.szInfo);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
}

/// Shows the native tray popup menu without holding any borrow on application state.
pub fn show_tray_context_menu(
    hwnd: HWND,
    capture_key: &str,
    pin_key: &str,
    history_key: &str,
    active_pins: usize,
) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };

        append_item(menu, MENU_CAPTURE, &format!("截屏 ({capture_key})"), true);
        append_item(
            menu,
            MENU_PIN_CLIPBOARD,
            &format!("剪贴板贴图 ({pin_key})"),
            true,
        );
        let hist_label = if history_key.trim().is_empty() {
            "历史截图回溯".to_string()
        } else {
            format!("历史截图回溯 ({history_key})")
        };
        append_item(menu, MENU_HISTORY, &hist_label, true);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        let close_label = format!("关闭全部贴图 ({active_pins})");
        append_item(menu, MENU_CLOSE_ALL_PINS, &close_label, active_pins > 0);
        append_item(menu, MENU_SETTINGS, "设置...", true);
        append_item(menu, MENU_OPEN_CONFIG, "打开配置文件 (picopin.toml)", true);
        append_item(menu, MENU_MEMORY_STATS, "查看实时内存占用", true);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(menu, MENU_EXIT, "退出 PicoPin", true);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
    }
}

unsafe fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: usize,
    label: &str,
    enabled: bool,
) {
    let w = to_wide_null(label);
    let flags = if enabled {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(w.as_ptr()));
    }
}

fn copy_wide_into(text: &str, dst: &mut [u16]) {
    dst.fill(0);
    let encoded = to_wide_null(text);
    let copy_len = encoded.len().min(dst.len().saturating_sub(1));
    dst[..copy_len].copy_from_slice(&encoded[..copy_len]);
}
