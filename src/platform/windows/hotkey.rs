//! Global Win32 hotkey registration (`F1` capture, `F3` pin, etc.).

use crate::config::HotkeySpec;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

pub const HOTKEY_ID_CAPTURE: i32 = 1;
pub const HOTKEY_ID_PIN: i32 = 2;
pub const HOTKEY_ID_HISTORY: i32 = 3;
const HOTKEY_PROBE_ID: i32 = 0x7FFE;

fn build_modifiers(spec: HotkeySpec) -> HOT_KEY_MODIFIERS {
    let mut mods = MOD_NOREPEAT;
    if spec.ctrl {
        mods |= MOD_CONTROL;
    }
    if spec.alt {
        mods |= MOD_ALT;
    }
    if spec.shift {
        mods |= MOD_SHIFT;
    }
    if spec.win {
        mods |= MOD_WIN;
    }
    HOT_KEY_MODIFIERS(mods.0)
}

/// Probes Windows in real time to check whether `spec` is currently available for global hotkey
/// registration (immediately unregisters on success so no side effects remain).
pub fn probe_hotkey_available(spec: HotkeySpec) -> bool {
    let mods = build_modifiers(spec);
    unsafe {
        if RegisterHotKey(HWND::default(), HOTKEY_PROBE_ID, mods, spec.vk).is_ok() {
            let _ = UnregisterHotKey(HWND::default(), HOTKEY_PROBE_ID);
            true
        } else {
            false
        }
    }
}

pub struct HotkeyManager {
    hwnd: HWND,
    registered: Vec<(i32, HotkeySpec)>,
}

impl HotkeyManager {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered: Vec::new(),
        }
    }

    pub fn is_registered(&self, id: i32) -> bool {
        self.registered.iter().any(|&(rid, _)| rid == id)
    }

    pub fn register(&mut self, id: i32, spec: HotkeySpec) -> Result<(), String> {
        let mods = build_modifiers(spec);
        unsafe {
            RegisterHotKey(self.hwnd, id, mods, spec.vk)
                .map_err(|e| format!("RegisterHotKey(id={id}) failed: {e}"))?;
        }
        if let Some(entry) = self.registered.iter_mut().find(|(rid, _)| *rid == id) {
            entry.1 = spec;
        } else {
            self.registered.push((id, spec));
        }
        Ok(())
    }

    pub fn unregister_all(&mut self) {
        for (id, _) in self.registered.drain(..) {
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, id);
            }
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.unregister_all();
    }
}
