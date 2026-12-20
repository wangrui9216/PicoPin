//! Lightweight non-destructive annotation engine supporting anti-aliased rectangle, ellipse,
//! vector arrow, Chaikin-smoothed freehand brush, mosaic pixelation, 2-pass separable box blur,
//! numbered step badges, and inline text labels, with zero-bloat undo/redo and 1:1 rasterization.

use crate::geometry::{Bitmap, ColorRgb, Rect};
use crate::ui::canvas::{Canvas, Rgba};

#[cfg(windows)]
use crate::platform::windows::capture::DibSurface;
#[cfg(windows)]
use crate::platform::windows::util::to_wide_null;
#[cfg(windows)]
use windows::Win32::Foundation::{COLORREF, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_LEFT, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, HDC,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
#[cfg(windows)]
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationTool {
    None,
    Rect,
    Ellipse,
    Arrow,
    Brush,
    Redact,
    Number,
    Text,
}

/// Redaction style inside the unified `Redact` tool:
/// defaults to `Solid` (cryptographically irreversible opaque blackout against AI de-pixelation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedactMode {
    #[default]
    Solid,
    Mosaic,
    Blur,
}

impl AnnotationTool {
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }

    pub const fn uses_color(self) -> bool {
        matches!(
            self,
            Self::Rect | Self::Ellipse | Self::Arrow | Self::Brush | Self::Number | Self::Text
        )
    }
}

pub const REDACT_PALETTE: [ColorRgb; 4] = [
    ColorRgb { r: 0, g: 0, b: 0 }, // Pure Black #000000 (default irreversible blackout)
    ColorRgb {
        r: 15,
        g: 23,
        b: 42,
    }, // Deep Slate #0F172A
    ColorRgb {
        r: 255,
        g: 255,
        b: 255,
    }, // Pure White #FFFFFF
    ColorRgb {
        r: 203,
        g: 213,
        b: 225,
    }, // Cool Gray #CBD5E1
];

pub const COLOR_PALETTE: [ColorRgb; 6] = [
    ColorRgb {
        r: 239,
        g: 68,
        b: 68,
    }, // Red #EF4444
    ColorRgb {
        r: 245,
        g: 158,
        b: 11,
    }, // Amber #F59E0B
    ColorRgb {
        r: 34,
        g: 197,
        b: 94,
    }, // Emerald #22C55E
    ColorRgb {
        r: 56,
        g: 189,
        b: 248,
    }, // Sky #38BDF8
    ColorRgb {
        r: 168,
        g: 85,
        b: 247,
    }, // Violet #A855F7
    ColorRgb {
        r: 248,
        g: 250,
        b: 252,
    }, // White #F8FAFC
];

// Continuous wheel sizing replaces fixed 3-level STROKE_SIZES; keep palette clean.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Annotation {
    Rect {
        rect: Rect,
        color: ColorRgb,
        thickness: i32,
    },
    Ellipse {
        rect: Rect,
        color: ColorRgb,
        thickness: i32,
    },
    Arrow {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        color: ColorRgb,
        thickness: i32,
    },
    Brush {
        points: Vec<(i32, i32)>,
        color: ColorRgb,
        thickness: i32,
    },
    SolidRedact {
        rect: Rect,
        color: ColorRgb,
    },
    Mosaic {
        rect: Rect,
        block_size: i32,
    },
    Blur {
        rect: Rect,
        radius: i32,
    },
    Number {
        x: i32,
        y: i32,
        number: u32,
        color: ColorRgb,
        size: i32,
    },
    Text {
        x: i32,
        y: i32,
        text: String,
        color: ColorRgb,
        font_size: i32,
    },
}

impl Annotation {
    pub const fn is_pixel_filter(&self) -> bool {
        matches!(
            self,
            Self::SolidRedact { .. } | Self::Mosaic { .. } | Self::Blur { .. }
        )
    }

    /// Returns a conservative visual bounding box (including stroke width, arrowhead, and shadow)
    /// for 144Hz dirty-rect invalidation.
    pub fn visual_bounds(&self) -> Rect {
        match self {
            Self::Rect {
                rect, thickness, ..
            }
            | Self::Ellipse {
                rect, thickness, ..
            } => {
                let pad = *thickness + 5;
                Rect::new(
                    rect.x - pad,
                    rect.y - pad,
                    rect.width + pad * 2,
                    rect.height + pad * 2,
                )
            }
            Self::Arrow {
                x1,
                y1,
                x2,
                y2,
                thickness,
                ..
            } => {
                let r = Rect::from_points(*x1, *y1, *x2, *y2);
                let pad = 18 + *thickness * 4;
                Rect::new(r.x - pad, r.y - pad, r.width + pad * 2, r.height + pad * 2)
            }
            Self::Brush {
                points, thickness, ..
            } => {
                if points.is_empty() {
                    return Rect::default();
                }
                let mut min_x = i32::MAX;
                let mut min_y = i32::MAX;
                let mut max_x = i32::MIN;
                let mut max_y = i32::MIN;
                for &(px, py) in points {
                    min_x = min_x.min(px);
                    min_y = min_y.min(py);
                    max_x = max_x.max(px);
                    max_y = max_y.max(py);
                }
                let pad = *thickness + 6;
                Rect::from_points(min_x - pad, min_y - pad, max_x + pad, max_y + pad)
            }
            Self::SolidRedact { rect, .. }
            | Self::Mosaic { rect, .. }
            | Self::Blur { rect, .. } => {
                Rect::new(rect.x - 2, rect.y - 2, rect.width + 4, rect.height + 4)
            }
            Self::Number { x, y, size, .. } => {
                let pad = *size + 7;
                Rect::new(*x - pad, *y - pad, pad * 2, pad * 2)
            }
            Self::Text {
                x,
                y,
                text,
                font_size,
                ..
            } => {
                let w = ((text.chars().count() as i32 + 2) * (*font_size) + 20).max(60);
                let h = (*font_size * 2 + 12).max(32);
                Rect::new(*x - 4, *y - 4, w, h)
            }
        }
    }
}

