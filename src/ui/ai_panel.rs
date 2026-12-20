//! Modern Windows 11 Light Fluent on-demand streaming AI Vision & fast translation panel:
//! - Smart `max_image_side` bilinear downsampling before PNG encoding for fast 4K uploads.
//! - Native `RICHEDIT50W` (`Msftedit.dll`) rich-text typography (cyan headers, `Consolas` code blocks).
//! - Universal CoT suppression (never renders `reasoning_content` or `<think>` blocks; fastest TTFT).
//! - Flicker-free & ghost-free atomic `DeferWindowPos` resizing with `WM_GETMINMAXINFO`.
//! - Multi-turn follow-up input bar, 1-click `复制代码/公式`, instant `<1 ms` WinHTTP cancellation.

use crate::ai::protocol::{ChatTurn, InlineThinkFilter, SseEvent, extract_code_or_latex_blocks};
use crate::ai::winhttp_client::{CancelToken, stream_chat_completion};
use crate::config::{AiConfig, AppConfig};
use crate::geometry::{Bitmap, Rect};
use crate::platform::windows::clipboard::copy_text_to_clipboard;
use crate::platform::windows::tray::MENU_SETTINGS;
use crate::platform::windows::util::{
    current_module, load_app_icon, style_modern_window, to_wide_null, wide_slice_to_string,
};
use crate::ui::theme::{
    ACCENT_CYAN, BG_CARD, BG_INPUT, BG_WINDOW, ButtonVariant, TEXT_MUTED, TEXT_PRIMARY,
    apply_dark_explorer_theme, attach_hover_tracking, create_ui_font, dpi_for_window,
    draw_modern_button, monitor_work_and_dpi_at, paint_dark_card, paint_input_box_frame_on, rgb,
    scale_dpi, window_size_for_client_dpi,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Mutex, Once, OnceLock};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HBRUSH, HDC, HFONT,
    InvalidateRect, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW,
    RedrawWindow, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_LIMITTEXT, EM_REPLACESEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_OWNERDRAW, BeginDeferWindowPos, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW,
    DefWindowProcW, DeferWindowPos, DestroyWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
    ES_READONLY, EndDeferWindowPos, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetParent,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowTextW, HMENU, IDC_ARROW, LoadCursorW, MINMAXINFO,
    PostMessageW, RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_SHOW, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_NCDESTROY, WM_PAINT, WM_SETFONT, WM_SIZE, WM_USER, WNDCLASSEXW, WNDPROC, WS_CAPTION,
    WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_THICKFRAME,
    WS_VISIBLE, WS_VSCROLL,
};
use windows::core::PCWSTR;

pub const WM_APP_AI_PANEL_CLOSED: u32 = WM_APP + 30;
const WM_AI_STREAM_EVENT: u32 = WM_APP + 31;
const WM_AI_SUBMIT_FOLLOWUP: u32 = WM_APP + 32;

const AI_PANEL_CLASS: &str = "PicoPinAiPanelWindowClass";

const CTRL_PRESET_COMBO: usize = 4001;
const CTRL_BTN_RERUN: usize = 4002;
const CTRL_BTN_CONFIG: usize = 4003;
const CTRL_EDIT_OUTPUT: usize = 4004;
const CTRL_LABEL_STATUS: usize = 4005;
const CTRL_BTN_COPY: usize = 4006;
const CTRL_BTN_CLOSE: usize = 4007;
const CTRL_EDIT_FOLLOWUP: usize = 4008;
const CTRL_BTN_SEND: usize = 4009;
const CTRL_BTN_COPY_CODE: usize = 4010;

// Win32 RichEdit (`Msftedit.dll` / `RICHEDIT50W`) message & CHARFORMATW constants
const EM_SCROLLCARET: u32 = WM_USER + 49;
const EM_EXLIMITTEXT: u32 = WM_USER + 53;
const EM_SETBKGNDCOLOR: u32 = WM_USER + 67;
const EM_SETCHARFORMAT: u32 = WM_USER + 68;
const SCF_SELECTION: usize = 0x0001;
const CFM_BOLD: u32 = 0x0000_0001;
const CFM_FACE: u32 = 0x2000_0000;
const CFM_COLOR: u32 = 0x4000_0000;
const CFM_SIZE: u32 = 0x8000_0000;
const CFE_BOLD: u32 = 0x0000_0001;
const END_OF_DOC_POS: usize = 0x7FFF_FFFE;

static REGISTER_AI_PANEL_CLASS: Once = Once::new();

#[repr(C)]
struct CharFormatW {
    cb_size: u32,
    dw_mask: u32,
    dw_effects: u32,
    y_height: i32,
    y_offset: i32,
    cr_text_color: u32,
    b_char_set: u8,
    b_pitch_and_family: u8,
    sz_face_name: [u16; 32],
}

#[derive(Clone, Copy)]
enum TextStyle {
    Header,
    Body,
    Code,
    Error,
}

fn ensure_richedit_loaded() -> bool {
    static LOADED: OnceLock<bool> = OnceLock::new();
    *LOADED.get_or_init(|| {
        let dll = to_wide_null("Msftedit.dll");
        unsafe { LoadLibraryW(PCWSTR(dll.as_ptr())).is_ok() }
    })
}

