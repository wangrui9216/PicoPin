//! PixPin / Snipaste-inspired full-screen multi-monitor freeze overlay with zero-copy DIB capture,
//! hardware 4-strip `GdiAlphaBlend` dimming, 144Hz dirty-rect invalidation, baked filter caching,
//! per-monitor clamping & DPI scaling, `Shift` 1:1 / 45° geometric snapping, frosted dark glass
//! vector-icon dock, and pure-Rust anti-aliased vector annotations.

use crate::geometry::{Bitmap, ColorFormat, Rect, ResizeHandle};
use crate::platform::windows::capture::{CapturedScreen, DibSurface};
use crate::platform::windows::util::{
    current_module, screenshot_corner_radius, to_wide_null, wide_slice_to_string,
};
use crate::ui::annotate::{
    Annotation, AnnotationStore, AnnotationTool, COLOR_PALETTE, REDACT_PALETTE, RedactMode,
    apply_pixel_annotations, composite_annotations_onto_bitmap, draw_canvas_annotation,
    draw_gdi_text_annotation,
};
use crate::ui::canvas::{Canvas, IconKind, Rgba};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Once;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_OVER, BLENDFUNCTION, BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_NOCLIP,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, GdiAlphaBlend, HBRUSH, HDC,
    HFONT, IntersectClipRect, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, RestoreDC, SRCCOPY,
    SaveDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_ESCAPE, VK_F2, VK_F3, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL,
    GWLP_USERDATA, GWLP_WNDPROC, GetCursorPos, GetWindowLongPtrW, GetWindowTextW, HCURSOR,
    IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE,
    IDC_SIZEWE, LoadCursorW, PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOW, SendMessageW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::PCWSTR;

pub const WM_APP_CAPTURE_OUTCOME: u32 = WM_APP + 10;
const WM_OVERLAY_COMMIT_TEXT: u32 = WM_APP + 11;
const WM_OVERLAY_CANCEL_TEXT: u32 = WM_APP + 12;

const OVERLAY_CLASS: &str = "PicoPinCaptureOverlayClass";
const HANDLE_GRIP_PX: i32 = 8;
const DIM_ALPHA: u8 = 116; // Clean ~45% dark mask so white floating dock pops with high contrast

// PixPin / Snipaste signature frosted snow-white Light dock palette
const GLASS_BG: Rgba = Rgba::new(252, 253, 255, 246);
const GLASS_BORDER: Rgba = Rgba::new(15, 23, 42, 30);
const GLASS_DIVIDER: Rgba = Rgba::new(15, 23, 42, 24);
const ICON_NORMAL: Rgba = Rgba::rgb(51, 65, 85);
const ICON_HOVER: Rgba = Rgba::rgb(15, 23, 42);
const ICON_DISABLED: Rgba = Rgba::new(148, 163, 184, 115);
const SELECTION_ACCENT: Rgba = Rgba::rgb(14, 165, 233);
const ACCENT_SKY: Rgba = Rgba::rgb(2, 132, 199);
const ACCENT_EMERALD: Rgba = Rgba::rgb(5, 150, 105);
const ACCENT_ROSE: Rgba = Rgba::rgb(225, 29, 72);

static REGISTER_OVERLAY_CLASS: Once = Once::new();

