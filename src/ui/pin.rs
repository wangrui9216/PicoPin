//! Borderless always-on-top desktop pin windows (`F3`) with zero duplicate bitmap copies,
//! smooth HALFTONE zoom, Ctrl+Wheel opacity, drag-without-Aero-snap, native zero-memory
//! Windows.Media.Ocr in-place text selection, WeChat-style in-place overlay translation with
//! sleek integrated bottom toolbar, strict user-controlled copying (zero auto-copy), context menu,
//! and instant memory drop on close.

use crate::ai::winhttp_client::{CancelToken, stream_batch_translation};
use crate::config::AppConfig;
use crate::geometry::{Bitmap, Rect};
use crate::ocr::OcrOutput;
use crate::ocr::windows_ocr::recognize_bitmap;
use crate::platform::windows::capture::DibSurface;
use crate::platform::windows::clipboard::{
    copy_bitmap_to_clipboard, copy_text_to_clipboard, save_png_with_dialog,
};
use crate::platform::windows::util::{
    current_module, is_windows_11, style_modern_window, to_wide_null,
};
use crate::ui::canvas::{Canvas, Rgba};
use crate::ui::theme::{
    ACCENT_CYAN, TEXT_MUTED, TEXT_PRIMARY, create_ui_font, dpi_for_window, monitor_work_and_dpi_at,
    rgb, scale_dpi,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Once};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT,
    DT_CENTER, DT_EDITCONTROL, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
    DeleteObject, DrawTextW, EndPaint, HALFTONE, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetBrushOrgEx, SetStretchBltMode, SetTextColor,
    StretchDIBits, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F2, VK_LEFT, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, GWLP_USERDATA, GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    HWND_TOPMOST, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, KillTimer, LWA_ALPHA, LoadCursorW,
    MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassExW, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_RIGHTBUTTON, TPM_TOPALIGN,
    TrackPopupMenu, WM_APP, WM_COMMAND, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;

pub const WM_APP_PIN_CLOSED: u32 = WM_APP + 20;
pub const WM_APP_PIN_AI_REQUEST: u32 = WM_APP + 21;
pub const WM_APP_PIN_CLOSE_ALL: u32 = WM_APP + 22;
pub const WM_APP_PIN_TOAST: u32 = WM_APP + 23;
const WM_PIN_OCR_RESULT: u32 = WM_APP + 24;
pub const WM_APP_PIN_TRANSLATE_REQUEST: u32 = WM_APP + 25;
const WM_PIN_TRANSLATE_EVENT: u32 = WM_APP + 26;

const PIN_CLASS: &str = "PicoPinPinnedWindowClass";
const TOAST_TIMER_ID: usize = 9001;
const COPY_FLASH_TIMER_ID: usize = 9002;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const PIN_MENU_OCR: usize = 3000;
const PIN_MENU_AI: usize = 3001;
const PIN_MENU_TRANSLATE: usize = 3009;
const PIN_MENU_COPY_TRANS_TEXT: usize = 3010;
const PIN_MENU_COPY_TRANS_IMG: usize = 3011;
const PIN_MENU_TOGGLE_TRANS: usize = 3012;
const PIN_MENU_COPY: usize = 3002;
const PIN_MENU_COPY_OCR: usize = 3008;
const PIN_MENU_SAVE: usize = 3003;
const PIN_MENU_RESET_ZOOM: usize = 3004;
const PIN_MENU_RESET_OPACITY: usize = 3005;
const PIN_MENU_CLOSE: usize = 3006;
const PIN_MENU_CLOSE_ALL: usize = 3007;
const PIN_MENU_LANG_BASE: usize = 3100;

const QUICK_TRANSLATE_LANGS: [&str; 8] = [
    "中文",
    "English",
    "日本語",
    "한국어",
    "Français",
    "Deutsch",
    "Español",
    "Русский",
];

static REGISTER_PIN_CLASS: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinInitMode {
    Normal,
    AutoOcr,
    AutoTranslate,
}

#[derive(Clone, Copy)]
struct PinMenuFlags {
    ocr_active: bool,
    has_ocr: bool,
    has_translation: bool,
    show_translation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FooterBtnKind {
    LangSelect,
    ToggleOriginal,
    CopyText,
    CopyImage,
    SaveImage,
    SwitchToTranslate,
    Close,
}

#[derive(Clone, Copy)]
struct FooterBtn {
    kind: FooterBtnKind,
    rect: Rect,
}

pub struct PinAiPayload {
    pub bitmap: Bitmap,
    pub anchor_rect: Rect,
}

pub struct PinToastPayload {
    pub title: String,
    pub message: String,
}

struct OcrMessage {
    result: Result<OcrOutput, String>,
}

#[derive(Clone)]
struct TranslatedBlock {
    rect: Rect,
    line_height: i32,
    translated_text: Option<String>,
    bg_rgba: Rgba,
    bg_noisy: bool,
    fg_color: COLORREF,
}

enum TranslateEvent {
    BlocksReady {
        blocks: Vec<TranslatedBlock>,
        target_lang: String,
    },
    BlockTranslated {
        index: usize,
        text: String,
    },
    Done {
        translated_count: usize,
    },
    FallbackToVisionPanel,
    Error(String),
}

struct TranslateMessage {
    req_id: u64,
    event: TranslateEvent,
}

struct PinWindowState {
    controller_hwnd: HWND,
    bitmap: Bitmap,
    scale: f32,
    dpi: u32,
    opacity: u8,
    show_border: bool,
    focused: bool,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    // Layout geometry (image region + optional WeChat-style bottom bar)
    img_offset_x: i32,
    img_draw_w: i32,
    img_draw_h: i32,
    footer_bar_h: i32,
    footer_buttons: Vec<FooterBtn>,
    hovered_footer_btn: Option<FooterBtnKind>,
    copy_flash_label: Option<&'static str>,
    ui_font: HFONT,
    small_font: HFONT,
    // Native zero-memory OCR state (never auto-copies; user chooses when to copy)
    ocr_active: bool,
    ocr_loading: bool,
    ocr_output: Option<OcrOutput>,
    ocr_selected_indices: Vec<usize>,
    ocr_selecting: bool,
    ocr_anchor_img: (i32, i32),
    ocr_drag_img_rect: Option<Rect>,
    hover_over_ocr_word: bool,
    // WeChat-style in-place overlay translation state (never auto-copies)
    translate_mode_active: bool,
    translate_loading: bool,
    translate_show_overlay: bool,
    translate_lang: String,
    translate_blocks: Vec<TranslatedBlock>,
    translate_selected_indices: Vec<usize>,
    translate_hover_idx: Option<usize>,
    translate_selecting: bool,
    translate_anchor_img: (i32, i32),
    translate_drag_img_rect: Option<Rect>,
    translate_req_id: u64,
    translate_cancel: Option<Arc<CancelToken>>,
    translate_status_hint: String,
    status_badge: Option<String>,
}

impl Drop for PinWindowState {
    fn drop(&mut self) {
        if let Some(cancel) = self.translate_cancel.take() {
            cancel.cancel();
        }
        unsafe {
            for f in [self.ui_font, self.small_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
        }
    }
}

impl PinWindowState {
    fn has_footer_bar(&self) -> bool {
        self.translate_mode_active || self.ocr_active || self.ocr_loading
    }

    fn compute_layout_metrics(&self) -> (i32, i32, i32, i32, i32, i32) {
        let img_w = ((self.bitmap.width as f32) * self.scale).round().max(24.0) as i32;
        let img_h = ((self.bitmap.height as f32) * self.scale).round().max(24.0) as i32;
        let dpi = self.dpi.max(96);
        if !self.has_footer_bar() {
            return (img_w, img_h, 0, img_w, img_h, 0);
        }
        let bar_h = scale_dpi(42, dpi);
        let min_w = if self.translate_mode_active {
            scale_dpi(420, dpi)
        } else {
            scale_dpi(310, dpi)
        };
        let win_w = img_w.max(min_w);
        let win_h = img_h + bar_h;
        let img_offset_x = (win_w - img_w) / 2;
        (win_w, win_h, img_offset_x, img_w, img_h, bar_h)
    }

