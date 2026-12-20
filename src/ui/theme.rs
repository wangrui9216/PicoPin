//! Shared zero-bloat Windows 11 Clean Light Fluent theme helpers for native Win32 dialogs:
//! Per-Monitor DPI scaling, anti-aliased `Canvas`-backed rounded white cards/buttons with
//! live hover highlights, and modern pill toggle switches.

use crate::geometry::Rect;
use crate::platform::windows::capture::{DibSurface, query_monitor_dpi};
use crate::platform::windows::util::to_wide_null;
use crate::ui::canvas::{Canvas, Rgba};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DrawTextW, GetMonitorInfoW, HDC, HFONT,
    InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS,
    SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_SELECTED};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWLP_USERDATA, GWLP_WNDPROC, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, IDC_HAND, LoadCursorW, SM_CXSCREEN,
    SM_CYSCREEN, SetCursor, SetWindowLongPtrW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_MOUSEMOVE,
    WM_SETCURSOR, WNDPROC,
};
use windows::core::{PCSTR, PCWSTR};

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

// Clean Windows 11 Light Fluent palette (crisp snow cards, cool alabaster window, slate ink)
pub const BG_WINDOW: COLORREF = rgb(243, 246, 251); // #F3F6FB cool Mica alabaster
pub const BG_CARD: COLORREF = rgb(255, 255, 255); // #FFFFFF elevated pure white card
pub const BG_INPUT: COLORREF = rgb(248, 250, 252); // #F8FAFC subtle input surface
pub const BORDER_SUBTLE: COLORREF = rgb(219, 228, 240); // #DBE4F0 hairline card border
pub const BORDER_INPUT: COLORREF = rgb(203, 213, 225); // #CBD5E1 crisp input border
pub const TEXT_PRIMARY: COLORREF = rgb(15, 23, 42); // #0F172A deep slate ink
pub const TEXT_MUTED: COLORREF = rgb(100, 116, 139); // #64748B cool slate secondary
pub const ACCENT_CYAN: COLORREF = rgb(2, 132, 199); // #0284C7 azure accent legible on white

static HOVERED_CONTROL: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Chip,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyBadge {
    None,
    Available,
    Unavailable,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

#[inline]
const fn colorref_to_rgba(c: COLORREF) -> Rgba {
    Rgba::rgb(
        (c.0 & 0xFF) as u8,
        ((c.0 >> 8) & 0xFF) as u8,
        ((c.0 >> 16) & 0xFF) as u8,
    )
}

#[inline]
pub fn system_dpi() -> u32 {
    unsafe { GetDpiForSystem().max(96) }
}

#[inline]
pub fn dpi_for_window(hwnd: HWND) -> u32 {
    if !hwnd.is_invalid() {
        let d = unsafe { GetDpiForWindow(hwnd) };
        if d >= 72 {
            return d;
        }
    }
    system_dpi()
}

#[inline]
pub fn scale_dpi(px: i32, dpi: u32) -> i32 {
    (px * (dpi as i32) + 48) / 96
}

/// Returns `(work_area_rect, effective_dpi)` for the physical monitor containing `pt`,
/// resilient against monitor hot-unplug/replug and stale process `GetDpiForSystem()` values.
pub fn monitor_work_and_dpi_at(pt: POINT) -> (RECT, u32) {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !hmon.is_invalid() && GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let dpi = query_monitor_dpi(hmon).clamp(96, 288);
            return (mi.rcWork, dpi);
        }
        (
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN).max(800),
                bottom: GetSystemMetrics(SM_CYSCREEN).max(600),
            },
            system_dpi(),
        )
    }
}

/// Returns `(work_area_rect, effective_dpi)` for the monitor currently under the mouse cursor.
pub fn active_monitor_work_and_dpi() -> (RECT, u32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    monitor_work_and_dpi_at(pt)
}

/// Computes the exact outer window `(width, height)` required to host a `(logical_w × logical_h)`
/// client area at `dpi` (including DPI-accurate titlebar & frame via `AdjustWindowRectExForDpi`).
pub fn window_size_for_client_dpi(
    logical_client_w: i32,
    logical_client_h: i32,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    dpi: u32,
) -> (i32, i32) {
    let d = dpi.clamp(96, 288);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: scale_dpi(logical_client_w, d),
        bottom: scale_dpi(logical_client_h, d),
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, d);
    }
    ((rc.right - rc.left).max(120), (rc.bottom - rc.top).max(120))
}

