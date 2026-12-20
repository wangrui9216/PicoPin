//! Modern Windows 11 Light Fluent on-demand Settings dialog:
//! Per-Monitor DPI V2 live scaling (`WM_DPICHANGED`), anti-aliased elevated white cards,
//! press-to-record hotkey capture with live Windows availability badges (green ✓ / red ✗),
//! modern pill toggle switches (`draw_toggle_switch`), live-hover AA buttons, API key mask toggle,
//! AI image max-side tuning, and 1-click provider presets.

use crate::config::{AppConfig, HotkeySpec, config_path, is_modifier_vk, key_requires_modifier};
use crate::geometry::Rect;
use crate::platform::windows::autostart::{is_autostart_enabled, set_autostart_enabled};
use crate::platform::windows::hotkey::probe_hotkey_available;
use crate::platform::windows::util::{
    current_module, load_app_icon, open_path_in_shell, show_error_box, style_modern_window,
    to_wide_null, wide_slice_to_string,
};
use crate::ui::theme::{
    ACCENT_CYAN, BG_CARD, BG_INPUT, BG_WINDOW, ButtonVariant, HotkeyBadge, TEXT_MUTED,
    TEXT_PRIMARY, active_monitor_work_and_dpi, apply_dark_explorer_theme, attach_hover_tracking,
    create_ui_font, dpi_for_window, draw_hotkey_recorder, draw_modern_button, draw_toggle_switch,
    paint_dark_card, paint_input_box_frame, rgb, scale_dpi, window_size_for_client_dpi,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HBRUSH, HDC, HFONT,
    InvalidateRect, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW,
    RedrawWindow, SetBkColor, SetTextColor,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETPASSWORDCHAR};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_OWNERDRAW, CB_ADDSTRING, CBS_DROPDOWN, CS_HREDRAW, CS_VREDRAW, CallWindowProcW,
    CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL, ES_PASSWORD, GWLP_USERDATA,
    GWLP_WNDPROC, GetClientRect, GetParent, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    HMENU, IDC_ARROW, IDC_HAND, LoadCursorW, MoveWindow, PostMessageW, RegisterClassExW, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX,
    WM_CTLCOLORSTATIC, WM_DEADCHAR, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND,
    WM_GETDLGCODE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFOCUS, WM_SETFONT, WM_SYSCHAR, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WNDCLASSEXW, WNDPROC, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOPMOST,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::PCWSTR;

pub const WM_APP_SETTINGS_CLOSED: u32 = WM_APP + 50;
pub const WM_APP_CONFIG_SAVED: u32 = WM_APP + 51;
pub const WM_APP_HOTKEYS_SUSPEND: u32 = WM_APP + 52;
pub const WM_APP_HOTKEYS_RESUME: u32 = WM_APP + 53;

const WM_SETTINGS_HK_FOCUS: u32 = WM_APP + 60;
const WM_SETTINGS_HK_KEY: u32 = WM_APP + 61;
const WM_SETTINGS_HK_MOD: u32 = WM_APP + 62;
const WM_SETTINGS_HK_BLUR: u32 = WM_APP + 63;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const DLGC_WANTALLKEYS: isize = 0x0004;

static HOTKEY_RECORDING_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns `true` while a hotkey recorder control in Settings currently has keyboard focus.
pub fn is_hotkey_recording() -> bool {
    HOTKEY_RECORDING_ACTIVE.load(Ordering::Relaxed)
}

const SETTINGS_CLASS: &str = "PicoPinSettingsWindowClass";
const SETTINGS_LOGICAL_CLIENT_W: i32 = 592;
const SETTINGS_LOGICAL_CLIENT_H: i32 = 596;
const SETTINGS_WIN_STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_CLIPCHILDREN.0);
const SETTINGS_WIN_EX_STYLE: WINDOW_EX_STYLE = WS_EX_TOPMOST;

const ID_HK_CAPTURE: usize = 6001;
const ID_HK_PIN: usize = 6002;
const ID_HK_HISTORY: usize = 6003;
const ID_CHK_SNAP: usize = 6004;
const ID_CHK_BORDER: usize = 6005;
const ID_CHK_HISTORY: usize = 6006;
const ID_CHK_AUTOSTART: usize = 6007;
const ID_EDIT_OPACITY: usize = 6008;
const ID_EDIT_HIST_MAX: usize = 6009;
const ID_BTN_TPL_DEEPSEEK: usize = 6021;
const ID_BTN_TPL_GEMINI: usize = 6010;
const ID_BTN_TPL_OPENAI: usize = 6011;
const ID_BTN_TPL_QWEN: usize = 6012;
const ID_BTN_TPL_OLLAMA: usize = 6013;
const ID_AI_URL: usize = 6014;
const ID_AI_KEY: usize = 6015;
const ID_BTN_TOGGLE_KEY: usize = 6022;
const ID_AI_MODEL: usize = 6016;
const ID_AI_PROXY: usize = 6017;
const ID_AI_MAX_SIDE: usize = 6023;
const ID_AI_TRANS_LANG: usize = 6024;
const ID_BTN_SAVE: usize = 6018;
const ID_BTN_TOML: usize = 6019;
const ID_BTN_CANCEL: usize = 6020;

static REGISTER_SETTINGS_CLASS: Once = Once::new();

#[derive(Clone, Copy)]
enum FontRole {
    Ui,
    Title,
    Small,
}

#[derive(Clone, Copy)]
enum HintTone {
    Neutral,
    Success,
    Error,
}

struct ManagedCtrl {
    hwnd: HWND,
    logical: Rect,
    role: FontRole,
}

struct SettingsState {
    controller_hwnd: HWND,
    base_config: AppConfig,
    initial_registered: [bool; 3],
    hk_ctrls: [HWND; 3],
    hk_values: [String; 3],
    hk_badges: [HotkeyBadge; 3],
    hk_errors: [String; 3],
    hk_hint_hwnd: HWND,
    hk_hint_tone: HintTone,
    focused_hk_slot: Option<usize>,
    recording_waiting: bool,
    recording_preview: String,
    hotkeys_suspended: bool,
    chk_snap: HWND,
    chk_border: HWND,
    chk_history: HWND,
    chk_autostart: HWND,
    snap_checked: bool,
    border_checked: bool,
    history_checked: bool,
    autostart_checked: bool,
    edit_opacity: HWND,
    edit_hist_max: HWND,
    ai_url: HWND,
    ai_key: HWND,
    btn_toggle_key: HWND,
    key_visible: bool,
    ai_model: HWND,
    ai_trans_lang: HWND,
    ai_proxy: HWND,
    ai_max_side: HWND,
    section_labels: Vec<HWND>,
    muted_labels: Vec<HWND>,
    controls: Vec<ManagedCtrl>,
    logical_cards: Vec<Rect>,
    logical_frames: Vec<Rect>,
    card_rects: Vec<RECT>,
    input_frames: Vec<RECT>,
    dpi: u32,
    ui_font: HFONT,
    title_font: HFONT,
    small_font: HFONT,
    win_brush: HBRUSH,
    card_brush: HBRUSH,
    input_brush: HBRUSH,
}

