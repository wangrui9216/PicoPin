//! PixPin-style bidirectional (vertical + horizontal) automatic long-screenshot capture UI:
//! - Flushes DWM (`DwmFlush`) before capturing Frame 0 so the previous capture overlay & tooltip
//!   NEVER leak into the initial stitched frame.
//! - Hollow click-through 3px sky-blue outer frame (`LWA_COLORKEY` + `WS_EX_TRANSPARENT`) placed
//!   strictly outside `screen_rect`.
//! - Direction-pick (`↓ 向下` / `→ 向右`) + closed-loop adaptive software auto-scrolling (waits
//!   for each frame to settle & stitch and adapts wheel step automatically so it never scrolls
//!   too fast, with automatic `Shift+Wheel` fallback for horizontal scrolling in browsers/editors).
//! - PixPin-style interactive manual tail/footer drag handle along the bottom (vertical) or right
//!   (horizontal) frame edge once scrolling stops, with `WDA_EXCLUDEFROMCAPTURE` so the border,
//!   grip, and HUD never pollute a single pixel of `BitBlt` capture.
//! - Non-activating Windows 11 Light Fluent HUD with live thumbnail preview, Copy / Pin / Save / AI.

use crate::geometry::{Bitmap, Rect};
use crate::platform::windows::capture::{
    DibSurface, capture_screen_rect_bitmap, capture_screen_rect_into,
};
use crate::platform::windows::util::{
    current_module, is_windows_11, screenshot_corner_radius, style_modern_window, to_wide_null,
};
use crate::stitch::{LockedAxis, ScrollAxis, ScrollStitcher, StitchResult};
use crate::ui::canvas::{Canvas, Rgba};
use crate::ui::theme::{
    ACCENT_CYAN, BG_CARD, BG_WINDOW, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, create_ui_font,
    monitor_work_and_dpi_at, rgb, scale_dpi,
};
use std::mem::size_of;
use std::sync::Once;
use std::time::Duration;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateSolidBrush, DIB_RGB_COLORS,
    DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetMonitorInfoW, HALFTONE, HFONT, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetBrushOrgEx,
    SetStretchBltMode, SetTextColor, StretchDIBits, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, MOUSEINPUT, ReleaseCapture, SendInput, SetCapture,
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect, GetCursorPos,
    GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZENS, IDC_SIZEWE,
    KillTimer, LWA_COLORKEY, LoadCursorW, MA_NOACTIVATE, PostMessageW, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursor,
    SetCursorPos, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_CAPTURECHANGED,
    WM_CLOSE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

pub const WM_APP_LONGSHOT_DONE: u32 = WM_APP + 70;
const WM_LONGSHOT_TAIL_DRAG: u32 = WM_APP + 71;
const WM_GRIP_SYNC: u32 = WM_APP + 72;

const FRAME_CLASS: &str = "PicoPinLongShotFrameClass";
const GRIP_CLASS: &str = "PicoPinLongShotGripClass";
const HUD_CLASS: &str = "PicoPinLongShotHudClass";
const FRAME_BORDER_PX: i32 = 3;
const COLORKEY_MAGENTA: COLORREF = COLORREF(0x00FF_00FF);

const TIMER_TICK_ID: usize = 9501;
const TICK_INTERVAL_MS: u32 = 90;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

static REGISTER_CLASSES: Once = Once::new();

pub enum LongShotOutcome {
    Cancel,
    Copy(Bitmap),
    Save(Bitmap),
    Pin { bitmap: Bitmap, screen_rect: Rect },
    AiAnalyze { bitmap: Bitmap, screen_rect: Rect },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HudBtnId {
    DirVertical,
    DirHorizontal,
    ToggleAutoScroll,
    Copy,
    Pin,
    Save,
    Ai,
    Reset,
    Cancel,
}

#[derive(Clone, Copy)]
struct HudButton {
    id: HudBtnId,
    label: &'static str,
    rect: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Info,
    Success,
    Warn,
}

struct GripState {
    hud_hwnd: HWND,
    dpi: u32,
    horizontal: bool,
    hovered: bool,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_extra: i32,
    current_extra: i32,
    font: HFONT,
}

impl Drop for GripState {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font);
            }
        }
    }
}

struct LongShotState {
    controller_hwnd: HWND,
    frame_hwnd: HWND,
    grip_hwnd: HWND,
    capture_excluded: bool,
    screen_rect: Rect,
    monitor_bounds: RECT,
    /// Signed tail adjustment along active axis: `> 0` extends past edge, `< 0` trims inward.
    tail_offset_px: i32,
    dpi: u32,
    capture_surface: DibSurface,
    stitcher: ScrollStitcher,
    preview: Bitmap,
    status_text: String,
    status_tone: StatusTone,
    // Closed-loop adaptive auto-scroll controller
    auto_scroll: bool,
    settle_countdown: u32,
    wheel_step: i32,
    horiz_use_shift_wheel: bool,
    auto_scroll_idle_ticks: u32,
    no_match_streak: u32,
    esc_was_down: bool,
    ui_font: HFONT,
    title_font: HFONT,
    small_font: HFONT,
    header_rect: Rect,
    status_rect: Rect,
    preview_card_rect: Rect,
    buttons: Vec<HudButton>,
    hovered: Option<HudBtnId>,
    dragging_hud: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    finished: bool,
    pending_destroy: bool,
}