pub enum CaptureOutcome {
    Cancel,
    CopyBitmap(Bitmap),
    SaveBitmap(Bitmap),
    PinBitmap { bitmap: Bitmap, screen_rect: Rect },
    OcrBitmap { bitmap: Bitmap, screen_rect: Rect },
    TranslateBitmap { bitmap: Bitmap, screen_rect: Rect },
    AiAnalyze { bitmap: Bitmap, screen_rect: Rect },
    StartLongShot { screen_rect: Rect },
    CopyColor(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarItemKind {
    Tool(AnnotationTool),
    RedactMode(RedactMode),
    RedactColor(usize),
    Undo,
    Redo,
    LongShot,
    Ocr,
    Translate,
    Pin,
    AiAnalyze,
    Save,
    Copy,
    Cancel,
    ColorSwatch(usize),
    SizeReadout,
}

#[derive(Debug, Clone, Copy)]
struct ToolbarButton {
    kind: ToolbarItemKind,
    icon: Option<IconKind>,
    tooltip: &'static str,
    rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InteractionMode {
    Hover,
    Drawing {
        anchor_x: i32,
        anchor_y: i32,
    },
    Selected,
    Adjusting {
        handle: ResizeHandle,
        start_x: i32,
        start_y: i32,
        initial_rect: Rect,
    },
    Annotating {
        start_x: i32,
        start_y: i32,
        draft: Annotation,
    },
}

struct InlineTextInput {
    hwnd: HWND,
    orig_proc: isize,
    x: i32,
    y: i32,
    font: HFONT,
}

struct BakedFilterCache {
    revision: u64,
    sel: Rect,
    bgra: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameDirtySnapshot {
    active: Option<Rect>,
    active_ui: Rect,
    toolbar_ui: Rect,
    toolbar_state: (
        Option<ToolbarItemKind>,
        AnnotationTool,
        RedactMode,
        usize,
        usize,
        i32,
        bool,
        bool,
    ),
    magnifier_ui: Rect,
    cursor_ring_ui: Rect,
    color_format: ColorFormat,
    draft_ui: Rect,
    items_len: usize,
    filter_rev: u64,
    content_rev: u64,
}

struct OverlayState {
    controller_hwnd: HWND,
    screen: CapturedScreen,
    window_snap: bool,
    color_format: ColorFormat,
    back_surface: DibSurface,
    dim_tile: DibSurface,
    font_dpi: u32,
    ui_font: HFONT,
    small_font: HFONT,
    mono_font: HFONT,
    edit_bg_brush: HBRUSH,
    mode: InteractionMode,
    selection: Option<Rect>,
    hover_snap: Option<Rect>,
    mouse_x: i32,
    mouse_y: i32,
    annotations: AnnotationStore,
    filter_cache: Option<BakedFilterCache>,
    inline_text: Option<InlineTextInput>,
    toolbar_dpi: u32,
    toolbar_rect: Rect,
    toolbar_dividers: Vec<i32>,
    toolbar_buttons: Vec<ToolbarButton>,
    style_rect: Rect,
    style_divider_x: Option<i32>,
    style_buttons: Vec<ToolbarButton>,
    hovered_button: Option<ToolbarItemKind>,
    finished: bool,
    pending_destroy: bool,
}

impl Drop for OverlayState {
    fn drop(&mut self) {
        if let Some(inp) = self.inline_text.take() {
            unsafe {
                let _ = DestroyWindow(inp.hwnd);
                if !inp.font.is_invalid() {
                    let _ = DeleteObject(inp.font);
                }
            }
        }
        unsafe {
            for f in [self.ui_font, self.small_font, self.mono_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
        }
    }
}

#[inline]
fn scale_px(px: i32, dpi: u32) -> i32 {
    (px * (dpi as i32) + 48) / 96
}

impl OverlayState {
    fn active_rect(&self) -> Option<Rect> {
        self.selection.or(self.hover_snap)
    }

    fn ensure_fonts_for_dpi(&mut self, dpi: u32) {
        let target = dpi.clamp(96, 288);
        if self.font_dpi == target {
            return;
        }
        unsafe {
            for f in [self.ui_font, self.small_font, self.mono_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
        }
        self.font_dpi = target;
        self.ui_font = create_font("Microsoft YaHei UI", -scale_px(12, target), 500);
        self.small_font = create_font("Microsoft YaHei UI", -scale_px(11, target), 400);
        self.mono_font = create_font("Consolas", -scale_px(12, target), 600);
    }

    fn magnifier_visible(&self) -> bool {
        self.hovered_button.is_none()
            && !self.annotations.tool.is_active()
            && !matches!(self.mode, InteractionMode::Annotating { .. })
            && self
                .screen
                .surface
                .pixel_rgb(self.mouse_x, self.mouse_y)
                .is_some()
    }

    fn compute_dimension_badge_rect(&self, r: Rect) -> Rect {
        let mon = self.screen.monitor_at(r.x, r.y);
        let dpi = mon.dpi;
        let m = mon.rect;
        let pill_w = scale_px(if self.selection.is_some() { 98 } else { 222 }, dpi);
        let pill_h = scale_px(24, dpi);
        let margin = scale_px(8, dpi);
        let bx = r.x.clamp(
            m.x + margin,
            (m.right() - pill_w - margin).max(m.x + margin),
        );
        let by = if r.y - pill_h - margin >= m.y + 6 {
            r.y - pill_h - margin
        } else {
            (r.y + margin).min((m.bottom() - pill_h - 6).max(m.y + 6))
        };
        Rect::new(bx, by, pill_w, pill_h)
    }

    fn compute_magnifier_layout(&self) -> (Rect, u32, i32, i32, i32) {
        let mon = self.screen.monitor_at(self.mouse_x, self.mouse_y);
        let dpi = mon.dpi;
        let m = mon.rect;
        let sample_cells = 11;
        let zoom = scale_px(12, dpi).max(10);
        let view_size = sample_cells * zoom;
        let pad = scale_px(6, dpi);
        let footer_h = scale_px(54, dpi);
        let panel_w = view_size + pad * 2;
        let panel_h = pad + view_size + footer_h;
        let offset = scale_px(22, dpi);
        let edge = scale_px(8, dpi);

        let px = if self.mouse_x + offset + panel_w <= m.right() - edge {
            self.mouse_x + offset
        } else {
            (self.mouse_x - offset - panel_w).max(m.x + edge)
        };
        let py = if self.mouse_y + offset + panel_h <= m.bottom() - edge {
            self.mouse_y + offset
        } else {
            (self.mouse_y - offset - panel_h).max(m.y + edge)
        };
        (
            Rect::new(px, py, panel_w, panel_h),
            dpi,
            sample_cells,
            zoom,
            pad,
        )
    }

    fn compute_tooltip_rect(&self, btn_r: Rect, tip: &str) -> Rect {
        let mon = self.screen.monitor_at(btn_r.x, btn_r.y);
        let dpi = self.toolbar_dpi.max(96);
        let m = mon.rect;
        let tip_w = scale_px((tip.chars().count() as i32 * 12 + 20).clamp(54, 156), dpi);
        let tip_h = scale_px(24, dpi);
        let gap = scale_px(8, dpi);
        let tx = (btn_r.x + (btn_r.width - tip_w) / 2)
            .clamp(m.x + gap, (m.right() - tip_w - gap).max(m.x + gap));
        let ty = if self.toolbar_rect.y - tip_h - gap >= m.y + 6 {
            self.toolbar_rect.y - tip_h - gap
        } else {
            let bottom_ref = if !self.style_rect.is_empty() {
                self.style_rect.bottom()
            } else {
                self.toolbar_rect.bottom()
            };
            (bottom_ref + gap).min((m.bottom() - tip_h - 6).max(m.y + 6))
        };
        Rect::new(tx, ty, tip_w, tip_h)
    }

    fn snapshot_dirty(&self) -> FrameDirtySnapshot {
        let bounds = self.screen.local_bounds();
        let active = self.active_rect().filter(|r| !r.is_empty());
        let active_ui = if let Some(a) = active {
            let frame = a.inflate_clamped(12, bounds);
            let badge = self
                .compute_dimension_badge_rect(a)
                .inflate_clamped(12, bounds);
            frame.union(badge)
        } else {
            Rect::default()
        };

        let mut toolbar_ui = if !self.toolbar_rect.is_empty() {
            self.toolbar_rect.inflate_clamped(16, bounds)
        } else {
            Rect::default()
        };
        if !self.style_rect.is_empty() {
            toolbar_ui = toolbar_ui.union(self.style_rect.inflate_clamped(14, bounds));
        }
        if let Some(hk) = self.hovered_button {
            for b in self.toolbar_buttons.iter().chain(self.style_buttons.iter()) {
                if b.kind == hk {
                    let tip_r = self.compute_tooltip_rect(b.rect, b.tooltip);
                    toolbar_ui = toolbar_ui.union(tip_r.inflate_clamped(12, bounds));
                    break;
                }
            }
        }

        let magnifier_ui = if self.magnifier_visible() {
            let (card, ..) = self.compute_magnifier_layout();
            card.inflate_clamped(16, bounds)
        } else {
            Rect::default()
        };

        let draft_ui = if let InteractionMode::Annotating { draft, .. } = &self.mode {
            draft.visual_bounds().clamp_to(bounds)
        } else {
            Rect::default()
        };

        let cursor_ring_ui = self.cursor_size_preview_bounds();

        FrameDirtySnapshot {
            active,
            active_ui,
            toolbar_ui,
            toolbar_state: (
                self.hovered_button,
                self.annotations.tool,
                self.annotations.redact_mode,
                self.annotations.redact_color_idx,
                self.annotations.color_idx,
                self.annotations.active_size_value(),
                self.annotations.can_undo(),
                self.annotations.can_redo(),
            ),
            magnifier_ui,
            cursor_ring_ui,
            color_format: self.color_format,
            draft_ui,
            items_len: self.annotations.items.len(),
            filter_rev: self.annotations.filter_revision(),
            content_rev: self.annotations.content_revision(),
        }
    }

    fn cursor_size_preview_bounds(&self) -> Rect {
        if self.mode != InteractionMode::Selected
            || !self.annotations.supports_wheel_size()
            || self.hovered_button.is_some()
        {
            return Rect::default();
        }
        let Some(sel) = self.selection else {
            return Rect::default();
        };
        if !sel.contains(self.mouse_x, self.mouse_y) {
            return Rect::default();
        }
        let r = match self.annotations.tool {
            AnnotationTool::Number => self.annotations.number_badge_radius() + 6,
            AnnotationTool::Rect
            | AnnotationTool::Ellipse
            | AnnotationTool::Arrow
            | AnnotationTool::Brush => (self.annotations.thickness() / 2 + 8).max(10),
            _ => 12,
        };
        Rect::new(self.mouse_x - r, self.mouse_y - r, r * 2, r * 2)
            .clamp_to(self.screen.local_bounds())
    }

    fn invalidate_delta(&self, hwnd: HWND, before: FrameDirtySnapshot) {
        let after = self.snapshot_dirty();
        let mut dirty = Rect::default();

        if before.active != after.active
            || before.items_len != after.items_len
            || before.filter_rev != after.filter_rev
            || before.content_rev != after.content_rev
        {
            dirty = dirty.union(before.active_ui).union(after.active_ui);
        }
        if before.toolbar_ui != after.toolbar_ui || before.toolbar_state != after.toolbar_state {
            dirty = dirty.union(before.toolbar_ui).union(after.toolbar_ui);
        }
        if before.magnifier_ui != after.magnifier_ui || before.color_format != after.color_format {
            dirty = dirty.union(before.magnifier_ui).union(after.magnifier_ui);
        }
        if before.cursor_ring_ui != after.cursor_ring_ui
            || before.toolbar_state.5 != after.toolbar_state.5
        {
            dirty = dirty
                .union(before.cursor_ring_ui)
                .union(after.cursor_ring_ui);
        }
        if before.draft_ui != after.draft_ui
            || (!after.draft_ui.is_empty() && before.toolbar_state.5 != after.toolbar_state.5)
        {
            dirty = dirty.union(before.draft_ui).union(after.draft_ui);
        }

        let clipped = dirty.clamp_to(self.screen.local_bounds());
        if !clipped.is_empty() {
            let rc = RECT {
                left: clipped.x,
                top: clipped.y,
                right: clipped.right(),
                bottom: clipped.bottom(),
            };
            unsafe {
                let _ = InvalidateRect(hwnd, Some(&rc), false);
            }
        }
    }

    fn update_hover_snap(&mut self) {
        if !self.window_snap || self.mode != InteractionMode::Hover {
            self.hover_snap = None;
            return;
        }
        self.hover_snap = self
            .screen
            .window_rects
            .iter()
            .copied()
            .find(|r| r.contains(self.mouse_x, self.mouse_y));
    }

    fn rebuild_toolbar(&mut self) {
        self.toolbar_buttons.clear();
        self.toolbar_dividers.clear();
        self.style_buttons.clear();
        self.toolbar_rect = Rect::default();
        self.style_rect = Rect::default();
        self.style_divider_x = None;

        if self.mode != InteractionMode::Selected {
            return;
        }
        let Some(sel) = self.selection else {
            return;
        };
        if sel.is_empty() {
            return;
        }

        // Anchor & scale toolbar to the single physical monitor containing the selection's anchor corner
        // so it NEVER splits across a multi-monitor bezel seam!
        let mon = self
            .screen
            .monitor_at((sel.right() - 1).max(sel.x), (sel.bottom() - 1).max(sel.y));
        let dpi = mon.dpi.clamp(96, 288);
        self.toolbar_dpi = dpi;
        let bounds = mon.rect;

        enum Slot {
            Btn(ToolbarItemKind, IconKind, &'static str),
            Sep,
        }
        const LAYOUT: &[Slot] = &[
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Rect),
                IconKind::Rect,
                "矩形 (Shift正方形)",
            ),
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Ellipse),
                IconKind::Ellipse,
                "椭圆 (Shift正圆)",
            ),
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Arrow),
                IconKind::Arrow,
                "箭头 (Shift 45°吸附)",
            ),
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Brush),
                IconKind::Brush,
                "平滑画笔",
            ),
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Redact),
                IconKind::SolidRedact,
                "打码脱敏 (涂黑防AI / 马赛克 / 模糊)",
            ),
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Number),
                IconKind::Number,
                "序号标记",
            ),
            Slot::Btn(
                ToolbarItemKind::Tool(AnnotationTool::Text),
                IconKind::Text,
                "文字标注",
            ),
            Slot::Sep,
            Slot::Btn(ToolbarItemKind::Undo, IconKind::Undo, "撤销 (Ctrl+Z)"),
            Slot::Btn(ToolbarItemKind::Redo, IconKind::Redo, "重做 (Ctrl+Y)"),
            Slot::Sep,
            Slot::Btn(
                ToolbarItemKind::LongShot,
                IconKind::LongShot,
                "截长图 (L · 自动滚动)",
            ),
            Slot::Btn(ToolbarItemKind::Ocr, IconKind::Ocr, "系统 OCR (O)"),
            Slot::Btn(
                ToolbarItemKind::Translate,
                IconKind::Translate,
                "截图翻译 (T)",
            ),
            Slot::Btn(ToolbarItemKind::AiAnalyze, IconKind::Ai, "AI 视觉解析 (F2)"),
            Slot::Sep,
            Slot::Btn(ToolbarItemKind::Pin, IconKind::Pin, "置顶贴图 (F3)"),
            Slot::Btn(ToolbarItemKind::Save, IconKind::Save, "保存 PNG (Ctrl+S)"),
            Slot::Btn(ToolbarItemKind::Cancel, IconKind::Cancel, "取消 (ESC)"),
            Slot::Btn(ToolbarItemKind::Copy, IconKind::Copy, "完成复制 (Enter)"),
        ];

        let btn_sz = scale_px(30, dpi);
        let gap = scale_px(2, dpi);
        let sep_w = scale_px(11, dpi);
        let pad_x = scale_px(7, dpi);
        let pad_y = scale_px(5, dpi);
        let bar_h = btn_sz + pad_y * 2;

        let mut content_w = pad_x * 2;
        for (i, slot) in LAYOUT.iter().enumerate() {
            match slot {
                Slot::Btn(..) => content_w += btn_sz,
                Slot::Sep => content_w += sep_w,
            }
            if i + 1 < LAYOUT.len() {
                content_w += gap;
            }
        }

        let show_sub = self.annotations.tool.is_active();
        let sub_h = scale_px(34, dpi);
        let sub_gap = scale_px(8, dpi);
        let margin = scale_px(10, dpi);
        let combined_h = bar_h + if show_sub { sub_gap + sub_h } else { 0 };

        let bar_x = (sel.right() - content_w).clamp(
            bounds.x + margin,
            (bounds.right() - content_w - margin).max(bounds.x + margin),
        );
        let bar_y = if sel.bottom() + margin + combined_h <= bounds.bottom() - 8 {
            sel.bottom() + margin
        } else if sel.y - margin - combined_h >= bounds.y + 8 {
            sel.y - margin - combined_h
        } else {
            (sel.bottom() - combined_h - margin).clamp(
                bounds.y + margin,
                (bounds.bottom() - combined_h - margin).max(bounds.y + margin),
            )
        };

        self.toolbar_rect = Rect::new(bar_x, bar_y, content_w, bar_h);

        let mut cx = bar_x + pad_x;
        let by = bar_y + pad_y;
        for slot in LAYOUT {
            match *slot {
                Slot::Btn(kind, icon, tooltip) => {
                    self.toolbar_buttons.push(ToolbarButton {
                        kind,
                        icon: Some(icon),
                        tooltip,
                        rect: Rect::new(cx, by, btn_sz, btn_sz),
                    });
                    cx += btn_sz + gap;
                }
                Slot::Sep => {
                    self.toolbar_dividers.push(cx + sep_w / 2);
                    cx += sep_w + gap;
                }
            }
        }

        if show_sub {
            let sub_y = bar_y + bar_h + sub_gap;
            let sw_sz = scale_px(24, dpi);
            let sw_pad_y = (sub_h - sw_sz) / 2;
            let mut sx = bar_x + scale_px(10, dpi);

            if self.annotations.tool == AnnotationTool::Redact {
                let mode_sz = scale_px(26, dpi);
                let mode_pad_y = (sub_h - mode_sz) / 2;
                for (mode, icon, tip) in [
                    (
                        RedactMode::Solid,
                        IconKind::SolidRedact,
                        "涂黑遮挡（不可逆防AI破解）",
                    ),
                    (RedactMode::Mosaic, IconKind::Mosaic, "马赛克"),
                    (RedactMode::Blur, IconKind::Blur, "高斯模糊"),
                ] {
                    self.style_buttons.push(ToolbarButton {
                        kind: ToolbarItemKind::RedactMode(mode),
                        icon: Some(icon),
                        tooltip: tip,
                        rect: Rect::new(sx, sub_y + mode_pad_y, mode_sz, mode_sz),
                    });
                    sx += mode_sz + scale_px(3, dpi);
                }
                self.style_divider_x = Some(sx + scale_px(4, dpi));
                sx += scale_px(13, dpi);

                if self.annotations.redact_mode == RedactMode::Solid {
                    const REDACT_TIPS: [&str; 4] = ["纯黑涂码", "深灰涂码", "纯白遮挡", "浅灰遮挡"];
                    for (idx, tip) in REDACT_TIPS.iter().enumerate() {
                        self.style_buttons.push(ToolbarButton {
                            kind: ToolbarItemKind::RedactColor(idx),
                            icon: None,
                            tooltip: tip,
                            rect: Rect::new(sx, sub_y + sw_pad_y, sw_sz, sw_sz),
                        });
                        sx += sw_sz + scale_px(2, dpi);
                    }
                } else {
                    let pill_w = scale_px(76, dpi);
                    self.style_buttons.push(ToolbarButton {
                        kind: ToolbarItemKind::SizeReadout,
                        icon: None,
                        tooltip: "滚轮实时调当前标注强度",
                        rect: Rect::new(sx, sub_y + sw_pad_y, pill_w, sw_sz),
                    });
                    sx += pill_w + scale_px(2, dpi);
                }
            } else {
                // PixPin-style live mouse-wheel stroke/size readout pill (replaces fixed 3 dots)
                let pill_w = scale_px(76, dpi);
                self.style_buttons.push(ToolbarButton {
                    kind: ToolbarItemKind::SizeReadout,
                    icon: None,
                    tooltip: "画完可滚轮实时改粗细 (左键+ / 右键-)",
                    rect: Rect::new(sx, sub_y + sw_pad_y, pill_w, sw_sz),
                });
                sx += pill_w + scale_px(2, dpi);
                if self.annotations.tool.uses_color() {
                    self.style_divider_x = Some(sx + scale_px(4, dpi));
                    sx += scale_px(13, dpi);
                    for idx in 0..COLOR_PALETTE.len() {
                        self.style_buttons.push(ToolbarButton {
                            kind: ToolbarItemKind::ColorSwatch(idx),
                            icon: None,
                            tooltip: "颜色",
                            rect: Rect::new(sx, sub_y + sw_pad_y, sw_sz, sw_sz),
                        });
                        sx += sw_sz + scale_px(1, dpi);
                    }
                }
            }

            let sub_w = (sx - bar_x) + scale_px(8, dpi);
            self.style_rect = Rect::new(bar_x, sub_y, sub_w, sub_h);
        }
    }

    fn hit_test_toolbar(&self, x: i32, y: i32) -> Option<ToolbarItemKind> {
        for b in &self.toolbar_buttons {
            if b.rect.contains(x, y) {
                return Some(b.kind);
            }
        }
        for b in &self.style_buttons {
            if b.rect.contains(x, y) {
                return Some(b.kind);
            }
        }
        None
    }

    fn update_annotation_draft(&mut self) {
        let bounds = self.screen.local_bounds();
        let sel = self.selection.unwrap_or(bounds);
        let cx = self.mouse_x.clamp(sel.x, sel.right());
        let cy = self.mouse_y.clamp(sel.y, sel.bottom());
        let shift_down = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };

        if let InteractionMode::Annotating {
            start_x,
            start_y,
            draft,
        } = &mut self.mode
        {
            match draft {
                Annotation::Rect { rect, .. } | Annotation::Ellipse { rect, .. } => {
                    if shift_down {
                        let dx = cx - *start_x;
                        let dy = cy - *start_y;
                        let sx = if dx >= 0 { 1 } else { -1 };
                        let sy = if dy >= 0 { 1 } else { -1 };
                        let max_x = if sx > 0 {
                            sel.right() - *start_x
                        } else {
                            *start_x - sel.x
                        };
                        let max_y = if sy > 0 {
                            sel.bottom() - *start_y
                        } else {
                            *start_y - sel.y
                        };
                        let side = dx.abs().max(dy.abs()).min(max_x).min(max_y);
                        *rect = Rect::from_points(
                            *start_x,
                            *start_y,
                            *start_x + sx * side,
                            *start_y + sy * side,
                        );
                    } else {
                        *rect = Rect::from_points(*start_x, *start_y, cx, cy).clamp_to(sel);
                    }
                }
                Annotation::SolidRedact { rect, .. }
                | Annotation::Mosaic { rect, .. }
                | Annotation::Blur { rect, .. } => {
                    *rect = Rect::from_points(*start_x, *start_y, cx, cy).clamp_to(sel);
                }
                Annotation::Arrow { x2, y2, .. } => {
                    if shift_down {
                        let dx = (cx - *start_x) as f64;
                        let dy = (cy - *start_y) as f64;
                        let len = dx.hypot(dy);
                        let step = std::f64::consts::FRAC_PI_4;
                        let snapped = (dy.atan2(dx) / step).round() * step;
                        let tx = (*start_x as f64 + len * snapped.cos()).round() as i32;
                        let ty = (*start_y as f64 + len * snapped.sin()).round() as i32;
                        *x2 = tx.clamp(sel.x, sel.right());
                        *y2 = ty.clamp(sel.y, sel.bottom());
                    } else {
                        *x2 = cx;
                        *y2 = cy;
                    }
                }
                Annotation::Brush { points, .. }
                    if points
                        .last()
                        .is_none_or(|&(lx, ly)| (lx - cx).abs() + (ly - cy).abs() >= 2) =>
                {
                    points.push((cx, cy));
                }
                _ => {}
            }
        }
    }

    fn open_inline_text(&mut self, parent_hwnd: HWND, x: i32, y: i32) {
        self.commit_inline_text(parent_hwnd);
        let Some(sel) = self.selection else {
            return;
        };
        let clamped_x = x.clamp(sel.x + 2, (sel.right() - 80).max(sel.x + 2));
        let clamped_y = y.clamp(sel.y + 2, (sel.bottom() - 32).max(sel.y + 2));
        let box_w = (sel.right() - clamped_x - 4).clamp(120, 320);
        let font_sz = self.annotations.text_font_size();
        let box_h = (font_sz + 12).max(28);
        let font = create_font("Microsoft YaHei UI", -font_sz, 600);

        let cls = to_wide_null("EDIT");
        let empty = to_wide_null("");
        let hinst = current_module();
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                clamped_x,
                clamped_y,
                box_w,
                box_h,
                parent_hwnd,
                None,
                hinst,
                None,
            )
        };
        let Ok(edit_hwnd) = edit else {
            unsafe {
                let _ = DeleteObject(font);
            }
            return;
        };

        unsafe {
            let _ = SendMessageW(edit_hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            let orig_proc = SetWindowLongPtrW(
                edit_hwnd,
                GWLP_WNDPROC,
                inline_edit_subclass_proc as *const () as isize,
            );
            SetWindowLongPtrW(edit_hwnd, GWLP_USERDATA, orig_proc);
            let _ = SetFocus(edit_hwnd);
            self.inline_text = Some(InlineTextInput {
                hwnd: edit_hwnd,
                orig_proc,
                x: clamped_x,
                y: clamped_y,
                font,
            });
        }
    }

    fn commit_inline_text(&mut self, parent_hwnd: HWND) {
        let Some(inp) = self.inline_text.take() else {
            return;
        };
        let mut buf = vec![0u16; 512];
        let len = unsafe { GetWindowTextW(inp.hwnd, &mut buf) as usize };
        let text = if len > 0 {
            wide_slice_to_string(&buf[..len.min(buf.len())])
        } else {
            String::new()
        };
        unsafe {
            let _ = SetWindowLongPtrW(inp.hwnd, GWLP_WNDPROC, inp.orig_proc);
            let _ = DestroyWindow(inp.hwnd);
            if !inp.font.is_invalid() {
                let _ = DeleteObject(inp.font);
            }
            let _ = SetFocus(parent_hwnd);
        }
        if !text.trim().is_empty() {
            let color = self.annotations.color();
            let font_size = self.annotations.text_font_size();
            self.annotations.push(Annotation::Text {
                x: inp.x,
                y: inp.y,
                text,
                color,
                font_size,
            });
        }
    }

    fn cancel_inline_text(&mut self, parent_hwnd: HWND) {
        let Some(inp) = self.inline_text.take() else {
            return;
        };
        unsafe {
            let _ = SetWindowLongPtrW(inp.hwnd, GWLP_WNDPROC, inp.orig_proc);
            let _ = DestroyWindow(inp.hwnd);
            if !inp.font.is_invalid() {
                let _ = DeleteObject(inp.font);
            }
            let _ = SetFocus(parent_hwnd);
        }
    }

    fn finish(&mut self, hwnd: HWND, outcome: CaptureOutcome) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.pending_destroy = true;
        self.cancel_inline_text(hwnd);
        let boxed = Box::new(outcome);
        let ptr = Box::into_raw(boxed) as isize;
        unsafe {
            let _ = ReleaseCapture();
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = PostMessageW(
                self.controller_hwnd,
                WM_APP_CAPTURE_OUTCOME,
                WPARAM(0),
                LPARAM(ptr),
            );
        }
    }

    fn build_annotated_crop(&mut self, hwnd: HWND) -> Option<(Bitmap, Rect)> {
        self.commit_inline_text(hwnd);
        let sel = self.selection?;
        let mut cropped = self.screen.surface.crop_to_bitmap(sel)?;
        if !self.annotations.items.is_empty() {
            composite_annotations_onto_bitmap(&mut cropped, sel, &self.annotations.items);
        }
        let dpi = self.screen.monitor_at(sel.x, sel.y).dpi;
        let corner_r = screenshot_corner_radius(dpi);
        if corner_r >= 1.0 {
            cropped.apply_rounded_corners(corner_r);
        }
        let screen_rect = self.screen.to_screen_rect(sel);
        Some((cropped, screen_rect))
    }

    fn handle_toolbar_click(&mut self, hwnd: HWND, kind: ToolbarItemKind) {
        let before = self.snapshot_dirty();
        match kind {
            ToolbarItemKind::Tool(tool) => {
                self.commit_inline_text(hwnd);
                self.annotations.finish_active_edit();
                self.annotations.tool = if self.annotations.tool == tool {
                    AnnotationTool::None
                } else {
                    tool
                };
                self.rebuild_toolbar();
                self.invalidate_delta(hwnd, before);
            }
            ToolbarItemKind::RedactMode(mode) => {
                self.annotations.finish_active_edit();
                self.annotations.redact_mode = mode;
                self.rebuild_toolbar();
                self.invalidate_delta(hwnd, before);
            }
            ToolbarItemKind::RedactColor(idx) => {
                self.annotations.set_redact_color_idx(idx);
                self.invalidate_delta(hwnd, before);
            }
            ToolbarItemKind::ColorSwatch(idx) => {
                self.annotations.set_color_idx(idx);
                self.invalidate_delta(hwnd, before);
            }
            ToolbarItemKind::SizeReadout => {
                if self.annotations.adjust_size_by_wheel(1) {
                    self.invalidate_delta(hwnd, before);
                }
            }
            ToolbarItemKind::Undo => {
                self.commit_inline_text(hwnd);
                if self.annotations.undo() {
                    self.invalidate_delta(hwnd, before);
                }
            }
            ToolbarItemKind::Redo => {
                self.commit_inline_text(hwnd);
                if self.annotations.redo() {
                    self.invalidate_delta(hwnd, before);
                }
            }
            ToolbarItemKind::LongShot => {
                if let Some(sel) = self.selection
                    && sel.width >= 32
                    && sel.height >= 32
                {
                    let screen_rect = self.screen.to_screen_rect(sel);
                    self.finish(hwnd, CaptureOutcome::StartLongShot { screen_rect });
                }
            }
            ToolbarItemKind::Ocr => {
                if let Some((bitmap, screen_rect)) = self.build_annotated_crop(hwnd) {
                    self.finish(
                        hwnd,
                        CaptureOutcome::OcrBitmap {
                            bitmap,
                            screen_rect,
                        },
                    );
                }
            }
            ToolbarItemKind::Translate => {
                if let Some((bitmap, screen_rect)) = self.build_annotated_crop(hwnd) {
                    self.finish(
                        hwnd,
                        CaptureOutcome::TranslateBitmap {
                            bitmap,
                            screen_rect,
                        },
                    );
                }
            }
            ToolbarItemKind::Pin => {
                if let Some((bitmap, screen_rect)) = self.build_annotated_crop(hwnd) {
                    self.finish(
                        hwnd,
                        CaptureOutcome::PinBitmap {
                            bitmap,
                            screen_rect,
                        },
                    );
                }
            }
            ToolbarItemKind::AiAnalyze => {
                if let Some((bitmap, screen_rect)) = self.build_annotated_crop(hwnd) {
                    self.finish(
                        hwnd,
                        CaptureOutcome::AiAnalyze {
                            bitmap,
                            screen_rect,
                        },
                    );
                }
            }
            ToolbarItemKind::Save => {
                if let Some((bitmap, _)) = self.build_annotated_crop(hwnd) {
                    self.finish(hwnd, CaptureOutcome::SaveBitmap(bitmap));
                }
            }
            ToolbarItemKind::Copy => {
                if let Some((bitmap, _)) = self.build_annotated_crop(hwnd) {
                    self.finish(hwnd, CaptureOutcome::CopyBitmap(bitmap));
                }
            }
            ToolbarItemKind::Cancel => self.finish(hwnd, CaptureOutcome::Cancel),
        }
    }

    fn ensure_baked_filters(&mut self, sel: Rect) {
        let rev = self.annotations.filter_revision();
        let up_to_date = self
            .filter_cache
            .as_ref()
            .is_some_and(|c| c.revision == rev && c.sel == sel);
        if up_to_date {
            return;
        }
        let Some(mut sub) = self.screen.surface.crop_to_bitmap(sel) else {
            self.filter_cache = None;
            return;
        };
        let local_clip = Rect::new(0, 0, sel.width, sel.height);
        apply_pixel_annotations(
            &mut sub.bgra,
            sel.width as usize,
            sel.height as usize,
            local_clip,
            sel.x,
            sel.y,
            &self.annotations.items,
        );
        self.filter_cache = Some(BakedFilterCache {
            revision: rev,
            sel,
            bgra: sub.bgra,
        });
    }

    fn render(&mut self, paint_dc: HDC, paint_rect: Rect) {
        let bounds = self.screen.local_bounds();
        let clip = paint_rect.clamp_to(bounds);
        if clip.is_empty() {
            return;
        }

        let w = self.screen.width() as i32;
        let h = self.screen.height() as i32;
        let back = self.back_surface.dc;

        unsafe {
            // 1. Blit original frozen desktop ONLY inside the dirty paint rectangle.
            let _ = BitBlt(
                back,
                clip.x,
                clip.y,
                clip.width,
                clip.height,
                self.screen.surface.dc,
                clip.x,
                clip.y,
                SRCCOPY,
            );

            // 2. Hardware-dim ONLY the exterior strips surrounding `active_rect` (zero 37.5 MB dim buffer!).
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: DIM_ALPHA,
                AlphaFormat: 0,
            };
            let active = self.active_rect().filter(|r| !r.is_empty());
            if let Some(a) = active {
                let exterior_strips = [
                    Rect::new(0, 0, w, a.y),
                    Rect::new(0, a.bottom(), w, h - a.bottom()),
                    Rect::new(0, a.y, a.x, a.height),
                    Rect::new(a.right(), a.y, w - a.right(), a.height),
                ];
                for strip in exterior_strips {
                    let s = strip.intersect(clip);
                    if !s.is_empty() {
                        let _ = GdiAlphaBlend(
                            back,
                            s.x,
                            s.y,
                            s.width,
                            s.height,
                            self.dim_tile.dc,
                            0,
                            0,
                            1,
                            1,
                            blend,
                        );
                    }
                }
            } else {
                let _ = GdiAlphaBlend(
                    back,
                    clip.x,
                    clip.y,
                    clip.width,
                    clip.height,
                    self.dim_tile.dc,
                    0,
                    0,
                    1,
                    1,
                    blend,
                );
            }

            // 3. Render committed + live annotations inside `active` (intersected with `clip`).
            if let Some(active) = active {
                if let Some(sel) = self.selection {
                    let sel_clip = sel.intersect(clip);
                    if !sel_clip.is_empty() {
                        if self.annotations.has_committed_filters() {
                            self.ensure_baked_filters(sel);
                            if let Some(ref cache) = self.filter_cache {
                                let dst_stride = (w as usize) * 4;
                                let cache_stride = (sel.width as usize) * 4;
                                let copy_bytes = (sel_clip.width as usize) * 4;
                                let dst_buf = self.back_surface.pixels_mut();
                                for row in 0..sel_clip.height as usize {
                                    let sy = (sel_clip.y - sel.y) as usize + row;
                                    let sx = (sel_clip.x - sel.x) as usize;
                                    let src_off = sy * cache_stride + sx * 4;
                                    let dst_off = (sel_clip.y as usize + row) * dst_stride
                                        + (sel_clip.x as usize) * 4;
                                    dst_buf[dst_off..dst_off + copy_bytes].copy_from_slice(
                                        &cache.bgra[src_off..src_off + copy_bytes],
                                    );
                                }
                            }
                        } else {
                            self.filter_cache = None;
                        }

                        if let InteractionMode::Annotating { draft, .. } = &self.mode
                            && draft.is_pixel_filter()
                        {
                            apply_pixel_annotations(
                                self.back_surface.pixels_mut(),
                                w as usize,
                                h as usize,
                                sel,
                                0,
                                0,
                                std::slice::from_ref(draft),
                            );
                        }

                        let has_gdi_text = self.annotations.items.iter().any(|a| {
                            matches!(a, Annotation::Number { .. } | Annotation::Text { .. })
                        }) || matches!(
                            &self.mode,
                            InteractionMode::Annotating {
                                draft: Annotation::Number { .. } | Annotation::Text { .. },
                                ..
                            }
                        );

                        if !has_gdi_text {
                            let mut canvas = Canvas::new(self.back_surface.pixels_mut(), w, h);
                            canvas.set_clip(sel_clip);
                            for item in &self.annotations.items {
                                draw_canvas_annotation(&mut canvas, item, 0, 0);
                            }
                            if let InteractionMode::Annotating { draft, .. } = &self.mode {
                                draw_canvas_annotation(&mut canvas, draft, 0, 0);
                            }
                        } else {
                            let saved = SaveDC(back);
                            IntersectClipRect(
                                back,
                                sel_clip.x,
                                sel_clip.y,
                                sel_clip.right(),
                                sel_clip.bottom(),
                            );
                            for item in &self.annotations.items {
                                {
                                    let mut canvas =
                                        Canvas::new(self.back_surface.pixels_mut(), w, h);
                                    canvas.set_clip(sel_clip);
                                    draw_canvas_annotation(&mut canvas, item, 0, 0);
                                }
                                draw_gdi_text_annotation(back, item, 0, 0);
                            }
                            if let InteractionMode::Annotating { draft, .. } = &self.mode {
                                {
                                    let mut canvas =
                                        Canvas::new(self.back_surface.pixels_mut(), w, h);
                                    canvas.set_clip(sel_clip);
                                    draw_canvas_annotation(&mut canvas, draft, 0, 0);
                                }
                                draw_gdi_text_annotation(back, draft, 0, 0);
                            }
                            let _ = RestoreDC(back, saved);
                        }
                    }
                }

                // Crisp anti-aliased selection outline (Win11 rounded / Win10 right-angled) & handles.
                if !active
                    .inflate_clamped(10, bounds)
                    .intersect(clip)
                    .is_empty()
                {
                    let mon_dpi = self.screen.monitor_at(active.x, active.y).dpi;
                    let corner_r = screenshot_corner_radius(mon_dpi)
                        .min(active.width.min(active.height) as f32 * 0.25);
                    let mut canvas = Canvas::new(self.back_surface.pixels_mut(), w, h);
                    canvas.set_clip(clip);
                    if corner_r >= 1.0 {
                        canvas.dim_exterior_rounded_corners(active, corner_r, DIM_ALPHA);
                    }
                    canvas.stroke_rounded_rect(active, corner_r.max(0.5), 2.0, SELECTION_ACCENT);
                    if self.selection.is_some() && !self.annotations.tool.is_active() {
                        draw_circular_handles(&mut canvas, active);
                    }
                    if self.mode == InteractionMode::Selected
                        && let Some(active_item) = self.annotations.active_edit_annotation()
                    {
                        let anchor_clip = active.inflate_clamped(6, bounds).intersect(clip);
                        if !anchor_clip.is_empty() {
                            canvas.set_clip(anchor_clip);
                            draw_active_edit_anchors(&mut canvas, active_item);
                        }
                    }
                }

                self.draw_dimension_badge(active, clip);
            }

            // 4. Draw frosted dark glass floating icon dock + style sub-dock + hover tooltip.
            if !self.toolbar_buttons.is_empty() {
                self.draw_toolbar(clip);
            }

            // 5. Draw sleek rounded pixel magnifier card when picking/selecting,
            //    or live stroke-diameter preview ring under cursor when an annotation tool is active.
            if self.magnifier_visible() {
                self.draw_magnifier(clip);
            } else {
                let ring_bounds = self.cursor_size_preview_bounds();
                if !ring_bounds.is_empty() && !ring_bounds.intersect(clip).is_empty() {
                    let mut canvas = Canvas::new(self.back_surface.pixels_mut(), w, h);
                    canvas.set_clip(clip);
                    let c = self.annotations.color();
                    let col = Rgba::new(c.r, c.g, c.b, 210);
                    match self.annotations.tool {
                        AnnotationTool::Number => {
                            let r = self.annotations.number_badge_radius() as f32;
                            canvas.stroke_circle(
                                self.mouse_x as f32,
                                self.mouse_y as f32,
                                r,
                                1.8,
                                col,
                            );
                        }
                        AnnotationTool::Rect
                        | AnnotationTool::Ellipse
                        | AnnotationTool::Arrow
                        | AnnotationTool::Brush => {
                            let r = (self.annotations.thickness() as f32 * 0.5).max(2.0);
                            canvas.fill_circle(
                                self.mouse_x as f32,
                                self.mouse_y as f32,
                                r,
                                Rgba::new(c.r, c.g, c.b, 140),
                                Some((1.2, Rgba::rgb(255, 255, 255))),
                            );
                        }
                        _ => {}
                    }
                }
            }

            // 6. Present ONLY the dirty paint region in a single flicker-free BitBlt.
            let _ = BitBlt(
                paint_dc,
                clip.x,
                clip.y,
                clip.width,
                clip.height,
                back,
                clip.x,
                clip.y,
                SRCCOPY,
            );
        }
    }

    fn draw_dimension_badge(&mut self, r: Rect, clip: Rect) {
        let pill = self.compute_dimension_badge_rect(r);
        let bounds = self.screen.local_bounds();
        if pill.inflate_clamped(10, bounds).intersect(clip).is_empty() {
            return;
        }
        let mon = self.screen.monitor_at(r.x, r.y);
        self.ensure_fonts_for_dpi(mon.dpi);

        let w = self.screen.width() as i32;
        let h = self.screen.height() as i32;
        let label = if self.selection.is_some() {
            format!("{} × {}", r.width, r.height)
        } else {
            format!("{} × {}  ·  单击吸附 / 拖拽", r.width, r.height)
        };

        {
            let mut canvas = Canvas::new(self.back_surface.pixels_mut(), w, h);
            canvas.set_clip(clip);
            canvas.draw_soft_shadow(pill, 7.0, 6, 80);
            canvas.fill_rounded_rect(pill, 7.0, GLASS_BG, Some(GLASS_BORDER));
        }

        let hdc = self.back_surface.dc;
        unsafe {
            let saved = SaveDC(hdc);
            IntersectClipRect(hdc, clip.x, clip.y, clip.right(), clip.bottom());
            let old_font = SelectObject(hdc, self.ui_font);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, rgb(15, 23, 42));
            let mut tr = RECT {
                left: pill.x,
                top: pill.y,
                right: pill.right(),
                bottom: pill.bottom(),
            };
            let mut wide: Vec<u16> = label.encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut wide,
                &mut tr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, old_font);
            let _ = RestoreDC(hdc, saved);
        }
    }

    fn draw_toolbar(&mut self, clip: Rect) {
        let bar = self.toolbar_rect;
        if bar.is_empty() {
            return;
        }
        let bounds = self.screen.local_bounds();
        let mut combined = bar.inflate_clamped(16, bounds);
        if !self.style_rect.is_empty() {
            combined = combined.union(self.style_rect.inflate_clamped(14, bounds));
        }
        let mut hovered_tooltip: Option<(Rect, &'static str)> = None;
        for btn in self.toolbar_buttons.iter().chain(self.style_buttons.iter()) {
            let hovered = self.hovered_button == Some(btn.kind);
            let disabled = (btn.kind == ToolbarItemKind::Undo && !self.annotations.can_undo())
                || (btn.kind == ToolbarItemKind::Redo && !self.annotations.can_redo());
            if hovered && !disabled {
                let tip_r = self.compute_tooltip_rect(btn.rect, btn.tooltip);
                combined = combined.union(tip_r.inflate_clamped(12, bounds));
                hovered_tooltip = Some((tip_r, btn.tooltip));
                break;
            }
        }
        if combined.intersect(clip).is_empty() {
            return;
        }

        let dpi = self.toolbar_dpi.max(96);
        self.ensure_fonts_for_dpi(dpi);
        let w = self.screen.width() as i32;
        let h = self.screen.height() as i32;

        {
            let mut canvas = Canvas::new(self.back_surface.pixels_mut(), w, h);
            canvas.set_clip(clip);

            canvas.draw_soft_shadow(bar, 10.0, 10, 110);
            canvas.fill_rounded_rect(bar, 10.0, GLASS_BG, Some(GLASS_BORDER));

            let div_pad = scale_px(9, dpi);
            for &dx in &self.toolbar_dividers {
                canvas.draw_v_divider(dx, bar.y + div_pad, bar.bottom() - div_pad, GLASS_DIVIDER);
            }

            for btn in &self.toolbar_buttons {
                let hovered = self.hovered_button == Some(btn.kind);
                let active_tool =
                    matches!(btn.kind, ToolbarItemKind::Tool(t) if t == self.annotations.tool);
                let disabled = (btn.kind == ToolbarItemKind::Undo && !self.annotations.can_undo())
                    || (btn.kind == ToolbarItemKind::Redo && !self.annotations.can_redo());

                if active_tool {
                    canvas.fill_rounded_rect(
                        btn.rect,
                        6.0,
                        Rgba::new(2, 132, 199, 28),
                        Some(Rgba::new(2, 132, 199, 140)),
                    );
                } else if btn.kind == ToolbarItemKind::AiAnalyze {
                    let bg = if hovered {
                        Rgba::new(14, 165, 233, 42)
                    } else {
                        Rgba::new(14, 165, 233, 18)
                    };
                    canvas.fill_rounded_rect(btn.rect, 6.0, bg, Some(Rgba::new(2, 132, 199, 95)));
                } else if hovered && !disabled {
                    canvas.fill_rounded_rect(btn.rect, 6.0, Rgba::new(15, 23, 42, 18), None);
                }

                let icon_col = if disabled {
                    ICON_DISABLED
                } else if active_tool || btn.kind == ToolbarItemKind::AiAnalyze {
                    ACCENT_SKY
                } else if btn.kind == ToolbarItemKind::Copy {
                    ACCENT_EMERALD
                } else if btn.kind == ToolbarItemKind::Cancel && hovered {
                    ACCENT_ROSE
                } else if hovered {
                    ICON_HOVER
                } else {
                    ICON_NORMAL
                };

                if let Some(icon) = btn.icon {
                    canvas.draw_icon(icon, btn.rect, icon_col);
                }
            }

            if !self.style_rect.is_empty() {
                let u = dpi as f32 / 96.0;
                canvas.draw_soft_shadow(self.style_rect, 9.0, 8, 95);
                canvas.fill_rounded_rect(self.style_rect, 9.0, GLASS_BG, Some(GLASS_BORDER));
                if let Some(dx) = self.style_divider_x {
                    let sp = scale_px(8, dpi);
                    canvas.draw_v_divider(
                        dx,
                        self.style_rect.y + sp,
                        self.style_rect.bottom() - sp,
                        GLASS_DIVIDER,
                    );
                }

                for btn in &self.style_buttons {
                    let cx = btn.rect.x as f32 + btn.rect.width as f32 * 0.5;
                    let cy = btn.rect.y as f32 + btn.rect.height as f32 * 0.5;
                    match btn.kind {
                        ToolbarItemKind::RedactMode(mode) => {
                            let selected = self.annotations.redact_mode == mode;
                            let hovered = self.hovered_button == Some(btn.kind);
                            if selected {
                                canvas.fill_rounded_rect(
                                    btn.rect,
                                    6.0,
                                    Rgba::new(2, 132, 199, 28),
                                    Some(Rgba::new(2, 132, 199, 145)),
                                );
                            } else if hovered {
                                canvas.fill_rounded_rect(
                                    btn.rect,
                                    6.0,
                                    Rgba::new(15, 23, 42, 16),
                                    None,
                                );
                            }
                            let icon_col = if selected {
                                ACCENT_SKY
                            } else if hovered {
                                ICON_HOVER
                            } else {
                                ICON_NORMAL
                            };
                            if let Some(icon) = btn.icon {
                                canvas.draw_icon(icon, btn.rect, icon_col);
                            }
                        }
                        ToolbarItemKind::RedactColor(idx) => {
                            let c = REDACT_PALETTE[idx];
                            let selected = self.annotations.redact_color_idx == idx;
                            if selected {
                                canvas.stroke_circle(cx, cy, 9.0 * u, 1.8 * u, ACCENT_SKY);
                            }
                            canvas.fill_circle(
                                cx,
                                cy,
                                (if selected { 6.6 } else { 7.4 }) * u,
                                Rgba::rgb(c.r, c.g, c.b),
                                Some((1.1 * u, Rgba::new(15, 23, 42, 85))),
                            );
                        }
                        ToolbarItemKind::SizeReadout => {
                            let hovered = self.hovered_button == Some(btn.kind);
                            canvas.fill_rounded_rect(
                                btn.rect,
                                6.0,
                                if hovered {
                                    Rgba::new(2, 132, 199, 26)
                                } else {
                                    Rgba::new(15, 23, 42, 10)
                                },
                                Some(Rgba::new(2, 132, 199, 75)),
                            );
                            // Actual live stroke preview dot on the left of the readout pill
                            let dot_x = btn.rect.x as f32 + 12.0 * u;
                            let raw_r = match self.annotations.tool {
                                AnnotationTool::Text => {
                                    self.annotations.text_font_size() as f32 * 0.16
                                }
                                AnnotationTool::Number => {
                                    self.annotations.number_badge_radius() as f32 * 0.3
                                }
                                AnnotationTool::Redact => {
                                    self.annotations.active_size_value() as f32 * 0.25
                                }
                                _ => self.annotations.thickness() as f32 * 0.45,
                            };
                            let dot_r = (raw_r * u).clamp(1.6 * u, 7.2 * u);
                            let dot_col = if self.annotations.tool.uses_color() {
                                let c = self.annotations.color();
                                Rgba::rgb(c.r, c.g, c.b)
                            } else {
                                ACCENT_SKY
                            };
                            canvas.fill_circle(
                                dot_x,
                                cy,
                                dot_r,
                                dot_col,
                                Some((0.8 * u, Rgba::new(15, 23, 42, 60))),
                            );
                        }
                        ToolbarItemKind::ColorSwatch(idx) => {
                            let c = COLOR_PALETTE[idx];
                            let selected = self.annotations.color_idx == idx;
                            if selected {
                                canvas.stroke_circle(cx, cy, 9.0 * u, 1.8 * u, ACCENT_SKY);
                            }
                            canvas.fill_circle(
                                cx,
                                cy,
                                (if selected { 6.6 } else { 7.4 }) * u,
                                Rgba::rgb(c.r, c.g, c.b),
                                Some((1.0 * u, Rgba::new(15, 23, 42, 55))),
                            );
                        }
                        _ => {}
                    }
                }
            }

            if let Some((tip_rect, _)) = hovered_tooltip {
                canvas.draw_soft_shadow(tip_rect, 6.0, 6, 75);
                canvas.fill_rounded_rect(
                    tip_rect,
                    6.0,
                    Rgba::new(255, 255, 255, 248),
                    Some(GLASS_BORDER),
                );
            }
        }

        // Render numeric live size readout inside the SizeReadout pill (mouse-wheel adjustable)
        if let Some(btn) = self
            .style_buttons
            .iter()
            .find(|b| b.kind == ToolbarItemKind::SizeReadout)
        {
            let label = self.annotations.active_size_label();
            let hdc = self.back_surface.dc;
            unsafe {
                let saved = SaveDC(hdc);
                IntersectClipRect(hdc, clip.x, clip.y, clip.right(), clip.bottom());
                let old_font = SelectObject(hdc, self.small_font);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, rgb(15, 23, 42));
                let mut tr = RECT {
                    left: btn.rect.x + scale_px(22, dpi),
                    top: btn.rect.y,
                    right: btn.rect.right() - scale_px(4, dpi),
                    bottom: btn.rect.bottom(),
                };
                let mut wide: Vec<u16> = label.encode_utf16().collect();
                DrawTextW(
                    hdc,
                    &mut wide,
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(hdc, old_font);
                let _ = RestoreDC(hdc, saved);
            }
        }

        if let Some((tip_rect, tip)) = hovered_tooltip {
            let hdc = self.back_surface.dc;
            unsafe {
                let saved = SaveDC(hdc);
                IntersectClipRect(hdc, clip.x, clip.y, clip.right(), clip.bottom());
                let old_font = SelectObject(hdc, self.small_font);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, rgb(15, 23, 42));
                let mut tr = RECT {
                    left: tip_rect.x,
                    top: tip_rect.y,
                    right: tip_rect.right(),
                    bottom: tip_rect.bottom(),
                };
                let mut wide: Vec<u16> = tip.encode_utf16().collect();
                DrawTextW(
                    hdc,
                    &mut wide,
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(hdc, old_font);
                let _ = RestoreDC(hdc, saved);
            }
        }
    }

    fn draw_magnifier(&mut self, clip: Rect) {
        let Some(color) = self.screen.surface.pixel_rgb(self.mouse_x, self.mouse_y) else {
            return;
        };
        let (card, dpi, sample_cells, zoom, pad) = self.compute_magnifier_layout();
        let bounds = self.screen.local_bounds();
        if card.inflate_clamped(14, bounds).intersect(clip).is_empty() {
            return;
        }
        self.ensure_fonts_for_dpi(dpi);

        let half = sample_cells / 2;
        let view_size = sample_cells * zoom;
        let sw = self.screen.width() as i32;
        let sh = self.screen.height() as i32;
        let px = card.x;
        let py = card.y;
        let panel_w = card.width;
        let panel_h = card.height;
        let view_x = px + pad;
        let view_y = py + pad;

        let src_x = (self.mouse_x - half).clamp(0, (sw - sample_cells).max(0));
        let src_y = (self.mouse_y - half).clamp(0, (sh - sample_cells).max(0));

        {
            let mut canvas = Canvas::new(self.back_surface.pixels_mut(), sw, sh);
            canvas.set_clip(clip);
            canvas.draw_soft_shadow(card, 10.0, 10, 115);
            canvas.fill_rounded_rect(card, 10.0, GLASS_BG, Some(GLASS_BORDER));
        }

        let hdc = self.back_surface.dc;
        unsafe {
            let saved = SaveDC(hdc);
            IntersectClipRect(hdc, clip.x, clip.y, clip.right(), clip.bottom());
            let _ = StretchBlt(
                hdc,
                view_x,
                view_y,
                view_size,
                view_size,
                self.screen.surface.dc,
                src_x,
                src_y,
                sample_cells,
                sample_cells,
                SRCCOPY,
            );
            let _ = RestoreDC(hdc, saved);
        }

        {
            let u = dpi as f32 / 96.0;
            let mut canvas = Canvas::new(self.back_surface.pixels_mut(), sw, sh);
            canvas.set_clip(clip);
            let grid_col = Rgba::new(15, 23, 42, 26);
            for i in 1..sample_cells {
                let gx = view_x + i * zoom;
                for y in view_y..view_y + view_size {
                    canvas.blend_pixel(gx, y, grid_col, 1.0);
                }
                let gy = view_y + i * zoom;
                for x in view_x..view_x + view_size {
                    canvas.blend_pixel(x, gy, grid_col, 1.0);
                }
            }

            let cx = view_x + (self.mouse_x - src_x) * zoom;
            let cy = view_y + (self.mouse_y - src_y) * zoom;
            canvas.stroke_rounded_rect(
                Rect::new(view_x, view_y, view_size, view_size),
                2.0,
                1.0,
                Rgba::new(15, 23, 42, 42),
            );
            canvas.stroke_rounded_rect(
                Rect::new(cx, cy, zoom, zoom),
                1.0,
                1.8 * u,
                SELECTION_ACCENT,
            );

            canvas.fill_circle(
                (px + scale_px(18, dpi)) as f32,
                (py + pad + view_size + scale_px(17, dpi)) as f32,
                7.0 * u,
                Rgba::rgb(color.r, color.g, color.b),
                Some((1.2 * u, Rgba::new(15, 23, 42, 70))),
            );
        }

        unsafe {
            let saved = SaveDC(hdc);
            IntersectClipRect(hdc, clip.x, clip.y, clip.right(), clip.bottom());
            let old_font = SelectObject(hdc, self.mono_font);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, rgb(15, 23, 42));
            let color_text = color.format(self.color_format);
            let mut line1: Vec<u16> = color_text.encode_utf16().collect();
            let mut r1 = RECT {
                left: px + scale_px(32, dpi),
                top: py + pad + view_size + scale_px(7, dpi),
                right: px + panel_w - scale_px(6, dpi),
                bottom: py + pad + view_size + scale_px(27, dpi),
            };
            DrawTextW(
                hdc,
                &mut line1,
                &mut r1,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );

            SelectObject(hdc, self.small_font);
            SetTextColor(hdc, rgb(100, 116, 139));
            let hint = format!(
                "{},{} · C复制 · Shift",
                self.mouse_x + self.screen.origin_x,
                self.mouse_y + self.screen.origin_y
            );
            let mut line2: Vec<u16> = hint.encode_utf16().collect();
            let mut r2 = RECT {
                left: px + scale_px(10, dpi),
                top: py + pad + view_size + scale_px(29, dpi),
                right: px + panel_w - scale_px(6, dpi),
                bottom: py + panel_h - scale_px(4, dpi),
            };
            DrawTextW(
                hdc,
                &mut line2,
                &mut r2,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
            );
            SelectObject(hdc, old_font);
            let _ = RestoreDC(hdc, saved);
        }
    }
}

