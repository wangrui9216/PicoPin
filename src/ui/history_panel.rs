//! Modern Windows 11 Dark Fluent on-demand History Browser window:
//! Per-Monitor DPI V2 live scaling (`WM_DPICHANGED`), anti-aliased split dark cards,
//! dark-themed listbox, crisp HALFTONE preview stage, live-hover AA buttons,
//! and zero RAM retention on close.

use crate::geometry::{Bitmap, Rect};
use crate::history::{HistoryEntry, clear_all, history_dir, list_entries, load_bitmap};
use crate::platform::windows::clipboard::copy_bitmap_to_clipboard;
use crate::platform::windows::util::{
    current_module, load_app_icon, open_path_in_shell, style_modern_window, to_wide_null,
};
use crate::ui::theme::{
    BG_CARD, BG_WINDOW, ButtonVariant, TEXT_MUTED, TEXT_PRIMARY, active_monitor_work_and_dpi,
    apply_dark_explorer_theme, attach_hover_tracking, create_ui_font, dpi_for_window,
    draw_modern_button, paint_dark_card, scale_dpi, window_size_for_client_dpi,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Once;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, HALFTONE, HBRUSH, HDC,
    HFONT, InvalidateRect, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW,
    RedrawWindow, SRCCOPY, SelectObject, SetBkColor, SetBkMode, SetBrushOrgEx, SetStretchBltMode,
    SetTextColor, StretchDIBits, TRANSPARENT,
};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    BS_OWNERDRAW, BeginDeferWindowPos, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
    DeferWindowPos, DestroyWindow, EndDeferWindowPos, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, HMENU, IDC_ARROW, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL,
    LBN_DBLCLK, LBN_SELCHANGE, LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LoadCursorW, MINMAXINFO,
    PostMessageW, RegisterClassExW, SW_SHOW, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORLISTBOX,
    WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_NCDESTROY,
    WM_PAINT, WM_SETFONT, WM_SIZE, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_TOPMOST, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_THICKFRAME, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::PCWSTR;

pub const WM_APP_HISTORY_CLOSED: u32 = WM_APP + 40;
pub const WM_APP_HISTORY_PIN: u32 = WM_APP + 41;
pub const WM_APP_HISTORY_AI: u32 = WM_APP + 42;

const HISTORY_CLASS: &str = "PicoPinHistoryWindowClass";

const CTRL_LIST: usize = 5001;
const CTRL_BTN_PIN: usize = 5002;
const CTRL_BTN_AI: usize = 5003;
const CTRL_BTN_COPY: usize = 5004;
const CTRL_BTN_OPEN_DIR: usize = 5005;
const CTRL_BTN_CLEAR: usize = 5006;
const CTRL_STATUS: usize = 5007;

static REGISTER_HISTORY_CLASS: Once = Once::new();

pub struct HistoryActionPayload {
    pub bitmap: Bitmap,
    pub anchor_rect: Rect,
}

struct HistoryWindowState {
    controller_hwnd: HWND,
    entries: Vec<HistoryEntry>,
    preview: Option<Bitmap>,
    list_hwnd: HWND,
    btn_pin: HWND,
    btn_ai: HWND,
    btn_copy: HWND,
    btn_dir: HWND,
    btn_clear: HWND,
    status_hwnd: HWND,
    dpi: u32,
    ui_font: HFONT,
    bg_brush: HBRUSH,
    card_brush: HBRUSH,
    list_card_rect: RECT,
    preview_rect: RECT,
}

impl Drop for HistoryWindowState {
    fn drop(&mut self) {
        self.preview = None;
        unsafe {
            if !self.ui_font.is_invalid() {
                let _ = DeleteObject(self.ui_font);
            }
            for b in [self.bg_brush, self.card_brush] {
                if !b.is_invalid() {
                    let _ = DeleteObject(b);
                }
            }
        }
    }
}

impl HistoryWindowState {
    fn update_dpi(&mut self, new_dpi: u32) {
        let dpi = new_dpi.clamp(96, 288);
        if self.dpi == dpi {
            return;
        }
        let old = self.ui_font;
        self.dpi = dpi;
        self.ui_font = create_ui_font(-scale_dpi(13, dpi), 400);
        unsafe {
            for h in [
                self.list_hwnd,
                self.btn_pin,
                self.btn_ai,
                self.btn_copy,
                self.btn_dir,
                self.btn_clear,
                self.status_hwnd,
            ] {
                let _ = SendMessageW(h, WM_SETFONT, WPARAM(self.ui_font.0 as usize), LPARAM(1));
            }
            if !old.is_invalid() {
                let _ = DeleteObject(old);
            }
        }
    }