impl Drop for LongShotState {
    fn drop(&mut self) {
        unsafe {
            if !self.grip_hwnd.is_invalid() {
                let _ = DestroyWindow(self.grip_hwnd);
                self.grip_hwnd = HWND::default();
            }
            if !self.frame_hwnd.is_invalid() {
                let _ = DestroyWindow(self.frame_hwnd);
                self.frame_hwnd = HWND::default();
            }
            for f in [self.ui_font, self.title_font, self.small_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
        }
    }
}

impl LongShotState {
    fn build_layout(&mut self, w: i32, h: i32) {
        let dpi = self.dpi.max(96);
        let s = |px: i32| scale_dpi(px, dpi);
        let pad = s(12);
        let gap = s(6);
        let inner_w = (w - pad * 2).max(s(120));

        let header_h = s(28);
        let status_h = s(24);
        let dir_h = s(28);
        let auto_h = s(32);
        let row1_h = s(32);
        let row2_h = s(28);

        self.header_rect = Rect::new(pad, s(10), inner_w, header_h);
        self.status_rect = Rect::new(pad, self.header_rect.bottom() + s(4), inner_w, status_h);

        let bottom_area = dir_h + auto_h + row1_h + row2_h + gap * 3 + pad + s(8);
        let preview_top = self.status_rect.bottom() + s(8);
        let preview_h = (h - preview_top - bottom_area).max(s(90));
        self.preview_card_rect = Rect::new(pad, preview_top, inner_w, preview_h);

        let dir_y = self.preview_card_rect.bottom() + s(8);
        let auto_y = dir_y + dir_h + gap;
        let row1_y = auto_y + auto_h + gap;
        let row2_y = row1_y + row1_h + gap;

        self.buttons.clear();

        // Direction row: Vertical ↓ | Horizontal →
        let half_w = (inner_w - gap) / 2;
        self.buttons.push(HudButton {
            id: HudBtnId::DirVertical,
            label: "↓ 向下长截图",
            rect: Rect::new(pad, dir_y, half_w, dir_h),
        });
        self.buttons.push(HudButton {
            id: HudBtnId::DirHorizontal,
            label: "→ 向右长截图",
            rect: Rect::new(pad + half_w + gap, dir_y, inner_w - half_w - gap, dir_h),
        });

        // Dedicated Auto-Scroll Start / Pause bar (software-controlled smooth pacing)
        self.buttons.push(HudButton {
            id: HudBtnId::ToggleAutoScroll,
            label: "▶ 开始自动滚屏",
            rect: Rect::new(pad, auto_y, inner_w, auto_h),
        });

        // Primary row: Copy + Pin
        let pin_w = s(78);
        let copy_w = (inner_w - pin_w - gap).max(s(90));
        self.buttons.push(HudButton {
            id: HudBtnId::Copy,
            label: "完成并复制",
            rect: Rect::new(pad, row1_y, copy_w, row1_h),
        });
        self.buttons.push(HudButton {
            id: HudBtnId::Pin,
            label: "贴图",
            rect: Rect::new(pad + copy_w + gap, row1_y, pin_w, row1_h),
        });

        // Secondary row: Save + AI + Reset + Cancel
        let col_w = (inner_w - gap * 3) / 4;
        let last_w = inner_w - col_w * 3 - gap * 3;
        let items = [
            (HudBtnId::Save, "保存", col_w),
            (HudBtnId::Ai, "AI解析", col_w),
            (HudBtnId::Reset, "重来", col_w),
            (HudBtnId::Cancel, "取消", last_w),
        ];
        let mut rx = pad;
        for (id, label, bw) in items {
            self.buttons.push(HudButton {
                id,
                label,
                rect: Rect::new(rx, row2_y, bw, row2_h),
            });
            rx += bw + gap;
        }
    }

    fn hit_test_button(&self, x: i32, y: i32) -> Option<HudBtnId> {
        self.buttons
            .iter()
            .find(|b| b.rect.contains(x, y))
            .map(|b| b.id)
    }

    fn refresh_preview(&mut self) {
        let pad = scale_dpi(12, self.dpi);
        let pw = (self.preview_card_rect.width - pad).max(40) as u32;
        let ph = (self.preview_card_rect.height - pad).max(40) as u32;
        self.preview = self.stitcher.render_preview(pw, ph);
    }

    fn is_horizontal_mode(&self) -> bool {
        self.stitcher.effective_axis() == LockedAxis::Horizontal
    }

    fn min_tail_offset_px(&self) -> i32 {
        if self.is_horizontal_mode() {
            -(self.screen_rect.width - 24).max(0)
        } else {
            -(self.screen_rect.height - 24).max(0)
        }
    }

    fn max_tail_offset_px(&self) -> i32 {
        if self.is_horizontal_mode() {
            (self.monitor_bounds.right - self.screen_rect.right()).max(0)
        } else {
            (self.monitor_bounds.bottom - self.screen_rect.bottom()).max(0)
        }
    }

    fn sync_frame_and_grip_geometry(&self) {
        let horiz = self.is_horizontal_mode();
        let offset = self.tail_offset_px;
        let (fw, fh) = if horiz {
            (
                (self.screen_rect.width + offset).max(24) + FRAME_BORDER_PX * 2,
                self.screen_rect.height + FRAME_BORDER_PX * 2,
            )
        } else {
            (
                self.screen_rect.width + FRAME_BORDER_PX * 2,
                (self.screen_rect.height + offset).max(24) + FRAME_BORDER_PX * 2,
            )
        };
        unsafe {
            if !self.frame_hwnd.is_invalid() {
                let _ = SetWindowPos(
                    self.frame_hwnd,
                    HWND_TOPMOST,
                    self.screen_rect.x - FRAME_BORDER_PX,
                    self.screen_rect.y - FRAME_BORDER_PX,
                    fw,
                    fh,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                let _ = InvalidateRect(self.frame_hwnd, None, false);
            }
            if !self.grip_hwnd.is_invalid() {
                let (gw, gh, gx, gy) = compute_grip_rect(
                    self.screen_rect,
                    self.monitor_bounds,
                    self.dpi,
                    horiz,
                    offset,
                );
                let _ = SetWindowPos(
                    self.grip_hwnd,
                    HWND_TOPMOST,
                    gx,
                    gy,
                    gw,
                    gh,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                let _ = PostMessageW(
                    self.grip_hwnd,
                    WM_GRIP_SYNC,
                    WPARAM(usize::from(horiz)),
                    LPARAM(offset as isize),
                );
            }
        }
    }

    fn set_grip_visible(&self, visible: bool) {
        if self.grip_hwnd.is_invalid() {
            return;
        }
        unsafe {
            if visible {
                self.sync_frame_and_grip_geometry();
                let _ = ShowWindow(self.grip_hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(self.grip_hwnd, SW_HIDE);
            }
        }
    }

    fn reset_tail_extension(&mut self) {
        let had_tail = self.tail_offset_px != 0
            || self.stitcher.manual_tail_len() > 0
            || self.stitcher.manual_tail_trim() > 0;
        self.tail_offset_px = 0;
        self.stitcher.set_manual_tail_extension(None);
        if had_tail {
            self.refresh_preview();
        }
        self.sync_frame_and_grip_geometry();
    }

    fn apply_manual_tail_drag(&mut self, hud_hwnd: HWND, phase: usize, raw_offset: i32) -> i32 {
        if self.finished || self.auto_scroll {
            return self.tail_offset_px;
        }
        let min_offset = self.min_tail_offset_px();
        let max_offset = self.max_tail_offset_px();
        let new_offset = raw_offset.clamp(min_offset, max_offset);
        if phase == 0 && new_offset == self.tail_offset_px {
            return self.tail_offset_px;
        }

        self.tail_offset_px = new_offset;
        self.sync_frame_and_grip_geometry();

        if new_offset == 0 {
            self.stitcher.set_manual_tail_extension(None);
            self.status_text = if self.is_horizontal_mode() {
                "已还原右边界 · 左拖裁切 / 右拖扩展页尾".to_string()
            } else {
                "已还原底边界 · 上拖裁切 / 下拖扩展页尾".to_string()
            };
            self.status_tone = StatusTone::Info;
        } else if new_offset < 0 {
            let trim = (-new_offset) as u32;
            self.stitcher.set_manual_tail_trim(trim);
            self.status_text = format!("✓ 已裁切页尾 -{trim}px · 拖回可无损恢复");
            self.status_tone = StatusTone::Success;
        } else {
            let tail_rect = if self.is_horizontal_mode() {
                Rect::new(
                    self.screen_rect.right(),
                    self.screen_rect.y,
                    new_offset,
                    self.screen_rect.height,
                )
            } else {
                Rect::new(
                    self.screen_rect.x,
                    self.screen_rect.bottom(),
                    self.screen_rect.width,
                    new_offset,
                )
            };

            let captured = if !self.capture_excluded && phase == 1 {
                // Legacy pre-2004 Win10 fallback when WDA_EXCLUDEFROMCAPTURE is unsupported
                unsafe {
                    if !self.frame_hwnd.is_invalid() {
                        let _ = ShowWindow(self.frame_hwnd, SW_HIDE);
                    }
                    if !self.grip_hwnd.is_invalid() {
                        let _ = ShowWindow(self.grip_hwnd, SW_HIDE);
                    }
                    let _ = DwmFlush();
                }
                let res = capture_screen_rect_bitmap(tail_rect);
                unsafe {
                    if !self.frame_hwnd.is_invalid() {
                        let _ = ShowWindow(self.frame_hwnd, SW_SHOWNOACTIVATE);
                    }
                    if !self.grip_hwnd.is_invalid() {
                        let _ = ShowWindow(self.grip_hwnd, SW_SHOWNOACTIVATE);
                    }
                }
                res
            } else {
                capture_screen_rect_bitmap(tail_rect)
            };

            if let Ok(tail_bmp) = captured {
                self.stitcher.set_manual_tail_extension(Some(tail_bmp));
                self.status_text = format!("✓ 已扩展页尾 +{new_offset}px · 拖回可裁切");
                self.status_tone = StatusTone::Success;
            }
        }

        self.refresh_preview();
        unsafe {
            let _ = InvalidateRect(hud_hwnd, None, false);
        }
        self.tail_offset_px
    }

    fn stop_auto_scroll(&mut self) {
        self.auto_scroll = false;
        self.settle_countdown = 0;
        self.auto_scroll_idle_ticks = 0;
        if !self.finished {
            self.set_grip_visible(true);
        }
    }

    fn start_auto_scroll(&mut self) {
        self.reset_tail_extension();
        self.set_grip_visible(false);
        self.auto_scroll = true;
        self.auto_scroll_idle_ticks = 0;
        self.no_match_streak = 0;
        self.wheel_step = 180;
        self.horiz_use_shift_wheel = false;
        // Move cursor once to center of target scrollable area so SendInput wheel hits it reliably
        let cx = self.screen_rect.x + self.screen_rect.width / 2;
        let cy = self.screen_rect.y + self.screen_rect.height / 2;
        unsafe {
            let _ = SetCursorPos(cx, cy);
        }
        self.send_one_scroll_step();
        self.settle_countdown = 2;
        let dir_txt = if self.stitcher.axis_pref() == ScrollAxis::Horizontal {
            "向右"
        } else {
            "向下"
        };
        self.status_text = format!("正在自动{dir_txt}滚屏拼接 · 移出选区即暂停");
        self.status_tone = StatusTone::Info;
    }

    fn send_one_scroll_step(&self) {
        let horizontal = self.stitcher.axis_pref() == ScrollAxis::Horizontal
            || self.stitcher.locked_axis() == Some(LockedAxis::Horizontal);
        let step = self.wheel_step.clamp(60, 300);

        if horizontal && self.horiz_use_shift_wheel {
            // Fallback for browsers / VS Code / Figma that scroll horizontally on Shift+Wheel
            let inputs = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_SHIFT,
                            wScan: 0,
                            dwFlags: Default::default(),
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouseData: (-step) as u32,
                            dwFlags: MOUSEEVENTF_WHEEL,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_SHIFT,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
            ];
            unsafe {
                let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
            }
            return;
        }

        let (flags, delta) = if horizontal {
            (MOUSEEVENTF_HWHEEL, step as u32)
        } else {
            (MOUSEEVENTF_WHEEL, (-step) as u32)
        };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], size_of::<INPUT>() as i32);
        }
    }