/// Manages the non-destructive annotation stack, undo/redo, active tool, color, continuous
/// wheel-adjustable stroke/size values, and step counter.
pub struct AnnotationStore {
    pub items: Vec<Annotation>,
    redo: Vec<Annotation>,
    pub tool: AnnotationTool,
    pub color_idx: usize,
    /// Continuous stroke width in pixels (`1..=24`, default `3`), adjusted smoothly via mouse wheel.
    pub stroke_width: i32,
    /// Continuous mosaic block size (`6..=32`, default `12`), adjusted via mouse wheel.
    pub mosaic_size: i32,
    /// Continuous blur radius (`3..=24`, default `9`), adjusted via mouse wheel.
    pub blur_size: i32,
    /// Continuous text font size (`12..=56`, default `20`), adjusted via mouse wheel.
    pub text_size: i32,
    /// Continuous numbered badge radius (`10..=28`, default `14`), adjusted via mouse wheel.
    pub number_size: i32,
    pub redact_mode: RedactMode,
    pub redact_color_idx: usize,
    next_number: u32,
    filter_revision: u64,
    content_revision: u64,
    /// Index in `items` of the most recently created annotation currently open for live
    /// post-draw editing (mouse wheel thickness/size, color swatch, Delete).
    active_edit_idx: Option<usize>,
}

impl Default for AnnotationStore {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            redo: Vec::new(),
            tool: AnnotationTool::None,
            color_idx: 0,
            stroke_width: 3,
            mosaic_size: 12,
            blur_size: 9,
            text_size: 20,
            number_size: 14,
            redact_mode: RedactMode::Solid,
            redact_color_idx: 0, // Pure opaque black #000000 default
            next_number: 1,
            filter_revision: 0,
            content_revision: 0,
            active_edit_idx: None,
        }
    }
}

impl AnnotationStore {
    pub fn color(&self) -> ColorRgb {
        COLOR_PALETTE[self.color_idx.min(COLOR_PALETTE.len() - 1)]
    }

    pub fn redact_color(&self) -> ColorRgb {
        REDACT_PALETTE[self.redact_color_idx.min(REDACT_PALETTE.len() - 1)]
    }

    pub fn thickness(&self) -> i32 {
        self.stroke_width.clamp(1, 24)
    }

    pub fn mosaic_block_size(&self) -> i32 {
        self.mosaic_size.clamp(6, 32)
    }

    pub fn blur_radius(&self) -> i32 {
        self.blur_size.clamp(3, 24)
    }

    pub fn text_font_size(&self) -> i32 {
        self.text_size.clamp(12, 56)
    }

    pub fn number_badge_radius(&self) -> i32 {
        self.number_size.clamp(10, 28)
    }

    /// Returns whether the currently active annotation (or active tool) supports continuous wheel sizing.
    pub fn supports_wheel_size(&self) -> bool {
        if let Some(item) = self.active_edit_annotation() {
            return !matches!(item, Annotation::SolidRedact { .. });
        }
        match self.tool {
            AnnotationTool::None => false,
            AnnotationTool::Redact => self.redact_mode != RedactMode::Solid,
            _ => true,
        }
    }

    /// Returns the just-drawn annotation currently open for live post-draw adjustments, if any.
    pub fn active_edit_annotation(&self) -> Option<&Annotation> {
        self.active_edit_idx.and_then(|idx| self.items.get(idx))
    }

    /// Locks the currently active annotation so subsequent wheel/color edits will not touch it.
    pub fn finish_active_edit(&mut self) {
        if self.active_edit_idx.take().is_some() {
            self.content_revision = self.content_revision.wrapping_add(1);
        }
    }

    /// Deletes the currently active annotation (pushing it to the redo stack so Ctrl+Y can restore it).
    pub fn delete_active_edit(&mut self) -> bool {
        let Some(idx) = self.active_edit_idx.take() else {
            return false;
        };
        if idx >= self.items.len() {
            return false;
        }
        let item = self.items.remove(idx);
        if item.is_pixel_filter() {
            self.filter_revision = self.filter_revision.wrapping_add(1);
        }
        if let Annotation::Number { number, .. } = item {
            self.next_number = number;
        }
        self.redo.push(item);
        self.content_revision = self.content_revision.wrapping_add(1);
        true
    }

    /// Selects a stroke/text color and live-updates the currently active annotation if applicable.
    pub fn set_color_idx(&mut self, idx: usize) {
        let clamped = idx.min(COLOR_PALETTE.len() - 1);
        self.color_idx = clamped;
        let new_col = self.color();
        if let Some(active_idx) = self.active_edit_idx
            && let Some(item) = self.items.get_mut(active_idx)
        {
            match item {
                Annotation::Rect { color, .. }
                | Annotation::Ellipse { color, .. }
                | Annotation::Arrow { color, .. }
                | Annotation::Brush { color, .. }
                | Annotation::Number { color, .. }
                | Annotation::Text { color, .. }
                    if *color != new_col =>
                {
                    *color = new_col;
                    self.content_revision = self.content_revision.wrapping_add(1);
                }
                _ => {}
            }
        }
    }