pub fn create_ui_font(height: i32, weight: i32) -> HFONT {
    create_named_font("Microsoft YaHei UI", height, weight)
}

pub fn create_named_font(face_name: &str, height: i32, weight: i32) -> HFONT {
    let face = to_wide_null(face_name);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            DEFAULT_PITCH.0 as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

/// Applies native Windows 11 Light Explorer theme (modern clean scrollbars, comboboxes, listboxes).
pub fn apply_dark_explorer_theme(hwnd: HWND) {
    type SetWindowThemeFn =
        unsafe extern "system" fn(HWND, *const u16, *const u16) -> windows::core::HRESULT;

    static FN_CACHE: std::sync::OnceLock<Option<SetWindowThemeFn>> = std::sync::OnceLock::new();
    let func_opt = FN_CACHE.get_or_init(|| {
        let dll = to_wide_null("uxtheme.dll");
        unsafe {
            let module = LoadLibraryW(PCWSTR(dll.as_ptr())).ok()?;
            let proc = GetProcAddress(module, PCSTR(c"SetWindowTheme".as_ptr().cast()))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                SetWindowThemeFn,
            >(proc))
        }
    });

    if let Some(func) = *func_opt {
        let theme = to_wide_null("Explorer");
        unsafe {
            let _ = func(hwnd, theme.as_ptr(), std::ptr::null());
        }
    }
}

/// Subclasses an owner-drawn `BUTTON` or pill toggle switch so mouse enter/leave triggers
/// instant smooth hover highlight repaints and displays the `IDC_HAND` pointer cursor.
pub fn attach_hover_tracking(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        let orig = SetWindowLongPtrW(
            hwnd,
            GWLP_WNDPROC,
            hover_control_subclass_proc as *const () as isize,
        );
        if orig != 0 {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, orig);
        }
    }
}

unsafe extern "system" fn hover_control_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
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
            let cur = hwnd.0 as isize;
            let prev = HOVERED_CONTROL.swap(cur, Ordering::Relaxed);
            if prev != cur {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                    let _ = InvalidateRect(hwnd, None, false);
                    if prev != 0 {
                        let _ = InvalidateRect(HWND(prev as *mut c_void), None, false);
                    }
                }
            }
        }
        WM_MOUSELEAVE_MSG => {
            let cur = hwnd.0 as isize;
            if HOVERED_CONTROL
                .compare_exchange(cur, 0, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
        _ => {}
    }

    let orig = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let proc_fn: WNDPROC = unsafe { std::mem::transmute(orig) };
    unsafe { CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam) }
}

fn is_control_hovered(hwnd: HWND) -> bool {
    if HOVERED_CONTROL.load(Ordering::Relaxed) == hwnd.0 as isize {
        return true;
    }
    let mut pt = POINT::default();
    let mut wr = RECT::default();
    unsafe {
        GetCursorPos(&mut pt).is_ok()
            && GetWindowRect(hwnd, &mut wr).is_ok()
            && pt.x >= wr.left
            && pt.x < wr.right
            && pt.y >= wr.top
            && pt.y < wr.bottom
    }
}

fn fill_bgra_solid(buf: &mut [u8], col: COLORREF) {
    let r = (col.0 & 0xFF) as u8;
    let g = ((col.0 >> 8) & 0xFF) as u8;
    let b = ((col.0 >> 16) & 0xFF) as u8;
    for px in buf.as_chunks_mut::<4>().0 {
        px[0] = b;
        px[1] = g;
        px[2] = r;
        px[3] = 255;
    }
}

/// Paints an anti-aliased rounded elevated white card container with subtle cool-gray border.
pub unsafe fn paint_dark_card(hdc: HDC, r: RECT, dpi: u32) {
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 2 || h <= 2 {
        return;
    }
    if let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) {
        fill_bgra_solid(surf.pixels_mut(), BG_WINDOW);
        let rad = (10.0 * dpi.clamp(96, 288) as f32 / 96.0).clamp(8.0, 22.0);
        {
            let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
            canvas.fill_rounded_rect(
                Rect::new(0, 0, w, h),
                rad,
                colorref_to_rgba(BG_CARD),
                Some(colorref_to_rgba(BORDER_SUBTLE)),
            );
        }
        unsafe {
            let _ = BitBlt(hdc, r.left, r.top, w, h, surf.dc, 0, 0, SRCCOPY);
        }
    }
}

/// Paints an anti-aliased rounded frame around a borderless inner `EDIT` control.
pub unsafe fn paint_input_box_frame(hdc: HDC, r: RECT, dpi: u32) {
    unsafe {
        paint_input_box_frame_on(hdc, r, BG_CARD, dpi);
    }
}