    fn on_tick(&mut self, hud_hwnd: HWND) {
        if self.finished {
            return;
        }

        // Edge-triggered Escape abort so ESC cancels even while target app holds focus
        let esc_down = unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 };
        if esc_down && !self.esc_was_down {
            self.finish(hud_hwnd, LongShotOutcome::Cancel);
            return;
        }
        self.esc_was_down = esc_down;

        if self.auto_scroll {
            // Yield immediately if user moved cursor outside selection (and not hovering our HUD)
            let mut pt = POINT::default();
            let mut hud_wr = RECT::default();
            let on_hud = unsafe {
                GetCursorPos(&mut pt).is_ok()
                    && GetWindowRect(hud_hwnd, &mut hud_wr).is_ok()
                    && pt.x >= hud_wr.left
                    && pt.x < hud_wr.right
                    && pt.y >= hud_wr.top
                    && pt.y < hud_wr.bottom
            };
            if !on_hud && !self.screen_rect.contains(pt.x, pt.y) {
                self.stop_auto_scroll();
                self.status_text = "已暂停滚屏 · 可拖边缘手柄补页尾或继续".to_string();
                self.status_tone = StatusTone::Info;
                unsafe {
                    let _ = InvalidateRect(hud_hwnd, None, false);
                }
                return;
            }

            // Wait for smooth-scroll animation to settle before capturing next stitched frame
            if self.settle_countdown > 0 {
                self.settle_countdown -= 1;
                return;
            }
        }

        if !self.auto_scroll && self.tail_offset_px != 0 {
            // Preserve the user's manual tail extension/trim until they finish, reset, or resume scroll.
            return;
        }

        if capture_screen_rect_into(self.screen_rect, &mut self.capture_surface).is_err() {
            return;
        }
        let Some(frame) = self.capture_surface.crop_to_bitmap(Rect::new(
            0,
            0,
            self.screen_rect.width,
            self.screen_rect.height,
        )) else {
            return;
        };