    /// Selects a solid redaction fill color and live-updates the active solid redaction if applicable.
    pub fn set_redact_color_idx(&mut self, idx: usize) {
        let clamped = idx.min(REDACT_PALETTE.len() - 1);
        self.redact_color_idx = clamped;
        let new_col = self.redact_color();
        if let Some(active_idx) = self.active_edit_idx
            && let Some(Annotation::SolidRedact { color, .. }) = self.items.get_mut(active_idx)
            && *color != new_col
        {
            *color = new_col;
            self.filter_revision = self.filter_revision.wrapping_add(1);
            self.content_revision = self.content_revision.wrapping_add(1);
        }
    }

    /// Adjusts the currently active annotation's thickness/size live (leaving earlier shapes
    /// strictly untouched), or updates the active tool's default size when no shape is active.
    pub fn adjust_size_by_wheel(&mut self, delta_steps: i32) -> bool {
        if delta_steps == 0 || !self.supports_wheel_size() {
            return false;
        }
        let dir = delta_steps.signum();

        if let Some(active_idx) = self.active_edit_idx
            && let Some(item) = self.items.get_mut(active_idx)
        {
            return match item {
                Annotation::Rect { thickness, .. }
                | Annotation::Ellipse { thickness, .. }
                | Annotation::Arrow { thickness, .. }
                | Annotation::Brush { thickness, .. } => {
                    let step = if *thickness >= 10 && dir > 0 || *thickness > 10 && dir < 0 {
                        2
                    } else {
                        1
                    };
                    let next = (*thickness + dir * step).clamp(1, 24);
                    if next != *thickness {
                        *thickness = next;
                        self.stroke_width = next;
                        self.content_revision = self.content_revision.wrapping_add(1);
                        true
                    } else {
                        false
                    }
                }
                Annotation::Text { font_size, .. } => {
                    let next = (*font_size + dir * 2).clamp(12, 56);
                    if next != *font_size {
                        *font_size = next;
                        self.text_size = next;
                        self.content_revision = self.content_revision.wrapping_add(1);
                        true
                    } else {
                        false
                    }
                }
                Annotation::Number { size, .. } => {
                    let next = (*size + dir).clamp(10, 28);
                    if next != *size {
                        *size = next;
                        self.number_size = next;
                        self.content_revision = self.content_revision.wrapping_add(1);
                        true
                    } else {
                        false
                    }
                }
                Annotation::Mosaic { block_size, .. } => {
                    let next = (*block_size + dir * 2).clamp(6, 32);
                    if next != *block_size {
                        *block_size = next;
                        self.mosaic_size = next;
                        self.filter_revision = self.filter_revision.wrapping_add(1);
                        self.content_revision = self.content_revision.wrapping_add(1);
                        true
                    } else {
                        false
                    }
                }
                Annotation::Blur { radius, .. } => {
                    let next = (*radius + dir * 2).clamp(3, 24);
                    if next != *radius {
                        *radius = next;
                        self.blur_size = next;
                        self.filter_revision = self.filter_revision.wrapping_add(1);
                        self.content_revision = self.content_revision.wrapping_add(1);
                        true
                    } else {
                        false
                    }
                }
                Annotation::SolidRedact { .. } => false,
            };
        }

        let before = self.active_size_value();
        match self.tool {
            AnnotationTool::Rect
            | AnnotationTool::Ellipse
            | AnnotationTool::Arrow
            | AnnotationTool::Brush => {
                let step =
                    if self.stroke_width >= 10 && dir > 0 || self.stroke_width > 10 && dir < 0 {
                        2
                    } else {
                        1
                    };
                self.stroke_width = (self.stroke_width + dir * step).clamp(1, 24);
            }
            AnnotationTool::Text => {
                self.text_size = (self.text_size + dir * 2).clamp(12, 56);
            }
            AnnotationTool::Number => {
                self.number_size = (self.number_size + dir).clamp(10, 28);
            }
            AnnotationTool::Redact => match self.redact_mode {
                RedactMode::Mosaic => {
                    self.mosaic_size = (self.mosaic_size + dir * 2).clamp(6, 32);
                }
                RedactMode::Blur => {
                    self.blur_size = (self.blur_size + dir * 2).clamp(3, 24);
                }
                RedactMode::Solid => {}
            },
            AnnotationTool::None => {}
        }
        self.active_size_value() != before
    }

    /// Current numeric size parameter for the active tool (used for dirty tracking & readout).
    pub fn active_size_value(&self) -> i32 {
        match self.tool {
            AnnotationTool::Text => self.text_font_size(),
            AnnotationTool::Number => self.number_badge_radius(),
            AnnotationTool::Redact => match self.redact_mode {
                RedactMode::Mosaic => self.mosaic_block_size(),
                RedactMode::Blur => self.blur_radius(),
                RedactMode::Solid => 0,
            },
            _ => self.thickness(),
        }
    }