fn draw_circular_handles(canvas: &mut Canvas<'_>, r: Rect) {
    let mid_x = r.x + r.width / 2;
    let mid_y = r.y + r.height / 2;
    let points = [
        (r.x, r.y),
        (mid_x, r.y),
        (r.right(), r.y),
        (r.right(), mid_y),
        (r.right(), r.bottom()),
        (mid_x, r.bottom()),
        (r.x, r.bottom()),
        (r.x, mid_y),
    ];
    for (px, py) in points {
        canvas.fill_circle(
            px as f32,
            py as f32 + 1.0,
            5.2,
            Rgba::new(0, 0, 0, 95),
            None,
        );
        canvas.fill_circle(
            px as f32,
            py as f32,
            4.2,
            Rgba::rgb(255, 255, 255),
            Some((1.5, SELECTION_ACCENT)),
        );
    }
}

/// Draws subtle non-exported anchor cues around the single just-drawn annotation that is
/// currently open for live mouse-wheel thickness/size and color adjustments.
fn draw_active_edit_anchors(canvas: &mut Canvas<'_>, item: &Annotation) {
    let draw_dot = |c: &mut Canvas<'_>, x: i32, y: i32| {
        c.fill_circle(x as f32, y as f32 + 0.8, 4.2, Rgba::new(0, 0, 0, 75), None);
        c.fill_circle(
            x as f32,
            y as f32,
            3.4,
            Rgba::rgb(255, 255, 255),
            Some((1.4, ACCENT_SKY)),
        );
    };

    match item {
        Annotation::Rect { rect, .. }
        | Annotation::Ellipse { rect, .. }
        | Annotation::SolidRedact { rect, .. }
        | Annotation::Mosaic { rect, .. }
        | Annotation::Blur { rect, .. } => {
            for (px, py) in [
                (rect.x, rect.y),
                (rect.right(), rect.y),
                (rect.x, rect.bottom()),
                (rect.right(), rect.bottom()),
            ] {
                draw_dot(canvas, px, py);
            }
        }
        Annotation::Arrow { x1, y1, x2, y2, .. } => {
            draw_dot(canvas, *x1, *y1);
            draw_dot(canvas, *x2, *y2);
        }
        Annotation::Brush { points, .. } => {
            if let Some(&(sx, sy)) = points.first() {
                draw_dot(canvas, sx, sy);
            }
            if points.len() > 1
                && let Some(&(ex, ey)) = points.last()
            {
                draw_dot(canvas, ex, ey);
            }
        }
        Annotation::Number { x, y, size, .. } => {
            canvas.stroke_circle(
                *x as f32,
                *y as f32,
                *size as f32 + 3.5,
                1.4,
                Rgba::new(2, 132, 199, 220),
            );
        }
        Annotation::Text {
            x, y, font_size, ..
        } => {
            let bar = Rect::new(*x - 5, *y + 1, 2, (*font_size + 2).max(12));
            canvas.fill_rounded_rect(bar, 1.0, ACCENT_SKY, None);
            draw_dot(canvas, *x - 4, *y + 1);
        }
    }
}