fn make_char_format(style: TextStyle) -> CharFormatW {
    let (color, bold, face, pt_twips): (COLORREF, bool, &str, i32) = match style {
        TextStyle::Header => (ACCENT_CYAN, true, "Microsoft YaHei UI", 210),
        TextStyle::Body => (TEXT_PRIMARY, false, "Microsoft YaHei UI", 220),
        TextStyle::Code => (rgb(3, 105, 161), false, "Consolas", 205),
        TextStyle::Error => (rgb(220, 38, 38), false, "Microsoft YaHei UI", 210),
    };
    let mut face_buf = [0u16; 32];
    for (dst, ch) in face_buf.iter_mut().take(31).zip(face.encode_utf16()) {
        *dst = ch;
    }
    CharFormatW {
        cb_size: size_of::<CharFormatW>() as u32,
        dw_mask: CFM_COLOR | CFM_FACE | CFM_SIZE | CFM_BOLD,
        dw_effects: if bold { CFE_BOLD } else { 0 },
        y_height: pt_twips,
        y_offset: 0,
        cr_text_color: color.0,
        b_char_set: 1, // DEFAULT_CHARSET
        b_pitch_and_family: 0,
        sz_face_name: face_buf,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiPanelMode {
    VisionAnalyze,
    Translate,
}

fn build_translate_prompt(target_lang: &str) -> String {
    format!(
        "请识别图片中的所有文字，并将其准确、自然、地道地直接翻译为【{target_lang}】。\n\
         严格要求：\n\
         1. 只输出最终的{target_lang}译文，不要输出原文对照，不要输出任何思考过程、解释、前言或总结；\n\
         2. 保持原文的段落换行、列表或排版层级；代码标识符与专有名词请保留准确写法。"
    )
}

fn build_translate_languages(configured: &str) -> Vec<String> {
    let mut langs = Vec::with_capacity(9);
    let primary = configured.trim();
    if !primary.is_empty() {
        langs.push(primary.to_string());
    }
    for preset in [
        "中文",
        "English",
        "日本語",
        "한국어",
        "Français",
        "Deutsch",
        "Español",
        "Русский",
    ] {
        if !langs.iter().any(|l| l.eq_ignore_ascii_case(preset)) {
            langs.push(preset.to_string());
        }
    }
    langs
}

enum StreamEventKind {
    ThinkingPulse,
    Delta(String),
    Done,
    Error(String),
}

struct StreamMessage {
    request_id: u64,
    kind: StreamEventKind,
}

struct AiPanelState {
    controller_hwnd: HWND,
    mode: AiPanelMode,
    translate_langs: Vec<String>,
    png_bytes: Arc<Vec<u8>>,
    cached_ocr: Arc<Mutex<Option<String>>>,
    ai_config: AiConfig,
    combo_hwnd: HWND,
    btn_rerun_hwnd: HWND,
    btn_config_hwnd: HWND,
    edit_hwnd: HWND,
    is_richedit: bool,
    followup_hwnd: HWND,
    btn_send_hwnd: HWND,
    status_hwnd: HWND,
    btn_copy_code_hwnd: HWND,
    btn_copy_hwnd: HWND,
    btn_close_hwnd: HWND,
    output_card_rect: RECT,
    followup_frame_rect: RECT,
    dpi: u32,
    ui_font: HFONT,
    body_font: HFONT,
    bg_brush: HBRUSH,
    card_brush: HBRUSH,
    input_brush: HBRUSH,
    conversation: Vec<ChatTurn>,
    current_turn_answer: String,
    last_completed_answer: String,
    in_code_fence: bool,
    backtick_streak: usize,
    think_filter: InlineThinkFilter,
    active_request_id: u64,
    active_cancel: Option<Arc<CancelToken>>,
    streaming: bool,
}

impl Drop for AiPanelState {
    fn drop(&mut self) {
        if let Some(cancel) = self.active_cancel.take() {
            cancel.cancel();
        }
        unsafe {
            for f in [self.ui_font, self.body_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
            for b in [self.bg_brush, self.card_brush, self.input_brush] {
                if !b.is_invalid() {
                    let _ = DeleteObject(b);
                }
            }
        }
    }
}

impl AiPanelState {
    fn update_dpi(&mut self, new_dpi: u32) {
        let dpi = new_dpi.clamp(96, 288);
        if self.dpi == dpi {
            return;
        }
        let old_ui = self.ui_font;
        let old_body = self.body_font;
        self.dpi = dpi;
        self.ui_font = create_ui_font(-scale_dpi(13, dpi), 400);
        self.body_font = create_ui_font(-scale_dpi(15, dpi), 400);
        unsafe {
            for h in [
                self.combo_hwnd,
                self.btn_rerun_hwnd,
                self.btn_config_hwnd,
                self.followup_hwnd,
                self.btn_send_hwnd,
                self.status_hwnd,
                self.btn_copy_code_hwnd,
                self.btn_copy_hwnd,
                self.btn_close_hwnd,
            ] {
                let _ = SendMessageW(h, WM_SETFONT, WPARAM(self.ui_font.0 as usize), LPARAM(1));
            }
            if !self.is_richedit {
                let _ = SendMessageW(
                    self.edit_hwnd,
                    WM_SETFONT,
                    WPARAM(self.body_font.0 as usize),
                    LPARAM(1),
                );
            }
            for f in [old_ui, old_body] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
        }
    }

    fn selected_preset_index(&self) -> usize {
        let idx = unsafe { SendMessageW(self.combo_hwnd, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
        let max_len = match self.mode {
            AiPanelMode::VisionAnalyze => self.ai_config.presets.len(),
            AiPanelMode::Translate => self.translate_langs.len(),
        };
        if idx < 0 {
            0
        } else {
            (idx as usize).min(max_len.saturating_sub(1))
        }
    }

    fn populate_presets(&mut self, select_idx: usize) {
        unsafe {
            let _ = SendMessageW(self.combo_hwnd, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
            match self.mode {
                AiPanelMode::VisionAnalyze => {
                    for preset in &self.ai_config.presets {
                        let wide = to_wide_null(&preset.name);
                        let _ = SendMessageW(
                            self.combo_hwnd,
                            CB_ADDSTRING,
                            WPARAM(0),
                            LPARAM(wide.as_ptr() as isize),
                        );
                    }
                    let clamped = select_idx.min(self.ai_config.presets.len().saturating_sub(1));
                    let _ = SendMessageW(self.combo_hwnd, CB_SETCURSEL, WPARAM(clamped), LPARAM(0));
                }
                AiPanelMode::Translate => {
                    self.translate_langs =
                        build_translate_languages(&self.ai_config.translate_lang);
                    for lang in &self.translate_langs {
                        let label = format!("翻译为：{lang}");
                        let wide = to_wide_null(&label);
                        let _ = SendMessageW(
                            self.combo_hwnd,
                            CB_ADDSTRING,
                            WPARAM(0),
                            LPARAM(wide.as_ptr() as isize),
                        );
                    }
                    let clamped = select_idx.min(self.translate_langs.len().saturating_sub(1));
                    let _ = SendMessageW(self.combo_hwnd, CB_SETCURSEL, WPARAM(clamped), LPARAM(0));
                }
            }
        }
    }

    fn active_translate_lang(&self) -> String {
        let idx = self.selected_preset_index();
        self.translate_langs
            .get(idx)
            .cloned()
            .unwrap_or_else(|| self.ai_config.translate_lang.clone())
    }

    fn set_status(&self, text: &str) {
        let wide = to_wide_null(text);
        unsafe {
            let _ = SetWindowTextW(self.status_hwnd, PCWSTR(wide.as_ptr()));
            let _ = InvalidateRect(self.status_hwnd, None, true);
        }
    }

    fn update_rerun_button(&self) {
        let label = match (self.mode, self.streaming) {
            (AiPanelMode::Translate, true) => "停止翻译",
            (AiPanelMode::Translate, false) => "重新翻译",
            (AiPanelMode::VisionAnalyze, true) => "停止生成",
            (AiPanelMode::VisionAnalyze, false) => "重新分析",
        };
        let wide = to_wide_null(label);
        unsafe {
            let _ = SetWindowTextW(self.btn_rerun_hwnd, PCWSTR(wide.as_ptr()));
            let _ = InvalidateRect(self.btn_rerun_hwnd, None, false);
        }
    }

    fn clear_output(&self) {
        let empty = to_wide_null("");
        unsafe {
            let _ = SetWindowTextW(self.edit_hwnd, PCWSTR(empty.as_ptr()));
        }
    }

    fn append_styled(&self, chunk: &str, style: TextStyle) {
        if chunk.is_empty() {
            return;
        }
        let crlf = normalize_crlf(chunk);
        let wide = to_wide_null(&crlf);
        unsafe {
            let _ = SendMessageW(
                self.edit_hwnd,
                EM_SETSEL,
                WPARAM(END_OF_DOC_POS),
                LPARAM(END_OF_DOC_POS as isize),
            );
            if self.is_richedit {
                let cf = make_char_format(style);
                let _ = SendMessageW(
                    self.edit_hwnd,
                    EM_SETCHARFORMAT,
                    WPARAM(SCF_SELECTION),
                    LPARAM((&cf as *const CharFormatW) as isize),
                );
            }
            let _ = SendMessageW(
                self.edit_hwnd,
                EM_REPLACESEL,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
            );
            let _ = SendMessageW(self.edit_hwnd, EM_SCROLLCARET, WPARAM(0), LPARAM(0));
        }
    }

    /// Streams markdown body delta while dynamically switching between `Body` and `Consolas` `Code`
    /// styles across arbitrary SSE token splits whenever ```` ``` ```` fences appear.
    fn append_markdown_delta(&mut self, chunk: &str) {
        if !self.is_richedit {
            self.append_styled(chunk, TextStyle::Body);
            return;
        }

        let mut seg = String::with_capacity(chunk.len());
        for ch in chunk.chars() {
            if ch == '`' {
                self.backtick_streak += 1;
                seg.push(ch);
                if self.backtick_streak == 3 {
                    if self.in_code_fence {
                        self.append_styled(&seg, TextStyle::Code);
                    } else {
                        let prose_end = seg.len().saturating_sub(3);
                        if prose_end > 0 {
                            self.append_styled(&seg[..prose_end], TextStyle::Body);
                        }
                        self.append_styled("```", TextStyle::Code);
                    }
                    seg.clear();
                    self.in_code_fence = !self.in_code_fence;
                    self.backtick_streak = 0;
                }
            } else {
                self.backtick_streak = 0;
                seg.push(ch);
            }
        }
        if !seg.is_empty() {
            let style = if self.in_code_fence {
                TextStyle::Code
            } else {
                TextStyle::Body
            };
            self.append_styled(&seg, style);
        }
    }

    fn stop_active_stream(&mut self, show_msg: bool) {
        if let Some(cancel) = self.active_cancel.take() {
            cancel.cancel();
        }
        self.active_request_id = self.active_request_id.wrapping_add(1);
        if self.streaming {
            self.streaming = false;
            if !self.current_turn_answer.is_empty() {
                self.last_completed_answer = self.current_turn_answer.clone();
            }
            self.update_rerun_button();
            if show_msg {
                self.set_status("已停止生成");
            }
        }
    }

    fn start_fresh_analysis(&mut self, panel_hwnd: HWND, reload_config: bool) {
        self.stop_active_stream(false);

        let prev_idx = self.selected_preset_index();
        if reload_config {
            let reloaded = AppConfig::reload_from_disk();
            if reloaded.ai.model != self.ai_config.model {
                *self.cached_ocr.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            self.ai_config = reloaded.ai;
            let sel = if self.mode == AiPanelMode::Translate {
                0
            } else {
                prev_idx
            };
            self.populate_presets(sel);
        }

        let (prompt, task_label) = match self.mode {
            AiPanelMode::VisionAnalyze => {
                let idx = self.selected_preset_index();
                let Some(preset) = self.ai_config.presets.get(idx).cloned() else {
                    self.clear_output();
                    self.append_styled(
                        "未找到可用的 AI 预设 Prompt，请检查设置或 picopin.toml。",
                        TextStyle::Error,
                    );
                    return;
                };
                (preset.prompt, preset.name)
            }
            AiPanelMode::Translate => {
                let lang = self.active_translate_lang();
                let win_title = to_wide_null(&format!("PicoPin · 截图翻译 → {lang}"));
                unsafe {
                    let _ = SetWindowTextW(panel_hwnd, PCWSTR(win_title.as_ptr()));
                }
                (build_translate_prompt(&lang), format!("直译为{lang}"))
            }
        };

        self.conversation.clear();
        self.conversation.push(ChatTurn::UserVision { prompt });
        self.current_turn_answer.clear();
        self.last_completed_answer.clear();
        self.in_code_fence = false;
        self.backtick_streak = 0;
        self.think_filter.reset();

        self.clear_output();
        self.set_status(&format!(
            "连接 {} · {}...",
            self.ai_config.model, task_label
        ));
        self.spawn_stream_worker(panel_hwnd);
    }

    fn submit_followup(&mut self, panel_hwnd: HWND) {
        let mut buf = vec![0u16; 2048];
        let len = unsafe { GetWindowTextW(self.followup_hwnd, &mut buf) as usize };
        let question = wide_slice_to_string(&buf[..len.min(buf.len())])
            .trim()
            .to_string();
        if question.is_empty() {
            return;
        }

        let empty = to_wide_null("");
        unsafe {
            let _ = SetWindowTextW(self.followup_hwnd, PCWSTR(empty.as_ptr()));
        }

        if self.streaming {
            self.stop_active_stream(false);
        }

        // Reload config in case user just filled API key in Settings!
        let reloaded = AppConfig::reload_from_disk();
        if reloaded.ai.model != self.ai_config.model {
            *self.cached_ocr.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        self.ai_config = reloaded.ai;

        if self.conversation.is_empty() {
            let base_prompt = match self.mode {
                AiPanelMode::Translate => build_translate_prompt(&self.active_translate_lang()),
                AiPanelMode::VisionAnalyze => {
                    let idx = self.selected_preset_index();
                    self.ai_config
                        .presets
                        .get(idx)
                        .map(|p| p.prompt.clone())
                        .unwrap_or_else(|| "请结合截图回答问题。".to_string())
                }
            };
            self.conversation.push(ChatTurn::UserVision {
                prompt: base_prompt,
            });
        }
        if !self.current_turn_answer.trim().is_empty() {
            let prev_ans = std::mem::take(&mut self.current_turn_answer);
            self.last_completed_answer = prev_ans.clone();
            self.conversation.push(ChatTurn::Assistant(prev_ans));
        }

        if let [ChatTurn::UserVision { prompt }] = self.conversation.as_slice()
            && self.last_completed_answer.is_empty()
        {
            // First turn hadn't succeeded yet (e.g. missing API key); replace prompt directly with question
            let _ = prompt;
            self.conversation.clear();
            self.conversation.push(ChatTurn::UserVision {
                prompt: question.clone(),
            });
            self.clear_output();
            self.append_styled(&format!("【提问】 {question}\n\n"), TextStyle::Header);
        } else {
            self.conversation.push(ChatTurn::UserText(question.clone()));
            self.append_styled(
                &format!("\n\n────────────────────────\n【追问】 {question}\n"),
                TextStyle::Header,
            );
        }

        self.current_turn_answer.clear();
        self.in_code_fence = false;
        self.backtick_streak = 0;
        self.think_filter.reset();

        self.set_status(&format!("追问 {} 中...", self.ai_config.model));
        self.spawn_stream_worker(panel_hwnd);
    }

    fn spawn_stream_worker(&mut self, panel_hwnd: HWND) {
        self.active_request_id = self.active_request_id.wrapping_add(1);
        let req_id = self.active_request_id;
        let cancel = CancelToken::new();
        self.active_cancel = Some(Arc::clone(&cancel));
        self.streaming = true;
        self.update_rerun_button();

        let hwnd_raw = panel_hwnd.0 as usize;
        let ai_cfg = self.ai_config.clone();
        let png = Arc::clone(&self.png_bytes);
        let turns = self.conversation.clone();
        let ocr_slot = Arc::clone(&self.cached_ocr);

        std::thread::spawn(move || {
            let mut local_ocr = ocr_slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let mut sent_pulse = false;
            let result =
                stream_chat_completion(&ai_cfg, &turns, &png, &mut local_ocr, &cancel, |ev| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    match ev {
                        SseEvent::Reasoning(_) => {
                            if !sent_pulse {
                                sent_pulse = true;
                                post_stream_msg(hwnd_raw, req_id, StreamEventKind::ThinkingPulse);
                            }
                        }
                        SseEvent::Delta(d) => {
                            post_stream_msg(hwnd_raw, req_id, StreamEventKind::Delta(d));
                        }
                        _ => {}
                    }
                });
            if local_ocr.is_some() {
                *ocr_slot.lock().unwrap_or_else(|e| e.into_inner()) = local_ocr;
            }
            if cancel.is_cancelled() {
                return;
            }
            match result {
                Ok(()) => post_stream_msg(hwnd_raw, req_id, StreamEventKind::Done),
                Err(err) => post_stream_msg(hwnd_raw, req_id, StreamEventKind::Error(err)),
            }
        });
    }

    fn active_answer_text(&self) -> &str {
        if !self.current_turn_answer.is_empty() {
            &self.current_turn_answer
        } else {
            &self.last_completed_answer
        }
    }

    fn layout(&mut self, width: i32, height: i32) {
        let dpi = self.dpi.max(96);
        let s = |px: i32| scale_dpi(px, dpi);

        let pad = s(14);
        let top_h = s(30);
        let followup_h = s(32);
        let bottom_h = s(32);
        let btn_w_config = s(72);
        let btn_w_rerun = s(88);
        let gap = s(8);
        let combo_w = (width - pad * 2 - btn_w_config - btn_w_rerun - gap * 2).max(s(110));

        let bottom_y = height - pad - bottom_h;
        let followup_y = bottom_y - s(10) - followup_h;

        let card_top = pad + top_h + s(10);
        let card_bottom = (followup_y - s(10)).max(card_top + s(80));
        self.output_card_rect = RECT {
            left: pad,
            top: card_top,
            right: (width - pad).max(pad + s(120)),
            bottom: card_bottom,
        };

        let btn_w_send = s(84);
        let followup_frame_w = (width - pad * 2 - btn_w_send - gap).max(s(100));
        self.followup_frame_rect = RECT {
            left: pad,
            top: followup_y,
            right: pad + followup_frame_w,
            bottom: followup_y + followup_h,
        };

        let btn_w_close = s(68);
        let btn_w_copy = s(86);
        let btn_w_code = s(108);
        let x_close = width - pad - btn_w_close;
        let x_copy = x_close - gap - btn_w_copy;
        let x_code = x_copy - gap - btn_w_code;
        let status_w = (x_code - gap - pad).max(s(40));

        let card_inset_x = s(12);
        let card_inset_y = s(10);
        let input_inset_x = s(9);
        let input_inset_y = s(6);

        let items = [
            (self.combo_hwnd, pad, pad + s(2), combo_w, s(240)),
            (
                self.btn_rerun_hwnd,
                pad + combo_w + gap,
                pad,
                btn_w_rerun,
                top_h,
            ),
            (
                self.btn_config_hwnd,
                pad + combo_w + gap + btn_w_rerun + gap,
                pad,
                btn_w_config,
                top_h,
            ),
            (
                self.edit_hwnd,
                self.output_card_rect.left + card_inset_x,
                self.output_card_rect.top + card_inset_y,
                (self.output_card_rect.right - self.output_card_rect.left - card_inset_x * 2)
                    .max(s(60)),
                (self.output_card_rect.bottom - self.output_card_rect.top - card_inset_y * 2)
                    .max(s(60)),
            ),
            (
                self.followup_hwnd,
                self.followup_frame_rect.left + input_inset_x,
                self.followup_frame_rect.top + input_inset_y,
                (followup_frame_w - input_inset_x * 2).max(s(40)),
                (followup_h - input_inset_y * 2).max(s(16)),
            ),
            (
                self.btn_send_hwnd,
                self.followup_frame_rect.right + gap,
                followup_y,
                btn_w_send,
                followup_h,
            ),
            (self.status_hwnd, pad, bottom_y + s(6), status_w, s(22)),
            (
                self.btn_copy_code_hwnd,
                x_code,
                bottom_y,
                btn_w_code,
                bottom_h,
            ),
            (self.btn_copy_hwnd, x_copy, bottom_y, btn_w_copy, bottom_h),
            (
                self.btn_close_hwnd,
                x_close,
                bottom_y,
                btn_w_close,
                bottom_h,
            ),
        ];

        // Atomic DeferWindowPos with SWP_NOCOPYBITS prevents stale button trails while dragging borders!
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
}

pub fn open_ai_panel(
    controller_hwnd: HWND,
    bitmap: Bitmap,
    anchor_rect: Rect,
) -> Result<HWND, String> {
    open_ai_panel_with_mode(
        controller_hwnd,
        bitmap,
        anchor_rect,
        AiPanelMode::VisionAnalyze,
    )
}

pub fn open_translate_panel(
    controller_hwnd: HWND,
    bitmap: Bitmap,
    anchor_rect: Rect,
) -> Result<HWND, String> {
    open_ai_panel_with_mode(controller_hwnd, bitmap, anchor_rect, AiPanelMode::Translate)
}

pub fn open_ai_panel_with_mode(
    controller_hwnd: HWND,
    bitmap: Bitmap,
    anchor_rect: Rect,
    mode: AiPanelMode,
) -> Result<HWND, String> {
    register_ai_panel_class()?;

    let cfg = AppConfig::reload_from_disk();
    let downsampled = bitmap.downsample_max_side(cfg.ai.max_image_side);
    let png_bytes = Arc::new(downsampled.encode_png()?);
    drop(downsampled);
    drop(bitmap);

    let anchor_pt = POINT {
        x: anchor_rect.x + anchor_rect.width / 2,
        y: anchor_rect.y + anchor_rect.height / 2,
    };
    let (work_rect, init_dpi) = monitor_work_and_dpi_at(anchor_pt);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN;
    let ex_style = WS_EX_TOPMOST;
    let (panel_w, panel_h) = window_size_for_client_dpi(552, 498, style, ex_style, init_dpi);

    let x = if anchor_rect.right() + 14 + panel_w <= work_rect.right {
        anchor_rect.right() + 14
    } else if anchor_rect.x - 14 - panel_w >= work_rect.left {
        anchor_rect.x - 14 - panel_w
    } else {
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        (work_rect.left + ((work_rect.right - work_rect.left) - panel_w) / 2)
            .clamp(vx + 12, (vx + vw - panel_w - 12).max(vx + 12))
    };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let y = anchor_rect.y.clamp(
        work_rect.top.max(vy + 12),
        (work_rect.bottom - panel_h - 12)
            .min(vy + vh - panel_h - 12)
            .max(work_rect.top),
    );

    let class_name = to_wide_null(AI_PANEL_CLASS);
    let init_title = match mode {
        AiPanelMode::VisionAnalyze => "PicoPin · AI 视觉解析".to_string(),
        AiPanelMode::Translate => format!("PicoPin · 截图翻译 → {}", cfg.ai.translate_lang),
    };
    let title = to_wide_null(&init_title);
    let hinst = current_module();

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            panel_w,
            panel_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("创建 AI 浮窗失败: {e}"))?
    };

    let dpi = dpi_for_window(hwnd);
    if dpi != init_dpi {
        let (adj_w, adj_h) = window_size_for_client_dpi(552, 498, style, ex_style, dpi);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                x,
                y,
                adj_w,
                adj_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    let ui_font = create_ui_font(-scale_dpi(13, dpi), 400);
    let body_font = create_ui_font(-scale_dpi(15, dpi), 400);
    let bg_brush = unsafe { CreateSolidBrush(BG_WINDOW) };
    let card_brush = unsafe { CreateSolidBrush(BG_CARD) };
    let input_brush = unsafe { CreateSolidBrush(BG_INPUT) };

    let combo_hwnd = create_child(
        hwnd,
        "COMBOBOX",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
        CTRL_PRESET_COMBO,
        ui_font,
    )?;
    apply_dark_explorer_theme(combo_hwnd);

    let rerun_label = if mode == AiPanelMode::Translate {
        "重新翻译"
    } else {
        "重新分析"
    };
    let btn_rerun_hwnd = create_owner_button(hwnd, rerun_label, CTRL_BTN_RERUN, ui_font)?;
    let btn_config_hwnd = create_owner_button(hwnd, "配置", CTRL_BTN_CONFIG, ui_font)?;

    let out_style = WS_CHILD
        | WS_VISIBLE
        | WS_VSCROLL
        | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32);
    let (edit_hwnd, is_richedit) = if ensure_richedit_loaded()
        && let Ok(re) = create_child(
            hwnd,
            "RICHEDIT50W",
            "",
            out_style,
            CTRL_EDIT_OUTPUT,
            body_font,
        ) {
        unsafe {
            let _ = SendMessageW(re, EM_SETBKGNDCOLOR, WPARAM(0), LPARAM(BG_CARD.0 as isize));
            let _ = SendMessageW(re, EM_EXLIMITTEXT, WPARAM(0), LPARAM(4 * 1024 * 1024));
        }
        (re, true)
    } else {
        let ed = create_child(hwnd, "EDIT", "", out_style, CTRL_EDIT_OUTPUT, body_font)?;
        unsafe {
            let _ = SendMessageW(ed, EM_LIMITTEXT, WPARAM(2 * 1024 * 1024), LPARAM(0));
        }
        (ed, false)
    };
    apply_dark_explorer_theme(edit_hwnd);

    let followup_hwnd = create_child(
        hwnd,
        "EDIT",
        "",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        CTRL_EDIT_FOLLOWUP,
        ui_font,
    )?;
    apply_dark_explorer_theme(followup_hwnd);
    unsafe {
        let cue_str = if mode == AiPanelMode::Translate {
            "微调译文要求（按 Enter 发送，如：改为学术风格 / 保留英文术语）..."
        } else {
            "继续追问截图内容（按 Enter 发送，如：转成 Python / 解释报错）..."
        };
        let cue = to_wide_null(cue_str);
        let _ = SendMessageW(
            followup_hwnd,
            0x1501,
            WPARAM(0),
            LPARAM(cue.as_ptr() as isize),
        );
        let orig = SetWindowLongPtrW(
            followup_hwnd,
            GWLP_WNDPROC,
            followup_edit_subclass_proc as *const () as isize,
        );
        if orig != 0 {
            SetWindowLongPtrW(followup_hwnd, GWLP_USERDATA, orig);
        }
    }

    let btn_send_hwnd = create_owner_button(hwnd, "发送追问", CTRL_BTN_SEND, ui_font)?;

    let status_hwnd = create_child(
        hwnd,
        "STATIC",
        "就绪",
        WS_CHILD | WS_VISIBLE,
        CTRL_LABEL_STATUS,
        ui_font,
    )?;
    let btn_copy_code_hwnd =
        create_owner_button(hwnd, "复制代码/公式", CTRL_BTN_COPY_CODE, ui_font)?;
    let copy_label = if mode == AiPanelMode::Translate {
        "复制译文"
    } else {
        "复制全文"
    };
    let btn_copy_hwnd = create_owner_button(hwnd, copy_label, CTRL_BTN_COPY, ui_font)?;
    let btn_close_hwnd = create_owner_button(hwnd, "关闭", CTRL_BTN_CLOSE, ui_font)?;

    let translate_langs = build_translate_languages(&cfg.ai.translate_lang);

    let mut state = Box::new(AiPanelState {
        controller_hwnd,
        mode,
        translate_langs,
        png_bytes,
        cached_ocr: Arc::new(Mutex::new(None)),
        ai_config: cfg.ai,
        combo_hwnd,
        btn_rerun_hwnd,
        btn_config_hwnd,
        edit_hwnd,
        is_richedit,
        followup_hwnd,
        btn_send_hwnd,
        status_hwnd,
        btn_copy_code_hwnd,
        btn_copy_hwnd,
        btn_close_hwnd,
        output_card_rect: RECT::default(),
        followup_frame_rect: RECT::default(),
        dpi,
        ui_font,
        body_font,
        bg_brush,
        card_brush,
        input_brush,
        conversation: Vec::new(),
        current_turn_answer: String::new(),
        last_completed_answer: String::new(),
        in_code_fence: false,
        backtick_streak: 0,
        think_filter: InlineThinkFilter::default(),
        active_request_id: 0,
        active_cancel: None,
        streaming: false,
    });

    state.populate_presets(0);
    let mut cr = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut cr);
    }
    state.layout(cr.right - cr.left, cr.bottom - cr.top);

    let state_ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        style_modern_window(hwnd, false, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(followup_hwnd);
        (*state_ptr).start_fresh_analysis(hwnd, false);
    }

    Ok(hwnd)
}

unsafe extern "system" fn followup_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_KEYDOWN && wparam.0 as u16 == VK_RETURN.0 {
        if let Ok(parent) = unsafe { GetParent(hwnd) } {
            unsafe {
                let _ = PostMessageW(parent, WM_AI_SUBMIT_FOLLOWUP, WPARAM(0), LPARAM(0));
            }
        }
        return LRESULT(0);
    }
    // Suppress default single-line EDIT system beep on Enter/Escape WM_CHAR
    if msg == WM_CHAR && (wparam.0 == 0x0D || wparam.0 == 0x1B) {
        return LRESULT(0);
    }
    let orig = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let proc_fn: WNDPROC = unsafe { std::mem::transmute(orig) };
    unsafe { CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam) }
}

fn post_stream_msg(hwnd_raw: usize, request_id: u64, kind: StreamEventKind) {
    let payload = Box::into_raw(Box::new(StreamMessage { request_id, kind }));
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let res = unsafe {
        PostMessageW(
            hwnd,
            WM_AI_STREAM_EVENT,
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

fn register_ai_panel_class() -> Result<(), String> {
    let mut reg_err: Option<String> = None;
    REGISTER_AI_PANEL_CLASS.call_once(|| {
        let class_name = to_wide_null(AI_PANEL_CLASS);
        let hinst = current_module();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(ai_panel_wnd_proc),
            hInstance: hinst.into(),
            hIcon: load_app_icon(false),
            hIconSm: load_app_icon(true),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            hbrBackground: unsafe { CreateSolidBrush(BG_WINDOW) },
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            reg_err = Some("RegisterClassExW failed for AI panel".to_string());
        }
    });
    match reg_err {
        Some(e) => Err(e),
        None => Ok(()),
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
    let class_w = to_wide_null(class);
    let text_w = to_wide_null(text);
    let hinst = current_module();
    let child = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_w.as_ptr()),
            PCWSTR(text_w.as_ptr()),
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
        .map_err(|e| format!("Create child control {class} failed: {e}"))?
    };
    unsafe {
        let _ = SendMessageW(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    }
    Ok(child)
}

unsafe extern "system" fn ai_panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AiPanelState };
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
            let _ = PostMessageW(
                controller,
                WM_APP_AI_PANEL_CLOSED,
                WPARAM(hwnd.0 as usize),
                LPARAM(0),
            );
        }
        return LRESULT(0);
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize = POINT {
                x: scale_dpi(480, state.dpi),
                y: scale_dpi(380, state.dpi),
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
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut cr = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut cr);
                let _ = FillRect(hdc, &cr, state.bg_brush);
                paint_dark_card(hdc, state.output_card_rect, state.dpi);
                paint_input_box_frame_on(hdc, state.followup_frame_rect, BG_WINDOW, state.dpi);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            let variant = match dis.CtlID as usize {
                CTRL_BTN_COPY | CTRL_BTN_SEND => ButtonVariant::Primary,
                CTRL_BTN_COPY_CODE => ButtonVariant::Chip,
                CTRL_BTN_RERUN if state.streaming => ButtonVariant::Danger,
                _ => ButtonVariant::Secondary,
            };
            unsafe {
                draw_modern_button(dis, variant, state.ui_font, BG_WINDOW);
            }
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut c_void);
            let ctrl = HWND(lparam.0 as *mut c_void);
            unsafe {
                if ctrl == state.edit_hwnd {
                    SetTextColor(hdc, TEXT_PRIMARY);
                    SetBkColor(hdc, BG_CARD);
                    return LRESULT(state.card_brush.0 as isize);
                }
                SetTextColor(hdc, TEXT_MUTED);
                SetBkColor(hdc, BG_WINDOW);
            }
            LRESULT(state.bg_brush.0 as isize)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            let ctrl = HWND(lparam.0 as *mut c_void);
            unsafe {
                SetTextColor(hdc, TEXT_PRIMARY);
                if ctrl == state.followup_hwnd {
                    SetBkColor(hdc, BG_INPUT);
                    return LRESULT(state.input_brush.0 as isize);
                }
                SetBkColor(hdc, BG_CARD);
            }
            LRESULT(state.card_brush.0 as isize)
        }
        WM_AI_SUBMIT_FOLLOWUP => {
            state.submit_followup(hwnd);
            LRESULT(0)
        }
        WM_AI_STREAM_EVENT => {
            let raw = lparam.0 as *mut StreamMessage;
            if !raw.is_null() {
                let ev = unsafe { *Box::from_raw(raw) };
                if ev.request_id == state.active_request_id {
                    match ev.kind {
                        StreamEventKind::ThinkingPulse => {
                            if state.current_turn_answer.is_empty() {
                                if state.mode == AiPanelMode::Translate {
                                    let lang = state.active_translate_lang();
                                    state.set_status(&format!("正在快速翻译为{lang}..."));
                                } else {
                                    state.set_status("正在快速生成结果...");
                                }
                            }
                        }
                        StreamEventKind::Delta(chunk) => {
                            let clean = state.think_filter.filter_chunk(&chunk);
                            if !clean.is_empty() {
                                state.current_turn_answer.push_str(&clean);
                                state.append_markdown_delta(&clean);
                                let chars = state.current_turn_answer.chars().count();
                                if state.mode == AiPanelMode::Translate {
                                    state.set_status(&format!("翻译输出中 · {chars} 字"));
                                } else {
                                    state.set_status(&format!("流式生成中 · {chars} 字"));
                                }
                            }
                        }
                        StreamEventKind::Done => {
                            state.streaming = false;
                            if !state.current_turn_answer.is_empty() {
                                state.last_completed_answer = state.current_turn_answer.clone();
                            }
                            state.update_rerun_button();
                            let chars = state.current_turn_answer.chars().count();
                            if chars == 0 {
                                state.set_status("完成（模型未返回文本内容）");
                            } else {
                                state.set_status(&format!(
                                    "完成 · {chars} 字 ({})",
                                    state.ai_config.model
                                ));
                            }
                        }
                        StreamEventKind::Error(err) => {
                            state.streaming = false;
                            state.update_rerun_button();
                            if state.current_turn_answer.is_empty() {
                                state.append_styled(&err, TextStyle::Error);
                            } else {
                                state.append_styled(&format!("\n\n[错误] {err}"), TextStyle::Error);
                            }
                            state.set_status("请求未完成，请查看上方提示");
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let notify = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                CTRL_PRESET_COMBO if notify == CBN_SELCHANGE => {
                    state.start_fresh_analysis(hwnd, false);
                }
                CTRL_BTN_RERUN => {
                    if state.streaming {
                        state.stop_active_stream(true);
                    } else {
                        state.start_fresh_analysis(hwnd, true);
                    }
                }
                CTRL_BTN_SEND => {
                    state.submit_followup(hwnd);
                }
                CTRL_BTN_CONFIG => {
                    unsafe {
                        let _ = PostMessageW(
                            state.controller_hwnd,
                            WM_COMMAND,
                            WPARAM(MENU_SETTINGS),
                            LPARAM(0),
                        );
                    }
                    state.set_status("已打开设置面板，保存后点「重新分析」或直接追问即可生效");
                }
                CTRL_BTN_COPY_CODE => {
                    let src = state.active_answer_text();
                    if let Some(extracted) = extract_code_or_latex_blocks(src) {
                        if let Err(e) = copy_text_to_clipboard(hwnd, &extracted) {
                            state.set_status(&format!("复制失败: {e}"));
                        } else {
                            state.set_status("已提取并复制代码/公式 ✓");
                        }
                    } else if src.trim().is_empty() {
                        state.set_status("当前没有可复制的内容");
                    } else {
                        state.set_status("未检测到代码块或公式，请用「复制全文」");
                    }
                }
                CTRL_BTN_COPY => {
                    let copy_src = state.active_answer_text();
                    if copy_src.is_empty() {
                        state.set_status("当前没有可复制的内容");
                    } else if let Err(e) = copy_text_to_clipboard(hwnd, copy_src) {
                        state.set_status(&format!("复制失败: {e}"));
                    } else {
                        state.set_status("已复制结果到剪贴板 ✓");
                    }
                }
                CTRL_BTN_CLOSE => unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                },
                _ => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn normalize_crlf(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let mut prev_cr = false;
    for ch in input.chars() {
        if ch == '\n' && !prev_cr {
            out.push('\r');
            out.push('\n');
        } else {
            out.push(ch);
        }
        prev_cr = ch == '\r';
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charformatw_matches_win32_richedit_abi_size() {
        assert_eq!(size_of::<CharFormatW>(), 92);
    }
}