        match self.stitcher.push_frame(frame) {
            StitchResult::Stitched { delta_px, axis } => {
                self.auto_scroll_idle_ticks = 0;
                self.no_match_streak = 0;
                self.refresh_preview();
                let dir_label = match axis {
                    LockedAxis::Vertical => "向下",
                    LockedAxis::Horizontal => "向右",
                };
                self.status_text = format!(
                    "✓ 自动{dir_label}拼接 +{delta_px}px（共 {} 帧）",
                    self.stitcher.stitched_frame_count()
                );
                self.status_tone = StatusTone::Success;

                if self.auto_scroll {
                    // Closed-loop adaptive wheel step: keep per-step displacement in ~22%..42%
                    // of viewport span so overlap is always 58%..78% (never scrolls too fast!).
                    let span = match axis {
                        LockedAxis::Vertical => self.screen_rect.height.max(64) as u32,
                        LockedAxis::Horizontal => self.screen_rect.width.max(64) as u32,
                    };
                    if delta_px > span * 42 / 100 {
                        self.wheel_step = (self.wheel_step * 2 / 3).max(60);
                    } else if delta_px < span * 18 / 100 {
                        self.wheel_step = (self.wheel_step + 40).min(300);
                    }
                    self.send_one_scroll_step();
                    self.settle_countdown = 2;
                }

                unsafe {
                    let _ = InvalidateRect(hud_hwnd, None, false);
                }
            }
            StitchResult::NoChange => {
                self.no_match_streak = 0;
                if self.auto_scroll {
                    self.auto_scroll_idle_ticks += 1;
                    let is_horiz = self.stitcher.axis_pref() == ScrollAxis::Horizontal;
                    if is_horiz && self.auto_scroll_idle_ticks == 2 && !self.horiz_use_shift_wheel {
                        // Seamlessly switch to Shift+Wheel for browsers/editors that ignore HWHEEL
                        self.horiz_use_shift_wheel = true;
                        self.send_one_scroll_step();
                        self.settle_countdown = 2;
                    } else if self.auto_scroll_idle_ticks >= 5 {
                        self.stop_auto_scroll();
                        self.status_text = "✓ 已滚至末尾 · 可拖边缘手柄补页尾或完成".to_string();
                        self.status_tone = StatusTone::Success;
                        unsafe {
                            let _ = InvalidateRect(hud_hwnd, None, false);
                        }
                    } else {
                        self.send_one_scroll_step();
                        self.settle_countdown = 2;
                    }
                }
            }
            StitchResult::NoMatch => {
                self.no_match_streak += 1;
                if self.auto_scroll {
                    // Pause sending new scroll ticks while mid-animation settles, and dial back step
                    if self.no_match_streak == 2 {
                        self.wheel_step = (self.wheel_step / 2).max(60);
                    } else if self.no_match_streak >= 6 {
                        self.stop_auto_scroll();
                        self.status_text = "页面变化过大已自动暂停 · 可点击完成或重来".to_string();
                        self.status_tone = StatusTone::Warn;
                        unsafe {
                            let _ = InvalidateRect(hud_hwnd, None, false);
                        }
                    }
                } else if self.no_match_streak >= 3 && self.status_tone != StatusTone::Warn {
                    self.status_text = "滚动过快 · 建议使用「开始自动滚屏」".to_string();
                    self.status_tone = StatusTone::Warn;
                    unsafe {
                        let _ = InvalidateRect(hud_hwnd, None, false);
                    }
                }
            }
            StitchResult::LimitReached => {
                self.stop_auto_scroll();
                self.status_text = "已达单边 20000px 上限 · 请点击完成".to_string();
                self.status_tone = StatusTone::Warn;
                unsafe {
                    let _ = InvalidateRect(hud_hwnd, None, false);
                }
            }
        }
    }

    fn build_final_bitmap(&self) -> Bitmap {
        let mut bmp = self.stitcher.finalize();
        let corner_r = screenshot_corner_radius(self.dpi);
        if corner_r >= 1.0 {
            bmp.apply_rounded_corners(corner_r);
        }
        bmp
    }

    fn finish(&mut self, hud_hwnd: HWND, outcome: LongShotOutcome) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.pending_destroy = true;
        self.stop_auto_scroll();
        unsafe {
            let _ = KillTimer(hud_hwnd, TIMER_TICK_ID);
            if !self.grip_hwnd.is_invalid() {
                let _ = DestroyWindow(self.grip_hwnd);
                self.grip_hwnd = HWND::default();
            }
            if !self.frame_hwnd.is_invalid() {
                let _ = DestroyWindow(self.frame_hwnd);
                self.frame_hwnd = HWND::default();
            }
            let ptr = Box::into_raw(Box::new(outcome)) as isize;
            let _ = PostMessageW(
                self.controller_hwnd,
                WM_APP_LONGSHOT_DONE,
                WPARAM(0),
                LPARAM(ptr),
            );
        }
    }

    fn switch_direction(&mut self, pref: ScrollAxis) {
        if self.stitcher.axis_pref() == pref {
            return;
        }
        self.stop_auto_scroll();
        self.tail_offset_px = 0;
        self.stitcher.set_manual_tail_extension(None);
        if self.stitcher.stitched_frame_count() > 1 {
            // Switching between Vertical and Horizontal after stitching resets cleanly to fresh frame
            if let Ok(fresh) = capture_screen_rect_bitmap(self.screen_rect) {
                self.stitcher = ScrollStitcher::new(fresh, pref);
                self.refresh_preview();
            }
        } else {
            self.stitcher.set_axis_pref(pref);
            self.refresh_preview();
        }
        self.sync_frame_and_grip_geometry();
        self.status_text = match pref {
            ScrollAxis::Horizontal => "已选向右长截图 · 自动滚屏或拖右侧补页尾".to_string(),
            _ => "已选向下长截图 · 自动滚屏或拖底部补页尾".to_string(),
        };
        self.status_tone = StatusTone::Info;
    }

    fn handle_button_click(&mut self, hud_hwnd: HWND, id: HudBtnId) {
        match id {
            HudBtnId::DirVertical => self.switch_direction(ScrollAxis::Vertical),
            HudBtnId::DirHorizontal => self.switch_direction(ScrollAxis::Horizontal),
            HudBtnId::ToggleAutoScroll => {
                if self.auto_scroll {
                    self.stop_auto_scroll();
                    self.status_text = "已暂停滚屏 · 可拖边缘手柄补页尾或完成".to_string();
                    self.status_tone = StatusTone::Info;
                } else {
                    self.start_auto_scroll();
                }
            }
            HudBtnId::Copy => {
                let bmp = self.build_final_bitmap();
                self.finish(hud_hwnd, LongShotOutcome::Copy(bmp));
                return;
            }
            HudBtnId::Pin => {
                let bmp = self.build_final_bitmap();
                self.finish(
                    hud_hwnd,
                    LongShotOutcome::Pin {
                        bitmap: bmp,
                        screen_rect: self.screen_rect,
                    },
                );
                return;
            }
            HudBtnId::Save => {
                let bmp = self.build_final_bitmap();
                self.finish(hud_hwnd, LongShotOutcome::Save(bmp));
                return;
            }
            HudBtnId::Ai => {
                let bmp = self.build_final_bitmap();
                self.finish(
                    hud_hwnd,
                    LongShotOutcome::AiAnalyze {
                        bitmap: bmp,
                        screen_rect: self.screen_rect,
                    },
                );
                return;
            }
            HudBtnId::Reset => {
                self.stop_auto_scroll();
                self.reset_tail_extension();
                if let Ok(fresh) = capture_screen_rect_bitmap(self.screen_rect) {
                    self.stitcher.reset(fresh);
                    self.refresh_preview();
                    self.status_text = "已重置 · 点击「开始自动滚屏」重新拼接".to_string();
                    self.status_tone = StatusTone::Info;
                }
            }
            HudBtnId::Cancel => {
                self.finish(hud_hwnd, LongShotOutcome::Cancel);
                return;
            }
        }
        unsafe {
            let _ = InvalidateRect(hud_hwnd, None, false);
        }
    }

    fn paint_hud(&self, hdc: windows::Win32::Graphics::Gdi::HDC, w: i32, h: i32) {
        let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) else {
            return;
        };

        let dpi = self.dpi.max(96);
        let u = dpi as f32 / 96.0;

        {
            let r = (BG_WINDOW.0 & 0xFF) as u8;
            let g = ((BG_WINDOW.0 >> 8) & 0xFF) as u8;
            let b = ((BG_WINDOW.0 >> 16) & 0xFF) as u8;
            for px in surf.pixels_mut().as_chunks_mut::<4>().0 {
                px[0] = b;
                px[1] = g;
                px[2] = r;
                px[3] = 255;
            }
        }

        let (st_fill, st_border, st_text_col) = match self.status_tone {
            StatusTone::Info => (
                Rgba::rgb(240, 249, 255),
                Rgba::rgb(186, 230, 253),
                rgb(3, 105, 161),
            ),
            StatusTone::Success => (
                Rgba::rgb(236, 253, 245),
                Rgba::rgb(167, 243, 208),
                rgb(4, 120, 87),
            ),
            StatusTone::Warn => (
                Rgba::rgb(255, 251, 235),
                Rgba::rgb(253, 230, 138),
                rgb(180, 83, 9),
            ),
        };

        {
            let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
            canvas.stroke_rounded_rect(
                Rect::new(0, 0, w, h),
                8.0 * u,
                1.2,
                Rgba::rgb(203, 213, 225),
            );
            canvas.fill_rounded_rect(self.status_rect, 6.0 * u, st_fill, Some(st_border));
            canvas.fill_rounded_rect(
                self.preview_card_rect,
                8.0 * u,
                Rgba::rgb(
                    (BG_CARD.0 & 0xFF) as u8,
                    ((BG_CARD.0 >> 8) & 0xFF) as u8,
                    ((BG_CARD.0 >> 16) & 0xFF) as u8,
                ),
                Some(Rgba::rgb(
                    (BORDER_SUBTLE.0 & 0xFF) as u8,
                    ((BORDER_SUBTLE.0 >> 8) & 0xFF) as u8,
                    ((BORDER_SUBTLE.0 >> 16) & 0xFF) as u8,
                )),
            );

            for btn in &self.buttons {
                let hovered = self.hovered == Some(btn.id);
                let active = match btn.id {
                    HudBtnId::DirVertical => self.stitcher.axis_pref() != ScrollAxis::Horizontal,
                    HudBtnId::DirHorizontal => self.stitcher.axis_pref() == ScrollAxis::Horizontal,
                    HudBtnId::ToggleAutoScroll => self.auto_scroll,
                    _ => false,
                };
                let (fill, border) = match btn.id {
                    HudBtnId::ToggleAutoScroll => {
                        if active {
                            if hovered {
                                (Rgba::rgb(254, 205, 211), Rgba::rgb(244, 63, 94))
                            } else {
                                (Rgba::rgb(255, 228, 230), Rgba::rgb(251, 113, 133))
                            }
                        } else if hovered {
                            (Rgba::rgb(16, 185, 129), Rgba::rgb(5, 150, 105))
                        } else {
                            (Rgba::rgb(5, 150, 105), Rgba::rgb(5, 150, 105))
                        }
                    }
                    HudBtnId::Copy => {
                        if hovered {
                            (Rgba::rgb(14, 165, 233), Rgba::rgb(2, 132, 199))
                        } else {
                            (Rgba::rgb(2, 132, 199), Rgba::rgb(2, 132, 199))
                        }
                    }
                    HudBtnId::DirVertical | HudBtnId::DirHorizontal | HudBtnId::Ai => {
                        if active {
                            (Rgba::rgb(224, 242, 254), Rgba::rgb(2, 132, 199))
                        } else if hovered {
                            (Rgba::rgb(240, 249, 255), Rgba::rgb(125, 211, 252))
                        } else {
                            (Rgba::rgb(255, 255, 255), Rgba::rgb(203, 213, 225))
                        }
                    }
                    HudBtnId::Cancel if hovered => {
                        (Rgba::rgb(255, 241, 242), Rgba::rgb(253, 164, 175))
                    }
                    _ => {
                        if hovered {
                            (Rgba::rgb(241, 245, 249), Rgba::rgb(148, 163, 184))
                        } else {
                            (Rgba::rgb(255, 255, 255), Rgba::rgb(203, 213, 225))
                        }
                    }
                };
                canvas.fill_rounded_rect(btn.rect, 6.0 * u, fill, Some(border));
            }
        }

        let pr = self.preview_card_rect;
        let pad = scale_dpi(8, dpi);
        let avail_w = (pr.width - pad * 2).max(1) as f32;
        let avail_h = (pr.height - pad * 2).max(1) as f32;
        let bmp = &self.preview;
        let scale = (avail_w / bmp.width.max(1) as f32)
            .min(avail_h / bmp.height.max(1) as f32)
            .min(1.0);
        let dw = ((bmp.width as f32) * scale).round().max(1.0) as i32;
        let dh = ((bmp.height as f32) * scale).round().max(1.0) as i32;
        let dx = pr.x + (pr.width - dw) / 2;
        let dy = pr.y + (pr.height - dh) / 2;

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

        unsafe {
            SetStretchBltMode(surf.dc, HALFTONE);
            let _ = SetBrushOrgEx(surf.dc, 0, 0, None);
            StretchDIBits(
                surf.dc,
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

            SetBkMode(surf.dc, TRANSPARENT);

            let old_f = SelectObject(surf.dc, self.title_font);
            SetTextColor(surf.dc, ACCENT_CYAN);
            let mut title_w: Vec<u16> = "截长图".encode_utf16().collect();
            let mut tr = to_win_rect(self.header_rect);
            DrawTextW(
                surf.dc,
                &mut title_w,
                &mut tr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );

            SelectObject(surf.dc, self.small_font);
            SetTextColor(surf.dc, TEXT_MUTED);
            let (cw, ch) = self.stitcher.current_dimensions();
            let dim_str = format!("{cw}×{ch} px · {}帧", self.stitcher.stitched_frame_count());
            let mut dim_w: Vec<u16> = dim_str.encode_utf16().collect();
            let mut dr = RECT {
                left: self.header_rect.x + scale_dpi(54, dpi),
                top: self.header_rect.y,
                right: self.header_rect.right(),
                bottom: self.header_rect.bottom(),
            };
            DrawTextW(
                surf.dc,
                &mut dim_w,
                &mut dr,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
            );

            SetTextColor(surf.dc, st_text_col);
            let mut st_w: Vec<u16> = self.status_text.encode_utf16().collect();
            let mut sr = to_win_rect(self.status_rect);
            DrawTextW(
                surf.dc,
                &mut st_w,
                &mut sr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            for btn in &self.buttons {
                let active = match btn.id {
                    HudBtnId::DirVertical => self.stitcher.axis_pref() != ScrollAxis::Horizontal,
                    HudBtnId::DirHorizontal => self.stitcher.axis_pref() == ScrollAxis::Horizontal,
                    HudBtnId::ToggleAutoScroll => self.auto_scroll,
                    _ => false,
                };
                let hovered = self.hovered == Some(btn.id);
                let label = if btn.id == HudBtnId::ToggleAutoScroll && self.auto_scroll {
                    "⏸ 暂停自动滚屏"
                } else {
                    btn.label
                };
                let (font, col) = match btn.id {
                    HudBtnId::Copy => (self.ui_font, rgb(255, 255, 255)),
                    HudBtnId::ToggleAutoScroll => {
                        if active {
                            (self.ui_font, rgb(190, 18, 60))
                        } else {
                            (self.ui_font, rgb(255, 255, 255))
                        }
                    }
                    HudBtnId::DirVertical | HudBtnId::DirHorizontal => (
                        self.small_font,
                        if active { ACCENT_CYAN } else { TEXT_PRIMARY },
                    ),
                    HudBtnId::Ai => (self.small_font, ACCENT_CYAN),
                    HudBtnId::Cancel if hovered => (self.small_font, rgb(225, 29, 72)),
                    HudBtnId::Pin => (self.ui_font, TEXT_PRIMARY),
                    _ => (self.small_font, TEXT_PRIMARY),
                };
                SelectObject(surf.dc, font);
                SetTextColor(surf.dc, col);
                let mut lw: Vec<u16> = label.encode_utf16().collect();
                let mut br = to_win_rect(btn.rect);
                DrawTextW(
                    surf.dc,
                    &mut lw,
                    &mut br,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }

            SelectObject(surf.dc, old_f);
            let _ = BitBlt(hdc, 0, 0, w, h, surf.dc, 0, 0, SRCCOPY);
        }
    }
}

fn to_win_rect(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

fn monitor_full_bounds_at(pt: POINT, fallback: RECT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !hmon.is_invalid() && GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcMonitor
        } else {
            fallback
        }
    }
}