    /// Compact readout text shown inside the style sub-bar and cursor size badge.
    pub fn active_size_label(&self) -> String {
        match self.tool {
            AnnotationTool::Text => format!("{}pt", self.text_font_size()),
            AnnotationTool::Number => format!("R{}", self.number_badge_radius()),
            AnnotationTool::Redact => match self.redact_mode {
                RedactMode::Mosaic => format!("块 {}", self.mosaic_block_size()),
                RedactMode::Blur => format!("强度 {}", self.blur_radius()),
                RedactMode::Solid => String::new(),
            },
            _ => format!("{}px", self.thickness()),
        }
    }

    pub fn filter_revision(&self) -> u64 {
        self.filter_revision
    }

    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    pub fn has_committed_filters(&self) -> bool {
        self.items.iter().any(Annotation::is_pixel_filter)
    }

    pub fn push(&mut self, item: Annotation) {
        if item.is_pixel_filter() {
            self.filter_revision = self.filter_revision.wrapping_add(1);
        }
        if let Annotation::Number { number, .. } = item {
            self.next_number = self.next_number.max(number + 1);
        }
        self.items.push(item);
        self.active_edit_idx = Some(self.items.len() - 1);
        self.redo.clear();
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    pub fn alloc_next_number(&mut self) -> u32 {
        let n = self.next_number;
        self.next_number += 1;
        n
    }

    pub fn undo(&mut self) -> bool {
        if let Some(item) = self.items.pop() {
            if item.is_pixel_filter() {
                self.filter_revision = self.filter_revision.wrapping_add(1);
            }
            if let Annotation::Number { number, .. } = item {
                self.next_number = number;
            }
            self.active_edit_idx = None;
            self.redo.push(item);
            self.content_revision = self.content_revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(item) = self.redo.pop() {
            if item.is_pixel_filter() {
                self.filter_revision = self.filter_revision.wrapping_add(1);
            }
            if let Annotation::Number { number, .. } = item {
                self.next_number = self.next_number.max(number + 1);
            }
            self.items.push(item);
            self.active_edit_idx = None;
            self.content_revision = self.content_revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        if self.has_committed_filters() {
            self.filter_revision = self.filter_revision.wrapping_add(1);
        }
        self.items.clear();
        self.redo.clear();
        self.active_edit_idx = None;
        self.tool = AnnotationTool::None;
        self.next_number = 1;
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    pub fn can_undo(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Applies irreversible 100%-opaque integer-pixel solid redaction directly onto a top-down 32-bit
/// BGRA buffer (zero alpha feathering, zero residual pixel entropy — immune to AI de-pixelation).
pub fn apply_solid_redact_bgra(
    bgra: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    area: Rect,
    color: ColorRgb,
) {
    let bounds = Rect::new(0, 0, buf_w as i32, buf_h as i32);
    let r = area.clamp_to(bounds);
    if r.is_empty() {
        return;
    }
    let x0 = r.x as usize;
    let y0 = r.y as usize;
    let x1 = r.right() as usize;
    let y1 = r.bottom() as usize;

    for y in y0..y1 {
        let row = y * buf_w * 4;
        for x in x0..x1 {
            let i = row + x * 4;
            bgra[i] = color.b;
            bgra[i + 1] = color.g;
            bgra[i + 2] = color.r;
            bgra[i + 3] = 255;
        }
    }
}

/// Applies pixel-level Mosaic block averaging directly onto a top-down 32-bit BGRA buffer.
pub fn apply_mosaic_bgra(bgra: &mut [u8], buf_w: usize, buf_h: usize, area: Rect, block_size: i32) {
    let bounds = Rect::new(0, 0, buf_w as i32, buf_h as i32);
    let r = area.clamp_to(bounds);
    if r.is_empty() {
        return;
    }
    let bs = block_size.clamp(4, 64) as usize;
    let x0 = r.x as usize;
    let y0 = r.y as usize;
    let x1 = r.right() as usize;
    let y1 = r.bottom() as usize;

    let mut by = y0;
    while by < y1 {
        let by_end = (by + bs).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let bx_end = (bx + bs).min(x1);
            let mut sum_b: u64 = 0;
            let mut sum_g: u64 = 0;
            let mut sum_r: u64 = 0;
            let mut count: u64 = 0;

            for y in by..by_end {
                let row = y * buf_w * 4;
                for x in bx..bx_end {
                    let i = row + x * 4;
                    sum_b += bgra[i] as u64;
                    sum_g += bgra[i + 1] as u64;
                    sum_r += bgra[i + 2] as u64;
                    count += 1;
                }
            }

            if let (Some(b), Some(g), Some(r)) = (
                sum_b.checked_div(count),
                sum_g.checked_div(count),
                sum_r.checked_div(count),
            ) {
                let avg_b = b as u8;
                let avg_g = g as u8;
                let avg_r = r as u8;
                for y in by..by_end {
                    let row = y * buf_w * 4;
                    for x in bx..bx_end {
                        let i = row + x * 4;
                        bgra[i] = avg_b;
                        bgra[i + 1] = avg_g;
                        bgra[i + 2] = avg_r;
                        bgra[i + 3] = 255;
                    }
                }
            }
            bx = bx_end;
        }
        by = by_end;
    }
}

/// Applies a fast 2-pass separable box blur (closely approximating Gaussian blur) on a top-down BGRA region.
pub fn apply_blur_bgra(bgra: &mut [u8], buf_w: usize, buf_h: usize, area: Rect, radius: i32) {
    let bounds = Rect::new(0, 0, buf_w as i32, buf_h as i32);
    let r = area.clamp_to(bounds);
    if r.is_empty() {
        return;
    }
    let rad = radius.clamp(2, 24) as usize;
    let rw = r.width as usize;
    let rh = r.height as usize;
    let x0 = r.x as usize;
    let y0 = r.y as usize;

    let mut cur = vec![0u8; rw * rh * 4];
    for y in 0..rh {
        let src = ((y0 + y) * buf_w + x0) * 4;
        let dst = y * rw * 4;
        cur[dst..dst + rw * 4].copy_from_slice(&bgra[src..src + rw * 4]);
    }
    let mut tmp = vec![0u8; rw * rh * 4];

    for _ in 0..2 {
        for y in 0..rh {
            let row = y * rw * 4;
            let mut sb: i64 = 0;
            let mut sg: i64 = 0;
            let mut sr: i64 = 0;
            let win = (rad * 2 + 1) as i64;
            for k in -(rad as isize)..=(rad as isize) {
                let sx = k.clamp(0, (rw - 1) as isize) as usize;
                let idx = row + sx * 4;
                sb += cur[idx] as i64;
                sg += cur[idx + 1] as i64;
                sr += cur[idx + 2] as i64;
            }
            for x in 0..rw {
                let dst = row + x * 4;
                tmp[dst] = (sb / win) as u8;
                tmp[dst + 1] = (sg / win) as u8;
                tmp[dst + 2] = (sr / win) as u8;
                tmp[dst + 3] = 255;

                let out_x = (x as isize - rad as isize).clamp(0, (rw - 1) as isize) as usize;
                let in_x = (x as isize + rad as isize + 1).clamp(0, (rw - 1) as isize) as usize;
                let oi = row + out_x * 4;
                let ii = row + in_x * 4;
                sb += cur[ii] as i64 - cur[oi] as i64;
                sg += cur[ii + 1] as i64 - cur[oi + 1] as i64;
                sr += cur[ii + 2] as i64 - cur[oi + 2] as i64;
            }
        }

        for x in 0..rw {
            let mut sb: i64 = 0;
            let mut sg: i64 = 0;
            let mut sr: i64 = 0;
            let win = (rad * 2 + 1) as i64;
            for k in -(rad as isize)..=(rad as isize) {
                let sy = k.clamp(0, (rh - 1) as isize) as usize;
                let idx = (sy * rw + x) * 4;
                sb += tmp[idx] as i64;
                sg += tmp[idx + 1] as i64;
                sr += tmp[idx + 2] as i64;
            }
            for y in 0..rh {
                let dst = (y * rw + x) * 4;
                cur[dst] = (sb / win) as u8;
                cur[dst + 1] = (sg / win) as u8;
                cur[dst + 2] = (sr / win) as u8;
                cur[dst + 3] = 255;

                let out_y = (y as isize - rad as isize).clamp(0, (rh - 1) as isize) as usize;
                let in_y = (y as isize + rad as isize + 1).clamp(0, (rh - 1) as isize) as usize;
                let oi = (out_y * rw + x) * 4;
                let ii = (in_y * rw + x) * 4;
                sb += tmp[ii] as i64 - tmp[oi] as i64;
                sg += tmp[ii + 1] as i64 - tmp[oi + 1] as i64;
                sr += tmp[ii + 2] as i64 - tmp[oi + 2] as i64;
            }
        }
    }

    for y in 0..rh {
        let src = y * rw * 4;
        let dst = ((y0 + y) * buf_w + x0) * 4;
        bgra[dst..dst + rw * 4].copy_from_slice(&cur[src..src + rw * 4]);
    }
}

/// Applies only pixel-filter annotations (`SolidRedact` / `Mosaic` / `Blur`) onto a BGRA buffer, translating by `(-origin_x, -origin_y)`.
pub fn apply_pixel_annotations(
    bgra: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    clip_rect: Rect,
    origin_x: i32,
    origin_y: i32,
    annotations: &[Annotation],
) {
    for item in annotations {
        match *item {
            Annotation::SolidRedact { rect, color } => {
                let shifted = Rect::new(
                    rect.x - origin_x,
                    rect.y - origin_y,
                    rect.width,
                    rect.height,
                )
                .clamp_to(clip_rect);
                apply_solid_redact_bgra(bgra, buf_w, buf_h, shifted, color);
            }
            Annotation::Mosaic { rect, block_size } => {
                let shifted = Rect::new(
                    rect.x - origin_x,
                    rect.y - origin_y,
                    rect.width,
                    rect.height,
                )
                .clamp_to(clip_rect);
                apply_mosaic_bgra(bgra, buf_w, buf_h, shifted, block_size);
            }
            Annotation::Blur { rect, radius } => {
                let shifted = Rect::new(
                    rect.x - origin_x,
                    rect.y - origin_y,
                    rect.width,
                    rect.height,
                )
                .clamp_to(clip_rect);
                apply_blur_bgra(bgra, buf_w, buf_h, shifted, radius);
            }
            _ => {}
        }
    }
}

/// Renders anti-aliased vector shapes (`Rect`, `Ellipse`, `Arrow`, `Brush`, and `Number` badge circle)
/// directly onto a pure-Rust `Canvas`, shifted by `(-offset_x, -offset_y)` and respecting `canvas.clip`.
pub fn draw_canvas_annotation(
    canvas: &mut Canvas<'_>,
    item: &Annotation,
    offset_x: i32,
    offset_y: i32,
) {
    const SHADOW: Rgba = Rgba::new(0, 0, 0, 72);

    match item {
        Annotation::Rect {
            rect,
            color,
            thickness,
        } => {
            let sr = Rect::new(
                rect.x - offset_x,
                rect.y - offset_y,
                rect.width,
                rect.height,
            );
            if sr.is_empty() {
                return;
            }
            let shadow_r = Rect::new(sr.x, sr.y + 1, sr.width, sr.height);
            let t = *thickness as f32;
            canvas.stroke_rounded_rect(shadow_r, 2.0, t + 1.0, SHADOW);
            canvas.stroke_rounded_rect(sr, 2.0, t, Rgba::rgb(color.r, color.g, color.b));
        }
        Annotation::Ellipse {
            rect,
            color,
            thickness,
        } => {
            let sr = Rect::new(
                rect.x - offset_x,
                rect.y - offset_y,
                rect.width,
                rect.height,
            );
            if sr.is_empty() {
                return;
            }
            let shadow_r = Rect::new(sr.x, sr.y + 1, sr.width, sr.height);
            let t = *thickness as f32;
            canvas.stroke_ellipse(shadow_r, t + 1.0, SHADOW);
            canvas.stroke_ellipse(sr, t, Rgba::rgb(color.r, color.g, color.b));
        }
        Annotation::Arrow {
            x1,
            y1,
            x2,
            y2,
            color,
            thickness,
        } => {
            let sx = (*x1 - offset_x) as f32;
            let sy = (*y1 - offset_y) as f32;
            let ex = (*x2 - offset_x) as f32;
            let ey = (*y2 - offset_y) as f32;
            let dx = ex - sx;
            let dy = ey - sy;
            let len = dx.hypot(dy);
            if len < 2.0 {
                return;
            }

            let t = *thickness as f32;
            let head_len = (11.0 + t * 2.8).min(len * 0.65);
            let head_half_w = head_len * 0.44;
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;

            let base_x = ex - ux * head_len * 0.72;
            let base_y = ey - uy * head_len * 0.72;
            let left = (
                ex - ux * head_len + px * head_half_w,
                ey - uy * head_len + py * head_half_w,
            );
            let right = (
                ex - ux * head_len - px * head_half_w,
                ey - uy * head_len - py * head_half_w,
            );

            // Subtle 1px directional contrast shadow
            canvas.draw_line_aa(sx, sy + 1.0, base_x, base_y + 1.0, t + 0.8, SHADOW);
            canvas.fill_triangle(
                (ex, ey + 1.2),
                (left.0, left.1 + 1.2),
                (right.0, right.1 + 1.2),
                SHADOW,
            );

            let fg = Rgba::rgb(color.r, color.g, color.b);
            canvas.draw_line_aa(sx, sy, base_x, base_y, t, fg);
            canvas.fill_triangle((ex, ey), left, right, fg);
        }
        Annotation::Brush {
            points,
            color,
            thickness,
        } => {
            if points.is_empty() {
                return;
            }
            let t = *thickness as f32;
            let ox = -(offset_x as f32);
            let oy = -(offset_y as f32);
            canvas.draw_smooth_polyline(points, ox, oy + 1.0, t + 0.8, SHADOW);
            canvas.draw_smooth_polyline(points, ox, oy, t, Rgba::rgb(color.r, color.g, color.b));
        }
        Annotation::Number {
            x, y, color, size, ..
        } => {
            let cx = (*x - offset_x) as f32;
            let cy = (*y - offset_y) as f32;
            let r = *size as f32;
            canvas.fill_circle(cx, cy + 1.5, r + 1.0, Rgba::new(0, 0, 0, 95), None);
            canvas.fill_circle(
                cx,
                cy,
                r,
                Rgba::rgb(color.r, color.g, color.b),
                Some((2.0, Rgba::rgb(255, 255, 255))),
            );
        }
        Annotation::Text { .. }
        | Annotation::SolidRedact { .. }
        | Annotation::Mosaic { .. }
        | Annotation::Blur { .. } => {}
    }
}

/// Renders ClearType glyph overlays (`Number` digits and `Text` labels) via Win32 GDI.
#[cfg(windows)]
pub unsafe fn draw_gdi_text_annotation(hdc: HDC, item: &Annotation, offset_x: i32, offset_y: i32) {
    match item {
        Annotation::Number {
            x,
            y,
            number,
            color,
            size,
        } => unsafe {
            let cx = x - offset_x;
            let cy = y - offset_y;
            let r = *size;
            let font_w = to_wide_null("Segoe UI");
            let font = CreateFontW(
                -(r * 13 / 10),
                0,
                0,
                0,
                700,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                DEFAULT_PITCH.0 as u32,
                PCWSTR(font_w.as_ptr()),
            );
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);
            let text_col = if color.r > 220 && color.g > 220 && color.b > 220 {
                COLORREF(0x002A_170F)
            } else {
                COLORREF(0x00FF_FFFF)
            };
            SetTextColor(hdc, text_col);
            let mut tr = RECT {
                left: cx - r,
                top: cy - r,
                right: cx + r,
                bottom: cy + r,
            };
            let mut label: Vec<u16> = number.to_string().encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut label,
                &mut tr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
        },
        Annotation::Text {
            x,
            y,
            text,
            color,
            font_size,
        } => unsafe {
            if text.is_empty() {
                return;
            }
            let font_w = to_wide_null("Microsoft YaHei UI");
            let font = CreateFontW(
                -*font_size,
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                DEFAULT_PITCH.0 as u32,
                PCWSTR(font_w.as_ptr()),
            );
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);

            let mut shadow_rect = RECT {
                left: x - offset_x + 1,
                top: y - offset_y + 1,
                right: x - offset_x + 2000,
                bottom: y - offset_y + 1000,
            };
            let mut wide_shadow: Vec<u16> = text.encode_utf16().collect();
            SetTextColor(hdc, COLORREF(0x0011_1111));
            DrawTextW(hdc, &mut wide_shadow, &mut shadow_rect, DT_LEFT | DT_NOCLIP);

            let mut text_rect = RECT {
                left: x - offset_x,
                top: y - offset_y,
                right: x - offset_x + 2000,
                bottom: y - offset_y + 1000,
            };
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            SetTextColor(hdc, to_colorref(*color));
            DrawTextW(hdc, &mut wide, &mut text_rect, DT_LEFT | DT_NOCLIP);

            SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
        },
        _ => {}
    }
}

/// Burns all annotations (Mosaic, Blur, anti-aliased vector shapes, arrows, brush, numbers, text)
/// permanently into a cropped `Bitmap`.
pub fn composite_annotations_onto_bitmap(
    bmp: &mut Bitmap,
    selection_origin: Rect,
    annotations: &[Annotation],
) {
    if annotations.is_empty() {
        return;
    }

    let w = bmp.width as usize;
    let h = bmp.height as usize;
    let clip = Rect::new(0, 0, w as i32, h as i32);

    // 1. Apply pixel-level redactions (Mosaic & Blur) first so vectors drawn on top stay crisp.
    apply_pixel_annotations(
        &mut bmp.bgra,
        w,
        h,
        clip,
        selection_origin.x,
        selection_origin.y,
        annotations,
    );

    // 2. Render all anti-aliased vector shapes directly in pure Rust onto `bmp.bgra` (zero GDI alloc!).
    let has_text_or_num = annotations
        .iter()
        .any(|a| matches!(a, Annotation::Number { .. } | Annotation::Text { .. }));

    if !has_text_or_num {
        let mut canvas = Canvas::new(&mut bmp.bgra, w as i32, h as i32);
        for item in annotations {
            draw_canvas_annotation(&mut canvas, item, selection_origin.x, selection_origin.y);
        }
        return;
    }

    // 3. When Number or Text annotations exist, preserve exact z-order between vectors and ClearType glyphs.
    #[cfg(windows)]
    {
        if let Ok(mut surf) = DibSurface::from_bgra_checked(bmp.width, bmp.height, &bmp.bgra) {
            for item in annotations {
                {
                    let mut canvas = Canvas::new(surf.pixels_mut(), w as i32, h as i32);
                    draw_canvas_annotation(
                        &mut canvas,
                        item,
                        selection_origin.x,
                        selection_origin.y,
                    );
                }
                unsafe {
                    draw_gdi_text_annotation(surf.dc, item, selection_origin.x, selection_origin.y);
                }
            }
            bmp.bgra.copy_from_slice(surf.pixels());
            for px in bmp.bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
    }
}

#[cfg(windows)]
const fn to_colorref(c: ColorRgb) -> COLORREF {
    COLORREF((c.r as u32) | ((c.g as u32) << 8) | ((c.b as u32) << 16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mosaic_averages_block_pixels_deterministically() {
        let mut bgra = vec![0u8; 8 * 8 * 4];
        for y in 4..8 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                bgra[i] = 255;
                bgra[i + 1] = 255;
                bgra[i + 2] = 255;
                bgra[i + 3] = 255;
            }
        }
        apply_mosaic_bgra(&mut bgra, 8, 8, Rect::new(0, 0, 8, 8), 8);
        assert_eq!(bgra[0], 127);
        assert_eq!(bgra[1], 127);
        assert_eq!(bgra[2], 127);
        assert_eq!(bgra[3], 255);
    }

    #[test]
    fn blur_smooths_sharp_step_edge() {
        let mut bgra = vec![0u8; 16 * 16 * 4];
        for y in 0..16 {
            for x in 8..16 {
                let i = (y * 16 + x) * 4;
                bgra[i] = 200;
                bgra[i + 1] = 200;
                bgra[i + 2] = 200;
                bgra[i + 3] = 255;
            }
        }
        apply_blur_bgra(&mut bgra, 16, 16, Rect::new(0, 0, 16, 16), 3);
        let mid_left = bgra[(8 * 16 + 7) * 4];
        assert!(mid_left > 20 && mid_left < 180);
    }

    #[test]
    fn annotation_store_undo_redo_and_step_counter() {
        let mut store = AnnotationStore::default();
        assert!(!store.can_undo());
        assert!(!store.can_redo());

        let n1 = store.alloc_next_number();
        assert_eq!(n1, 1);
        store.push(Annotation::Number {
            x: 10,
            y: 10,
            number: n1,
            color: COLOR_PALETTE[0],
            size: 14,
        });
        assert_eq!(store.alloc_next_number(), 2);
        assert!(store.undo());
        assert!(!store.can_undo());
        assert!(store.can_redo());
        assert!(store.redo());
        assert!(store.can_undo());
        assert!(!store.can_redo());

        // Verify continuous mouse-wheel sizing across tools
        store.tool = AnnotationTool::Arrow;
        assert_eq!(store.thickness(), 3);
        assert!(store.adjust_size_by_wheel(1));
        assert_eq!(store.thickness(), 4);
        for _ in 0..30 {
            store.adjust_size_by_wheel(1);
        }
        assert_eq!(store.thickness(), 24);
        for _ in 0..30 {
            store.adjust_size_by_wheel(-1);
        }
        assert_eq!(store.thickness(), 1);
    }

    #[test]
    fn post_draw_wheel_and_color_edit_only_active_annotation() {
        let mut store = AnnotationStore {
            tool: AnnotationTool::Rect,
            ..Default::default()
        };

        // Draw first rectangle (thickness 3, palette[0])
        store.push(Annotation::Rect {
            rect: Rect::new(10, 10, 40, 30),
            color: COLOR_PALETTE[0],
            thickness: store.thickness(),
        });
        assert!(store.active_edit_annotation().is_some());

        // Roll wheel +2 while first rectangle is active -> mutates ONLY first rect + remembers default
        assert!(store.adjust_size_by_wheel(1));
        assert!(store.adjust_size_by_wheel(1));
        assert_eq!(store.thickness(), 5);
        assert!(matches!(
            store.items[0],
            Annotation::Rect { thickness: 5, .. }
        ));

        // Draw second shape (arrow) -> first rect is locked, second arrow becomes active
        store.finish_active_edit();
        store.tool = AnnotationTool::Arrow;
        store.push(Annotation::Arrow {
            x1: 20,
            y1: 20,
            x2: 80,
            y2: 60,
            color: store.color(),
            thickness: store.thickness(),
        });
        assert!(store.adjust_size_by_wheel(1));
        assert!(store.adjust_size_by_wheel(1));
        store.set_color_idx(3);

        // First rect MUST remain untouched (thickness 5, palette[0])
        assert!(matches!(
            store.items[0],
            Annotation::Rect { thickness: 5, color, .. } if color == COLOR_PALETTE[0]
        ));
        // Active arrow MUST reflect thickness 7 and palette[3]
        assert!(matches!(
            store.items[1],
            Annotation::Arrow { thickness: 7, color, .. } if color == COLOR_PALETTE[3]
        ));

        // Finishing active edit locks the arrow too; wheel now only changes default for next shape
        store.finish_active_edit();
        assert!(store.adjust_size_by_wheel(-1));
        assert_eq!(store.thickness(), 6);
        assert!(matches!(
            store.items[1],
            Annotation::Arrow { thickness: 7, .. }
        ));

        // Deleting active annotation works cleanly and supports redo
        store.push(Annotation::Mosaic {
            rect: Rect::new(0, 0, 20, 20),
            block_size: 12,
        });
        let rev_before = store.filter_revision();
        assert!(store.adjust_size_by_wheel(1));
        assert!(store.filter_revision() > rev_before);
        assert!(matches!(
            store.items[2],
            Annotation::Mosaic { block_size: 14, .. }
        ));
        assert!(store.delete_active_edit());
        assert_eq!(store.items.len(), 2);
        assert!(store.redo());
        assert_eq!(store.items.len(), 3);
    }

    #[test]
    fn pure_rust_aa_vector_composite_works_without_gdi() {
        let mut bmp = Bitmap::new(64, 64, vec![255u8; 64 * 64 * 4]).unwrap();
        let items = vec![
            Annotation::Rect {
                rect: Rect::new(108, 108, 48, 48),
                color: COLOR_PALETTE[0],
                thickness: 4,
            },
            Annotation::Ellipse {
                rect: Rect::new(112, 116, 40, 28),
                color: COLOR_PALETTE[2],
                thickness: 3,
            },
            Annotation::Arrow {
                x1: 110,
                y1: 110,
                x2: 150,
                y2: 150,
                color: COLOR_PALETTE[3],
                thickness: 4,
            },
            Annotation::Brush {
                points: vec![(115, 145), (130, 125), (148, 138)],
                color: COLOR_PALETTE[1],
                thickness: 3,
            },
        ];
        composite_annotations_onto_bitmap(&mut bmp, Rect::new(100, 100, 64, 64), &items);
        // Top border of red rectangle at local (20, 8) should now be red-tinted, not white 255,255,255
        let px = bmp.pixel_rgb(20, 8).unwrap();
        assert!(px.r > 200 && px.g < 100 && px.b < 100);
    }

    #[test]
    fn solid_redaction_erases_all_pixel_entropy_irreversibly() {
        let mut bgra = vec![0u8; 16 * 16 * 4];
        for (i, px) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = (i % 251) as u8;
            px[1] = ((i * 7) % 251) as u8;
            px[2] = ((i * 13) % 251) as u8;
            px[3] = 255;
        }
        let area = Rect::new(4, 3, 6, 5);
        apply_solid_redact_bgra(&mut bgra, 16, 16, area, REDACT_PALETTE[0]);
        for y in 0..16 {
            for x in 0..16 {
                let off = (y * 16 + x) * 4;
                if area.contains(x as i32, y as i32) {
                    assert_eq!(&bgra[off..off + 4], &[0, 0, 0, 255]);
                }
            }
        }
    }
}