    fn rebuild_footer_buttons(&mut self, win_w: i32, img_h: i32, bar_h: i32) {
        self.footer_buttons.clear();
        if bar_h <= 0 {
            return;
        }
        let dpi = self.dpi.max(96);
        let s = |px: i32| scale_dpi(px, dpi);
        let pad_x = s(10);
        let gap = s(6);
        let btn_h = s(26);
        let by = img_h + (bar_h - btn_h) / 2;

        if self.translate_mode_active {
            // Left: language selector pill ("中文 ▾")
            let lang_w = s(76);
            self.footer_buttons.push(FooterBtn {
                kind: FooterBtnKind::LangSelect,
                rect: Rect::new(pad_x, by, lang_w, btn_h),
            });

            // Right-to-left crisp WeChat action buttons
            let close_w = s(26);
            let save_w = s(44);
            let copy_img_w = s(58);
            let copy_txt_w = s(68);
            let orig_w = s(64);

            let mut rx = win_w - pad_x;
            let push_right =
                |btns: &mut Vec<FooterBtn>, rx: &mut i32, w: i32, kind: FooterBtnKind| {
                    *rx -= w;
                    btns.push(FooterBtn {
                        kind,
                        rect: Rect::new(*rx, by, w, btn_h),
                    });
                    *rx -= gap;
                };
            push_right(
                &mut self.footer_buttons,
                &mut rx,
                close_w,
                FooterBtnKind::Close,
            );
            push_right(
                &mut self.footer_buttons,
                &mut rx,
                save_w,
                FooterBtnKind::SaveImage,
            );
            push_right(
                &mut self.footer_buttons,
                &mut rx,
                copy_img_w,
                FooterBtnKind::CopyImage,
            );
            push_right(
                &mut self.footer_buttons,
                &mut rx,
                copy_txt_w,
                FooterBtnKind::CopyText,
            );
            push_right(
                &mut self.footer_buttons,
                &mut rx,
                orig_w,
                FooterBtnKind::ToggleOriginal,
            );
        } else {
            // OCR bottom bar: right-aligned [复制全文/选中] [翻译] [✕]
            let close_w = s(26);
            let trans_w = s(48);
            let copy_w = s(72);

            let mut rx = win_w - pad_x;
            rx -= close_w;
            self.footer_buttons.push(FooterBtn {
                kind: FooterBtnKind::Close,
                rect: Rect::new(rx, by, close_w, btn_h),
            });
            rx -= gap + trans_w;
            self.footer_buttons.push(FooterBtn {
                kind: FooterBtnKind::SwitchToTranslate,
                rect: Rect::new(rx, by, trans_w, btn_h),
            });
            rx -= gap + copy_w;
            self.footer_buttons.push(FooterBtn {
                kind: FooterBtnKind::CopyText,
                rect: Rect::new(rx, by, copy_w, btn_h),
            });
        }
    }