pub unsafe fn paint_input_box_frame_on(hdc: HDC, r: RECT, parent_bg: COLORREF, dpi: u32) {
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 2 || h <= 2 {
        return;
    }
    if let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) {
        fill_bgra_solid(surf.pixels_mut(), parent_bg);
        let rad = (6.5 * dpi.clamp(96, 288) as f32 / 96.0).clamp(5.0, 14.0);
        {
            let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
            canvas.fill_rounded_rect(
                Rect::new(0, 0, w, h),
                rad,
                colorref_to_rgba(BG_INPUT),
                Some(colorref_to_rgba(BORDER_INPUT)),
            );
        }
        unsafe {
            let _ = BitBlt(hdc, r.left, r.top, w, h, surf.dc, 0, 0, SRCCOPY);
        }
    }
}

/// Renders an anti-aliased, flicker-free owner-drawn (`BS_OWNERDRAW`) modern rounded Fluent Light button
/// with live mouse-hover highlight.
pub unsafe fn draw_modern_button(
    dis: &DRAWITEMSTRUCT,
    variant: ButtonVariant,
    font: HFONT,
    parent_bg: COLORREF,
) {
    let hdc = dis.hDC;
    let r = dis.rcItem;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 2 || h <= 2 {
        return;
    }

    let pressed = (dis.itemState.0 & ODS_SELECTED.0) != 0;
    let disabled = (dis.itemState.0 & ODS_DISABLED.0) != 0;
    let hovered = !disabled && !pressed && is_control_hovered(dis.hwndItem);

    let (fill, border, text_col) = if disabled {
        (
            Rgba::rgb(241, 245, 249),
            Rgba::rgb(226, 232, 240),
            rgb(148, 163, 184),
        )
    } else {
        match (variant, pressed, hovered) {
            (ButtonVariant::Primary, true, _) => (
                Rgba::rgb(3, 105, 161),
                Rgba::rgb(3, 105, 161),
                rgb(248, 250, 252),
            ),
            (ButtonVariant::Primary, false, true) => (
                Rgba::rgb(14, 165, 233),
                Rgba::rgb(2, 132, 199),
                rgb(255, 255, 255),
            ),
            (ButtonVariant::Primary, false, false) => (
                Rgba::rgb(2, 132, 199),
                Rgba::rgb(2, 132, 199),
                rgb(255, 255, 255),
            ),
            (ButtonVariant::Secondary, true, _) => (
                Rgba::rgb(226, 232, 240),
                Rgba::rgb(148, 163, 184),
                TEXT_PRIMARY,
            ),
            (ButtonVariant::Secondary, false, true) => (
                Rgba::rgb(241, 245, 249),
                Rgba::rgb(148, 163, 184),
                TEXT_PRIMARY,
            ),
            (ButtonVariant::Secondary, false, false) => (
                Rgba::rgb(255, 255, 255),
                Rgba::rgb(203, 213, 225),
                rgb(30, 41, 59),
            ),
            (ButtonVariant::Chip, true, _) => (
                Rgba::rgb(186, 230, 253),
                Rgba::rgb(2, 132, 199),
                rgb(12, 74, 110),
            ),
            (ButtonVariant::Chip, false, true) => (
                Rgba::rgb(224, 242, 254),
                Rgba::rgb(56, 189, 248),
                rgb(3, 105, 161),
            ),
            (ButtonVariant::Chip, false, false) => (
                Rgba::rgb(240, 249, 255),
                Rgba::rgb(186, 230, 253),
                ACCENT_CYAN,
            ),
            (ButtonVariant::Danger, true, _) => (
                Rgba::rgb(254, 205, 211),
                Rgba::rgb(251, 113, 133),
                rgb(159, 18, 57),
            ),
            (ButtonVariant::Danger, false, true) => (
                Rgba::rgb(255, 228, 230),
                Rgba::rgb(253, 164, 175),
                rgb(190, 18, 60),
            ),
            (ButtonVariant::Danger, false, false) => (
                Rgba::rgb(255, 241, 242),
                Rgba::rgb(254, 205, 211),
                rgb(225, 29, 72),
            ),
        }
    };

    let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) else {
        return;
    };
    fill_bgra_solid(surf.pixels_mut(), parent_bg);

    let dpi = dpi_for_window(dis.hwndItem);
    let u = dpi as f32 / 96.0;
    let radius = if variant == ButtonVariant::Chip {
        (h as f32 * 0.42).min(11.0 * u)
    } else {
        6.5 * u
    };
    {
        let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
        canvas.fill_rounded_rect(Rect::new(0, 0, w, h), radius, fill, Some(border));
    }

    unsafe {
        let mut buf = [0u16; 128];
        let len = GetWindowTextW(dis.hwndItem, &mut buf) as usize;
        if len > 0 {
            let old_font = SelectObject(surf.dc, font);
            SetBkMode(surf.dc, TRANSPARENT);
            SetTextColor(surf.dc, text_col);
            let mut tr = RECT {
                left: 0,
                top: if pressed { 1 } else { 0 },
                right: w,
                bottom: h + if pressed { 1 } else { 0 },
            };
            DrawTextW(
                surf.dc,
                &mut buf[..len],
                &mut tr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(surf.dc, old_font);
        }
        let _ = BitBlt(hdc, r.left, r.top, w, h, surf.dc, 0, 0, SRCCOPY);
    }
}