/// Computes `(width, height, x, y)` for the interactive tail-compensation drag handle placed
/// strictly outside the active edge (clamped inside monitor bounds when extended to screen edge).
fn compute_grip_rect(
    screen_rect: Rect,
    mon: RECT,
    dpi: u32,
    horizontal: bool,
    extra: i32,
) -> (i32, i32, i32, i32) {
    let gap = scale_dpi(4, dpi);
    if horizontal {
        let gw = scale_dpi(26, dpi);
        let gh = scale_dpi(108, dpi).min(screen_rect.height.max(scale_dpi(56, dpi)));
        let ideal_x = screen_rect.right() + extra + FRAME_BORDER_PX + gap;
        let gx = ideal_x.clamp(mon.left + 4, (mon.right - gw - 4).max(mon.left + 4));
        let gy = (screen_rect.y + (screen_rect.height - gh) / 2)
            .clamp(mon.top + 4, (mon.bottom - gh - 4).max(mon.top + 4));
        (gw, gh, gx, gy)
    } else {
        let gw = scale_dpi(142, dpi).min(screen_rect.width.max(scale_dpi(110, dpi)));
        let gh = scale_dpi(26, dpi);
        let gx = (screen_rect.x + (screen_rect.width - gw) / 2)
            .clamp(mon.left + 4, (mon.right - gw - 4).max(mon.left + 4));
        let ideal_y = screen_rect.bottom() + extra + FRAME_BORDER_PX + gap;
        let gy = ideal_y.clamp(mon.top + 4, (mon.bottom - gh - 4).max(mon.top + 4));
        (gw, gh, gx, gy)
    }
}