    fn sync_window_layout(&mut self, hwnd: HWND) {
        let (win_w, win_h, off_x, img_w, img_h, bar_h) = self.compute_layout_metrics();
        self.img_offset_x = off_x;
        self.img_draw_w = img_w;
        self.img_draw_h = img_h;
        self.footer_bar_h = bar_h;
        self.rebuild_footer_buttons(win_w, img_h, bar_h);

        let mut wr = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut wr).is_ok() } {
            let cur_w = wr.right - wr.left;
            let cur_h = wr.bottom - wr.top;
            if cur_w != win_w || cur_h != win_h {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        wr.left,
                        wr.top,
                        win_w,
                        win_h,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    fn hit_test_footer(&self, cx: i32, cy: i32) -> Option<FooterBtnKind> {
        if self.footer_bar_h <= 0 || cy < self.img_draw_h {
            return None;
        }
        self.footer_buttons
            .iter()
            .find(|b| b.rect.contains(cx, cy))
            .map(|b| b.kind)
    }

    fn point_in_image_area(&self, cx: i32, cy: i32) -> bool {
        cx >= self.img_offset_x
            && cx < self.img_offset_x + self.img_draw_w
            && cy >= 0
            && cy < self.img_draw_h
    }

    fn client_to_img(&self, cx: i32, cy: i32) -> (i32, i32) {
        let ix = (((cx - self.img_offset_x) as f32) / self.scale)
            .floor()
            .clamp(0.0, self.bitmap.width.saturating_sub(1) as f32) as i32;
        let iy = ((cy as f32) / self.scale)
            .floor()
            .clamp(0.0, self.bitmap.height.saturating_sub(1) as f32) as i32;
        (ix, iy)
    }

    fn img_rect_to_client(&self, r: Rect) -> RECT {
        RECT {
            left: self.img_offset_x + ((r.x as f32) * self.scale).floor() as i32,
            top: ((r.y as f32) * self.scale).floor() as i32,
            right: self.img_offset_x + ((r.right() as f32) * self.scale).ceil() as i32,
            bottom: ((r.bottom() as f32) * self.scale).ceil() as i32,
        }
    }

    fn apply_opacity(&self, hwnd: HWND) {
        let alpha = ((self.opacity.clamp(20, 100) as u16 * 255) / 100) as u8;
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }

    fn set_temp_badge(&mut self, hwnd: HWND, text: String) {
        self.status_badge = Some(text);
        unsafe {
            let _ = SetTimer(hwnd, TOAST_TIMER_ID, 2000, None);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    fn flash_copy_feedback(&mut self, hwnd: HWND, label: &'static str) {
        self.copy_flash_label = Some(label);
        unsafe {
            let _ = SetTimer(hwnd, COPY_FLASH_TIMER_ID, 1500, None);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    fn has_any_translated_block(&self) -> bool {
        self.translate_blocks
            .iter()
            .any(|b| b.translated_text.is_some())
    }

    fn translated_block_at(&self, ix: i32, iy: i32) -> Option<usize> {
        self.translate_blocks.iter().position(|b| {
            b.translated_text.is_some()
                && ix >= b.rect.x - 4
                && ix <= b.rect.right() + 4
                && iy >= b.rect.y - 3
                && iy <= b.rect.bottom() + 3
        })
    }

    fn hit_translated_blocks(&self, region: Rect) -> Vec<usize> {
        self.translate_blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let r = b.rect;
                (b.translated_text.is_some()
                    && !r.is_empty()
                    && r.x < region.right()
                    && r.right() > region.x
                    && r.y < region.bottom()
                    && r.bottom() > region.y)
                    .then_some(i)
            })
            .collect()
    }

    /// Explicitly copies translated text ONLY when triggered by user button click or `Ctrl+C`.
    fn copy_translated_text(&mut self, hwnd: HWND, all_override: bool) -> bool {
        if !self.has_any_translated_block() {
            return false;
        }
        let text = if !all_override && !self.translate_selected_indices.is_empty() {
            let mut sorted = self.translate_selected_indices.clone();
            sorted.sort_unstable();
            sorted.dedup();
            sorted
                .into_iter()
                .filter_map(|i| {
                    self.translate_blocks
                        .get(i)
                        .and_then(|b| b.translated_text.as_deref())
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            self.translate_blocks
                .iter()
                .filter_map(|b| b.translated_text.as_deref())
                .collect::<Vec<_>>()
                .join("\n")
        };
        if text.trim().is_empty() {
            return false;
        }
        if copy_text_to_clipboard(hwnd, &text).is_ok() {
            self.flash_copy_feedback(hwnd, "已复制 ✓");
        }
        true
    }

    /// Renders a native-resolution bitmap with the translated overlay cleanly baked onto it
    /// (excluding the bottom action toolbar and preserving original transparent corner alpha).
    fn render_composited_bitmap(&self) -> Bitmap {
        if !self.translate_show_overlay || !self.has_any_translated_block() {
            return self.bitmap.clone();
        }
        let w = self.bitmap.width;
        let h = self.bitmap.height;
        let Ok(mut surf) = DibSurface::new_blank(w, h) else {
            return self.bitmap.clone();
        };
        surf.pixels_mut().copy_from_slice(&self.bitmap.bgra);
        draw_translated_blocks_on_surface(
            &mut surf,
            &self.translate_blocks,
            1.0,
            0,
            w as i32,
            h as i32,
            &[],
            None,
        );
        let mut out_bgra = surf.pixels().to_vec();
        for (dst, src) in out_bgra
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.bitmap.bgra.as_chunks::<4>().0.iter())
        {
            dst[3] = src[3];
        }
        Bitmap::new(w, h, out_bgra).unwrap_or_else(|| self.bitmap.clone())
    }

    /// Starts WeChat-style in-place overlay translation (with optional target language override).
    /// Never writes to clipboard automatically — user decides when/what to copy.
    fn trigger_inplace_translate(&mut self, hwnd: HWND, lang_override: Option<String>) {
        if let Some(cancel) = self.translate_cancel.take() {
            cancel.cancel();
        }
        self.ocr_active = false;
        self.ocr_loading = false;
        self.translate_mode_active = true;
        self.translate_req_id = self.translate_req_id.wrapping_add(1);
        let req_id = self.translate_req_id;
        let cancel = CancelToken::new();
        self.translate_cancel = Some(Arc::clone(&cancel));
        self.translate_loading = true;
        self.translate_show_overlay = true;
        self.translate_blocks.clear();
        self.translate_selected_indices.clear();
        self.translate_hover_idx = None;
        self.status_badge = None;

        let cfg = AppConfig::reload_from_disk().ai;
        let target_lang = lang_override.unwrap_or_else(|| {
            if cfg.translate_lang.trim().is_empty() {
                "中文".to_string()
            } else {
                cfg.translate_lang.clone()
            }
        });
        self.translate_lang = target_lang.clone();
        self.translate_status_hint = "识别中...".to_string();
        self.sync_window_layout(hwnd);
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }

        let hwnd_raw = hwnd.0 as usize;
        let bmp_clone = self.bitmap.clone();

        std::thread::spawn(move || {
            let ocr = match recognize_bitmap(&bmp_clone) {
                Ok(o) => o,
                Err(_) => {
                    post_translate_event(hwnd_raw, req_id, TranslateEvent::FallbackToVisionPanel);
                    return;
                }
            };
            if cancel.is_cancelled() {
                return;
            }
            let raw_blocks = ocr.group_into_blocks();
            if raw_blocks.is_empty() {
                drop(bmp_clone);
                post_translate_event(hwnd_raw, req_id, TranslateEvent::FallbackToVisionPanel);
                return;
            }

            let mut prepared: Vec<TranslatedBlock> = Vec::with_capacity(raw_blocks.len());
            let mut source_texts: Vec<String> = Vec::with_capacity(raw_blocks.len());
            for blk in raw_blocks {
                let (bg_rgba, bg_noisy, fg_color) = sample_block_colors(&bmp_clone, blk.rect);
                source_texts.push(blk.text.clone());
                prepared.push(TranslatedBlock {
                    rect: blk.rect,
                    line_height: blk.line_height,
                    translated_text: None,
                    bg_rgba,
                    bg_noisy,
                    fg_color,
                });
            }
            drop(bmp_clone);

            post_translate_event(
                hwnd_raw,
                req_id,
                TranslateEvent::BlocksReady {
                    blocks: prepared,
                    target_lang: target_lang.clone(),
                },
            );

            let res = stream_batch_translation(
                &cfg,
                &source_texts,
                &target_lang,
                &cancel,
                |idx, text| {
                    if !cancel.is_cancelled() {
                        post_translate_event(
                            hwnd_raw,
                            req_id,
                            TranslateEvent::BlockTranslated { index: idx, text },
                        );
                    }
                },
            );
            if cancel.is_cancelled() {
                return;
            }
            match res {
                Ok(count) => post_translate_event(
                    hwnd_raw,
                    req_id,
                    TranslateEvent::Done {
                        translated_count: count,
                    },
                ),
                Err(msg) => post_translate_event(hwnd_raw, req_id, TranslateEvent::Error(msg)),
            }
        });
    }

    fn notify_controller_toast(&self, title: &str, message: &str) {
        let payload = Box::new(PinToastPayload {
            title: title.to_string(),
            message: message.to_string(),
        });
        unsafe {
            let _ = PostMessageW(
                self.controller_hwnd,
                WM_APP_PIN_TOAST,
                WPARAM(0),
                LPARAM(Box::into_raw(payload) as isize),
            );
        }
    }

    /// Triggers native zero-memory Windows OCR for in-place text selection.
    /// Never auto-copies to clipboard — leaves full copy control to the user!
    fn trigger_ocr(&mut self, hwnd: HWND) {
        self.translate_mode_active = false;
        self.translate_show_overlay = false;
        if let Some(cancel) = self.translate_cancel.take() {
            cancel.cancel();
        }
        self.translate_loading = false;

        if self.ocr_output.is_some() {
            self.ocr_active = !self.ocr_active;
            self.ocr_selected_indices.clear();
            self.ocr_drag_img_rect = None;
            self.sync_window_layout(hwnd);
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return;
        }

        if self.ocr_loading {
            return;
        }
        self.ocr_loading = true;
        self.status_badge = None;
        self.sync_window_layout(hwnd);
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }

        let hwnd_raw = hwnd.0 as usize;
        let bmp_clone = self.bitmap.clone();
        std::thread::spawn(move || {
            let result = recognize_bitmap(&bmp_clone);
            drop(bmp_clone);
            let payload = Box::into_raw(Box::new(OcrMessage { result }));
            let target = HWND(hwnd_raw as *mut c_void);
            let res = unsafe {
                PostMessageW(
                    target,
                    WM_PIN_OCR_RESULT,
                    WPARAM(0),
                    LPARAM(payload as isize),
                )
            };
            if res.is_err() {
                unsafe {
                    drop(Box::from_raw(payload));
                }
            }
        });
    }

    /// Explicitly copies selected (or all) OCR text ONLY when user clicks Copy or presses `Ctrl+C`.
    fn copy_selected_or_all_ocr(&mut self, hwnd: HWND) -> bool {
        let Some(ref out) = self.ocr_output else {
            return false;
        };
        let text = if !self.ocr_selected_indices.is_empty() {
            out.extract_text_for_indices(&self.ocr_selected_indices)
        } else {
            out.full_text.clone()
        };
        if text.is_empty() {
            return false;
        }
        if copy_text_to_clipboard(hwnd, &text).is_ok() {
            self.flash_copy_feedback(hwnd, "已复制 ✓");
        }
        true
    }

    fn request_ai_analysis(&self, hwnd: HWND, msg_id: u32) {
        let mut wr = RECT::default();
        let anchor_rect = if unsafe { GetWindowRect(hwnd, &mut wr).is_ok() } {
            Rect::new(wr.left, wr.top, wr.right - wr.left, wr.bottom - wr.top)
        } else {
            Rect::new(100, 100, self.img_draw_w, self.img_draw_h)
        };
        let payload = Box::new(PinAiPayload {
            bitmap: self.bitmap.clone(),
            anchor_rect,
        });
        unsafe {
            let _ = PostMessageW(
                self.controller_hwnd,
                msg_id,
                WPARAM(0),
                LPARAM(Box::into_raw(payload) as isize),
            );
        }
    }

    fn paint_full(&self, hdc: windows::Win32::Graphics::Gdi::HDC, win_w: i32, win_h: i32) {
        let Ok(mut surf) = DibSurface::new_blank(win_w as u32, win_h as u32) else {
            return;
        };

        // Soft alabaster surface (visible around narrow screenshots and behind footer bar)
        for px in surf.pixels_mut().as_chunks_mut::<4>().0 {
            px[0] = 252;
            px[1] = 250;
            px[2] = 248;
            px[3] = 255;
        }

        // 1. Draw the screenshot bitmap cleanly in its display area
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.bitmap.width as i32,
                biHeight: -(self.bitmap.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        unsafe {
            SetStretchBltMode(surf.dc, HALFTONE);
            let _ = SetBrushOrgEx(surf.dc, 0, 0, None);
            StretchDIBits(
                surf.dc,
                self.img_offset_x,
                0,
                self.img_draw_w.max(1),
                self.img_draw_h.max(1),
                0,
                0,
                self.bitmap.width as i32,
                self.bitmap.height as i32,
                Some(self.bitmap.bgra.as_ptr().cast()),
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }

        // 2. WeChat-style in-place translated blocks OR native OCR highlights
        if self.translate_mode_active
            && self.translate_show_overlay
            && self.has_any_translated_block()
        {
            draw_translated_blocks_on_surface(
                &mut surf,
                &self.translate_blocks,
                self.scale,
                self.img_offset_x,
                self.img_draw_w,
                self.img_draw_h,
                &self.translate_selected_indices,
                self.translate_hover_idx,
            );
            if let Some(drag_img) = self.translate_drag_img_rect {
                let dr = self.img_rect_to_client(drag_img);
                let mut canvas = Canvas::new(surf.pixels_mut(), win_w, win_h);
                canvas.stroke_rounded_rect(
                    Rect::new(dr.left, dr.top, dr.right - dr.left, dr.bottom - dr.top),
                    2.0,
                    1.5,
                    Rgba::rgb(2, 132, 199),
                );
            }
        } else if self.ocr_active
            && let Some(ref out) = self.ocr_output
        {
            draw_ocr_overlays_on_surface(&mut surf, self, out);
        }

        // 3. Sleek WeChat-style bottom floating toolbar (zero overlap with screenshot!)
        if self.footer_bar_h > 0 {
            self.paint_footer_bar(&mut surf, win_w, win_h);
        }

        // 4. Optional temporary toast badge (only when no footer bar is shown)
        if self.footer_bar_h == 0
            && let Some(ref badge) = self.status_badge
        {
            draw_pin_badge(&mut surf, win_w, win_h, badge);
        }

        // 5. Crisp hairline border around Pin window
        if self.show_border {
            let border_col = if self.translate_mode_active {
                Rgba::rgb(14, 165, 233)
            } else if self.ocr_active {
                Rgba::rgb(20, 184, 166)
            } else if self.focused {
                Rgba::rgb(56, 189, 248)
            } else {
                Rgba::rgb(203, 213, 225)
            };
            let mut canvas = Canvas::new(surf.pixels_mut(), win_w, win_h);
            canvas.stroke_rounded_rect(Rect::new(0, 0, win_w, win_h), 1.0, 1.4, border_col);
        }

        unsafe {
            let _ = BitBlt(hdc, 0, 0, win_w, win_h, surf.dc, 0, 0, SRCCOPY);
        }
    }

    fn paint_footer_bar(&self, surf: &mut DibSurface, win_w: i32, win_h: i32) {
        let dpi = self.dpi.max(96);
        let u = dpi as f32 / 96.0;
        let bar_top = self.img_draw_h;

        // Crisp pure white bar background + top hairline divider
        {
            let mut canvas = Canvas::new(surf.pixels_mut(), win_w, win_h);
            canvas.fill_rounded_rect(
                Rect::new(0, bar_top, win_w, self.footer_bar_h),
                0.0,
                Rgba::rgb(255, 255, 255),
                None,
            );
            canvas.draw_line_aa(
                0.0,
                bar_top as f32 + 0.5,
                win_w as f32,
                bar_top as f32 + 0.5,
                1.0,
                Rgba::rgb(226, 232, 240),
            );

            for btn in &self.footer_buttons {
                let hovered = self.hovered_footer_btn == Some(btn.kind);
                let (fill, border) = match btn.kind {
                    FooterBtnKind::LangSelect => (
                        if hovered {
                            Rgba::rgb(224, 242, 254)
                        } else {
                            Rgba::rgb(240, 249, 255)
                        },
                        Some(Rgba::rgb(186, 230, 253)),
                    ),
                    FooterBtnKind::ToggleOriginal => {
                        let viewing_orig = !self.translate_show_overlay;
                        if viewing_orig {
                            (Rgba::rgb(224, 242, 254), Some(Rgba::rgb(2, 132, 199)))
                        } else if hovered {
                            (Rgba::rgb(241, 245, 249), Some(Rgba::rgb(203, 213, 225)))
                        } else {
                            (Rgba::rgb(248, 250, 252), Some(Rgba::rgb(226, 232, 240)))
                        }
                    }
                    FooterBtnKind::CopyText => {
                        if self.copy_flash_label.is_some() {
                            (Rgba::rgb(220, 252, 231), Some(Rgba::rgb(16, 185, 129)))
                        } else if hovered {
                            (Rgba::rgb(14, 165, 233), Some(Rgba::rgb(2, 132, 199)))
                        } else {
                            (Rgba::rgb(2, 132, 199), Some(Rgba::rgb(2, 132, 199)))
                        }
                    }
                    FooterBtnKind::Close => {
                        if hovered {
                            (Rgba::rgb(254, 226, 226), Some(Rgba::rgb(252, 165, 165)))
                        } else {
                            (Rgba::rgb(248, 250, 252), None)
                        }
                    }
                    _ => (
                        if hovered {
                            Rgba::rgb(241, 245, 249)
                        } else {
                            Rgba::rgb(248, 250, 252)
                        },
                        Some(Rgba::rgb(226, 232, 240)),
                    ),
                };
                canvas.fill_rounded_rect(btn.rect, 6.0 * u, fill, border);
            }
        }

        // Draw crisp labels on buttons + left status cue
        unsafe {
            SetBkMode(surf.dc, TRANSPARENT);
            let old_f = SelectObject(surf.dc, self.small_font);

            // Status hint text inside the open left space
            let left_status: String = if self.translate_mode_active {
                if self.translate_loading {
                    self.translate_status_hint.clone()
                } else if !self.translate_selected_indices.is_empty() {
                    format!("已选 {} 处", self.translate_selected_indices.len())
                } else {
                    String::new()
                }
            } else if self.ocr_loading {
                "正在识别文字...".to_string()
            } else if !self.ocr_selected_indices.is_empty() {
                let count = self
                    .ocr_output
                    .as_ref()
                    .map(|o| {
                        o.extract_text_for_indices(&self.ocr_selected_indices)
                            .chars()
                            .count()
                    })
                    .unwrap_or(0);
                format!("已选中 {count} 字")
            } else if let Some(ref out) = self.ocr_output {
                if out.is_empty() {
                    "未检测到文字".to_string()
                } else {
                    format!("已识别 {} 字 · 可拖选", out.full_text.chars().count())
                }
            } else {
                String::new()
            };

            if !left_status.is_empty() {
                let status_x = if self.translate_mode_active {
                    self.footer_buttons
                        .first()
                        .map(|b| b.rect.right() + scale_dpi(8, dpi))
                        .unwrap_or(scale_dpi(10, dpi))
                } else {
                    scale_dpi(12, dpi)
                };
                let right_limit = self
                    .footer_buttons
                    .iter()
                    .filter(|b| b.kind != FooterBtnKind::LangSelect)
                    .map(|b| b.rect.x)
                    .min()
                    .unwrap_or(win_w)
                    - scale_dpi(6, dpi);
                if right_limit > status_x + scale_dpi(24, dpi) {
                    SetTextColor(surf.dc, TEXT_MUTED);
                    let mut wide: Vec<u16> = left_status.encode_utf16().collect();
                    let mut tr = RECT {
                        left: status_x,
                        top: bar_top,
                        right: right_limit,
                        bottom: bar_top + self.footer_bar_h,
                    };
                    DrawTextW(
                        surf.dc,
                        &mut wide,
                        &mut tr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
            }

            // Button captions
            for btn in &self.footer_buttons {
                let hovered = self.hovered_footer_btn == Some(btn.kind);
                let (label, col): (String, COLORREF) = match btn.kind {
                    FooterBtnKind::LangSelect => {
                        (format!("{} ▾", self.translate_lang), ACCENT_CYAN)
                    }
                    FooterBtnKind::ToggleOriginal => {
                        if self.translate_show_overlay {
                            ("查看原图".to_string(), TEXT_PRIMARY)
                        } else {
                            ("查看译文".to_string(), ACCENT_CYAN)
                        }
                    }
                    FooterBtnKind::CopyText => {
                        if let Some(flash) = self.copy_flash_label {
                            (flash.to_string(), rgb(5, 150, 105))
                        } else if self.translate_mode_active {
                            let lbl = if !self.translate_selected_indices.is_empty() {
                                "复制选中"
                            } else {
                                "复制译文"
                            };
                            (lbl.to_string(), rgb(255, 255, 255))
                        } else {
                            let lbl = if !self.ocr_selected_indices.is_empty() {
                                "复制选中"
                            } else {
                                "复制全文"
                            };
                            (lbl.to_string(), rgb(255, 255, 255))
                        }
                    }
                    FooterBtnKind::CopyImage => ("复制图".to_string(), TEXT_PRIMARY),
                    FooterBtnKind::SaveImage => ("保存".to_string(), TEXT_PRIMARY),
                    FooterBtnKind::SwitchToTranslate => ("翻译".to_string(), ACCENT_CYAN),
                    FooterBtnKind::Close => (
                        "✕".to_string(),
                        if hovered {
                            rgb(225, 29, 72)
                        } else {
                            TEXT_MUTED
                        },
                    ),
                };
                SetTextColor(surf.dc, col);
                let mut wide: Vec<u16> = label.encode_utf16().collect();
                let mut tr = RECT {
                    left: btn.rect.x,
                    top: btn.rect.y,
                    right: btn.rect.right(),
                    bottom: btn.rect.bottom(),
                };
                DrawTextW(
                    surf.dc,
                    &mut wide,
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }

            SelectObject(surf.dc, old_f);
        }
    }
}

pub struct PinEntry {
    pub hwnd: HWND,
    pub bitmap_bytes: usize,
}

#[derive(Default)]
pub struct PinManager {
    pins: Vec<PinEntry>,
}

impl PinManager {
    pub fn active_count(&self) -> usize {
        self.pins.len()
    }

    #[cfg(test)]
    pub fn first_hwnd(&self) -> Option<HWND> {
        self.pins.first().map(|p| p.hwnd)
    }

    pub fn total_bitmap_bytes(&self) -> usize {
        self.pins.iter().map(|p| p.bitmap_bytes).sum()
    }

    pub fn register(&mut self, entry: PinEntry) {
        self.pins.push(entry);
    }

    pub fn on_pin_closed(&mut self, hwnd: HWND) {
        self.pins.retain(|p| p.hwnd != hwnd);
    }

    pub fn take_all_hwnds(&mut self) -> Vec<HWND> {
        self.pins.drain(..).map(|p| p.hwnd).collect()
    }
}

/// Creates and displays a borderless topmost pin window OUTSIDE any controller `RefCell` borrow
/// so synchronous Win32 activation messages (`WM_ACTIVATEAPP`) can never trigger borrow re-entrancy.
pub fn create_pin_window(
    controller_hwnd: HWND,
    bitmap: Bitmap,
    screen_pos: (i32, i32),
    default_opacity: u8,
    show_border: bool,
    init_mode: PinInitMode,
) -> Result<PinEntry, String> {
    register_pin_class()?;

    let raw_w = bitmap.width as i32;
    let raw_h = bitmap.height as i32;
    let bitmap_bytes = bitmap.byte_len();

    let (work, mon_dpi) = monitor_work_and_dpi_at(POINT {
        x: screen_pos.0,
        y: screen_pos.1,
    });
    let max_w = ((work.right - work.left) as f32 * 0.85).max(300.0);
    let max_h = ((work.bottom - work.top) as f32 * 0.82).max(260.0);
    let init_scale = if raw_w as f32 > max_w || raw_h as f32 > max_h {
        (max_w / raw_w as f32)
            .min(max_h / raw_h as f32)
            .clamp(0.15, 1.0)
    } else {
        1.0
    };
    let img_w = ((raw_w as f32) * init_scale).round().max(24.0) as i32;
    let img_h = ((raw_h as f32) * init_scale).round().max(24.0) as i32;

    let want_bar = init_mode != PinInitMode::Normal;
    let bar_h = if want_bar { scale_dpi(42, mon_dpi) } else { 0 };
    let min_w = match init_mode {
        PinInitMode::AutoTranslate => scale_dpi(420, mon_dpi),
        PinInitMode::AutoOcr => scale_dpi(310, mon_dpi),
        PinInitMode::Normal => 0,
    };
    let win_w = img_w.max(min_w);
    let win_h = img_h + bar_h;

    let (px, py) = if init_scale < 0.999 || want_bar {
        (
            screen_pos
                .0
                .clamp(work.left + 8, (work.right - win_w - 8).max(work.left + 8)),
            screen_pos
                .1
                .clamp(work.top + 8, (work.bottom - win_h - 8).max(work.top + 8)),
        )
    } else {
        screen_pos
    };

    let ui_font = create_ui_font(-scale_dpi(13, mon_dpi), 500);
    let small_font = create_ui_font(-scale_dpi(12, mon_dpi), 400);

    let state = Box::new(PinWindowState {
        controller_hwnd,
        bitmap,
        scale: init_scale,
        dpi: mon_dpi,
        opacity: default_opacity.clamp(20, 100),
        show_border,
        focused: true,
        dragging: false,
        drag_start_cursor: POINT::default(),
        drag_start_win: POINT::default(),
        img_offset_x: (win_w - img_w) / 2,
        img_draw_w: img_w,
        img_draw_h: img_h,
        footer_bar_h: bar_h,
        footer_buttons: Vec::with_capacity(6),
        hovered_footer_btn: None,
        copy_flash_label: None,
        ui_font,
        small_font,
        ocr_active: false,
        ocr_loading: false,
        ocr_output: None,
        ocr_selected_indices: Vec::new(),
        ocr_selecting: false,
        ocr_anchor_img: (0, 0),
        ocr_drag_img_rect: None,
        hover_over_ocr_word: false,
        translate_mode_active: false,
        translate_loading: false,
        translate_show_overlay: false,
        translate_lang: String::new(),
        translate_blocks: Vec::new(),
        translate_selected_indices: Vec::new(),
        translate_hover_idx: None,
        translate_selecting: false,
        translate_anchor_img: (0, 0),
        translate_drag_img_rect: None,
        translate_req_id: 0,
        translate_cancel: None,
        translate_status_hint: String::new(),
        status_badge: None,
    });

    let class_name = to_wide_null(PIN_CLASS);
    let title = to_wide_null("PicoPin");
    let hinst = current_module();
    let state_ptr = Box::into_raw(state);

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            px,
            py,
            win_w,
            win_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
    };

    let hwnd = match hwnd {
        Ok(h) => h,
        Err(e) => {
            unsafe {
                drop(Box::from_raw(state_ptr));
            }
            return Err(format!("CreateWindowExW for pin failed: {e}"));
        }
    };

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        let actual_dpi = dpi_for_window(hwnd);
        (*state_ptr).dpi = actual_dpi;
        (*state_ptr).apply_opacity(hwnd);
        style_modern_window(hwnd, false, is_windows_11());
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        match init_mode {
            PinInitMode::Normal => {}
            PinInitMode::AutoOcr => (*state_ptr).trigger_ocr(hwnd),
            PinInitMode::AutoTranslate => (*state_ptr).trigger_inplace_translate(hwnd, None),
        }
        let _ = InvalidateRect(hwnd, None, false);
    }

    Ok(PinEntry { hwnd, bitmap_bytes })
}

fn register_pin_class() -> Result<(), String> {
    let mut reg_err: Option<String> = None;
    REGISTER_PIN_CLASS.call_once(|| {
        let class_name = to_wide_null(PIN_CLASS);
        let hinst = current_module();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_SIZEALL).unwrap_or_default() },
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            reg_err = Some("RegisterClassExW failed for pin window".to_string());
        }
    });
    match reg_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

unsafe extern "system" fn pin_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PinWindowState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_NCDESTROY {
        unsafe {
            let _ = KillTimer(hwnd, TOAST_TIMER_ID);
            let _ = KillTimer(hwnd, COPY_FLASH_TIMER_ID);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(ptr);
            let controller = boxed.controller_hwnd;
            drop(boxed);
            let _ = PostMessageW(
                controller,
                WM_APP_PIN_CLOSED,
                WPARAM(hwnd.0 as usize),
                LPARAM(0),
            );
        }
        return LRESULT(0);
    }

    let mut close_self = false;
    let mut popup_menu: Option<PinMenuFlags> = None;
    let mut popup_lang_menu: Option<POINT> = None;

    let result = {
        let state = unsafe { &mut *ptr };
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                let over_footer = state.hovered_footer_btn.is_some();
                let over_trans = state.translate_mode_active
                    && state.translate_show_overlay
                    && (state.translate_hover_idx.is_some() || state.translate_selecting);
                let over_ocr =
                    state.ocr_active && (state.hover_over_ocr_word || state.ocr_selecting);
                let cursor_id = if over_footer {
                    IDC_HAND
                } else if over_trans || over_ocr {
                    IDC_IBEAM
                } else {
                    IDC_SIZEALL
                };
                unsafe {
                    let cur = LoadCursorW(None, cursor_id).unwrap_or_default();
                    SetCursor(cur);
                }
                LRESULT(1)
            }
            WM_TIMER => {
                if wparam.0 == TOAST_TIMER_ID {
                    unsafe {
                        let _ = KillTimer(hwnd, TOAST_TIMER_ID);
                    }
                    state.status_badge = None;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if wparam.0 == COPY_FLASH_TIMER_ID {
                    unsafe {
                        let _ = KillTimer(hwnd, COPY_FLASH_TIMER_ID);
                    }
                    state.copy_flash_label = None;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_PIN_OCR_RESULT => {
                let raw = lparam.0 as *mut OcrMessage;
                if !raw.is_null() {
                    let msg_data = unsafe { *Box::from_raw(raw) };
                    state.ocr_loading = false;
                    match msg_data.result {
                        Ok(out) => {
                            state.ocr_output = Some(out);
                            state.ocr_active = true;
                            state.ocr_selected_indices.clear();
                            state.sync_window_layout(hwnd);
                        }
                        Err(err) => {
                            state.ocr_active = false;
                            state.sync_window_layout(hwnd);
                            state.set_temp_badge(hwnd, "OCR 识别失败".to_string());
                            state.notify_controller_toast("PicoPin OCR 失败", &err);
                        }
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_PIN_TRANSLATE_EVENT => {
                let raw = lparam.0 as *mut TranslateMessage;
                if !raw.is_null() {
                    let msg_data = unsafe { *Box::from_raw(raw) };
                    if msg_data.req_id == state.translate_req_id {
                        match msg_data.event {
                            TranslateEvent::BlocksReady {
                                blocks,
                                target_lang,
                            } => {
                                let n = blocks.len();
                                state.translate_blocks = blocks;
                                state.translate_lang = target_lang;
                                state.translate_status_hint = format!("翻译中 0/{n}...");
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            TranslateEvent::BlockTranslated { index, text } => {
                                if let Some(blk) = state.translate_blocks.get_mut(index) {
                                    blk.translated_text = Some(text);
                                    let done = state
                                        .translate_blocks
                                        .iter()
                                        .filter(|b| b.translated_text.is_some())
                                        .count();
                                    let total = state.translate_blocks.len();
                                    state.translate_status_hint =
                                        format!("翻译中 {done}/{total}...");
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                }
                            }
                            TranslateEvent::Done { translated_count } => {
                                state.translate_loading = false;
                                if translated_count == 0 {
                                    state.translate_status_hint = "未返回译文".to_string();
                                } else {
                                    state.translate_status_hint.clear();
                                }
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            TranslateEvent::FallbackToVisionPanel => {
                                state.translate_loading = false;
                                state.request_ai_analysis(hwnd, WM_APP_PIN_TRANSLATE_REQUEST);
                                close_self = true;
                            }
                            TranslateEvent::Error(err) => {
                                state.translate_loading = false;
                                state.translate_show_overlay = false;
                                state.translate_status_hint = "翻译失败".to_string();
                                state.notify_controller_toast("PicoPin 截图翻译失败", &err);
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut cr = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut cr);
                }
                let win_w = (cr.right - cr.left).max(1);
                let win_h = (cr.bottom - cr.top).max(1);
                state.paint_full(hdc, win_w, win_h);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                state.focused = true;
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                state.focused = false;
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (cx, cy) = unpack_lparam_xy(lparam);
                unsafe {
                    let _ = SetFocus(hwnd);
                }

                // 1. Check WeChat-style bottom toolbar button click
                if let Some(btn_kind) = state.hit_test_footer(cx, cy) {
                    match btn_kind {
                        FooterBtnKind::LangSelect => {
                            let mut wr = RECT::default();
                            if unsafe { GetWindowRect(hwnd, &mut wr).is_ok() } {
                                let anchor = state
                                    .footer_buttons
                                    .iter()
                                    .find(|b| b.kind == FooterBtnKind::LangSelect)
                                    .map(|b| POINT {
                                        x: wr.left + b.rect.x,
                                        y: wr.top + b.rect.bottom() + 2,
                                    })
                                    .unwrap_or(POINT {
                                        x: wr.left + 10,
                                        y: wr.bottom,
                                    });
                                popup_lang_menu = Some(anchor);
                            }
                        }
                        FooterBtnKind::ToggleOriginal => {
                            if state.has_any_translated_block() {
                                state.translate_show_overlay = !state.translate_show_overlay;
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                        FooterBtnKind::CopyText => {
                            if state.translate_mode_active {
                                let _ = state.copy_translated_text(hwnd, false);
                            } else {
                                let _ = state.copy_selected_or_all_ocr(hwnd);
                            }
                        }
                        FooterBtnKind::CopyImage => {
                            let bmp = state.render_composited_bitmap();
                            if copy_bitmap_to_clipboard(hwnd, &bmp).is_ok() {
                                state.flash_copy_feedback(hwnd, "图已复制");
                            }
                        }
                        FooterBtnKind::SaveImage => {
                            let bmp = state.render_composited_bitmap();
                            let _ = save_png_with_dialog(hwnd, &bmp);
                        }
                        FooterBtnKind::SwitchToTranslate => {
                            state.trigger_inplace_translate(hwnd, None);
                        }
                        FooterBtnKind::Close => {
                            close_self = true;
                        }
                    }
                    LRESULT(0)
                } else {
                    // 2. Click inside image area: select translated blocks or OCR words (NO auto-copy!)
                    let ctrl_down =
                        unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
                    if state.point_in_image_area(cx, cy) && !ctrl_down {
                        if state.translate_mode_active
                            && state.translate_show_overlay
                            && state.has_any_translated_block()
                        {
                            let (ix, iy) = state.client_to_img(cx, cy);
                            if let Some(hit_idx) = state.translated_block_at(ix, iy) {
                                state.translate_selecting = true;
                                state.translate_anchor_img = (ix, iy);
                                state.translate_drag_img_rect = None;
                                state.translate_selected_indices = vec![hit_idx];
                                unsafe {
                                    SetCapture(hwnd);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return LRESULT(0);
                            } else if !state.translate_selected_indices.is_empty() {
                                state.translate_selected_indices.clear();
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        } else if state.ocr_active {
                            let (ix, iy) = state.client_to_img(cx, cy);
                            let on_word = state
                                .ocr_output
                                .as_ref()
                                .and_then(|o| o.word_at(ix, iy))
                                .is_some();
                            if on_word {
                                state.ocr_selecting = true;
                                state.ocr_anchor_img = (ix, iy);
                                state.ocr_drag_img_rect = Some(Rect::new(ix, iy, 1, 1));
                                if let Some(ref out) = state.ocr_output {
                                    state.ocr_selected_indices =
                                        out.hit_words_in_rect(Rect::new(ix, iy, 1, 1));
                                }
                                unsafe {
                                    SetCapture(hwnd);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return LRESULT(0);
                            } else if !state.ocr_selected_indices.is_empty() {
                                state.ocr_selected_indices.clear();
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                    }

                    // 3. Drag to move the pin window
                    let mut cur = POINT::default();
                    let mut wr = RECT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut cur);
                        let _ = GetWindowRect(hwnd, &mut wr);
                        SetCapture(hwnd);
                    }
                    state.dragging = true;
                    state.drag_start_cursor = cur;
                    state.drag_start_win = POINT {
                        x: wr.left,
                        y: wr.top,
                    };
                    LRESULT(0)
                }
            }
            WM_MOUSEMOVE => {
                let (cx, cy) = unpack_lparam_xy(lparam);
                if state.translate_selecting {
                    let (ix, iy) = state.client_to_img(cx, cy);
                    let dx = (ix - state.translate_anchor_img.0).abs();
                    let dy = (iy - state.translate_anchor_img.1).abs();
                    if dx > 4 || dy > 4 {
                        let r = Rect::from_points(
                            state.translate_anchor_img.0,
                            state.translate_anchor_img.1,
                            ix,
                            iy,
                        );
                        let query = Rect::new(r.x, r.y, r.width.max(1), r.height.max(1));
                        state.translate_drag_img_rect = Some(query);
                        state.translate_selected_indices = state.hit_translated_blocks(query);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    return LRESULT(0);
                }

                if state.ocr_selecting {
                    let (ix, iy) = state.client_to_img(cx, cy);
                    let r =
                        Rect::from_points(state.ocr_anchor_img.0, state.ocr_anchor_img.1, ix, iy);
                    let query = Rect::new(r.x, r.y, r.width.max(1), r.height.max(1));
                    state.ocr_drag_img_rect = Some(query);
                    if let Some(ref out) = state.ocr_output {
                        state.ocr_selected_indices = out.hit_words_in_rect(query);
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }

                if state.dragging {
                    let mut cur = POINT::default();
                    if unsafe { GetCursorPos(&mut cur).is_ok() } {
                        let nx = state.drag_start_win.x + (cur.x - state.drag_start_cursor.x);
                        let ny = state.drag_start_win.y + (cur.y - state.drag_start_cursor.y);
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                nx,
                                ny,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                    }
                    return LRESULT(0);
                }

                let mut need_repaint = false;
                let next_footer = state.hit_test_footer(cx, cy);
                if next_footer != state.hovered_footer_btn {
                    state.hovered_footer_btn = next_footer;
                    need_repaint = true;
                    if next_footer.is_some() {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                    }
                }

                if state.translate_mode_active
                    && state.translate_show_overlay
                    && state.has_any_translated_block()
                {
                    let next_hover = if state.point_in_image_area(cx, cy) {
                        let (ix, iy) = state.client_to_img(cx, cy);
                        state.translated_block_at(ix, iy)
                    } else {
                        None
                    };
                    if next_hover != state.translate_hover_idx {
                        state.translate_hover_idx = next_hover;
                        need_repaint = true;
                    }
                } else if state.ocr_active {
                    state.hover_over_ocr_word = if state.point_in_image_area(cx, cy) {
                        let (ix, iy) = state.client_to_img(cx, cy);
                        state
                            .ocr_output
                            .as_ref()
                            .and_then(|o| o.word_at(ix, iy))
                            .is_some()
                    } else {
                        false
                    };
                }

                if need_repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE_MSG => {
                if state.hovered_footer_btn.is_some() || state.translate_hover_idx.is_some() {
                    state.hovered_footer_btn = None;
                    state.translate_hover_idx = None;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if state.translate_selecting {
                    state.translate_selecting = false;
                    state.translate_drag_img_rect = None;
                    unsafe {
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    // Strictly NO auto-copy: user clicks "复制选中" / "复制译文" or presses Ctrl+C!
                    return LRESULT(0);
                }
                if state.ocr_selecting {
                    state.ocr_selecting = false;
                    state.ocr_drag_img_rect = None;
                    unsafe {
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    // Strictly NO auto-copy: user clicks "复制选中" / "复制全文" or presses Ctrl+C!
                    return LRESULT(0);
                }
                if state.dragging {
                    state.dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (cx, cy) = unpack_lparam_xy(lparam);
                if state.hit_test_footer(cx, cy).is_some() {
                    return LRESULT(0);
                }
                if state.translate_mode_active
                    && state.translate_show_overlay
                    && state.translate_hover_idx.is_some()
                {
                    // Double-clicking translated text selects all blocks (no auto-copy!)
                    state.translate_selected_indices = (0..state.translate_blocks.len()).collect();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if state.ocr_active && state.hover_over_ocr_word {
                    // Double-clicking OCR text selects all words (no auto-copy!)
                    if let Some(ref out) = state.ocr_output {
                        state.ocr_selected_indices = (0..out.words.len()).collect();
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                } else {
                    close_self = true;
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let ctrl_down = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
                if ctrl_down {
                    let step: i32 = if delta > 0 { 5 } else { -5 };
                    state.opacity = (state.opacity as i32 + step).clamp(20, 100) as u8;
                    state.apply_opacity(hwnd);
                } else {
                    let factor = if delta > 0 { 1.1f32 } else { 1.0 / 1.1f32 };
                    let old_scale = state.scale;
                    let new_scale = (old_scale * factor).clamp(0.15, 8.0);
                    if (new_scale - old_scale).abs() > 0.001 {
                        let mut wr = RECT::default();
                        let mut cur = POINT::default();
                        unsafe {
                            let _ = GetWindowRect(hwnd, &mut wr);
                            let _ = GetCursorPos(&mut cur);
                        }
                        let rel_x = (cur.x - wr.left) as f32;
                        let rel_y = (cur.y - wr.top) as f32;
                        let ratio = new_scale / old_scale;
                        let new_x = cur.x - (rel_x * ratio).round() as i32;
                        let new_y = cur.y - (rel_y * ratio).round() as i32;

                        state.scale = new_scale;
                        let (nw, nh, off_x, img_w, img_h, bar_h) = state.compute_layout_metrics();
                        state.img_offset_x = off_x;
                        state.img_draw_w = img_w;
                        state.img_draw_h = img_h;
                        state.footer_bar_h = bar_h;
                        state.rebuild_footer_buttons(nw, img_h, bar_h);
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                new_x,
                                new_y,
                                nw,
                                nh,
                                SWP_NOACTIVATE,
                            );
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                popup_menu = Some(PinMenuFlags {
                    ocr_active: state.ocr_active,
                    has_ocr: state.ocr_output.is_some(),
                    has_translation: state.has_any_translated_block(),
                    show_translation: state.translate_show_overlay,
                });
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = wparam.0 & 0xFFFF;
                if (PIN_MENU_LANG_BASE..PIN_MENU_LANG_BASE + QUICK_TRANSLATE_LANGS.len())
                    .contains(&cmd)
                {
                    let lang = QUICK_TRANSLATE_LANGS[cmd - PIN_MENU_LANG_BASE].to_string();
                    state.trigger_inplace_translate(hwnd, Some(lang));
                    return LRESULT(0);
                }
                match cmd {
                    PIN_MENU_OCR => state.trigger_ocr(hwnd),
                    PIN_MENU_COPY_OCR => {
                        let _ = state.copy_selected_or_all_ocr(hwnd);
                    }
                    PIN_MENU_TRANSLATE => {
                        state.trigger_inplace_translate(hwnd, None);
                    }
                    PIN_MENU_COPY_TRANS_TEXT => {
                        let _ = state.copy_translated_text(hwnd, true);
                    }
                    PIN_MENU_COPY_TRANS_IMG => {
                        let composited = state.render_composited_bitmap();
                        if copy_bitmap_to_clipboard(hwnd, &composited).is_ok() {
                            state.flash_copy_feedback(hwnd, "图已复制");
                        }
                    }
                    PIN_MENU_TOGGLE_TRANS => {
                        if state.has_any_translated_block() {
                            state.translate_show_overlay = !state.translate_show_overlay;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                    PIN_MENU_AI => state.request_ai_analysis(hwnd, WM_APP_PIN_AI_REQUEST),
                    PIN_MENU_COPY => {
                        let bmp = state.render_composited_bitmap();
                        let _ = copy_bitmap_to_clipboard(hwnd, &bmp);
                        if state.has_footer_bar() {
                            state.flash_copy_feedback(hwnd, "图已复制");
                        } else {
                            state.set_temp_badge(hwnd, "已复制图片 ✓".to_string());
                        }
                    }
                    PIN_MENU_SAVE => {
                        let bmp = state.render_composited_bitmap();
                        let _ = save_png_with_dialog(hwnd, &bmp);
                    }
                    PIN_MENU_RESET_ZOOM => {
                        state.scale = 1.0;
                        state.sync_window_layout(hwnd);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    PIN_MENU_RESET_OPACITY => {
                        state.opacity = 100;
                        state.apply_opacity(hwnd);
                    }
                    PIN_MENU_CLOSE => {
                        close_self = true;
                    }
                    PIN_MENU_CLOSE_ALL => unsafe {
                        let _ = PostMessageW(
                            state.controller_hwnd,
                            WM_APP_PIN_CLOSE_ALL,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    },
                    _ => {}
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if handle_pin_keydown(hwnd, state, wparam.0 as u16) {
                    close_self = true;
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    };

    if let Some(anchor) = popup_lang_menu {
        show_lang_popup_menu(hwnd, anchor);
    }
    if let Some(flags) = popup_menu {
        show_pin_context_menu(hwnd, flags);
    }
    if close_self {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    result
}

fn post_translate_event(hwnd_raw: usize, req_id: u64, event: TranslateEvent) {
    let payload = Box::into_raw(Box::new(TranslateMessage { req_id, event }));
    let target = HWND(hwnd_raw as *mut c_void);
    let res = unsafe {
        PostMessageW(
            target,
            WM_PIN_TRANSLATE_EVENT,
            WPARAM(0),
            LPARAM(payload as isize),
        )
    };
    if res.is_err() {
        unsafe {
            drop(Box::from_raw(payload));
        }
    }
}

/// Samples median RGB color and variance along a 2px perimeter ring around `rect` in `bitmap`:
/// uniform backgrounds blend seamlessly into the page; noisy/photo backgrounds get a clean
/// frosted WeChat-style pill so translated text is always sharp and readable.
fn sample_block_colors(bitmap: &Bitmap, rect: Rect) -> (Rgba, bool, COLORREF) {
    let w = bitmap.width as i32;
    let h = bitmap.height as i32;
    if w <= 0 || h <= 0 {
        return (Rgba::rgb(255, 255, 255), false, rgb(18, 24, 38));
    }

    let x0 = (rect.x - 2).clamp(0, w - 1);
    let x1 = (rect.right() + 1).clamp(0, w - 1);
    let y0 = (rect.y - 2).clamp(0, h - 1);
    let y1 = (rect.bottom() + 1).clamp(0, h - 1);

    let mut rs: Vec<u8> = Vec::with_capacity(96);
    let mut gs: Vec<u8> = Vec::with_capacity(96);
    let mut bs: Vec<u8> = Vec::with_capacity(96);

    let mut push_px = |px: i32, py: i32| {
        if let Some(c) = bitmap.pixel_rgb(px, py) {
            rs.push(c.r);
            gs.push(c.g);
            bs.push(c.b);
        }
    };

    let step_x = ((x1 - x0) / 24).max(1);
    let mut x = x0;
    while x <= x1 {
        push_px(x, y0);
        push_px(x, y1);
        x += step_x;
    }
    let step_y = ((y1 - y0) / 16).max(1);
    let mut y = y0;
    while y <= y1 {
        push_px(x0, y);
        push_px(x1, y);
        y += step_y;
    }

    if rs.is_empty() {
        return (Rgba::rgb(255, 255, 255), false, rgb(18, 24, 38));
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    let (r, g, b) = (rs[mid], gs[mid], bs[mid]);

    // Estimate spread via IQR (75th - 25th percentile) to detect photo/gradient backgrounds
    let q1 = rs.len() / 4;
    let q3 = (rs.len() * 3) / 4;
    let spread = (rs[q3] - rs[q1]) as u32 + (gs[q3] - gs[q1]) as u32 + (bs[q3] - bs[q1]) as u32;
    let bg_noisy = spread > 48;

    let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
    let (bg_rgba, fg) = if bg_noisy {
        if lum >= 135.0 {
            (Rgba::new(252, 253, 255, 238), rgb(15, 23, 42))
        } else {
            (Rgba::new(24, 32, 48, 236), rgb(248, 250, 252))
        }
    } else if lum >= 135.0 {
        (Rgba::rgb(r, g, b), rgb(18, 24, 38))
    } else {
        (Rgba::rgb(r, g, b), rgb(244, 247, 252))
    };
    (bg_rgba, bg_noisy, fg)
}

/// Paints anti-aliased WeChat-style translated overlay patches + crisp ClearType text directly
/// onto a `DibSurface` (shared between live screen rendering and clean bitmap export).
#[allow(clippy::too_many_arguments)]
fn draw_translated_blocks_on_surface(
    surf: &mut DibSurface,
    blocks: &[TranslatedBlock],
    scale: f32,
    offset_x: i32,
    img_w: i32,
    img_h: i32,
    selected_indices: &[usize],
    hovered_idx: Option<usize>,
) {
    let font_face = to_wide_null("Microsoft YaHei UI");
    let surf_w = surf.width as i32;
    let surf_h = surf.height as i32;

    for (idx, blk) in blocks.iter().enumerate() {
        let Some(ref translated) = blk.translated_text else {
            continue;
        };
        if translated.trim().is_empty() {
            continue;
        }

        let left = offset_x
            + (((blk.rect.x as f32) * scale).floor() as i32 - 3).clamp(0, (img_w - 8).max(0));
        let top = (((blk.rect.y as f32) * scale).floor() as i32 - 2).clamp(0, (img_h - 8).max(0));
        let right = (offset_x + ((blk.rect.right() as f32) * scale).ceil() as i32 + 3)
            .clamp(left + 10, offset_x + img_w);
        let bottom =
            (((blk.rect.bottom() as f32) * scale).ceil() as i32 + 2).clamp(top + 10, img_h);

        let pad_x = 4;
        let inner_w = (right - left - pad_x * 2).max(16);
        let inner_h = (bottom - top - 2).max(12);

        let start_px = ((blk.line_height as f32) * scale * 0.94).clamp(11.5, 44.0);
        let min_px = (10.0 * scale).clamp(9.5, 14.0);
        let mut wide: Vec<u16> = translated.encode_utf16().collect();

        let mut chosen_px = start_px;
        let mut measured_h = inner_h;
        let mut measured_w = inner_w;

        let mut try_px = start_px;
        for _ in 0..8 {
            unsafe {
                let test_font = CreateFontW(
                    -(try_px.round().max(9.0) as i32),
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET.0 as u32,
                    OUT_DEFAULT_PRECIS.0 as u32,
                    CLIP_DEFAULT_PRECIS.0 as u32,
                    CLEARTYPE_QUALITY.0 as u32,
                    DEFAULT_PITCH.0 as u32,
                    PCWSTR(font_face.as_ptr()),
                );
                let old_f = SelectObject(surf.dc, test_font);
                let mut calc = RECT {
                    left: 0,
                    top: 0,
                    right: inner_w,
                    bottom: 0,
                };
                DrawTextW(
                    surf.dc,
                    &mut wide,
                    &mut calc,
                    DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT | DT_EDITCONTROL,
                );
                SelectObject(surf.dc, old_f);
                let _ = DeleteObject(test_font);

                chosen_px = try_px;
                measured_h = calc.bottom;
                measured_w = calc.right;
                if calc.bottom <= inner_h + 2 || try_px <= min_px + 0.2 {
                    break;
                }
                try_px = (try_px * 0.87).max(min_px);
            }
        }

        let patch_bottom = if measured_h > inner_h {
            (top + measured_h + 4).min(img_h)
        } else {
            bottom
        };
        let patch_rect = Rect::new(
            left,
            top,
            (right - left).max(8),
            (patch_bottom - top).max(8),
        );

        let is_selected = selected_indices.contains(&idx);
        let is_hovered = hovered_idx == Some(idx);

        // Paint crisp anti-aliased rounded background patch via pure-Rust Canvas
        {
            let mut canvas = Canvas::new(surf.pixels_mut(), surf_w, surf_h);
            let border = if is_selected {
                Some(Rgba::rgb(2, 132, 199))
            } else if is_hovered {
                Some(Rgba::new(56, 189, 248, 210))
            } else if blk.bg_noisy {
                Some(Rgba::new(148, 163, 184, 95))
            } else {
                None
            };
            let rad = if blk.bg_noisy || is_selected || is_hovered {
                5.0
            } else {
                3.0
            };
            canvas.fill_rounded_rect(patch_rect, rad, blk.bg_rgba, border);
            if is_selected {
                // Soft sky-blue selection tint (exact webpage / WeChat text selection feel)
                canvas.fill_rounded_rect(
                    patch_rect,
                    rad,
                    Rgba::new(14, 165, 233, 46),
                    Some(Rgba::rgb(2, 132, 199)),
                );
            }
        }

        unsafe {
            let draw_font = CreateFontW(
                -(chosen_px.round().max(9.0) as i32),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                DEFAULT_PITCH.0 as u32,
                PCWSTR(font_face.as_ptr()),
            );
            let old_font = SelectObject(surf.dc, draw_font);
            SetBkMode(surf.dc, TRANSPARENT);
            SetTextColor(surf.dc, blk.fg_color);

            let patch_inner_h = (patch_rect.height - 2).max(1);
            let single_line =
                measured_h <= ((chosen_px * 1.48).round() as i32) && measured_w <= inner_w;
            if single_line {
                let mut tr = RECT {
                    left: patch_rect.x + pad_x,
                    top: patch_rect.y,
                    right: patch_rect.right() - pad_x,
                    bottom: patch_rect.bottom(),
                };
                DrawTextW(
                    surf.dc,
                    &mut wide,
                    &mut tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            } else {
                let v_offset = ((patch_inner_h - measured_h) / 2).max(0);
                let mut tr = RECT {
                    left: patch_rect.x + pad_x,
                    top: patch_rect.y + 1 + v_offset,
                    right: patch_rect.right() - pad_x,
                    bottom: patch_rect.bottom() - 1,
                };
                DrawTextW(
                    surf.dc,
                    &mut wide,
                    &mut tr,
                    DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL,
                );
            }

            SelectObject(surf.dc, old_font);
            let _ = DeleteObject(draw_font);
        }
    }
}

fn draw_ocr_overlays_on_surface(surf: &mut DibSurface, state: &PinWindowState, out: &OcrOutput) {
    let w = surf.width as i32;
    let h = surf.height as i32;
    let mut canvas = Canvas::new(surf.pixels_mut(), w, h);

    for (idx, word) in out.words.iter().enumerate() {
        let selected = state.ocr_selected_indices.contains(&idx);
        let cr = state.img_rect_to_client(word.rect);
        let r = Rect::new(
            cr.left,
            cr.top,
            (cr.right - cr.left).max(1),
            (cr.bottom - cr.top).max(1),
        );
        if selected {
            canvas.fill_rounded_rect(r, 2.0, Rgba::new(14, 165, 233, 96), None);
        } else {
            canvas.fill_rounded_rect(r, 2.0, Rgba::new(20, 184, 166, 36), None);
        }
    }

    if let Some(drag_img) = state.ocr_drag_img_rect {
        let dr = state.img_rect_to_client(drag_img);
        canvas.stroke_rounded_rect(
            Rect::new(dr.left, dr.top, dr.right - dr.left, dr.bottom - dr.top),
            2.0,
            1.5,
            Rgba::rgb(2, 132, 199),
        );
    }
}

fn draw_pin_badge(surf: &mut DibSurface, win_w: i32, win_h: i32, text: &str) {
    let bw = (win_w - 20).clamp(130, 300);
    let bh = 26;
    let x = ((win_w - bw) / 2).max(6);
    let y = (win_h - bh - 10).max(4);
    let rect = Rect::new(x, y, bw, bh);

    {
        let mut canvas = Canvas::new(surf.pixels_mut(), win_w, win_h);
        canvas.fill_rounded_rect(
            rect,
            12.0,
            Rgba::new(252, 253, 255, 244),
            Some(Rgba::rgb(2, 132, 199)),
        );
    }

    unsafe {
        let font = create_ui_font(-12, 500);
        let old_font = SelectObject(surf.dc, font);
        SetBkMode(surf.dc, TRANSPARENT);
        SetTextColor(surf.dc, TEXT_PRIMARY);
        let mut tr = RECT {
            left: rect.x,
            top: rect.y,
            right: rect.right(),
            bottom: rect.bottom(),
        };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(
            surf.dc,
            &mut wide,
            &mut tr,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(surf.dc, old_font);
        let _ = DeleteObject(font);
    }
}

fn handle_pin_keydown(hwnd: HWND, state: &mut PinWindowState, vk: u16) -> bool {
    let ctrl_down = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
    let shift_down = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
    let step = if shift_down { 10 } else { 1 };

    match vk {
        k if k == VK_ESCAPE.0 => {
            if state.ocr_active && !state.ocr_selected_indices.is_empty() {
                state.ocr_selected_indices.clear();
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            } else if state.translate_mode_active && !state.translate_selected_indices.is_empty() {
                state.translate_selected_indices.clear();
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            } else {
                return true;
            }
        }
        k if k == VK_F2.0 => state.request_ai_analysis(hwnd, WM_APP_PIN_AI_REQUEST),
        0x54 if !ctrl_down => state.trigger_inplace_translate(hwnd, None),
        k if k == VK_SPACE.0 && !ctrl_down => {
            if state.translate_mode_active && state.has_any_translated_block() {
                state.translate_show_overlay = !state.translate_show_overlay;
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
        0x4F if !ctrl_down => state.trigger_ocr(hwnd),
        0x41 if ctrl_down && state.translate_mode_active && state.has_any_translated_block() => {
            state.translate_selected_indices = (0..state.translate_blocks.len()).collect();
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        0x41 if ctrl_down && state.ocr_active => {
            if let Some(ref out) = state.ocr_output {
                state.ocr_selected_indices = (0..out.words.len()).collect();
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
        0x43 if ctrl_down && shift_down => {
            let bmp = state.render_composited_bitmap();
            if copy_bitmap_to_clipboard(hwnd, &bmp).is_ok() {
                if state.has_footer_bar() {
                    state.flash_copy_feedback(hwnd, "图已复制");
                } else {
                    state.set_temp_badge(hwnd, "已复制译文图片 ✓".to_string());
                }
            }
        }
        0x43 if ctrl_down => {
            if state.translate_mode_active && state.copy_translated_text(hwnd, false) {
                return false;
            }
            if state.ocr_active && state.copy_selected_or_all_ocr(hwnd) {
                return false;
            }
            let bmp = state.render_composited_bitmap();
            let _ = copy_bitmap_to_clipboard(hwnd, &bmp);
            state.set_temp_badge(hwnd, "已复制图片 ✓".to_string());
        }
        0x53 if ctrl_down => {
            let bmp = state.render_composited_bitmap();
            let _ = save_png_with_dialog(hwnd, &bmp);
        }
        0x30 => {
            state.scale = 1.0;
            state.opacity = 100;
            state.apply_opacity(hwnd);
            state.sync_window_layout(hwnd);
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        k if k == VK_UP.0 => nudge_pin(hwnd, 0, -step),
        k if k == VK_DOWN.0 => nudge_pin(hwnd, 0, step),
        k if k == VK_LEFT.0 => nudge_pin(hwnd, -step, 0),
        k if k == VK_RIGHT.0 => nudge_pin(hwnd, step, 0),
        _ => {}
    }
    false
}

fn nudge_pin(hwnd: HWND, dx: i32, dy: i32) {
    let mut wr = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut wr).is_ok() {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                wr.left + dx,
                wr.top + dy,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

fn show_lang_popup_menu(hwnd: HWND, anchor: POINT) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        for (idx, lang) in QUICK_TRANSLATE_LANGS.iter().enumerate() {
            append_pin_item(menu, PIN_MENU_LANG_BASE + idx, &format!("翻译为 {lang}"));
        }
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON,
            anchor.x,
            anchor.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
    }
}

fn show_pin_context_menu(hwnd: HWND, flags: PinMenuFlags) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        if flags.has_translation {
            append_pin_item(menu, PIN_MENU_COPY_TRANS_TEXT, "复制全部译文 (Ctrl+C)");
            append_pin_item(menu, PIN_MENU_COPY_TRANS_IMG, "复制译文图片 (Ctrl+Shift+C)");
            let toggle_label = if flags.show_translation {
                "切换原图对照 (Space)"
            } else {
                "显示译文覆盖 (Space)"
            };
            append_pin_item(menu, PIN_MENU_TOGGLE_TRANS, toggle_label);
            append_pin_item(menu, PIN_MENU_TRANSLATE, "重新翻译 (T)");
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        } else {
            append_pin_item(menu, PIN_MENU_TRANSLATE, "原位覆盖翻译 (T)");
        }
        let ocr_label = if flags.ocr_active {
            "退出 OCR 划词 (O)"
        } else {
            "文字识别 / 原位划词 (O)"
        };
        append_pin_item(menu, PIN_MENU_OCR, ocr_label);
        if flags.has_ocr {
            append_pin_item(menu, PIN_MENU_COPY_OCR, "复制识别文字 (Ctrl+C)");
        }
        append_pin_item(menu, PIN_MENU_AI, "AI 深度解析 (F2)");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_pin_item(
            menu,
            PIN_MENU_COPY,
            if flags.has_translation && flags.show_translation {
                "复制当前画面 (Ctrl+Shift+C)"
            } else {
                "复制图片 (Ctrl+C)"
            },
        );
        append_pin_item(
            menu,
            PIN_MENU_SAVE,
            if flags.has_translation && flags.show_translation {
                "另存译文图 PNG (Ctrl+S)"
            } else {
                "另存为 PNG (Ctrl+S)"
            },
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_pin_item(menu, PIN_MENU_RESET_ZOOM, "重置缩放 (100%)");
        append_pin_item(menu, PIN_MENU_RESET_OPACITY, "重置透明度 (100%)");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_pin_item(menu, PIN_MENU_CLOSE, "关闭贴图 (ESC / 双击)");
        append_pin_item(menu, PIN_MENU_CLOSE_ALL, "关闭全部贴图");

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
    }
}

unsafe fn append_pin_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: usize,
    label: &str,
) {
    let w = to_wide_null(label);
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
    }
}

fn unpack_lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}