/// Opens the full-screen freeze overlay directly over `screen.surface` (ZERO full-screen `Vec<u8>`
/// copies or dimmed-surface allocations).
pub fn open_overlay(
    controller_hwnd: HWND,
    screen: CapturedScreen,
    window_snap: bool,
    color_format: ColorFormat,
) -> Result<HWND, String> {
    register_overlay_class()?;

    let w = screen.width() as i32;
    let h = screen.height() as i32;
    let origin_x = screen.origin_x;
    let origin_y = screen.origin_y;

    let back_surface = DibSurface::new_blank(w as u32, h as u32)?;
    let mut dim_tile = DibSurface::new_blank(1, 1)?;
    dim_tile.pixels_mut().copy_from_slice(&[0, 0, 0, 255]);

    let mut cur_pt = POINT::default();
    let (init_mx, init_my) = if unsafe { GetCursorPos(&mut cur_pt).is_ok() } {
        (
            (cur_pt.x - origin_x).clamp(0, w - 1),
            (cur_pt.y - origin_y).clamp(0, h - 1),
        )
    } else {
        (w / 2, h / 2)
    };
    let init_dpi = screen.monitor_at(init_mx, init_my).dpi.clamp(96, 288);

    let ui_font = create_font("Microsoft YaHei UI", -scale_px(12, init_dpi), 500);
    let small_font = create_font("Microsoft YaHei UI", -scale_px(11, init_dpi), 400);
    let mono_font = create_font("Consolas", -scale_px(12, init_dpi), 600);
    let edit_bg_brush = unsafe { CreateSolidBrush(rgb(255, 255, 255)) };

    let mut state = Box::new(OverlayState {
        controller_hwnd,
        screen,
        window_snap,
        color_format,
        back_surface,
        dim_tile,
        font_dpi: init_dpi,
        ui_font,
        small_font,
        mono_font,
        edit_bg_brush,
        mode: InteractionMode::Hover,
        selection: None,
        hover_snap: None,
        mouse_x: init_mx,
        mouse_y: init_my,
        annotations: AnnotationStore::default(),
        filter_cache: None,
        inline_text: None,
        toolbar_dpi: init_dpi,
        toolbar_rect: Rect::default(),
        toolbar_dividers: Vec::new(),
        toolbar_buttons: Vec::new(),
        style_rect: Rect::default(),
        style_divider_x: None,
        style_buttons: Vec::new(),
        hovered_button: None,
        finished: false,
        pending_destroy: false,
    });
    state.update_hover_snap();

    let class_name = to_wide_null(OVERLAY_CLASS);
    let title = to_wide_null("PicoPin Capture");
    let hinst = current_module();

    let state_ptr = Box::into_raw(state);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            origin_x,
            origin_y,
            w,
            h,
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
            return Err(format!("CreateWindowExW for capture overlay failed: {e}"));
        }
    };

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }

    Ok(hwnd)
}