impl Drop for SettingsState {
    fn drop(&mut self) {
        unsafe {
            for f in [self.ui_font, self.title_font, self.small_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
            for b in [self.win_brush, self.card_brush, self.input_brush] {
                if !b.is_invalid() {
                    let _ = DeleteObject(b);
                }
            }
        }
    }
}

impl SettingsState {
    fn font_for(&self, role: FontRole) -> HFONT {
        match role {
            FontRole::Ui => self.ui_font,
            FontRole::Title => self.title_font,
            FontRole::Small => self.small_font,
        }
    }

    fn apply_dpi(&mut self, new_dpi: u32) {
        let dpi = new_dpi.clamp(96, 288);
        if self.dpi != dpi || self.ui_font.is_invalid() {
            let old_fonts = [self.ui_font, self.title_font, self.small_font];
            self.dpi = dpi;
            self.ui_font = create_ui_font(-scale_dpi(13, dpi), 400);
            self.title_font = create_ui_font(-scale_dpi(14, dpi), 700);
            self.small_font = create_ui_font(-scale_dpi(12, dpi), 400);

            for ctrl in &self.controls {
                let f = self.font_for(ctrl.role);
                unsafe {
                    let _ = SendMessageW(ctrl.hwnd, WM_SETFONT, WPARAM(f.0 as usize), LPARAM(0));
                }
            }
            unsafe {
                for f in old_fonts {
                    if !f.is_invalid() {
                        let _ = DeleteObject(f);
                    }
                }
            }
        }

        self.card_rects = self
            .logical_cards
            .iter()
            .map(|r| scale_rect(*r, dpi))
            .collect();
        self.input_frames = self
            .logical_frames
            .iter()
            .map(|r| scale_rect(*r, dpi))
            .collect();

        for ctrl in &self.controls {
            let sr = scale_rect(ctrl.logical, dpi);
            unsafe {
                let _ = MoveWindow(
                    ctrl.hwnd,
                    sr.left,
                    sr.top,
                    sr.right - sr.left,
                    sr.bottom - sr.top,
                    true,
                );
            }
        }
    }

    fn set_hk_hint(&mut self, text: &str, tone: HintTone) {
        self.hk_hint_tone = tone;
        set_text(self.hk_hint_hwnd, text);
        unsafe {
            let _ = InvalidateRect(self.hk_hint_hwnd, None, true);
        }
    }