/// Flushes DWM compositor so the just-hidden capture overlay & tooltip are 100% physically gone
/// from the display buffer before capturing Frame 0!
fn flush_dwm_before_initial_capture() {
    unsafe {
        if DwmFlush().is_ok() {
            let _ = DwmFlush();
        }
    }
    std::thread::sleep(Duration::from_millis(35));
}

/// Launches an interactive bidirectional auto-scrolling long-screenshot session over `screen_rect`.
pub fn open_longshot_session(controller_hwnd: HWND, screen_rect: Rect) -> Result<HWND, String> {
    if screen_rect.width < 32 || screen_rect.height < 32 {
        return Err("选区过小，无法启动截长图".to_string());
    }
    register_longshot_classes()?;

    // Ensure the destroyed capture overlay window & tooltip have fully disappeared from DWM!
    flush_dwm_before_initial_capture();

    let mut capture_surface =
        DibSurface::new_blank(screen_rect.width as u32, screen_rect.height as u32)?;
    capture_screen_rect_into(screen_rect, &mut capture_surface)?;
    let initial = capture_surface
        .crop_to_bitmap(Rect::new(0, 0, screen_rect.width, screen_rect.height))
        .ok_or_else(|| "截长图初始帧采集失败".to_string())?;

    let anchor_pt = POINT {
        x: screen_rect.x + screen_rect.width / 2,
        y: screen_rect.y + screen_rect.height / 2,
    };
    let (work, dpi) = monitor_work_and_dpi_at(anchor_pt);
    let monitor_bounds = monitor_full_bounds_at(anchor_pt, work);

    let hinst = current_module();

    // 1. Hollow click-through outer selection frame (strictly outside screen_rect!)
    let frame_cls = to_wide_null(FRAME_CLASS);
    let empty = to_wide_null("");
    let frame_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            PCWSTR(frame_cls.as_ptr()),
            PCWSTR(empty.as_ptr()),
            WS_POPUP,
            screen_rect.x - FRAME_BORDER_PX,
            screen_rect.y - FRAME_BORDER_PX,
            screen_rect.width + FRAME_BORDER_PX * 2,
            screen_rect.height + FRAME_BORDER_PX * 2,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("创建长截图选区框失败: {e}"))?
    };
    let frame_excluded = unsafe {
        let _ = SetLayeredWindowAttributes(frame_hwnd, COLORKEY_MAGENTA, 255, LWA_COLORKEY);
        let ok = SetWindowDisplayAffinity(frame_hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok();
        let _ = ShowWindow(frame_hwnd, SW_SHOWNOACTIVATE);
        ok
    };

    // 2. Non-activating floating Control & Live Preview HUD
    let hud_w = scale_dpi(282, dpi);
    let hud_h = scale_dpi(468, dpi);
    let margin = scale_dpi(12, dpi);

    let (hud_x, hud_y) = if screen_rect.right() + margin + hud_w <= work.right {
        (
            screen_rect.right() + margin,
            screen_rect
                .y
                .clamp(work.top + 8, (work.bottom - hud_h - 8).max(work.top + 8)),
        )
    } else if screen_rect.x - margin - hud_w >= work.left {
        (
            screen_rect.x - margin - hud_w,
            screen_rect
                .y
                .clamp(work.top + 8, (work.bottom - hud_h - 8).max(work.top + 8)),
        )
    } else {
        (
            (work.right - hud_w - margin).max(work.left + 8),
            (work.bottom - hud_h - margin).max(work.top + 8),
        )
    };

    let hud_cls = to_wide_null(HUD_CLASS);
    let hud_title = to_wide_null("PicoPin · 截长图");
    let hud_hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(hud_cls.as_ptr()),
            PCWSTR(hud_title.as_ptr()),
            WS_POPUP,
            hud_x,
            hud_y,
            hud_w,
            hud_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            unsafe {
                let _ = DestroyWindow(frame_hwnd);
            }
            return Err(format!("创建长截图控制面板失败: {e}"));
        }
    };

    // 3. PixPin-style interactive tail-compensation drag handle (bottom edge for Vertical,
    //    right edge for Horizontal), excluded from desktop capture via WDA_EXCLUDEFROMCAPTURE.
    let (gw, gh, gx, gy) = compute_grip_rect(screen_rect, monitor_bounds, dpi, false, 0);
    let grip_cls = to_wide_null(GRIP_CLASS);
    let grip_hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(grip_cls.as_ptr()),
            PCWSTR(empty.as_ptr()),
            WS_POPUP,
            gx,
            gy,
            gw,
            gh,
            HWND::default(),
            None,
            hinst,
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            unsafe {
                let _ = DestroyWindow(hud_hwnd);
                let _ = DestroyWindow(frame_hwnd);
            }
            return Err(format!("创建页尾补偿手柄失败: {e}"));
        }
    };
    let grip_font = create_ui_font(-scale_dpi(12, dpi), 600);
    let grip_state = Box::new(GripState {
        hud_hwnd,
        dpi,
        horizontal: false,
        hovered: false,
        dragging: false,
        drag_start_cursor: POINT::default(),
        drag_start_extra: 0,
        current_extra: 0,
        font: grip_font,
    });
    let grip_excluded = unsafe {
        SetWindowLongPtrW(grip_hwnd, GWLP_USERDATA, Box::into_raw(grip_state) as isize);
        style_modern_window(grip_hwnd, false, is_windows_11());
        let ok = SetWindowDisplayAffinity(grip_hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok();
        let _ = ShowWindow(grip_hwnd, SW_SHOWNOACTIVATE);
        ok
    };
    let capture_excluded = frame_excluded && grip_excluded;

    let stitcher = ScrollStitcher::new(initial, ScrollAxis::Vertical);
    let ui_font = create_ui_font(-scale_dpi(13, dpi), 500);
    let title_font = create_ui_font(-scale_dpi(14, dpi), 700);
    let small_font = create_ui_font(-scale_dpi(12, dpi), 400);
    let preview = stitcher.render_preview(scale_dpi(246, dpi) as u32, scale_dpi(210, dpi) as u32);
    let esc_was_down = unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 };

    let mut state = Box::new(LongShotState {
        controller_hwnd,
        frame_hwnd,
        grip_hwnd,
        capture_excluded,
        screen_rect,
        monitor_bounds,
        tail_offset_px: 0,
        dpi,
        capture_surface,
        stitcher,
        preview,
        status_text: "选方向后自动滚屏 · 停止可拖边缘补页尾".to_string(),
        status_tone: StatusTone::Info,
        auto_scroll: false,
        settle_countdown: 0,
        wheel_step: 180,
        horiz_use_shift_wheel: false,
        auto_scroll_idle_ticks: 0,
        no_match_streak: 0,
        esc_was_down,
        ui_font,
        title_font,
        small_font,
        header_rect: Rect::default(),
        status_rect: Rect::default(),
        preview_card_rect: Rect::default(),
        buttons: Vec::with_capacity(9),
        hovered: None,
        dragging_hud: false,
        drag_start_cursor: POINT::default(),
        drag_start_win: POINT::default(),
        finished: false,
        pending_destroy: false,
    });
    state.build_layout(hud_w, hud_h);
    state.refresh_preview();

    let ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hud_hwnd, GWLP_USERDATA, ptr as isize);
        style_modern_window(hud_hwnd, false, is_windows_11());
        let _ = SetWindowDisplayAffinity(hud_hwnd, WDA_EXCLUDEFROMCAPTURE);
        let _ = ShowWindow(hud_hwnd, SW_SHOWNOACTIVATE);
        let _ = SetTimer(hud_hwnd, TIMER_TICK_ID, TICK_INTERVAL_MS, None);
        let _ = InvalidateRect(hud_hwnd, None, false);
    }

    Ok(hud_hwnd)
}