    fn refresh_list(&mut self, hwnd: HWND) {
        self.entries = list_entries();
        self.preview = None;
        unsafe {
            let _ = SendMessageW(self.list_hwnd, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
            for (i, entry) in self.entries.iter().enumerate() {
                let wide = to_wide_null(&entry.display_label(i));
                let _ = SendMessageW(
                    self.list_hwnd,
                    LB_ADDSTRING,
                    WPARAM(0),
                    LPARAM(wide.as_ptr() as isize),
                );
            }
            if !self.entries.is_empty() {
                let _ = SendMessageW(self.list_hwnd, LB_SETCURSEL, WPARAM(0), LPARAM(0));
                self.load_selected_preview(hwnd);
            } else {
                self.set_status("暂无历史截图缓存");
                let _ = InvalidateRect(hwnd, None, true);
            }
        }
    }

    fn selected_index(&self) -> Option<usize> {
        let idx = unsafe { SendMessageW(self.list_hwnd, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
        if idx >= 0 && (idx as usize) < self.entries.len() {
            Some(idx as usize)
        } else {
            None
        }
    }

    fn load_selected_preview(&mut self, hwnd: HWND) {
        self.preview = None;
        if let Some(idx) = self.selected_index() {
            let entry = &self.entries[idx];
            match load_bitmap(entry) {
                Ok(bmp) => {
                    self.set_status(&format!(
                        "{}×{} · {:.1} KB · 双击列表项可立即重新贴图",
                        bmp.width,
                        bmp.height,
                        entry.file_bytes as f64 / 1024.0
                    ));
                    self.preview = Some(bmp);
                }
                Err(e) => self.set_status(&e),
            }
        }
        unsafe {
            let _ = InvalidateRect(hwnd, Some(&self.preview_rect), true);
        }
    }

    fn set_status(&self, msg: &str) {
        let w = to_wide_null(msg);
        unsafe {
            let _ = SetWindowTextW(self.status_hwnd, PCWSTR(w.as_ptr()));
            let _ = InvalidateRect(self.status_hwnd, None, true);
        }
    }

    fn layout(&mut self, width: i32, height: i32) {
        let dpi = self.dpi.max(96);
        let pad = scale_dpi(14, dpi);
        let list_card_w = scale_dpi(258, dpi)
            .min((width - pad * 3) / 2)
            .max(scale_dpi(170, dpi));
        let bottom_h = scale_dpi(32, dpi);
        let status_h = scale_dpi(20, dpi);
        let content_h =
            (height - pad * 3 - bottom_h - status_h - scale_dpi(8, dpi)).max(scale_dpi(120, dpi));

        self.list_card_rect = RECT {
            left: pad,
            top: pad,
            right: pad + list_card_w,
            bottom: pad + content_h,
        };

        let preview_x = pad * 2 + list_card_w;
        let preview_w = (width - preview_x - pad).max(scale_dpi(120, dpi));
        self.preview_rect = RECT {
            left: preview_x,
            top: pad,
            right: preview_x + preview_w,
            bottom: pad + content_h,
        };

        let status_y = pad + content_h + scale_dpi(10, dpi);
        let btn_y = status_y + status_h + scale_dpi(8, dpi);
        let gap = scale_dpi(8, dpi);
        let inset = scale_dpi(8, dpi);

        let w_pin = scale_dpi(96, dpi);
        let w_ai = scale_dpi(92, dpi);
        let w_copy = scale_dpi(88, dpi);
        let w_dir = scale_dpi(88, dpi);
        let w_clear = scale_dpi(88, dpi);

        let x_pin = pad;
        let x_ai = x_pin + w_pin + gap;
        let x_copy = x_ai + w_ai + gap;
        let x_dir = x_copy + w_copy + gap;
        let x_clear = (width - pad - w_clear).max(x_dir + w_dir + gap);

        let items = [
            (
                self.list_hwnd,
                self.list_card_rect.left + inset,
                self.list_card_rect.top + inset,
                (list_card_w - inset * 2).max(60),
                (content_h - inset * 2).max(60),
            ),
            (
                self.status_hwnd,
                pad,
                status_y,
                (width - pad * 2).max(60),
                status_h,
            ),
            (self.btn_pin, x_pin, btn_y, w_pin, bottom_h),
            (self.btn_ai, x_ai, btn_y, w_ai, bottom_h),
            (self.btn_copy, x_copy, btn_y, w_copy, bottom_h),
            (self.btn_dir, x_dir, btn_y, w_dir, bottom_h),
            (self.btn_clear, x_clear, btn_y, w_clear, bottom_h),
        ];

        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
        unsafe {
            if let Ok(mut hdwp) = BeginDeferWindowPos(items.len() as i32) {
                let mut ok = true;
                for (ctrl, x, y, w, h) in items {
                    if let Ok(next) = DeferWindowPos(hdwp, ctrl, HWND::default(), x, y, w, h, flags)
                    {
                        hdwp = next;
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let _ = EndDeferWindowPos(hdwp);
                    return;
                }
            }
            for (ctrl, x, y, w, h) in items {
                let _ = SetWindowPos(ctrl, HWND::default(), x, y, w, h, flags);
            }
        }
    }

    fn emit_selected_to(&self, msg: u32) {
        let Some(ref bmp) = self.preview else {
            return;
        };
        let payload = Box::new(HistoryActionPayload {
            bitmap: bmp.clone(),
            anchor_rect: Rect::new(140, 120, bmp.width as i32, bmp.height as i32),
        });
        unsafe {
            let _ = PostMessageW(
                self.controller_hwnd,
                msg,
                WPARAM(0),
                LPARAM(Box::into_raw(payload) as isize),
            );
        }
    }
}

pub fn open_history_window(controller_hwnd: HWND) -> Result<HWND, String> {
    register_history_class()?;

    let (work_rect, init_dpi) = active_monitor_work_and_dpi();
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN;
    let ex_style = WS_EX_TOPMOST;
    let (win_w, win_h) = window_size_for_client_dpi(732, 448, style, ex_style, init_dpi);
    let x = work_rect.left + ((work_rect.right - work_rect.left) - win_w) / 2;
    let y = work_rect.top + ((work_rect.bottom - work_rect.top) - win_h) / 2;

    let cls = to_wide_null(HISTORY_CLASS);
    let title = to_wide_null("PicoPin · 历史截图回溯");
    let hinst = current_module();

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            win_w,
            win_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("创建历史窗口失败: {e}"))?
    };

    let dpi = dpi_for_window(hwnd);
    if dpi != init_dpi {
        let (adj_w, adj_h) = window_size_for_client_dpi(732, 448, style, ex_style, dpi);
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
    let ui_font = create_ui_font(-scale_dpi(13, dpi), 400);
    let bg_brush = unsafe { CreateSolidBrush(BG_WINDOW) };
    let card_brush = unsafe { CreateSolidBrush(BG_CARD) };

    let list_hwnd = create_child(
        hwnd,
        "LISTBOX",
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_VSCROLL
            | WS_TABSTOP
            | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32),
        CTRL_LIST,
        ui_font,
    )?;
    apply_dark_explorer_theme(list_hwnd);

    let btn_pin = create_owner_button(hwnd, "重新贴图", CTRL_BTN_PIN, ui_font)?;
    let btn_ai = create_owner_button(hwnd, "AI 解析", CTRL_BTN_AI, ui_font)?;
    let btn_copy = create_owner_button(hwnd, "复制图片", CTRL_BTN_COPY, ui_font)?;
    let btn_dir = create_owner_button(hwnd, "打开目录", CTRL_BTN_OPEN_DIR, ui_font)?;
    let btn_clear = create_owner_button(hwnd, "清空历史", CTRL_BTN_CLEAR, ui_font)?;
    let status_hwnd = create_child(
        hwnd,
        "STATIC",
        "",
        WS_CHILD | WS_VISIBLE,
        CTRL_STATUS,
        ui_font,
    )?;

    let mut state = Box::new(HistoryWindowState {
        controller_hwnd,
        entries: Vec::new(),
        preview: None,
        list_hwnd,
        btn_pin,
        btn_ai,
        btn_copy,
        btn_dir,
        btn_clear,
        status_hwnd,
        dpi,
        ui_font,
        bg_brush,
        card_brush,
        list_card_rect: RECT::default(),
        preview_rect: RECT::default(),
    });

    let mut cr = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut cr);
    }
    state.layout(cr.right - cr.left, cr.bottom - cr.top);
    state.refresh_list(hwnd);

