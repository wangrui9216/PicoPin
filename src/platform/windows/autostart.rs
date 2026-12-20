//! Optional Windows user-level autostart via HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
//! Only modified when explicitly toggled by the user in Settings.

use super::util::to_wide_null;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "PicoPin";

pub fn is_autostart_enabled() -> bool {
    let subkey_w = to_wide_null(RUN_SUBKEY);
    let val_w = to_wide_null(VALUE_NAME);
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let exists = RegQueryValueExW(hkey, PCWSTR(val_w.as_ptr()), None, None, None, None).is_ok();
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let subkey_w = to_wide_null(RUN_SUBKEY);
    let val_w = to_wide_null(VALUE_NAME);
    let mut hkey = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("打开开机启动注册表失败: {e}"))?;

        let res = if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
            let cmd = format!("\"{}\"", exe.display());
            let cmd_w = to_wide_null(&cmd);
            let bytes = std::slice::from_raw_parts(cmd_w.as_ptr().cast::<u8>(), cmd_w.len() * 2);
            RegSetValueExW(hkey, PCWSTR(val_w.as_ptr()), 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("写入开机启动失败: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(val_w.as_ptr()));
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        res
    }
}