    fn suspend_global_hotkeys(&mut self) {
        if !self.hotkeys_suspended {
            self.hotkeys_suspended = true;
            unsafe {
                let _ = SendMessageW(
                    self.controller_hwnd,
                    WM_APP_HOTKEYS_SUSPEND,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn resume_global_hotkeys(&mut self) {
        if self.hotkeys_suspended {
            self.hotkeys_suspended = false;
            unsafe {
                let _ = SendMessageW(
                    self.controller_hwnd,
                    WM_APP_HOTKEYS_RESUME,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn invalidate_hk_controls(&self) {
        unsafe {
            for &h in &self.hk_ctrls {
                let _ = InvalidateRect(h, None, false);
            }
        }
    }

    /// Re-validates all 3 hotkey slots for duplicates and real-time Windows availability.
    fn revalidate_hotkeys(&mut self) {
        const SLOT_NAMES: [&str; 3] = ["截屏", "贴图", "历史"];
        let base_specs: [Option<HotkeySpec>; 3] = [
            HotkeySpec::parse(self.base_config.hotkeys.capture.trim()).ok(),
            HotkeySpec::parse(self.base_config.hotkeys.pin.trim()).ok(),
            HotkeySpec::parse(self.base_config.hotkeys.history.trim()).ok(),
        ];

        let parsed: [Option<Result<HotkeySpec, String>>; 3] = std::array::from_fn(|i| {
            let raw = self.hk_values[i].trim();
            if raw.is_empty() {
                None
            } else {
                Some(HotkeySpec::parse(raw))
            }
        });

        for i in 0..3 {
            self.hk_errors[i].clear();
            let Some(ref res) = parsed[i] else {
                self.hk_badges[i] = HotkeyBadge::None;
                continue;
            };
            let Ok(spec) = *res else {
                self.hk_badges[i] = HotkeyBadge::Unavailable;
                self.hk_errors[i] = format!("{}快捷键格式无效", SLOT_NAMES[i]);
                continue;
            };

            // Check duplicate among the 3 slots first
            let mut dup_with: Option<&str> = None;
            for (j, other) in parsed.iter().enumerate() {
                if j != i
                    && let Some(Ok(ospec)) = other
                    && *ospec == spec
                {
                    dup_with = Some(SLOT_NAMES[j]);
                    break;
                }
            }
            if let Some(other_name) = dup_with {
                self.hk_badges[i] = HotkeyBadge::Unavailable;
                self.hk_errors[i] = format!(
                    "{}快捷键 {} 与「{}」重复",
                    SLOT_NAMES[i], self.hk_values[i], other_name
                );
                continue;
            }

            // When our own global hotkeys are NOT suspended, account for slots PicoPin itself owns
            let owned_by_self = !self.hotkeys_suspended
                && (0..3).any(|k| self.initial_registered[k] && base_specs[k] == Some(spec));

            if owned_by_self || probe_hotkey_available(spec) {
                self.hk_badges[i] = HotkeyBadge::Available;
            } else {
                self.hk_badges[i] = HotkeyBadge::Unavailable;
                self.hk_errors[i] = format!(
                    "{}快捷键 {} 已被其他程序占用",
                    SLOT_NAMES[i], self.hk_values[i]
                );
            }
        }
        self.invalidate_hk_controls();
    }

    fn handle_hk_key(&mut self, settings_hwnd: HWND, slot: usize, vk: u32) {
        let ctrl = is_vk_down(VK_CONTROL.0 as i32);
        let alt = is_vk_down(VK_MENU.0 as i32);
        let shift = is_vk_down(VK_SHIFT.0 as i32);
        let win = is_vk_down(VK_LWIN.0 as i32) || is_vk_down(VK_RWIN.0 as i32);

        if vk == VK_ESCAPE.0 as u32 && !ctrl && !alt && !shift && !win {
            self.recording_waiting = false;
            self.focused_hk_slot = None;
            HOTKEY_RECORDING_ACTIVE.store(false, Ordering::Relaxed);
            self.resume_global_hotkeys();
            self.set_hk_hint(
                "点击输入框后直接按键录入 · Backspace 清空禁用",
                HintTone::Neutral,
            );
            unsafe {
                let _ = SetFocus(settings_hwnd);
            }
            self.invalidate_hk_controls();
            return;
        }

        if (vk == VK_BACK.0 as u32 || vk == VK_DELETE.0 as u32) && !ctrl && !alt && !shift && !win {
            self.hk_values[slot].clear();
            self.recording_waiting = false;
            self.revalidate_hotkeys();
            self.set_hk_hint("已清空并禁用该快捷键", HintTone::Neutral);
            return;
        }

        if is_modifier_vk(vk) {
            self.recording_waiting = true;
            self.recording_preview = format_modifier_preview(ctrl, alt, shift, win);
            self.invalidate_hk_controls();
            return;
        }

        if key_requires_modifier(vk) && !ctrl && !alt && !shift && !win {
            self.recording_waiting = true;
            self.recording_preview = "请加 Ctrl/Alt/Shift".to_string();
            self.set_hk_hint(
                "✗ 字母/数字键需搭配 Ctrl、Alt 或 Shift 组合使用",
                HintTone::Error,
            );
            self.invalidate_hk_controls();
            return;
        }

        let spec = HotkeySpec {
            ctrl,
            alt,
            shift,
            win,
            vk,
        };
        let display = spec.format_display();
        if HotkeySpec::parse(&display).is_err() {
            self.recording_waiting = true;
            self.recording_preview = "不支持该按键".to_string();
            self.set_hk_hint("✗ 不支持该按键，请改用字母、数字或 F1–F12", HintTone::Error);
            self.invalidate_hk_controls();
            return;
        }

        self.hk_values[slot] = display.clone();
        self.recording_waiting = false;
        self.recording_preview.clear();
        self.revalidate_hotkeys();

        match self.hk_badges[slot] {
            HotkeyBadge::Available => {
                self.set_hk_hint(&format!("✓ 快捷键 {display} 可用"), HintTone::Success);
            }
            HotkeyBadge::Unavailable => {
                let msg = if self.hk_errors[slot].is_empty() {
                    format!("✗ 快捷键 {display} 不可用")
                } else {
                    format!("✗ {}", self.hk_errors[slot])
                };
                self.set_hk_hint(&msg, HintTone::Error);
            }
            HotkeyBadge::None => {}
        }
    }
}

fn is_vk_down(vk: i32) -> bool {
    unsafe { (GetKeyState(vk) as u16 & 0x8000) != 0 }
}

fn format_modifier_preview(ctrl: bool, alt: bool, shift: bool, win: bool) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Win");
    }
    if parts.is_empty() {
        "请按下快捷键...".to_string()
    } else {
        format!("{}+...", parts.join("+"))
    }
}

fn slot_from_ctrl_id(id: usize) -> Option<usize> {
    match id {
        ID_HK_CAPTURE => Some(0),
        ID_HK_PIN => Some(1),
        ID_HK_HISTORY => Some(2),
        _ => None,
    }
}

fn scale_rect(r: Rect, dpi: u32) -> RECT {
    let left = scale_dpi(r.x, dpi);
    let top = scale_dpi(r.y, dpi);
    let width = scale_dpi(r.width, dpi);
    let height = scale_dpi(r.height, dpi);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub fn open_settings_window(
    controller_hwnd: HWND,
    initial_registered: [bool; 3],
) -> Result<HWND, String> {
    register_settings_class()?;

    let cfg = AppConfig::reload_from_disk();
    let autostart = is_autostart_enabled();

    let (work_rect, init_dpi) = active_monitor_work_and_dpi();
    let (win_w, win_h) = window_size_for_client_dpi(
        SETTINGS_LOGICAL_CLIENT_W,
        SETTINGS_LOGICAL_CLIENT_H,
        SETTINGS_WIN_STYLE,
        SETTINGS_WIN_EX_STYLE,
        init_dpi,
    );
    let work_w = (work_rect.right - work_rect.left).max(win_w);
    let work_h = (work_rect.bottom - work_rect.top).max(win_h);
    let x = work_rect.left + (work_w - win_w) / 2;
    let y = work_rect.top + (work_h - win_h) / 2;

    let cls = to_wide_null(SETTINGS_CLASS);
    let title = to_wide_null("PicoPin · 设置");
    let hinst = current_module();

    let hwnd = unsafe {
        CreateWindowExW(
            SETTINGS_WIN_EX_STYLE,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            SETTINGS_WIN_STYLE,
            x,
            y,
            win_w,
            win_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("创建设置窗口失败: {e}"))?
    };

    // Re-sync outer window size against actual landing monitor DPI (prevents stale System DPI
    // mismatch after unplugging/replugging external monitors with different scaling factors!).
    let dpi = dpi_for_window(hwnd);
    if dpi != init_dpi {
        let (adj_w, adj_h) = window_size_for_client_dpi(
            SETTINGS_LOGICAL_CLIENT_W,
            SETTINGS_LOGICAL_CLIENT_H,
            SETTINGS_WIN_STYLE,
            SETTINGS_WIN_EX_STYLE,
            dpi,
        );
        let ax = work_rect.left + ((work_rect.right - work_rect.left) - adj_w) / 2;
        let ay = work_rect.top + ((work_rect.bottom - work_rect.top) - adj_h) / 2;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                ax,
                ay,
                adj_w,
                adj_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    let win_brush = unsafe { CreateSolidBrush(BG_WINDOW) };
    let card_brush = unsafe { CreateSolidBrush(BG_CARD) };
    let input_brush = unsafe { CreateSolidBrush(BG_INPUT) };

    let mut controls = Vec::with_capacity(40);
    let mut section_labels = Vec::new();
    let mut muted_labels = Vec::new();
    let mut logical_frames = Vec::new();

    let logical_cards = vec![
        Rect::new(16, 14, 560, 88),
        Rect::new(16, 114, 560, 122),
        Rect::new(16, 248, 560, 282),
    ];

    // --- Card 1: Hotkeys (Press-to-Record with Live Availability Badge) ---
    section_labels.push(add_label(
        hwnd,
        "全局快捷键",
        Rect::new(30, 24, 96, 22),
        FontRole::Title,
        &mut controls,
    )?);
    let hk_hint_hwnd = add_label(
        hwnd,
        "点击输入框后直接按键录入 · Backspace 清空禁用",
        Rect::new(128, 26, 434, 20),
        FontRole::Small,
        &mut controls,
    )?;

    let y1 = 56;
    let _ = add_label(
        hwnd,
        "截屏",
        Rect::new(30, y1 + 5, 34, 20),
        FontRole::Ui,
        &mut controls,
    );
    let hk_capture = add_hotkey_recorder(
        hwnd,
        Rect::new(66, y1, 138, 28),
        ID_HK_CAPTURE,
        &mut controls,
    )?;
    let _ = add_label(
        hwnd,
        "贴图",
        Rect::new(214, y1 + 5, 34, 20),
        FontRole::Ui,
        &mut controls,
    );
    let hk_pin = add_hotkey_recorder(hwnd, Rect::new(250, y1, 138, 28), ID_HK_PIN, &mut controls)?;
    let _ = add_label(
        hwnd,
        "历史",
        Rect::new(398, y1 + 5, 34, 20),
        FontRole::Ui,
        &mut controls,
    );
    let hk_history = add_hotkey_recorder(
        hwnd,
        Rect::new(434, y1, 130, 28),
        ID_HK_HISTORY,
        &mut controls,
    )?;

    // --- Card 2: General, Pinning & History (Modern Pill Toggle Switches) ---
    section_labels.push(add_label(
        hwnd,
        "常规、贴图与低内存磁盘历史",
        Rect::new(30, 124, 260, 22),
        FontRole::Title,
        &mut controls,
    )?);

    let chk_snap = add_toggle_switch(
        hwnd,
        "截屏自动吸附窗口",
        Rect::new(30, 155, 168, 26),
        ID_CHK_SNAP,
        &mut controls,
    )?;
    let chk_border = add_toggle_switch(
        hwnd,
        "贴图显示细边框",
        Rect::new(212, 155, 154, 26),
        ID_CHK_BORDER,
        &mut controls,
    )?;
    let chk_autostart = add_toggle_switch(
        hwnd,
        "开机自动启动",
        Rect::new(382, 155, 152, 26),
        ID_CHK_AUTOSTART,
        &mut controls,
    )?;

    let y2 = 192;
    let chk_history = add_toggle_switch(
        hwnd,
        "启用磁盘历史缓存",
        Rect::new(30, y2 + 1, 168, 26),
        ID_CHK_HISTORY,
        &mut controls,
    )?;
    let _ = add_label(
        hwnd,
        "保留条数",
        Rect::new(212, y2 + 5, 64, 20),
        FontRole::Ui,
        &mut controls,
    );
    let edit_hist_max = add_framed_edit(
        hwnd,
        &cfg.history.max_items.to_string(),
        Rect::new(280, y2, 64, 28),
        ID_EDIT_HIST_MAX,
        false,
        &mut logical_frames,
        &mut controls,
    )?;
    let _ = add_label(
        hwnd,
        "贴图透明度%",
        Rect::new(374, y2 + 5, 94, 20),
        FontRole::Ui,
        &mut controls,
    );
    let edit_opacity = add_framed_edit(
        hwnd,
        &cfg.pin.default_opacity.to_string(),
        Rect::new(472, y2, 64, 28),
        ID_EDIT_OPACITY,
        false,
        &mut logical_frames,
        &mut controls,
    )?;

    // --- Card 3: AI Vision BYOK ---
    section_labels.push(add_label(
        hwnd,
        "AI 视觉解析引擎（BYOK）",
        Rect::new(30, 258, 178, 22),
        FontRole::Title,
        &mut controls,
    )?);
    muted_labels.push(add_label(
        hwnd,
        "OpenAI 兼容接口 · 文本模型自动 OCR",
        Rect::new(212, 260, 350, 20),
        FontRole::Small,
        &mut controls,
    )?);

    let y_chips = 290;
    let _ = add_label(
        hwnd,
        "一键填充",
        Rect::new(30, y_chips + 4, 62, 20),
        FontRole::Ui,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "DeepSeek",
        Rect::new(96, y_chips, 86, 26),
        ID_BTN_TPL_DEEPSEEK,
        FontRole::Small,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "Gemini",
        Rect::new(188, y_chips, 78, 26),
        ID_BTN_TPL_GEMINI,
        FontRole::Small,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "OpenAI",
        Rect::new(272, y_chips, 78, 26),
        ID_BTN_TPL_OPENAI,
        FontRole::Small,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "通义千问",
        Rect::new(356, y_chips, 84, 26),
        ID_BTN_TPL_QWEN,
        FontRole::Small,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "本地 Ollama",
        Rect::new(446, y_chips, 98, 26),
        ID_BTN_TPL_OLLAMA,
        FontRole::Small,
        &mut controls,
    );

    let mut row_y = 330;
    let _ = add_label(
        hwnd,
        "Base URL",
        Rect::new(30, row_y + 5, 68, 20),
        FontRole::Ui,
        &mut controls,
    );
    let ai_url = add_framed_edit(
        hwnd,
        &cfg.ai.base_url,
        Rect::new(104, row_y, 456, 28),
        ID_AI_URL,
        false,
        &mut logical_frames,
        &mut controls,
    )?;
    row_y += 38;

    let _ = add_label(
        hwnd,
        "API Key",
        Rect::new(30, row_y + 5, 68, 20),
        FontRole::Ui,
        &mut controls,
    );
    let ai_key = add_framed_edit(
        hwnd,
        &cfg.ai.api_key,
        Rect::new(104, row_y, 392, 28),
        ID_AI_KEY,
        true,
        &mut logical_frames,
        &mut controls,
    )?;
    let btn_toggle_key = add_owner_button(
        hwnd,
        "显示",
        Rect::new(502, row_y, 58, 28),
        ID_BTN_TOGGLE_KEY,
        FontRole::Small,
        &mut controls,
    )?;
    row_y += 38;

    let _ = add_label(
        hwnd,
        "模型名称",
        Rect::new(30, row_y + 5, 68, 20),
        FontRole::Ui,
        &mut controls,
    );
    let ai_model = add_framed_edit(
        hwnd,
        &cfg.ai.model,
        Rect::new(104, row_y, 248, 28),
        ID_AI_MODEL,
        false,
        &mut logical_frames,
        &mut controls,
    )?;
    let _ = add_label(
        hwnd,
        "翻译为",
        Rect::new(364, row_y + 5, 52, 20),
        FontRole::Ui,
        &mut controls,
    );
    let ai_trans_lang = create_ctrl(
        hwnd,
        "COMBOBOX",
        &cfg.ai.translate_lang,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWN as u32),
        Rect::new(418, row_y + 1, 142, 220),
        ID_AI_TRANS_LANG,
        FontRole::Ui,
        &mut controls,
    )?;
    apply_dark_explorer_theme(ai_trans_lang);
    for lang in [
        "中文",
        "English",
        "日本語",
        "한국어",
        "Français",
        "Deutsch",
        "Español",
        "Русский",
    ] {
        let wide = to_wide_null(lang);
        unsafe {
            let _ = SendMessageW(
                ai_trans_lang,
                CB_ADDSTRING,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
            );
        }
    }
    set_text(ai_trans_lang, &cfg.ai.translate_lang);
    row_y += 38;

    let _ = add_label(
        hwnd,
        "代理地址",
        Rect::new(30, row_y + 5, 68, 20),
        FontRole::Ui,
        &mut controls,
    );
    let ai_proxy = add_framed_edit(
        hwnd,
        &cfg.ai.proxy,
        Rect::new(104, row_y, 284, 28),
        ID_AI_PROXY,
        false,
        &mut logical_frames,
        &mut controls,
    )?;
    let _ = add_label(
        hwnd,
        "识图长边px",
        Rect::new(400, row_y + 5, 82, 20),
        FontRole::Ui,
        &mut controls,
    );
    let ai_max_side = add_framed_edit(
        hwnd,
        &cfg.ai.max_image_side.to_string(),
        Rect::new(486, row_y, 74, 28),
        ID_AI_MAX_SIDE,
        false,
        &mut logical_frames,
        &mut controls,
    )?;
    row_y += 36;

    muted_labels.push(add_label(
        hwnd,
        "识图长边 0=原图 · 代理留空则跟随系统",
        Rect::new(104, row_y, 456, 20),
        FontRole::Small,
        &mut controls,
    )?);

    // --- Footer Action Bar ---
    let foot_y = 546;
    let _ = add_owner_button(
        hwnd,
        "编辑完整 picopin.toml",
        Rect::new(16, foot_y, 170, 34),
        ID_BTN_TOML,
        FontRole::Ui,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "保存并生效",
        Rect::new(362, foot_y, 118, 34),
        ID_BTN_SAVE,
        FontRole::Ui,
        &mut controls,
    );
    let _ = add_owner_button(
        hwnd,
        "取消",
        Rect::new(488, foot_y, 88, 34),
        ID_BTN_CANCEL,
        FontRole::Ui,
        &mut controls,
    );

    let snap_checked = cfg.capture.window_snap;
    let border_checked = cfg.pin.show_border;
    let history_checked = cfg.history.enabled;
    let hk_values = [
        canonicalize_hk_str(&cfg.hotkeys.capture),
        canonicalize_hk_str(&cfg.hotkeys.pin),
        canonicalize_hk_str(&cfg.hotkeys.history),
    ];

    let mut state = Box::new(SettingsState {
        controller_hwnd,
        base_config: cfg,
        initial_registered,
        hk_ctrls: [hk_capture, hk_pin, hk_history],
        hk_values,
        hk_badges: [HotkeyBadge::None; 3],
        hk_errors: [String::new(), String::new(), String::new()],
        hk_hint_hwnd,
        hk_hint_tone: HintTone::Neutral,
        focused_hk_slot: None,
        recording_waiting: false,
        recording_preview: String::new(),
        hotkeys_suspended: false,
        chk_snap,
        chk_border,
        chk_history,
        chk_autostart,
        snap_checked,
        border_checked,
        history_checked,
        autostart_checked: autostart,
        edit_opacity,
        edit_hist_max,
        ai_url,
        ai_key,
        btn_toggle_key,
        key_visible: false,
        ai_model,
        ai_trans_lang,
        ai_proxy,
        ai_max_side,
        section_labels,
        muted_labels,
        controls,
        logical_cards,
        logical_frames,
        card_rects: Vec::new(),
        input_frames: Vec::new(),
        dpi: 0,
        ui_font: HFONT::default(),
        title_font: HFONT::default(),
        small_font: HFONT::default(),
        win_brush,
        card_brush,
        input_brush,
    });
    state.apply_dpi(dpi);
    state.revalidate_hotkeys();

    let ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        style_modern_window(hwnd, false, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }

    Ok(hwnd)
}

fn register_settings_class() -> Result<(), String> {
    let mut err: Option<String> = None;
    REGISTER_SETTINGS_CLASS.call_once(|| {
        let cls = to_wide_null(SETTINGS_CLASS);
        let hinst = current_module();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst.into(),
            hIcon: load_app_icon(false),
            hIconSm: load_app_icon(true),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            hbrBackground: unsafe { CreateSolidBrush(BG_WINDOW) },
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            err = Some("RegisterClassExW failed for settings window".to_string());
        }
    });
    match err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_CLOSE {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        HOTKEY_RECORDING_ACTIVE.store(false, Ordering::Relaxed);
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(ptr);
            let controller = boxed.controller_hwnd;
            let was_suspended = boxed.hotkeys_suspended;
            drop(boxed);
            if was_suspended {
                let _ = PostMessageW(controller, WM_APP_HOTKEYS_RESUME, WPARAM(0), LPARAM(0));
            }
            let _ = PostMessageW(controller, WM_APP_SETTINGS_CLOSED, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }
    let mut pending_save_err: Option<String> = None;
    let res = {
        let state = unsafe { &mut *ptr };

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as u32;
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                let (adj_w, adj_h) = window_size_for_client_dpi(
                    SETTINGS_LOGICAL_CLIENT_W,
                    SETTINGS_LOGICAL_CLIENT_H,
                    SETTINGS_WIN_STYLE,
                    SETTINGS_WIN_EX_STYLE,
                    new_dpi,
                );
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND::default(),
                        suggested.left,
                        suggested.top,
                        adj_w,
                        adj_h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                state.apply_dpi(new_dpi);
                unsafe {
                    let _ = RedrawWindow(
                        hwnd,
                        None,
                        None,
                        RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                    );
                }
                LRESULT(0)
            }
            WM_DISPLAYCHANGE => {
                let new_dpi = dpi_for_window(hwnd);
                let (adj_w, adj_h) = window_size_for_client_dpi(
                    SETTINGS_LOGICAL_CLIENT_W,
                    SETTINGS_LOGICAL_CLIENT_H,
                    SETTINGS_WIN_STYLE,
                    SETTINGS_WIN_EX_STYLE,
                    new_dpi,
                );
                let mut wr = RECT::default();
                unsafe {
                    let _ = GetWindowRect(hwnd, &mut wr);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND::default(),
                        wr.left,
                        wr.top,
                        adj_w,
                        adj_h,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                state.apply_dpi(new_dpi);
                unsafe {
                    let _ = RedrawWindow(
                        hwnd,
                        None,
                        None,
                        RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                    );
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut cr = RECT::default();
                let dpi = state.dpi.max(96);
                unsafe {
                    let _ = GetClientRect(hwnd, &mut cr);
                    let _ = FillRect(hdc, &cr, state.win_brush);
                    for &card in &state.card_rects {
                        paint_dark_card(hdc, card, dpi);
                    }
                    for &fr in &state.input_frames {
                        paint_input_box_frame(hdc, fr, dpi);
                    }
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_SETTINGS_HK_FOCUS => {
                if let Some(slot) = slot_from_ctrl_id(wparam.0) {
                    state.focused_hk_slot = Some(slot);
                    state.recording_waiting = true;
                    state.recording_preview = "请按下快捷键...".to_string();
                    HOTKEY_RECORDING_ACTIVE.store(true, Ordering::Relaxed);
                    state.suspend_global_hotkeys();
                    state.set_hk_hint(
                        "请直接在键盘上按下目标快捷键 · Backspace 清空 · Esc 取消",
                        HintTone::Neutral,
                    );
                    state.invalidate_hk_controls();
                }
                LRESULT(0)
            }
            WM_SETTINGS_HK_BLUR => {
                if let Some(slot) = slot_from_ctrl_id(wparam.0)
                    && state.focused_hk_slot == Some(slot)
                {
                    let next_hwnd = HWND(lparam.0 as *mut c_void);
                    let moving_to_other_hk = state.hk_ctrls.contains(&next_hwnd);
                    state.focused_hk_slot = None;
                    state.recording_waiting = false;
                    if !moving_to_other_hk {
                        HOTKEY_RECORDING_ACTIVE.store(false, Ordering::Relaxed);
                        state.resume_global_hotkeys();
                    }
                    state.invalidate_hk_controls();
                }
                LRESULT(0)
            }
            WM_SETTINGS_HK_KEY => {
                if let Some(slot) = slot_from_ctrl_id(wparam.0) {
                    state.handle_hk_key(hwnd, slot, lparam.0 as u32);
                }
                LRESULT(0)
            }
            WM_SETTINGS_HK_MOD => {
                if state.focused_hk_slot.is_some() && state.recording_waiting {
                    let ctrl = is_vk_down(VK_CONTROL.0 as i32);
                    let alt = is_vk_down(VK_MENU.0 as i32);
                    let shift = is_vk_down(VK_SHIFT.0 as i32);
                    let win = is_vk_down(VK_LWIN.0 as i32) || is_vk_down(VK_RWIN.0 as i32);
                    state.recording_preview = format_modifier_preview(ctrl, alt, shift, win);
                    state.invalidate_hk_controls();
                }
                LRESULT(0)
            }
            WM_DRAWITEM => {
                let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
                let id = dis.CtlID as usize;
                unsafe {
                    match id {
                        ID_HK_CAPTURE | ID_HK_PIN | ID_HK_HISTORY => {
                            if let Some(slot) = slot_from_ctrl_id(id) {
                                let is_rec =
                                    state.focused_hk_slot == Some(slot) && state.recording_waiting;
                                let text: &str = if is_rec {
                                    &state.recording_preview
                                } else if state.hk_values[slot].is_empty() {
                                    "已禁用"
                                } else {
                                    &state.hk_values[slot]
                                };
                                draw_hotkey_recorder(
                                    dis,
                                    text,
                                    is_rec,
                                    state.hk_badges[slot],
                                    state.ui_font,
                                    BG_CARD,
                                );
                            }
                        }
                        ID_CHK_SNAP => {
                            draw_toggle_switch(dis, state.snap_checked, state.ui_font, BG_CARD)
                        }
                        ID_CHK_BORDER => {
                            draw_toggle_switch(dis, state.border_checked, state.ui_font, BG_CARD)
                        }
                        ID_CHK_HISTORY => {
                            draw_toggle_switch(dis, state.history_checked, state.ui_font, BG_CARD)
                        }
                        ID_CHK_AUTOSTART => {
                            draw_toggle_switch(dis, state.autostart_checked, state.ui_font, BG_CARD)
                        }
                        _ => {
                            let (variant, font, parent_bg) = match id {
                                ID_BTN_SAVE => (ButtonVariant::Primary, state.ui_font, BG_WINDOW),
                                ID_BTN_TOML | ID_BTN_CANCEL => {
                                    (ButtonVariant::Secondary, state.ui_font, BG_WINDOW)
                                }
                                ID_BTN_TOGGLE_KEY => {
                                    (ButtonVariant::Secondary, state.small_font, BG_CARD)
                                }
                                _ => (ButtonVariant::Chip, state.small_font, BG_CARD),
                            };
                            draw_modern_button(dis, variant, font, parent_bg);
                        }
                    }
                }
                LRESULT(1)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let hdc = HDC(wparam.0 as *mut c_void);
                let ctrl = HWND(lparam.0 as *mut c_void);
                let text_col: COLORREF = if ctrl == state.hk_hint_hwnd {
                    match state.hk_hint_tone {
                        HintTone::Neutral => TEXT_MUTED,
                        HintTone::Success => rgb(5, 150, 105),
                        HintTone::Error => rgb(220, 38, 38),
                    }
                } else if state.section_labels.contains(&ctrl) {
                    ACCENT_CYAN
                } else if state.muted_labels.contains(&ctrl) {
                    TEXT_MUTED
                } else {
                    TEXT_PRIMARY
                };
                unsafe {
                    SetTextColor(hdc, text_col);
                    SetBkColor(hdc, BG_CARD);
                }
                LRESULT(state.card_brush.0 as isize)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let hdc = HDC(wparam.0 as *mut c_void);
                unsafe {
                    SetTextColor(hdc, TEXT_PRIMARY);
                    SetBkColor(hdc, BG_INPUT);
                }
                LRESULT(state.input_brush.0 as isize)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xFFFF;
                match id {
                    ID_CHK_SNAP => {
                        state.snap_checked = !state.snap_checked;
                        unsafe {
                            let _ = InvalidateRect(state.chk_snap, None, false);
                        }
                    }
                    ID_CHK_BORDER => {
                        state.border_checked = !state.border_checked;
                        unsafe {
                            let _ = InvalidateRect(state.chk_border, None, false);
                        }
                    }
                    ID_CHK_HISTORY => {
                        state.history_checked = !state.history_checked;
                        unsafe {
                            let _ = InvalidateRect(state.chk_history, None, false);
                        }
                    }
                    ID_CHK_AUTOSTART => {
                        state.autostart_checked = !state.autostart_checked;
                        unsafe {
                            let _ = InvalidateRect(state.chk_autostart, None, false);
                        }
                    }
                    ID_BTN_TPL_DEEPSEEK => {
                        set_text(state.ai_url, "https://api.deepseek.com/v1");
                        set_text(state.ai_model, "deepseek-flash");
                    }
                    ID_BTN_TPL_GEMINI => {
                        set_text(
                            state.ai_url,
                            "https://generativelanguage.googleapis.com/v1beta/openai",
                        );
                        set_text(state.ai_model, "gemini-2.5-flash");
                    }
                    ID_BTN_TPL_OPENAI => {
                        set_text(state.ai_url, "https://api.openai.com/v1");
                        set_text(state.ai_model, "gpt-4o-mini");
                    }
                    ID_BTN_TPL_QWEN => {
                        set_text(
                            state.ai_url,
                            "https://dashscope.aliyuncs.com/compatible-mode/v1",
                        );
                        set_text(state.ai_model, "qwen-vl-plus");
                    }
                    ID_BTN_TPL_OLLAMA => {
                        set_text(state.ai_url, "http://localhost:11434/v1");
                        set_text(state.ai_model, "qwen2.5vl:7b");
                    }
                    ID_BTN_TOGGLE_KEY => {
                        state.key_visible = !state.key_visible;
                        let mask = if state.key_visible {
                            0usize
                        } else {
                            '•' as usize
                        };
                        unsafe {
                            let _ = SendMessageW(
                                state.ai_key,
                                EM_SETPASSWORDCHAR,
                                WPARAM(mask),
                                LPARAM(0),
                            );
                            let _ = InvalidateRect(state.ai_key, None, true);
                        }
                        set_text(
                            state.btn_toggle_key,
                            if state.key_visible {
                                "隐藏"
                            } else {
                                "显示"
                            },
                        );
                    }
                    ID_BTN_TOML => {
                        open_path_in_shell(&config_path());
                    }
                    ID_BTN_SAVE => {
                        state.revalidate_hotkeys();
                        if let Err(err) = save_settings(state) {
                            pending_save_err = Some(err);
                        } else {
                            state.hotkeys_suspended = false;
                            HOTKEY_RECORDING_ACTIVE.store(false, Ordering::Relaxed);
                            unsafe {
                                let _ = PostMessageW(
                                    state.controller_hwnd,
                                    WM_APP_CONFIG_SAVED,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                    ID_BTN_CANCEL => unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    },
                    _ => {}
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    };
    if let Some(err) = pending_save_err {
        show_error_box(hwnd, "保存设置失败", &err);
    }
    res
}

fn save_settings(state: &SettingsState) -> Result<(), String> {
    let hk_cap = state.hk_values[0].trim().to_string();
    let hk_pin = state.hk_values[1].trim().to_string();
    let hk_hist = state.hk_values[2].trim().to_string();

    for i in 0..3 {
        if state.hk_badges[i] == HotkeyBadge::Unavailable {
            let msg = if state.hk_errors[i].is_empty() {
                format!(
                    "快捷键 {} 不可用或已被占用，请更换后再保存。",
                    state.hk_values[i]
                )
            } else {
                format!(
                    "{}，请更换为显示绿色 ✓ 的快捷键后再保存。",
                    state.hk_errors[i]
                )
            };
            return Err(msg);
        }
    }

    let parsed_cap = if hk_cap.is_empty() {
        None
    } else {
        Some(HotkeySpec::parse(&hk_cap).map_err(|e| format!("截屏热键格式无效: {e}"))?)
    };
    let parsed_pin = if hk_pin.is_empty() {
        None
    } else {
        Some(HotkeySpec::parse(&hk_pin).map_err(|e| format!("贴图热键格式无效: {e}"))?)
    };
    let parsed_hist = if hk_hist.is_empty() {
        None
    } else {
        Some(HotkeySpec::parse(&hk_hist).map_err(|e| format!("历史热键格式无效: {e}"))?)
    };

    if let (Some(a), Some(b)) = (parsed_cap, parsed_pin)
        && a == b
    {
        return Err(format!("截屏与贴图快捷键不能重复 ({hk_cap})"));
    }
    if let (Some(a), Some(c)) = (parsed_cap, parsed_hist)
        && a == c
    {
        return Err(format!("截屏与历史快捷键不能重复 ({hk_cap})"));
    }
    if let (Some(b), Some(c)) = (parsed_pin, parsed_hist)
        && b == c
    {
        return Err(format!("贴图与历史快捷键不能重复 ({hk_pin})"));
    }

    let opacity: u8 = read_text(state.edit_opacity)
        .trim()
        .parse::<u8>()
        .unwrap_or(100)
        .clamp(20, 100);
    let hist_max: usize = read_text(state.edit_hist_max)
        .trim()
        .parse::<usize>()
        .unwrap_or(30)
        .min(500);
    let max_side_raw: u32 = read_text(state.ai_max_side)
        .trim()
        .parse::<u32>()
        .unwrap_or(state.base_config.ai.max_image_side);
    let max_image_side = if max_side_raw == 0 {
        0
    } else {
        max_side_raw.clamp(512, 8192)
    };

    let mut cfg = state.base_config.clone();
    cfg.hotkeys.capture = hk_cap;
    cfg.hotkeys.pin = hk_pin;
    cfg.hotkeys.history = hk_hist;
    cfg.capture.window_snap = state.snap_checked;
    cfg.pin.show_border = state.border_checked;
    cfg.pin.default_opacity = opacity;
    cfg.history.enabled = state.history_checked;
    cfg.history.max_items = hist_max;
    cfg.ai.base_url = read_text(state.ai_url).trim().to_string();
    cfg.ai.api_key = read_text(state.ai_key).trim().to_string();
    cfg.ai.model = read_text(state.ai_model).trim().to_string();
    let trans_lang = read_text(state.ai_trans_lang).trim().to_string();
    cfg.ai.translate_lang = if trans_lang.is_empty() {
        "中文".to_string()
    } else {
        trans_lang
    };
    cfg.ai.proxy = read_text(state.ai_proxy).trim().to_string();
    cfg.ai.max_image_side = max_image_side;

    cfg.save_to_disk()?;
    set_autostart_enabled(state.autostart_checked)?;
    Ok(())
}

fn read_text(hwnd: HWND) -> String {
    let mut buf = vec![0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) as usize };
    wide_slice_to_string(&buf[..len.min(buf.len())])
}

fn set_text(hwnd: HWND, val: &str) {
    let w = to_wide_null(val);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn canonicalize_hk_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    HotkeySpec::parse(trimmed)
        .map(HotkeySpec::format_display)
        .unwrap_or_else(|_| trimmed.to_string())
}

fn add_hotkey_recorder(
    parent: HWND,
    logical: Rect,
    id: usize,
    controls: &mut Vec<ManagedCtrl>,
) -> Result<HWND, String> {
    let h = create_ctrl(
        parent,
        "BUTTON",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
        logical,
        id,
        FontRole::Ui,
        controls,
    )?;
    unsafe {
        let orig = SetWindowLongPtrW(
            h,
            GWLP_WNDPROC,
            hotkey_recorder_subclass_proc as *const () as isize,
        );
        if orig != 0 {
            SetWindowLongPtrW(h, GWLP_USERDATA, orig);
        }
    }
    Ok(h)
}

unsafe extern "system" fn hotkey_recorder_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctrl_id = unsafe {
        GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_ID) as usize
    };
    match msg {
        WM_SETCURSOR => {
            unsafe {
                if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(hand);
                }
            }
            return LRESULT(1);
        }
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        WM_MOUSELEAVE_MSG => unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        },
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = SetFocus(hwnd);
                if let Ok(parent) = GetParent(hwnd) {
                    let _ = SendMessageW(parent, WM_SETTINGS_HK_FOCUS, WPARAM(ctrl_id), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            return LRESULT(0);
        }
        WM_SETFOCUS => {
            if let Ok(parent) = unsafe { GetParent(hwnd) } {
                unsafe {
                    let _ = SendMessageW(parent, WM_SETTINGS_HK_FOCUS, WPARAM(ctrl_id), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            if let Ok(parent) = unsafe { GetParent(hwnd) } {
                unsafe {
                    let _ = SendMessageW(
                        parent,
                        WM_SETTINGS_HK_BLUR,
                        WPARAM(ctrl_id),
                        LPARAM(wparam.0 as isize),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_GETDLGCODE => return LRESULT(DLGC_WANTALLKEYS),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // Ignore auto-repeat keydown events
            let is_repeat = (lparam.0 & (1 << 30)) != 0;
            let vk = wparam.0 as u32;
            if !is_repeat && let Ok(parent) = unsafe { GetParent(hwnd) } {
                unsafe {
                    let _ = SendMessageW(
                        parent,
                        WM_SETTINGS_HK_KEY,
                        WPARAM(ctrl_id),
                        LPARAM(vk as isize),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_KEYUP | WM_SYSKEYUP => {
            let vk = wparam.0 as u32;
            if is_modifier_vk(vk)
                && let Ok(parent) = unsafe { GetParent(hwnd) }
            {
                unsafe {
                    let _ = SendMessageW(parent, WM_SETTINGS_HK_MOD, WPARAM(ctrl_id), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_CHAR | WM_SYSCHAR | WM_DEADCHAR => {
            return LRESULT(0);
        }
        _ => {}
    }

    let orig = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let proc_fn: WNDPROC = unsafe { std::mem::transmute(orig) };
    unsafe { CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam) }
}

fn add_label(
    parent: HWND,
    text: &str,
    logical: Rect,
    role: FontRole,
    controls: &mut Vec<ManagedCtrl>,
) -> Result<HWND, String> {
    create_ctrl(
        parent,
        "STATIC",
        text,
        WS_CHILD | WS_VISIBLE,
        logical,
        0,
        role,
        controls,
    )
}

fn add_framed_edit(
    parent: HWND,
    text: &str,
    frame: Rect,
    id: usize,
    password: bool,
    frames: &mut Vec<Rect>,
    controls: &mut Vec<ManagedCtrl>,
) -> Result<HWND, String> {
    frames.push(frame);
    let mut extra = ES_AUTOHSCROLL as u32;
    if password {
        extra |= ES_PASSWORD as u32;
    }
    let inner = Rect::new(
        frame.x + 8,
        frame.y + 5,
        (frame.width - 16).max(24),
        (frame.height - 10).max(16),
    );
    let edit = create_ctrl(
        parent,
        "EDIT",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(extra),
        inner,
        id,
        FontRole::Ui,
        controls,
    )?;
    if password {
        unsafe {
            let _ = SendMessageW(edit, EM_SETPASSWORDCHAR, WPARAM('•' as usize), LPARAM(0));
        }
    }
    apply_dark_explorer_theme(edit);
    Ok(edit)
}

fn add_toggle_switch(
    parent: HWND,
    text: &str,
    logical: Rect,
    id: usize,
    controls: &mut Vec<ManagedCtrl>,
) -> Result<HWND, String> {
    let h = create_ctrl(
        parent,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
        logical,
        id,
        FontRole::Ui,
        controls,
    )?;
    attach_hover_tracking(h);
    Ok(h)
}

fn add_owner_button(
    parent: HWND,
    text: &str,
    logical: Rect,
    id: usize,
    role: FontRole,
    controls: &mut Vec<ManagedCtrl>,
) -> Result<HWND, String> {
    let h = create_ctrl(
        parent,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
        logical,
        id,
        role,
        controls,
    )?;
    attach_hover_tracking(h);
    Ok(h)
}

#[allow(clippy::too_many_arguments)]
fn create_ctrl(
    parent: HWND,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    logical: Rect,
    id: usize,
    role: FontRole,
    controls: &mut Vec<ManagedCtrl>,
) -> Result<HWND, String> {
    let cls_w = to_wide_null(class);
    let txt_w = to_wide_null(text);
    let hinst = current_module();
    let child = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls_w.as_ptr()),
            PCWSTR(txt_w.as_ptr()),
            style,
            logical.x,
            logical.y,
            logical.width,
            logical.height,
            parent,
            HMENU(id as *mut c_void),
            hinst,
            None,
        )
        .map_err(|e| format!("Create settings control {class} failed: {e}"))?
    };
    controls.push(ManagedCtrl {
        hwnd: child,
        logical,
        role,
    });
    Ok(child)
}