    let ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        style_modern_window(hwnd, false, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, true);
    }
    Ok(hwnd)
}

fn register_history_class() -> Result<(), String> {
    let mut err: Option<String> = None;
    REGISTER_HISTORY_CLASS.call_once(|| {
        let cls = to_wide_null(HISTORY_CLASS);
        let hinst = current_module();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(history_wnd_proc),
            hInstance: hinst.into(),
            hIcon: load_app_icon(false),
            hIconSm: load_app_icon(true),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            hbrBackground: unsafe { CreateSolidBrush(BG_WINDOW) },
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            err = Some("RegisterClassExW failed for history window".to_string());
        }
    });
    match err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

unsafe extern "system" fn history_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HistoryWindowState };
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
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(ptr);
            let controller = boxed.controller_hwnd;
            drop(boxed);
            let _ = PostMessageW(controller, WM_APP_HISTORY_CLOSED, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize = POINT {
                x: scale_dpi(560, state.dpi),
                y: scale_dpi(360, state.dpi),
            };
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            state.update_dpi(new_dpi);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let mut cr = RECT::default();
                let _ = GetClientRect(hwnd, &mut cr);
                state.layout(cr.right - cr.left, cr.bottom - cr.top);
                let _ = RedrawWindow(
                    hwnd,
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                );
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as i32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as i32;
            state.layout(w, h);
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
        WM_DRAWITEM => {
            let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            let variant = match dis.CtlID as usize {
                CTRL_BTN_PIN => ButtonVariant::Primary,
                CTRL_BTN_AI => ButtonVariant::Chip,
                CTRL_BTN_CLEAR => ButtonVariant::Danger,
                _ => ButtonVariant::Secondary,
            };
            unsafe {
                draw_modern_button(dis, variant, state.ui_font, BG_WINDOW);
            }
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut c_void);
            unsafe {
                SetTextColor(hdc, TEXT_MUTED);
                SetBkColor(hdc, BG_WINDOW);
            }
            LRESULT(state.bg_brush.0 as isize)
        }
        WM_CTLCOLORLISTBOX => {
            let hdc = HDC(wparam.0 as *mut c_void);
            unsafe {
                SetTextColor(hdc, TEXT_PRIMARY);
                SetBkColor(hdc, BG_CARD);
            }
            LRESULT(state.card_brush.0 as isize)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut cr = RECT::default();
            let pr = state.preview_rect;
            let pad = scale_dpi(24, state.dpi);
            unsafe {
                let _ = GetClientRect(hwnd, &mut cr);
                let _ = FillRect(hdc, &cr, state.bg_brush);
                paint_dark_card(hdc, state.list_card_rect, state.dpi);
                paint_dark_card(hdc, pr, state.dpi);

                if let Some(ref bmp) = state.preview {
                    let avail_w = (pr.right - pr.left - pad).max(1) as f32;
                    let avail_h = (pr.bottom - pr.top - pad).max(1) as f32;
                    let scale = (avail_w / bmp.width as f32)
                        .min(avail_h / bmp.height as f32)
                        .min(1.0);
                    let dw = ((bmp.width as f32) * scale).round().max(1.0) as i32;
                    let dh = ((bmp.height as f32) * scale).round().max(1.0) as i32;
                    let dx = pr.left + (pr.right - pr.left - dw) / 2;
                    let dy = pr.top + (pr.bottom - pr.top - dh) / 2;

                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: bmp.width as i32,
                            biHeight: -(bmp.height as i32),
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    SetStretchBltMode(hdc, HALFTONE);
                    let _ = SetBrushOrgEx(hdc, 0, 0, None);
                    StretchDIBits(
                        hdc,
                        dx,
                        dy,
                        dw,
                        dh,
                        0,
                        0,
                        bmp.width as i32,
                        bmp.height as i32,
                        Some(bmp.bgra.as_ptr().cast()),
                        &bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                } else {
                    let old_font = SelectObject(hdc, state.ui_font);
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, TEXT_MUTED);
                    let mut tr = pr;
                    let mut label: Vec<u16> = "选择左侧条目以预览截图".encode_utf16().collect();
                    DrawTextW(
                        hdc,
                        &mut label,
                        &mut tr,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    SelectObject(hdc, old_font);
                }

                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let notify = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                CTRL_LIST if notify == LBN_SELCHANGE => {
                    state.load_selected_preview(hwnd);
                }
                CTRL_LIST if notify == LBN_DBLCLK => {
                    state.emit_selected_to(WM_APP_HISTORY_PIN);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
                CTRL_BTN_PIN => {
                    state.emit_selected_to(WM_APP_HISTORY_PIN);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
                CTRL_BTN_AI => {
                    state.emit_selected_to(WM_APP_HISTORY_AI);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
                CTRL_BTN_COPY => {
                    if let Some(ref bmp) = state.preview {
                        if let Err(e) = copy_bitmap_to_clipboard(hwnd, bmp) {
                            state.set_status(&format!("复制失败: {e}"));
                        } else {
                            state.set_status("已复制到剪贴板 ✓");
                        }
                    }
                }
                CTRL_BTN_OPEN_DIR => {
                    let dir = history_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    open_path_in_shell(&dir);
                }
                CTRL_BTN_CLEAR => {
                    let n = clear_all();
                    state.refresh_list(hwnd);
                    state.set_status(&format!("已清理 {n} 条历史缓存"));
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn create_owner_button(parent: HWND, text: &str, id: usize, font: HFONT) -> Result<HWND, String> {
    let h = create_child(
        parent,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
        id,
        font,
    )?;
    attach_hover_tracking(h);
    Ok(h)
}

fn create_child(
    parent: HWND,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    id: usize,
    font: HFONT,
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
            0,
            0,
            100,
            24,
            parent,
            HMENU(id as *mut c_void),
            hinst,
            None,
        )
        .map_err(|e| format!("Create history child {class} failed: {e}"))?
    };
    unsafe {
        let _ = SendMessageW(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    }
    Ok(child)
}