/// Renders an anti-aliased Windows 11 Light Fluent Pill Toggle Switch + crisp dark-slate text label.
pub unsafe fn draw_toggle_switch(
    dis: &DRAWITEMSTRUCT,
    checked: bool,
    font: HFONT,
    parent_bg: COLORREF,
) {
    let hdc = dis.hDC;
    let r = dis.rcItem;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 4 || h <= 4 {
        return;
    }

    let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) else {
        return;
    };
    fill_bgra_solid(surf.pixels_mut(), parent_bg);

    let dpi = dpi_for_window(dis.hwndItem);
    let u = dpi as f32 / 96.0;
    let hovered = is_control_hovered(dis.hwndItem);

    let track_w = scale_dpi(36, dpi);
    let track_h = scale_dpi(20, dpi).min(h - 2);
    let track_y = (h - track_h) / 2;
    let track_r = Rect::new(1, track_y, track_w, track_h);

    let (track_fill, track_border, thumb_col) = if checked {
        (
            if hovered {
                Rgba::rgb(14, 165, 233)
            } else {
                Rgba::rgb(2, 132, 199)
            },
            Rgba::rgb(2, 132, 199),
            Rgba::rgb(255, 255, 255),
        )
    } else {
        (
            if hovered {
                Rgba::rgb(203, 213, 225)
            } else {
                Rgba::rgb(226, 232, 240)
            },
            if hovered {
                Rgba::rgb(148, 163, 184)
            } else {
                Rgba::rgb(184, 196, 212)
            },
            Rgba::rgb(255, 255, 255),
        )
    };

    {
        let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
        canvas.fill_rounded_rect(
            track_r,
            track_h as f32 * 0.5,
            track_fill,
            Some(track_border),
        );
        let thumb_r = (track_h as f32 * 0.5 - 3.0 * u).max(4.0);
        let cy = track_r.y as f32 + track_r.height as f32 * 0.5;
        let cx = if checked {
            track_r.right() as f32 - track_h as f32 * 0.5
        } else {
            track_r.x as f32 + track_h as f32 * 0.5
        };
        canvas.fill_circle(cx, cy + 0.7, thumb_r, Rgba::new(15, 23, 42, 42), None);
        canvas.fill_circle(cx, cy, thumb_r, thumb_col, None);
    }

    unsafe {
        let mut buf = [0u16; 128];
        let len = GetWindowTextW(dis.hwndItem, &mut buf) as usize;
        if len > 0 {
            let old_font = SelectObject(surf.dc, font);
            SetBkMode(surf.dc, TRANSPARENT);
            SetTextColor(
                surf.dc,
                if hovered {
                    rgb(2, 132, 199)
                } else {
                    TEXT_PRIMARY
                },
            );
            let mut tr = RECT {
                left: track_r.right() + scale_dpi(8, dpi),
                top: 0,
                right: w,
                bottom: h,
            };
            DrawTextW(
                surf.dc,
                &mut buf[..len],
                &mut tr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(surf.dc, old_font);
        }
        let _ = BitBlt(hdc, r.left, r.top, w, h, surf.dc, 0, 0, SRCCOPY);
    }
}