fn register_longshot_classes() -> Result<(), String> {
    let mut reg_err: Option<String> = None;
    REGISTER_CLASSES.call_once(|| {
        let hinst = current_module();
        let frame_cls = to_wide_null(FRAME_CLASS);
        let wc_frame = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(frame_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(frame_cls.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc_frame) } == 0 {
            reg_err = Some("RegisterClassExW failed for longshot frame".to_string());
            return;
        }

        let hud_cls = to_wide_null(HUD_CLASS);
        let wc_hud = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(hud_wnd_proc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: PCWSTR(hud_cls.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc_hud) } == 0 {
            reg_err = Some("RegisterClassExW failed for longshot hud".to_string());
            return;
        }

        let grip_cls = to_wide_null(GRIP_CLASS);
        let wc_grip = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(grip_wnd_proc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_SIZENS).unwrap_or_default() },
            lpszClassName: PCWSTR(grip_cls.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc_grip) } == 0 {
            reg_err = Some("RegisterClassExW failed for longshot grip".to_string());
        }
    });
    match reg_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

unsafe extern "system" fn frame_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut cr = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut cr);
                let border_brush = CreateSolidBrush(rgb(14, 165, 233)); // #0EA5E9 crisp sky frame
                let key_brush = CreateSolidBrush(COLORKEY_MAGENTA);
                let _ = FillRect(hdc, &cr, border_brush);
                let inner = RECT {
                    left: cr.left + FRAME_BORDER_PX,
                    top: cr.top + FRAME_BORDER_PX,
                    right: cr.right - FRAME_BORDER_PX,
                    bottom: cr.bottom - FRAME_BORDER_PX,
                };
                let _ = FillRect(hdc, &inner, key_brush);
                let _ = DeleteObject(border_brush);
                let _ = DeleteObject(key_brush);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn grip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut GripState };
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

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            let horiz = unsafe { (*ptr).horizontal };
            let id = if horiz { IDC_SIZEWE } else { IDC_SIZENS };
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    SetCursor(c);
                }
            }
            LRESULT(1)
        }
        WM_GRIP_SYNC => {
            {
                let grip = unsafe { &mut *ptr };
                grip.horizontal = wparam.0 != 0;
                grip.current_extra = lparam.0 as i32;
            }
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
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
            let w = (cr.right - cr.left).max(1);
            let h = (cr.bottom - cr.top).max(1);
            {
                let grip = unsafe { &*ptr };
                paint_grip(hdc, grip, w, h);
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let drag_info = {
                let grip = unsafe { &*ptr };
                if grip.dragging {
                    Some((
                        grip.hud_hwnd,
                        grip.horizontal,
                        grip.drag_start_cursor,
                        grip.drag_start_extra,
                    ))
                } else {
                    None
                }
            };
            if let Some((hud_hwnd, horizontal, start_cur, start_extra)) = drag_info {
                let mut cur = POINT::default();
                if unsafe { GetCursorPos(&mut cur).is_ok() } {
                    let delta = if horizontal {
                        cur.x - start_cur.x
                    } else {
                        cur.y - start_cur.y
                    };
                    let raw = start_extra + delta;
                    // Borrow of GripState is dropped BEFORE SendMessageW to guarantee zero re-entrant aliasing.
                    let clamped = unsafe {
                        SendMessageW(
                            hud_hwnd,
                            WM_LONGSHOT_TAIL_DRAG,
                            WPARAM(0),
                            LPARAM(raw as isize),
                        )
                        .0 as i32
                    };
                    let changed = {
                        let grip = unsafe { &mut *ptr };
                        if clamped != grip.current_extra {
                            grip.current_extra = clamped;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
                return LRESULT(0);
            }
            let became_hovered = {
                let grip = unsafe { &mut *ptr };
                if !grip.hovered {
                    grip.hovered = true;
                    true
                } else {
                    false
                }
            };
            if became_hovered {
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
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            let was_hovered = {
                let grip = unsafe { &mut *ptr };
                let prev = grip.hovered;
                grip.hovered = false;
                prev
            };
            if was_hovered {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut cur = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut cur);
            }
            {
                let grip = unsafe { &mut *ptr };
                grip.dragging = true;
                grip.drag_start_cursor = cur;
                grip.drag_start_extra = grip.current_extra;
            }
            unsafe {
                SetCapture(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            let finish_info = {
                let grip = unsafe { &mut *ptr };
                if grip.dragging {
                    grip.dragging = false;
                    Some((grip.hud_hwnd, grip.current_extra))
                } else {
                    None
                }
            };
            if let Some((hud_hwnd, cur_extra)) = finish_info {
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let final_extra = unsafe {
                        SendMessageW(
                            hud_hwnd,
                            WM_LONGSHOT_TAIL_DRAG,
                            WPARAM(1),
                            LPARAM(cur_extra as isize),
                        )
                        .0 as i32
                    };
                    {
                        let grip = unsafe { &mut *ptr };
                        grip.current_extra = final_extra;
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else {
                    // WM_CAPTURECHANGED may fire synchronously inside DestroyWindow(grip_hwnd)
                    // called from hud_wnd_proc; post asynchronously so hud_wnd_proc never re-enters.
                    unsafe {
                        let _ = PostMessageW(
                            hud_hwnd,
                            WM_LONGSHOT_TAIL_DRAG,
                            WPARAM(1),
                            LPARAM(cur_extra as isize),
                        );
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_grip(hdc: windows::Win32::Graphics::Gdi::HDC, grip: &GripState, w: i32, h: i32) {
    let Ok(mut surf) = DibSurface::new_blank(w as u32, h as u32) else {
        return;
    };
    let u = grip.dpi.max(96) as f32 / 96.0;
    let is_trimming = grip.current_extra < 0;
    let is_extending = grip.current_extra > 0;
    let (fill, border, text_col) = if grip.dragging {
        if is_trimming {
            (
                Rgba::rgb(217, 119, 6),
                Rgba::rgb(180, 83, 9),
                rgb(255, 255, 255),
            )
        } else {
            (
                Rgba::rgb(2, 132, 199),
                Rgba::rgb(3, 105, 161),
                rgb(255, 255, 255),
            )
        }
    } else if grip.hovered {
        if is_trimming {
            (
                Rgba::rgb(254, 243, 199),
                Rgba::rgb(217, 119, 6),
                rgb(180, 83, 9),
            )
        } else {
            (
                Rgba::rgb(224, 242, 254),
                Rgba::rgb(2, 132, 199),
                rgb(3, 105, 161),
            )
        }
    } else if is_trimming {
        (
            Rgba::rgb(255, 251, 235),
            Rgba::rgb(245, 158, 11),
            rgb(180, 83, 9),
        )
    } else if is_extending {
        (
            Rgba::rgb(240, 249, 255),
            Rgba::rgb(14, 165, 233),
            rgb(2, 132, 199),
        )
    } else {
        (
            Rgba::rgb(255, 255, 255),
            Rgba::rgb(14, 165, 233),
            rgb(3, 105, 161),
        )
    };

    {
        let mut canvas = Canvas::new(surf.pixels_mut(), w, h);
        canvas.fill_rounded_rect(Rect::new(0, 0, w, h), 5.0 * u, fill, Some(border));
        if grip.horizontal {
            // Subtle tactile grab bars above & below the ⇄ symbol
            let bar_col = if grip.dragging {
                Rgba::new(255, 255, 255, 180)
            } else if is_trimming {
                Rgba::new(217, 119, 6, 145)
            } else {
                Rgba::new(2, 132, 199, 130)
            };
            let cx = w / 2;
            for dy in [-24, -18, 18, 24] {
                let y = h / 2 + scale_dpi(dy, grip.dpi);
                canvas.fill_rounded_rect(Rect::new(cx - 5, y, 10, 2), 1.0, bar_col, None);
            }
        }
    }

    let label = if grip.horizontal {
        "⇄".to_string()
    } else if grip.current_extra > 0 {
        format!("⇅ 扩展 +{}px", grip.current_extra)
    } else if grip.current_extra < 0 {
        format!("⇅ 裁切 -{}px", -grip.current_extra)
    } else {
        "⇅ 拖动调整页尾".to_string()
    };

    unsafe {
        SetBkMode(surf.dc, TRANSPARENT);
        let old_f = SelectObject(surf.dc, grip.font);
        SetTextColor(surf.dc, text_col);
        let mut lw: Vec<u16> = label.encode_utf16().collect();
        let mut r = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        DrawTextW(
            surf.dc,
            &mut lw,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(surf.dc, old_f);
        let _ = BitBlt(hdc, 0, 0, w, h, surf.dc, 0, 0, SRCCOPY);
    }
}

unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut LongShotState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_CLOSE {
        let should_destroy = {
            let state = unsafe { &mut *ptr };
            if !state.finished {
                state.finish(hwnd, LongShotOutcome::Cancel);
            }
            true
        };
        if should_destroy {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        return LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_TICK_ID);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
        }
        return LRESULT(0);
    }

    let (result, should_destroy) = {
        let state = unsafe { &mut *ptr };
        let res = match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_SETCURSOR => {
                let id = if state.hovered.is_some() {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                unsafe {
                    if let Ok(c) = LoadCursorW(None, id) {
                        SetCursor(c);
                    }
                }
                LRESULT(1)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_TICK_ID {
                    state.on_tick(hwnd);
                }
                LRESULT(0)
            }
            WM_LONGSHOT_TAIL_DRAG => {
                let clamped = state.apply_manual_tail_drag(hwnd, wparam.0, lparam.0 as i32);
                LRESULT(clamped as isize)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut cr = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut cr);
                }
                let w = (cr.right - cr.left).max(1);
                let h = (cr.bottom - cr.top).max(1);
                state.paint_hud(hdc, w, h);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (mx, my) = unpack_xy(lparam);
                if state.dragging_hud {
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
                let next = state.hit_test_button(mx, my);
                if next != state.hovered {
                    state.hovered = next;
                    if next.is_some() {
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
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE_MSG => {
                if state.hovered.is_some() {
                    state.hovered = None;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (mx, my) = unpack_xy(lparam);
                if let Some(btn) = state.hit_test_button(mx, my) {
                    state.handle_button_click(hwnd, btn);
                } else {
                    let mut cur = POINT::default();
                    let mut wr = RECT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut cur);
                        let _ = GetWindowRect(hwnd, &mut wr);
                        SetCapture(hwnd);
                    }
                    state.dragging_hud = true;
                    state.drag_start_cursor = cur;
                    state.drag_start_win = POINT {
                        x: wr.left,
                        y: wr.top,
                    };
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if state.dragging_hud {
                    state.dragging_hud = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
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

fn unpack_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}