fn register_overlay_class() -> Result<(), String> {
    let mut reg_err: Option<String> = None;
    REGISTER_OVERLAY_CLASS.call_once(|| {
        let class_name = to_wide_null(OVERLAY_CLASS);
        let hinst = current_module();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_CROSS).unwrap_or_default() },
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            reg_err = Some("RegisterClassExW failed for capture overlay".to_string());
        }
    });
    match reg_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

unsafe extern "system" fn inline_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let orig = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if msg == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        if vk == VK_RETURN.0 {
            let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) };
            if let Ok(p) = parent {
                unsafe {
                    let _ = PostMessageW(p, WM_OVERLAY_COMMIT_TEXT, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        if vk == VK_ESCAPE.0 {
            let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) };
            if let Ok(p) = parent {
                unsafe {
                    let _ = PostMessageW(p, WM_OVERLAY_CANCEL_TEXT, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
    }
    let proc_fn: windows::Win32::UI::WindowsAndMessaging::WNDPROC =
        unsafe { std::mem::transmute(orig) };
    unsafe { CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
        }
        return LRESULT(0);
    }

    let (result, should_destroy) = {
        let state = unsafe { &mut *ptr };
        let res = match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut c_void);
                let c = state.annotations.color();
                let text_col = if c.r > 220 && c.g > 220 && c.b > 220 {
                    rgb(15, 23, 42)
                } else {
                    rgb(c.r, c.g, c.b)
                };
                unsafe {
                    SetTextColor(hdc, text_col);
                    SetBkColor(hdc, rgb(255, 255, 255));
                }
                LRESULT(state.edit_bg_brush.0 as isize)
            }
            WM_OVERLAY_COMMIT_TEXT => {
                let before = state.snapshot_dirty();
                state.commit_inline_text(hwnd);
                state.invalidate_delta(hwnd, before);
                LRESULT(0)
            }
            WM_OVERLAY_CANCEL_TEXT => {
                let before = state.snapshot_dirty();
                state.cancel_inline_text(hwnd);
                state.invalidate_delta(hwnd, before);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let paint_rect = Rect::new(
                    ps.rcPaint.left,
                    ps.rcPaint.top,
                    ps.rcPaint.right - ps.rcPaint.left,
                    ps.rcPaint.bottom - ps.rcPaint.top,
                );
                state.render(hdc, paint_rect);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let cursor = choose_cursor(state);
                unsafe {
                    SetCursor(cursor);
                }
                LRESULT(1)
            }
            WM_MOUSEMOVE => {
                let (mx, my) = unpack_lparam_xy(lparam);
                if mx == state.mouse_x && my == state.mouse_y {
                    return LRESULT(0);
                }
                let before = state.snapshot_dirty();
                state.mouse_x = mx;
                state.mouse_y = my;

                let bounds = state.screen.local_bounds();
                match &mut state.mode {
                    InteractionMode::Hover => {
                        state.hovered_button = None;
                        state.update_hover_snap();
                    }
                    InteractionMode::Drawing { anchor_x, anchor_y } => {
                        let (ax, ay) = (*anchor_x, *anchor_y);
                        state.selection = Some(Rect::from_points(ax, ay, mx, my).clamp_to(bounds));
                    }
                    InteractionMode::Adjusting {
                        handle,
                        start_x,
                        start_y,
                        initial_rect,
                    } => {
                        state.selection = Some(initial_rect.apply_drag(
                            *handle,
                            mx - *start_x,
                            my - *start_y,
                            bounds,
                        ));
                    }
                    InteractionMode::Annotating { .. } => {
                        state.update_annotation_draft();
                    }
                    InteractionMode::Selected => {
                        state.hovered_button = state.hit_test_toolbar(mx, my);
                    }
                }
                state.invalidate_delta(hwnd, before);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (mx, my) = unpack_lparam_xy(lparam);
                let before = state.snapshot_dirty();
                state.mouse_x = mx;
                state.mouse_y = my;

                if let Some(kind) = state.hit_test_toolbar(mx, my) {
                    state.handle_toolbar_click(hwnd, kind);
                    return LRESULT(0);
                }

                if state.inline_text.is_some() {
                    state.commit_inline_text(hwnd);
                    state.invalidate_delta(hwnd, before);
                    return LRESULT(0);
                }

                if state.mode == InteractionMode::Selected
                    && state.annotations.tool.is_active()
                    && let Some(sel) = state.selection
                    && sel.contains(mx, my)
                {
                    // Lock the previously drawn shape before starting a new annotation.
                    state.annotations.finish_active_edit();
                    let tool = state.annotations.tool;
                    match tool {
                        AnnotationTool::Number => {
                            let num = state.annotations.alloc_next_number();
                            let color = state.annotations.color();
                            let size = state.annotations.number_badge_radius();
                            state.annotations.push(Annotation::Number {
                                x: mx,
                                y: my,
                                number: num,
                                color,
                                size,
                            });
                            state.invalidate_delta(hwnd, before);
                            return LRESULT(0);
                        }
                        AnnotationTool::Text => {
                            state.open_inline_text(hwnd, mx, my);
                            return LRESULT(0);
                        }
                        _ => {
                            let color = state.annotations.color();
                            let thickness = state.annotations.thickness();
                            let draft = match tool {
                                AnnotationTool::Rect => Annotation::Rect {
                                    rect: Rect::new(mx, my, 0, 0),
                                    color,
                                    thickness,
                                },
                                AnnotationTool::Ellipse => Annotation::Ellipse {
                                    rect: Rect::new(mx, my, 0, 0),
                                    color,
                                    thickness,
                                },
                                AnnotationTool::Arrow => Annotation::Arrow {
                                    x1: mx,
                                    y1: my,
                                    x2: mx,
                                    y2: my,
                                    color,
                                    thickness,
                                },
                                AnnotationTool::Brush => Annotation::Brush {
                                    points: vec![(mx, my)],
                                    color,
                                    thickness,
                                },
                                AnnotationTool::Redact => match state.annotations.redact_mode {
                                    RedactMode::Solid => Annotation::SolidRedact {
                                        rect: Rect::new(mx, my, 0, 0),
                                        color: state.annotations.redact_color(),
                                    },
                                    RedactMode::Mosaic => Annotation::Mosaic {
                                        rect: Rect::new(mx, my, 0, 0),
                                        block_size: state.annotations.mosaic_block_size(),
                                    },
                                    RedactMode::Blur => Annotation::Blur {
                                        rect: Rect::new(mx, my, 0, 0),
                                        radius: state.annotations.blur_radius(),
                                    },
                                },
                                _ => return LRESULT(0),
                            };
                            state.mode = InteractionMode::Annotating {
                                start_x: mx,
                                start_y: my,
                                draft,
                            };
                            unsafe {
                                SetCapture(hwnd);
                            }
                            state.invalidate_delta(hwnd, before);
                            return LRESULT(0);
                        }
                    }
                }

                if state.mode == InteractionMode::Selected
                    && !state.annotations.tool.is_active()
                    && let Some(sel) = state.selection
                    && let Some(handle) = sel.hit_test(mx, my, HANDLE_GRIP_PX)
                {
                    state.mode = InteractionMode::Adjusting {
                        handle,
                        start_x: mx,
                        start_y: my,
                        initial_rect: sel,
                    };
                    state.rebuild_toolbar();
                    state.hovered_button = None;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    state.invalidate_delta(hwnd, before);
                    return LRESULT(0);
                }

                if !state.annotations.tool.is_active() {
                    state.annotations.clear();
                    state.filter_cache = None;
                    state.mode = InteractionMode::Drawing {
                        anchor_x: mx,
                        anchor_y: my,
                    };
                    state.selection = None;
                    state.rebuild_toolbar();
                    state.hovered_button = None;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    state.invalidate_delta(hwnd, before);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (mx, my) = unpack_lparam_xy(lparam);
                let before = state.snapshot_dirty();
                state.mouse_x = mx;
                state.mouse_y = my;

                let prev_mode = std::mem::replace(&mut state.mode, InteractionMode::Selected);
                match prev_mode {
                    InteractionMode::Drawing { anchor_x, anchor_y } => {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let dragged = Rect::from_points(anchor_x, anchor_y, mx, my)
                            .clamp_to(state.screen.local_bounds());
                        if dragged.width >= 4 && dragged.height >= 4 {
                            state.selection = Some(dragged);
                            state.mode = InteractionMode::Selected;
                            state.rebuild_toolbar();
                        } else if let Some(snap) = state.hover_snap {
                            state.selection = Some(snap);
                            state.mode = InteractionMode::Selected;
                            state.rebuild_toolbar();
                        } else {
                            state.selection = None;
                            state.mode = InteractionMode::Hover;
                            state.update_hover_snap();
                        }
                    }
                    InteractionMode::Adjusting { .. } => {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        if state.selection.is_some_and(|r| !r.is_empty()) {
                            state.mode = InteractionMode::Selected;
                            state.rebuild_toolbar();
                        } else {
                            state.selection = None;
                            state.mode = InteractionMode::Hover;
                        }
                    }
                    InteractionMode::Annotating { draft, .. } => {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let valid = match &draft {
                            Annotation::Rect { rect, .. }
                            | Annotation::Ellipse { rect, .. }
                            | Annotation::SolidRedact { rect, .. }
                            | Annotation::Mosaic { rect, .. }
                            | Annotation::Blur { rect, .. } => rect.width >= 3 && rect.height >= 3,
                            Annotation::Arrow { x1, y1, x2, y2, .. } => {
                                (x2 - x1).abs() + (y2 - y1).abs() >= 4
                            }
                            Annotation::Brush { points, .. } => !points.is_empty(),
                            _ => true,
                        };
                        if valid {
                            state.annotations.push(draft);
                        }
                        state.mode = InteractionMode::Selected;
                        state.rebuild_toolbar();
                    }
                    other => {
                        state.mode = other;
                    }
                }
                state.invalidate_delta(hwnd, before);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let (mx, my) = unpack_lparam_xy(lparam);
                if !state.annotations.tool.is_active()
                    && state.selection.is_some_and(|s| s.contains(mx, my))
                    && state.hit_test_toolbar(mx, my).is_none()
                {
                    state.handle_toolbar_click(hwnd, ToolbarItemKind::Copy);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let steps = if delta > 0 { 1 } else { -1 };
                match &state.mode {
                    InteractionMode::Selected if state.annotations.supports_wheel_size() => {
                        let before = state.snapshot_dirty();
                        if state.annotations.adjust_size_by_wheel(steps) {
                            state.invalidate_delta(hwnd, before);
                        }
                    }
                    InteractionMode::Annotating { .. }
                        if state.annotations.supports_wheel_size() =>
                    {
                        let before = state.snapshot_dirty();
                        if state.annotations.adjust_size_by_wheel(steps) {
                            let thickness = state.annotations.thickness();
                            let block = state.annotations.mosaic_block_size();
                            let blur_r = state.annotations.blur_radius();
                            if let InteractionMode::Annotating { draft, .. } = &mut state.mode {
                                match draft {
                                    Annotation::Rect { thickness: t, .. }
                                    | Annotation::Ellipse { thickness: t, .. }
                                    | Annotation::Arrow { thickness: t, .. }
                                    | Annotation::Brush { thickness: t, .. } => *t = thickness,
                                    Annotation::Mosaic { block_size, .. } => *block_size = block,
                                    Annotation::Blur { radius, .. } => *radius = blur_r,
                                    _ => {}
                                }
                            }
                            state.invalidate_delta(hwnd, before);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (mx, my) = unpack_lparam_xy(lparam);
                if state.hit_test_toolbar(mx, my) == Some(ToolbarItemKind::SizeReadout) {
                    let before = state.snapshot_dirty();
                    if state.annotations.adjust_size_by_wheel(-1) {
                        state.invalidate_delta(hwnd, before);
                    }
                    return LRESULT(0);
                }
                let before = state.snapshot_dirty();
                if state.inline_text.is_some() {
                    state.commit_inline_text(hwnd);
                } else if state.annotations.tool.is_active() {
                    state.annotations.finish_active_edit();
                    state.annotations.tool = AnnotationTool::None;
                    state.rebuild_toolbar();
                } else if state.selection.is_some() {
                    state.selection = None;
                    state.annotations.clear();
                    state.filter_cache = None;
                    state.hovered_button = None;
                    state.mode = InteractionMode::Hover;
                    state.rebuild_toolbar();
                    state.update_hover_snap();
                } else {
                    state.finish(hwnd, CaptureOutcome::Cancel);
                    return LRESULT(0);
                }
                state.invalidate_delta(hwnd, before);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let is_repeat = (lparam.0 & (1 << 30)) != 0;
                handle_keydown(hwnd, state, wparam.0 as u16, is_repeat);
                LRESULT(0)
            }
            WM_KEYUP => {
                if wparam.0 as u16 == VK_SHIFT.0
                    && matches!(state.mode, InteractionMode::Annotating { .. })
                {
                    let before = state.snapshot_dirty();
                    state.update_annotation_draft();
                    state.invalidate_delta(hwnd, before);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        };
        let destroy = state.pending_destroy;
        state.pending_destroy = false;
        (res, destroy)
    };

    if should_destroy {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    result
}

fn handle_keydown(hwnd: HWND, state: &mut OverlayState, vk: u16, is_repeat: bool) {
    let ctrl_down = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
    let shift_down = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
    let step = if shift_down { 10 } else { 1 };

    match vk {
        k if k == VK_ESCAPE.0 => {
            let before = state.snapshot_dirty();
            if state.inline_text.is_some() {
                state.cancel_inline_text(hwnd);
            } else if state.annotations.tool.is_active() {
                state.annotations.finish_active_edit();
                state.annotations.tool = AnnotationTool::None;
                state.rebuild_toolbar();
            } else {
                state.finish(hwnd, CaptureOutcome::Cancel);
                return;
            }
            state.invalidate_delta(hwnd, before);
        }
        k if (k == VK_DELETE.0 || k == VK_BACK.0) && state.inline_text.is_none() => {
            let before = state.snapshot_dirty();
            if state.annotations.delete_active_edit() {
                state.invalidate_delta(hwnd, before);
            }
        }
        k if k == VK_SHIFT.0 => {
            let before = state.snapshot_dirty();
            if matches!(state.mode, InteractionMode::Annotating { .. }) {
                state.update_annotation_draft();
            } else if !is_repeat && state.magnifier_visible() {
                state.color_format = state.color_format.toggle();
            }
            state.invalidate_delta(hwnd, before);
        }
        k if k == VK_RETURN.0 => state.handle_toolbar_click(hwnd, ToolbarItemKind::Copy),
        k if k == VK_F3.0 => state.handle_toolbar_click(hwnd, ToolbarItemKind::Pin),
        k if k == VK_F2.0 => state.handle_toolbar_click(hwnd, ToolbarItemKind::AiAnalyze),
        0x4C if !ctrl_down && state.selection.is_some() => {
            state.handle_toolbar_click(hwnd, ToolbarItemKind::LongShot);
        }
        0x4F if !ctrl_down && state.selection.is_some() => {
            state.handle_toolbar_click(hwnd, ToolbarItemKind::Ocr);
        }
        0x54 if !ctrl_down && state.selection.is_some() => {
            state.handle_toolbar_click(hwnd, ToolbarItemKind::Translate);
        }
        0x5A if ctrl_down => {
            let before = state.snapshot_dirty();
            let changed = if shift_down {
                state.annotations.redo()
            } else {
                state.annotations.undo()
            };
            if changed {
                state.invalidate_delta(hwnd, before);
            }
        }
        0x59 if ctrl_down => {
            let before = state.snapshot_dirty();
            if state.annotations.redo() {
                state.invalidate_delta(hwnd, before);
            }
        }
        0x43 => {
            if ctrl_down && state.selection.is_some() {
                state.handle_toolbar_click(hwnd, ToolbarItemKind::Copy);
            } else if let Some(color) = state.screen.surface.pixel_rgb(state.mouse_x, state.mouse_y)
            {
                let formatted = color.format(state.color_format);
                state.finish(hwnd, CaptureOutcome::CopyColor(formatted));
            }
        }
        0x53 if ctrl_down => {
            state.handle_toolbar_click(hwnd, ToolbarItemKind::Save);
        }
        k if !state.annotations.tool.is_active() && (k == 0x57 || k == VK_UP.0) => {
            nudge_selection(hwnd, state, 0, -step);
        }
        k if !state.annotations.tool.is_active() && (k == 0x53 || k == VK_DOWN.0) => {
            nudge_selection(hwnd, state, 0, step);
        }
        k if !state.annotations.tool.is_active() && (k == 0x41 || k == VK_LEFT.0) => {
            nudge_selection(hwnd, state, -step, 0);
        }
        k if !state.annotations.tool.is_active() && (k == 0x44 || k == VK_RIGHT.0) => {
            nudge_selection(hwnd, state, step, 0);
        }
        _ => {}
    }
}

fn nudge_selection(hwnd: HWND, state: &mut OverlayState, dx: i32, dy: i32) {
    if let Some(sel) = state.selection {
        let before = state.snapshot_dirty();
        state.selection = Some(sel.translate_clamped(dx, dy, state.screen.local_bounds()));
        state.rebuild_toolbar();
        state.invalidate_delta(hwnd, before);
    }
}

fn choose_cursor(state: &OverlayState) -> HCURSOR {
    let id = if state.hovered_button.is_some() {
        IDC_HAND
    } else if state.annotations.tool == AnnotationTool::Text
        && state
            .selection
            .is_some_and(|s| s.contains(state.mouse_x, state.mouse_y))
    {
        IDC_IBEAM
    } else if state.annotations.tool.is_active()
        && state
            .selection
            .is_some_and(|s| s.contains(state.mouse_x, state.mouse_y))
    {
        IDC_CROSS
    } else if state.mode == InteractionMode::Selected
        && !state.annotations.tool.is_active()
        && let Some(sel) = state.selection
        && let Some(handle) = sel.hit_test(state.mouse_x, state.mouse_y, HANDLE_GRIP_PX)
    {
        match handle {
            ResizeHandle::TopLeft | ResizeHandle::BottomRight => IDC_SIZENWSE,
            ResizeHandle::TopRight | ResizeHandle::BottomLeft => IDC_SIZENESW,
            ResizeHandle::Top | ResizeHandle::Bottom => IDC_SIZENS,
            ResizeHandle::Left | ResizeHandle::Right => IDC_SIZEWE,
            ResizeHandle::Move => IDC_SIZEALL,
        }
    } else if state.mode == InteractionMode::Hover {
        IDC_CROSS
    } else {
        IDC_ARROW
    };
    unsafe { LoadCursorW(None, id).unwrap_or_default() }
}

fn unpack_lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn create_font(face: &str, height: i32, weight: i32) -> HFONT {
    let wide = to_wide_null(face);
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
            PCWSTR(wide.as_ptr()),
        )
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}