/// Renders an interactive anti-aliased press-to-record hotkey box with a crisp emerald-green `✓`
/// badge when the shortcut is available, or a crimson-red `✗` badge when occupied/conflicting.
pub unsafe fn draw_hotkey_recorder(
    dis: &DRAWITEMSTRUCT,
    display_text: &str,
    recording: bool,
    badge: HotkeyBadge,
    font: HFONT,
    parent_bg: COLORREF,
) {
    let hdc = dis.hDC;
    let r = dis.rcItem;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 4 || h <= 4 {
        return;
    }

    let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) else {
        return;
    };
    fill_bgra_solid(surf.pixels_mut(), parent_bg);

    let dpi = dpi_for_window(dis.hwndItem);
    let u = dpi as f32 / 96.0;
    let hovered = is_control_hovered(dis.hwndItem);

    let (fill, border, text_col) = if recording {
        (
            Rgba::rgb(240, 249, 255),
            Rgba::rgb(2, 132, 199),
            ACCENT_CYAN,
        )
    } else {
        match badge {
            HotkeyBadge::Unavailable => (
                Rgba::rgb(254, 242, 242),
                Rgba::rgb(239, 68, 68),
                rgb(185, 28, 28),
            ),
            HotkeyBadge::Available => (
                if hovered {
                    Rgba::rgb(255, 255, 255)
                } else {
                    colorref_to_rgba(BG_INPUT)
                },
                if hovered {
                    Rgba::rgb(56, 189, 248)
                } else {
                    colorref_to_rgba(BORDER_INPUT)
                },
                TEXT_PRIMARY,
            ),
            HotkeyBadge::None => (
                if hovered {
                    Rgba::rgb(255, 255, 255)
                } else {
                    colorref_to_rgba(BG_INPUT)
                },
                if hovered {
                    Rgba::rgb(148, 163, 184)
                } else {
                    colorref_to_rgba(BORDER_INPUT)
                },
                TEXT_MUTED,
            ),
        }
    };

    let rad = (6.5 * u).clamp(5.0, 14.0);
    let badge_reserve = if badge != HotkeyBadge::None && !recording {
        scale_dpi(24, dpi)
    } else {
        scale_dpi(8, dpi)
    };

    {
        let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
        canvas.fill_rounded_rect(Rect::new(0, 0, w, h), rad, fill, Some(border));
        if recording {
            // Subtle inner focus ring so user knows keyboard capture is active
            canvas.fill_rounded_rect(
                Rect::new(1, 1, (w - 2).max(1), (h - 2).max(1)),
                (rad - 1.0).max(3.0),
                fill,
                Some(Rgba::new(56, 189, 248, 170)),
            );
        }

        if !recording {
            let cx = w as f32 - 13.0 * u;
            let cy = h as f32 * 0.5;
            let br = (7.6 * u).max(6.0);
            match badge {
                HotkeyBadge::Available => {
                    canvas.fill_circle(cx, cy, br, Rgba::rgb(220, 252, 231), None);
                    let stroke = (1.8 * u).max(1.4);
                    let ink = Rgba::rgb(16, 185, 129); // crisp emerald green ✓
                    canvas.draw_line_aa(
                        cx - 3.4 * u,
                        cy + 0.1 * u,
                        cx - 0.9 * u,
                        cy + 2.7 * u,
                        stroke,
                        ink,
                    );
                    canvas.draw_line_aa(
                        cx - 0.9 * u,
                        cy + 2.7 * u,
                        cx + 3.6 * u,
                        cy - 2.6 * u,
                        stroke,
                        ink,
                    );
                }
                HotkeyBadge::Unavailable => {
                    canvas.fill_circle(cx, cy, br, Rgba::rgb(254, 226, 226), None);
                    let stroke = (1.8 * u).max(1.4);
                    let ink = Rgba::rgb(239, 68, 68); // crisp rose red ✗
                    let d = 2.8 * u;
                    canvas.draw_line_aa(cx - d, cy - d, cx + d, cy + d, stroke, ink);
                    canvas.draw_line_aa(cx + d, cy - d, cx - d, cy + d, stroke, ink);
                }
                HotkeyBadge::None => {}
            }
        }
    }

    unsafe {
        let mut wide: Vec<u16> = display_text.encode_utf16().collect();
        if !wide.is_empty() {
            let old_font = SelectObject(surf.dc, font);
            SetBkMode(surf.dc, TRANSPARENT);
            SetTextColor(surf.dc, text_col);
            let mut tr = RECT {
                left: scale_dpi(9, dpi),
                top: 0,
                right: (w - badge_reserve).max(scale_dpi(20, dpi)),
                bottom: h,
            };
            DrawTextW(
                surf.dc,
                &mut wide,
                &mut tr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(surf.dc, old_font);
        }
        let _ = BitBlt(hdc, r.left, r.top, w, h, surf.dc, 0, 0, SRCCOPY);
    }
}
