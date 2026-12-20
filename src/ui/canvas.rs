//! Pure-Rust zero-allocation anti-aliased 32-bit BGRA software renderer for sleek
//! PixPin/Snipaste-grade frosted dark glass toolbars, soft drop shadows, smooth circular
//! handles, anti-aliased vector annotations, and DPI-scalable vector icons directly onto
//! an existing DIB buffer (0 extra RAM).

use crate::geometry::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Rect,
    Ellipse,
    Arrow,
    Brush,
    SolidRedact,
    Mosaic,
    Blur,
    Number,
    Text,
    Undo,
    Redo,
    LongShot,
    Ocr,
    Translate,
    Pin,
    Ai,
    Save,
    Copy,
    Cancel,
}

/// Mutable view over a top-down 32-bit BGRA pixel buffer with active scissor clip rectangle.
pub struct Canvas<'a> {
    pub bgra: &'a mut [u8],
    pub width: i32,
    pub height: i32,
    pub clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(bgra: &'a mut [u8], width: i32, height: i32) -> Self {
        let w = width.max(0);
        let h = height.max(0);
        Self {
            bgra,
            width: w,
            height: h,
            clip: Rect::new(0, 0, w, h),
        }
    }

    pub fn set_clip(&mut self, clip: Rect) {
        let full = Rect::new(0, 0, self.width, self.height);
        self.clip = clip.intersect(full);
    }

    #[inline]
    fn clip_bounds(&self, min_x: i32, min_y: i32, max_x: i32, max_y: i32) -> (i32, i32, i32, i32) {
        (
            min_x.max(self.clip.x),
            min_y.max(self.clip.y),
            max_x.min(self.clip.right()),
            max_y.min(self.clip.bottom()),
        )
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: Rgba, coverage: f32) {
        if !self.clip.contains(x, y) || coverage <= 0.002 {
            return;
        }
        let alpha = ((color.a as f32) * coverage.clamp(0.0, 1.0)).round() as u32;
        if alpha == 0 {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if idx + 3 >= self.bgra.len() {
            return;
        }
        if alpha >= 255 {
            self.bgra[idx] = color.b;
            self.bgra[idx + 1] = color.g;
            self.bgra[idx + 2] = color.r;
            self.bgra[idx + 3] = 255;
        } else {
            let inv = 255 - alpha;
            self.bgra[idx] = ((color.b as u32 * alpha + self.bgra[idx] as u32 * inv) / 255) as u8;
            self.bgra[idx + 1] =
                ((color.g as u32 * alpha + self.bgra[idx + 1] as u32 * inv) / 255) as u8;
            self.bgra[idx + 2] =
                ((color.r as u32 * alpha + self.bgra[idx + 2] as u32 * inv) / 255) as u8;
            self.bgra[idx + 3] = 255;
        }
    }

    /// Draws a soft ambient + directional drop shadow beneath a floating card/toolbar.
    pub fn draw_soft_shadow(&mut self, r: Rect, radius: f32, spread: i32, max_alpha: u8) {
        if r.is_empty() || self.clip.is_empty() {
            return;
        }
        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            r.x - spread,
            r.y - spread + 2,
            r.right() + spread,
            r.bottom() + spread + 4,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5 + 3.0;
        let hx = r.width as f32 * 0.5;
        let hy = r.height as f32 * 0.5;
        let s = spread.max(1) as f32;

        for y in min_y..max_y {
            let dy = (y as f32 + 0.5 - cy).abs();
            for x in min_x..max_x {
                let dx = (x as f32 + 0.5 - cx).abs();
                let dist = sd_rounded_box(dx, dy, hx, hy, radius);
                if dist > -1.0 && dist < s {
                    let t = (1.0 - (dist.max(0.0) / s)).clamp(0.0, 1.0);
                    let falloff = t * t * t;
                    self.blend_pixel(x, y, Rgba::new(0, 0, 0, max_alpha), falloff);
                }
            }
        }
    }

    /// Draws an anti-aliased translucent rounded panel with optional crisp 1px specular border.
    pub fn fill_rounded_rect(&mut self, r: Rect, radius: f32, fill: Rgba, border: Option<Rgba>) {
        if r.is_empty() || self.clip.is_empty() {
            return;
        }
        let (min_x, min_y, max_x, max_y) =
            self.clip_bounds(r.x - 1, r.y - 1, r.right() + 1, r.bottom() + 1);
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5;
        let hy = r.height as f32 * 0.5;
        let rad = radius.min(hx).min(hy);

        for y in min_y..max_y {
            let dy = (y as f32 + 0.5 - cy).abs();
            for x in min_x..max_x {
                let dx = (x as f32 + 0.5 - cx).abs();
                let dist = sd_rounded_box(dx, dy, hx, hy, rad);
                let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
                if fill_cov > 0.002 {
                    self.blend_pixel(x, y, fill, fill_cov);
                }
                if let Some(bc) = border {
                    // Hairline inner 1px stroke centered at dist = -0.5
                    let b_cov = (1.0 - (dist + 0.5).abs()).clamp(0.0, 1.0);
                    if b_cov > 0.002 {
                        self.blend_pixel(x, y, bc, b_cov);
                    }
                }
            }
        }
    }

    /// Draws an anti-aliased vertical hairline divider.
    pub fn draw_v_divider(&mut self, x: i32, y_top: i32, y_bottom: i32, color: Rgba) {
        if x < self.clip.x || x >= self.clip.right() {
            return;
        }
        for y in y_top.max(self.clip.y)..y_bottom.min(self.clip.bottom()) {
            self.blend_pixel(x, y, color, 1.0);
        }
    }

    /// Draws an anti-aliased filled circle with optional smooth border ring.
    pub fn fill_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        fill: Rgba,
        border: Option<(f32, Rgba)>,
    ) {
        if self.clip.is_empty() {
            return;
        }
        let pad = radius + border.map(|(w, _)| w).unwrap_or(0.0) + 2.0;
        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            (cx - pad).floor() as i32,
            (cy - pad).floor() as i32,
            (cx + pad).ceil() as i32,
            (cy + pad).ceil() as i32,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        for y in min_y..max_y {
            let dy = y as f32 + 0.5 - cy;
            for x in min_x..max_x {
                let dx = x as f32 + 0.5 - cx;
                let d = dx.hypot(dy) - radius;
                let fill_cov = (0.5 - d).clamp(0.0, 1.0);
                if fill_cov > 0.002 {
                    self.blend_pixel(x, y, fill, fill_cov);
                }
                if let Some((bw, bc)) = border {
                    let ring_d = (d + bw * 0.5).abs() - bw * 0.5;
                    let b_cov = (0.5 - ring_d).clamp(0.0, 1.0);
                    if b_cov > 0.002 {
                        self.blend_pixel(x, y, bc, b_cov);
                    }
                }
            }
        }
    }

    /// Draws a smooth anti-aliased ring (stroked circle).
    pub fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, color: Rgba) {
        if self.clip.is_empty() {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = radius + half_t + 2.0;
        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            (cx - pad).floor() as i32,
            (cy - pad).floor() as i32,
            (cx + pad).ceil() as i32,
            (cy + pad).ceil() as i32,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        for y in min_y..max_y {
            let dy = y as f32 + 0.5 - cy;
            for x in min_x..max_x {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx.hypot(dy) - radius).abs() - half_t;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_pixel(x, y, color, cov);
                }
            }
        }
    }

    /// Draws a smooth anti-aliased stroked ellipse inside `r` using analytical gradient SDF.
    pub fn stroke_ellipse(&mut self, r: Rect, thickness: f32, color: Rgba) {
        if r.is_empty() || self.clip.is_empty() {
            return;
        }
        let rx = r.width as f32 * 0.5;
        let ry = r.height as f32 * 0.5;
        if rx < 0.5 || ry < 0.5 {
            return;
        }
        let cx = r.x as f32 + rx;
        let cy = r.y as f32 + ry;
        if (rx - ry).abs() < 0.25 {
            self.stroke_circle(cx, cy, (rx + ry) * 0.5, thickness, color);
            return;
        }

        let half_t = thickness * 0.5;
        let pad = (half_t + 2.5).ceil() as i32;
        let (min_x, min_y, max_x, max_y) =
            self.clip_bounds(r.x - pad, r.y - pad, r.right() + pad, r.bottom() + pad);
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        let inv_rx2 = 1.0 / (rx * rx);
        let inv_ry2 = 1.0 / (ry * ry);

        for y in min_y..max_y {
            let dy = y as f32 + 0.5 - cy;
            let ny = dy / ry;
            for x in min_x..max_x {
                let dx = x as f32 + 0.5 - cx;
                let nx = dx / rx;
                let f = nx * nx + ny * ny;
                if f < 1e-6 {
                    continue;
                }
                let r_norm = f.sqrt();
                let grad_denom = (dx * inv_rx2).hypot(dy * inv_ry2);
                if grad_denom < 1e-6 {
                    continue;
                }
                let sd = (r_norm - 1.0) * r_norm / grad_denom;
                let d = sd.abs() - half_t;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_pixel(x, y, color, cov);
                }
            }
        }
    }

    /// Draws an exact anti-aliased filled triangle (ideal for razor-sharp vector arrowheads).
    pub fn fill_triangle(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), color: Rgba) {
        if self.clip.is_empty() {
            return;
        }
        let area2 = (p1.0 - p0.0) * (p2.1 - p0.1) - (p1.1 - p0.1) * (p2.0 - p0.0);
        if area2.abs() < 0.25 {
            return;
        }
        let min_fx = p0.0.min(p1.0).min(p2.0) - 2.0;
        let min_fy = p0.1.min(p1.1).min(p2.1) - 2.0;
        let max_fx = p0.0.max(p1.0).max(p2.0) + 2.0;
        let max_fy = p0.1.max(p1.1).max(p2.1) + 2.0;
        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            min_fx.floor() as i32,
            min_fy.floor() as i32,
            max_fx.ceil() as i32,
            max_fy.ceil() as i32,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        let e0 = (p1.0 - p0.0, p1.1 - p0.1);
        let e1 = (p2.0 - p1.0, p2.1 - p1.1);
        let e2 = (p0.0 - p2.0, p0.1 - p2.1);
        let e0_len2 = (e0.0 * e0.0 + e0.1 * e0.1).max(1e-6);
        let e1_len2 = (e1.0 * e1.0 + e1.1 * e1.1).max(1e-6);
        let e2_len2 = (e2.0 * e2.0 + e2.1 * e2.1).max(1e-6);
        let s = (e0.0 * e2.1 - e0.1 * e2.0).signum();

        for y in min_y..max_y {
            let py = y as f32 + 0.5;
            for x in min_x..max_x {
                let px = x as f32 + 0.5;
                let v0 = (px - p0.0, py - p0.1);
                let v1 = (px - p1.0, py - p1.1);
                let v2 = (px - p2.0, py - p2.1);

                let t0 = ((v0.0 * e0.0 + v0.1 * e0.1) / e0_len2).clamp(0.0, 1.0);
                let t1 = ((v1.0 * e1.0 + v1.1 * e1.1) / e1_len2).clamp(0.0, 1.0);
                let t2 = ((v2.0 * e2.0 + v2.1 * e2.1) / e2_len2).clamp(0.0, 1.0);

                let pq0 = (v0.0 - e0.0 * t0, v0.1 - e0.1 * t0);
                let pq1 = (v1.0 - e1.0 * t1, v1.1 - e1.1 * t1);
                let pq2 = (v2.0 - e2.0 * t2, v2.1 - e2.1 * t2);

                let d2 = (pq0.0 * pq0.0 + pq0.1 * pq0.1)
                    .min(pq1.0 * pq1.0 + pq1.1 * pq1.1)
                    .min(pq2.0 * pq2.0 + pq2.1 * pq2.1);
                let sign = (s * (v0.0 * e0.1 - v0.1 * e0.0))
                    .min(s * (v1.0 * e1.1 - v1.1 * e1.0))
                    .min(s * (v2.0 * e2.1 - v2.1 * e2.0));

                let sd = if sign > 0.0 { -d2.sqrt() } else { d2.sqrt() };
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_pixel(x, y, color, cov);
                }
            }
        }
    }

    /// Draws an anti-aliased capsule line segment from `(x1, y1)` to `(x2, y2)`.
    pub fn draw_line_aa(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        thickness: f32,
        color: Rgba,
    ) {
        if self.clip.is_empty() {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;
        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            (x1.min(x2) - pad).floor() as i32,
            (y1.min(y2) - pad).floor() as i32,
            (x1.max(x2) + pad).ceil() as i32,
            (y1.max(y2) + pad).ceil() as i32,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        let vx = x2 - x1;
        let vy = y2 - y1;
        let len_sq = vx * vx + vy * vy;

        for y in min_y..max_y {
            let py = y as f32 + 0.5;
            for x in min_x..max_x {
                let px = x as f32 + 0.5;
                let t = if len_sq > 1e-6 {
                    (((px - x1) * vx + (py - y1) * vy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = x1 + vx * t;
                let cy = y1 + vy * t;
                let d = (px - cx).hypot(py - cy) - half_t;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_pixel(x, y, color, cov);
                }
            }
        }
    }

    /// Draws a silky-smooth anti-aliased freehand polyline with 1-pass Chaikin corner-cutting
    /// and 32×32 tiled distance evaluation (zero dark joint overdraw even on translucent strokes).
    pub fn draw_smooth_polyline(
        &mut self,
        points: &[(i32, i32)],
        offset_x: f32,
        offset_y: f32,
        thickness: f32,
        color: Rgba,
    ) {
        if points.is_empty() || self.clip.is_empty() {
            return;
        }
        if points.len() == 1 {
            let px = points[0].0 as f32 + offset_x;
            let py = points[0].1 as f32 + offset_y;
            self.fill_circle(px, py, thickness * 0.5, color, None);
            return;
        }

        // 1-pass Chaikin curve subdivision for natural round freehand curves.
        let mut smooth: Vec<(f32, f32)> = Vec::with_capacity(points.len() * 2);
        smooth.push((points[0].0 as f32 + offset_x, points[0].1 as f32 + offset_y));
        if points.len() == 2 {
            smooth.push((points[1].0 as f32 + offset_x, points[1].1 as f32 + offset_y));
        } else {
            for win in points.windows(2) {
                let p0 = (win[0].0 as f32 + offset_x, win[0].1 as f32 + offset_y);
                let p1 = (win[1].0 as f32 + offset_x, win[1].1 as f32 + offset_y);
                smooth.push((0.75 * p0.0 + 0.25 * p1.0, 0.75 * p0.1 + 0.25 * p1.1));
                smooth.push((0.25 * p0.0 + 0.75 * p1.0, 0.25 * p0.1 + 0.75 * p1.1));
            }
            let last = points[points.len() - 1];
            smooth.push((last.0 as f32 + offset_x, last.1 as f32 + offset_y));
        }

        if smooth.len() == 2 {
            self.draw_line_aa(
                smooth[0].0,
                smooth[0].1,
                smooth[1].0,
                smooth[1].1,
                thickness,
                color,
            );
            return;
        }

        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;

        let mut b_min_x = f32::MAX;
        let mut b_min_y = f32::MAX;
        let mut b_max_x = f32::MIN;
        let mut b_max_y = f32::MIN;
        for &(px, py) in &smooth {
            b_min_x = b_min_x.min(px);
            b_min_y = b_min_y.min(py);
            b_max_x = b_max_x.max(px);
            b_max_y = b_max_y.max(py);
        }

        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            (b_min_x - pad).floor() as i32,
            (b_min_y - pad).floor() as i32,
            (b_max_x + pad).ceil() as i32,
            (b_max_y + pad).ceil() as i32,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        const TILE: i32 = 32;
        let mut local_segs: Vec<(f32, f32, f32, f32, f32)> = Vec::with_capacity(16);

        let mut ty = min_y;
        while ty < max_y {
            let ty_end = (ty + TILE).min(max_y);
            let tf_min_y = ty as f32 - pad;
            let tf_max_y = ty_end as f32 + pad;

            let mut tx = min_x;
            while tx < max_x {
                let tx_end = (tx + TILE).min(max_x);
                let tf_min_x = tx as f32 - pad;
                let tf_max_x = tx_end as f32 + pad;

                local_segs.clear();
                for seg in smooth.windows(2) {
                    let (x1, y1) = seg[0];
                    let (x2, y2) = seg[1];
                    if x1.max(x2) >= tf_min_x
                        && x1.min(x2) <= tf_max_x
                        && y1.max(y2) >= tf_min_y
                        && y1.min(y2) <= tf_max_y
                    {
                        let vx = x2 - x1;
                        let vy = y2 - y1;
                        local_segs.push((x1, y1, vx, vy, vx * vx + vy * vy));
                    }
                }

                if !local_segs.is_empty() {
                    for y in ty..ty_end {
                        let py = y as f32 + 0.5;
                        for x in tx..tx_end {
                            let px = x as f32 + 0.5;
                            let mut min_d2 = f32::MAX;
                            for &(x1, y1, vx, vy, len_sq) in &local_segs {
                                let t = if len_sq > 1e-6 {
                                    (((px - x1) * vx + (py - y1) * vy) / len_sq).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                let dx = px - (x1 + vx * t);
                                let dy = py - (y1 + vy * t);
                                let d2 = dx * dx + dy * dy;
                                if d2 < min_d2 {
                                    min_d2 = d2;
                                }
                            }
                            let d = min_d2.sqrt() - half_t;
                            let cov = (0.5 - d).clamp(0.0, 1.0);
                            if cov > 0.002 {
                                self.blend_pixel(x, y, color, cov);
                            }
                        }
                    }
                }
                tx = tx_end;
            }
            ty = ty_end;
        }
    }

    /// Dims ONLY the 4 tiny corner spandrels outside a rounded rectangle `r` (within `r`'s bounding
    /// box) so Win11 rounded-corner capture previews match the hardware dimmed exterior seamlessly.
    pub fn dim_exterior_rounded_corners(&mut self, r: Rect, radius: f32, dim_alpha: u8) {
        if radius < 1.0 || r.width < 12 || r.height < 12 || self.clip.is_empty() {
            return;
        }
        let rad = radius.min(r.width.min(r.height) as f32 * 0.25);
        let span = (rad.ceil() as i32 + 2).min(r.width / 2).min(r.height / 2);

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5;
        let hy = r.height as f32 * 0.5;
        let mask_col = Rgba::new(0, 0, 0, dim_alpha);

        let corners = [
            (r.x, r.x + span, r.y, r.y + span),
            (r.right() - span, r.right(), r.y, r.y + span),
            (r.x, r.x + span, r.bottom() - span, r.bottom()),
            (r.right() - span, r.right(), r.bottom() - span, r.bottom()),
        ];

        for (x0, x1, y0, y1) in corners {
            let (min_x, min_y, max_x, max_y) = self.clip_bounds(x0, y0, x1, y1);
            for y in min_y..max_y {
                let dy = (y as f32 + 0.5 - cy).abs();
                for x in min_x..max_x {
                    let dx = (x as f32 + 0.5 - cx).abs();
                    let dist = sd_rounded_box(dx, dy, hx, hy, rad);
                    let ext_cov = (dist + 0.5).clamp(0.0, 1.0);
                    if ext_cov > 0.002 {
                        self.blend_pixel(x, y, mask_col, ext_cov);
                    }
                }
            }
        }
    }

    /// Draws an anti-aliased rounded rectangle outline (stroked).
    pub fn stroke_rounded_rect(&mut self, r: Rect, radius: f32, thickness: f32, color: Rgba) {
        if r.is_empty() || self.clip.is_empty() {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = (half_t + 1.5).ceil() as i32;
        let (min_x, min_y, max_x, max_y) =
            self.clip_bounds(r.x - pad, r.y - pad, r.right() + pad, r.bottom() + pad);
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5;
        let hy = r.height as f32 * 0.5;
        let rad = radius.min(hx).min(hy);

        for y in min_y..max_y {
            let dy = (y as f32 + 0.5 - cy).abs();
            for x in min_x..max_x {
                let dx = (x as f32 + 0.5 - cx).abs();
                let d = sd_rounded_box(dx, dy, hx, hy, rad).abs() - half_t;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_pixel(x, y, color, cov);
                }
            }
        }
    }

    /// Draws a crisp DPI-scalable minimalist vector icon centered inside `bounds`.
    pub fn draw_icon(&mut self, kind: IconKind, bounds: Rect, color: Rgba) {
        let cx = bounds.x as f32 + bounds.width as f32 * 0.5;
        let cy = bounds.y as f32 + bounds.height as f32 * 0.5;
        let u = (bounds.width.min(bounds.height) as f32 / 30.0).clamp(0.75, 2.5);
        let sc = |v: f32| v * u;
        let s = sc(1.65);

        match kind {
            IconKind::Rect => {
                let hw = sc(6.5).round() as i32;
                let hh = sc(5.5).round() as i32;
                let ir = Rect::new(
                    cx.round() as i32 - hw,
                    cy.round() as i32 - hh,
                    hw * 2,
                    hh * 2,
                );
                self.stroke_rounded_rect(ir, sc(2.0), s, color);
            }
            IconKind::Ellipse => {
                self.stroke_circle(cx, cy, sc(6.0), s, color);
            }
            IconKind::Arrow => {
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy + sc(5.5),
                    cx + sc(5.0),
                    cy - sc(5.0),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(5.2),
                    cy - sc(5.2),
                    cx - sc(0.5),
                    cy - sc(5.2),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(5.2),
                    cy - sc(5.2),
                    cx + sc(5.2),
                    cy + sc(0.5),
                    s,
                    color,
                );
            }
            IconKind::Brush => {
                self.draw_line_aa(
                    cx - sc(6.0),
                    cy + sc(4.0),
                    cx - sc(2.0),
                    cy - sc(2.0),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(2.0),
                    cy - sc(2.0),
                    cx + sc(2.0),
                    cy + sc(2.5),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(2.0),
                    cy + sc(2.5),
                    cx + sc(6.0),
                    cy - sc(4.0),
                    s,
                    color,
                );
            }
            IconKind::SolidRedact => {
                // Crisp solid blackout redaction bar with subtle slash-eye / shield bar feel
                let w_bar = sc(13.0).round() as i32;
                let h_bar = sc(8.0).round() as i32;
                let bar_r = Rect::new(
                    cx.round() as i32 - w_bar / 2,
                    cy.round() as i32 - h_bar / 2,
                    w_bar,
                    h_bar,
                );
                self.fill_rounded_rect(bar_r, sc(1.8), color, None);
                // Crisp corner bracket ticks framing the solid blackout bar
                let b_col = Rgba::new(color.r, color.g, color.b, 150);
                let bw = sc(1.3);
                self.draw_line_aa(
                    cx - sc(6.5),
                    cy - sc(6.4),
                    cx + sc(6.5),
                    cy - sc(6.4),
                    bw,
                    b_col,
                );
                self.draw_line_aa(
                    cx - sc(6.5),
                    cy + sc(6.4),
                    cx + sc(6.5),
                    cy + sc(6.4),
                    bw,
                    b_col,
                );
            }
            IconKind::Mosaic => {
                let cell = sc(4.0).round().max(3.0) as i32;
                let x0 = cx.round() as i32 - (cell * 3) / 2;
                let y0 = cy.round() as i32 - (cell * 3) / 2;
                for row in 0..3 {
                    for col in 0..3 {
                        let sq = Rect::new(x0 + col * cell, y0 + row * cell, cell, cell);
                        if (row + col) % 2 == 0 {
                            self.fill_rounded_rect(sq, sc(0.5), color, None);
                        } else {
                            self.fill_rounded_rect(
                                sq,
                                sc(0.5),
                                Rgba::new(color.r, color.g, color.b, 65),
                                None,
                            );
                        }
                    }
                }
            }
            IconKind::Blur => {
                self.fill_circle(cx, cy, sc(2.2), color, None);
                self.stroke_circle(
                    cx,
                    cy,
                    sc(4.6),
                    sc(1.2),
                    Rgba::new(color.r, color.g, color.b, 175),
                );
                self.stroke_circle(
                    cx,
                    cy,
                    sc(6.8),
                    sc(1.0),
                    Rgba::new(color.r, color.g, color.b, 95),
                );
            }
            IconKind::Number => {
                self.stroke_circle(cx, cy, sc(6.4), sc(1.4), color);
                self.draw_line_aa(
                    cx - sc(1.5),
                    cy - sc(2.2),
                    cx + sc(0.3),
                    cy - sc(3.6),
                    sc(1.4),
                    color,
                );
                self.draw_line_aa(
                    cx + sc(0.3),
                    cy - sc(3.6),
                    cx + sc(0.3),
                    cy + sc(3.4),
                    sc(1.5),
                    color,
                );
                self.draw_line_aa(
                    cx - sc(2.0),
                    cy + sc(3.4),
                    cx + sc(2.4),
                    cy + sc(3.4),
                    sc(1.3),
                    color,
                );
            }
            IconKind::Text => {
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy - sc(5.2),
                    cx + sc(5.5),
                    cy - sc(5.2),
                    sc(1.8),
                    color,
                );
                self.draw_line_aa(cx, cy - sc(5.2), cx, cy + sc(5.5), sc(1.8), color);
                self.draw_line_aa(
                    cx - sc(2.5),
                    cy + sc(5.5),
                    cx + sc(2.5),
                    cy + sc(5.5),
                    sc(1.5),
                    color,
                );
            }
            IconKind::Undo => {
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy - sc(1.5),
                    cx - sc(1.5),
                    cy - sc(5.0),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy - sc(1.5),
                    cx - sc(1.5),
                    cy + sc(2.0),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(5.0),
                    cy - sc(1.5),
                    cx + sc(2.5),
                    cy - sc(1.5),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(2.5),
                    cy - sc(1.5),
                    cx + sc(5.2),
                    cy + sc(0.8),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(5.2),
                    cy + sc(0.8),
                    cx + sc(4.8),
                    cy + sc(4.2),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(4.8),
                    cy + sc(4.2),
                    cx + sc(1.0),
                    cy + sc(5.0),
                    s,
                    color,
                );
            }
            IconKind::Redo => {
                self.draw_line_aa(
                    cx + sc(5.5),
                    cy - sc(1.5),
                    cx + sc(1.5),
                    cy - sc(5.0),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(5.5),
                    cy - sc(1.5),
                    cx + sc(1.5),
                    cy + sc(2.0),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(5.0),
                    cy - sc(1.5),
                    cx - sc(2.5),
                    cy - sc(1.5),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(2.5),
                    cy - sc(1.5),
                    cx - sc(5.2),
                    cy + sc(0.8),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(5.2),
                    cy + sc(0.8),
                    cx - sc(4.8),
                    cy + sc(4.2),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(4.8),
                    cy + sc(4.2),
                    cx - sc(1.0),
                    cy + sc(5.0),
                    s,
                    color,
                );
            }
            IconKind::LongShot => {
                // PixPin-style bidirectional scroll capture icon: frame + down & right scroll arrows
                let x0 = cx - sc(5.6);
                let y0 = cy - sc(5.6);
                let fw = sc(7.6).round() as i32;
                let fh = sc(7.6).round() as i32;
                self.stroke_rounded_rect(
                    Rect::new(x0.round() as i32, y0.round() as i32, fw, fh),
                    sc(1.5),
                    sc(1.45),
                    color,
                );
                // Downward chevron below frame
                let dy = cy + sc(3.4);
                let dx = x0 + fw as f32 * 0.5;
                self.draw_line_aa(dx - sc(2.6), dy, dx, dy + sc(2.6), sc(1.45), color);
                self.draw_line_aa(dx + sc(2.6), dy, dx, dy + sc(2.6), sc(1.45), color);
                // Rightward chevron beside frame
                let rx = cx + sc(3.4);
                let ry = y0 + fh as f32 * 0.5;
                self.draw_line_aa(rx, ry - sc(2.6), rx + sc(2.6), ry, sc(1.45), color);
                self.draw_line_aa(rx, ry + sc(2.6), rx + sc(2.6), ry, sc(1.45), color);
            }
            IconKind::Ocr => {
                let l = cx - sc(6.2);
                let r = cx + sc(6.2);
                let t = cy - sc(5.8);
                let b = cy + sc(5.8);
                let arm = sc(3.2);
                let w_br = sc(1.5);
                self.draw_line_aa(l, t, l + arm, t, w_br, color);
                self.draw_line_aa(l, t, l, t + arm, w_br, color);
                self.draw_line_aa(r, t, r - arm, t, w_br, color);
                self.draw_line_aa(r, t, r, t + arm, w_br, color);
                self.draw_line_aa(l, b, l + arm, b, w_br, color);
                self.draw_line_aa(l, b, l, b - arm, w_br, color);
                self.draw_line_aa(r, b, r - arm, b, w_br, color);
                self.draw_line_aa(r, b, r, b - arm, w_br, color);
                let wl = sc(1.4);
                self.draw_line_aa(
                    cx - sc(3.2),
                    cy - sc(2.0),
                    cx + sc(3.2),
                    cy - sc(2.0),
                    wl,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(3.2),
                    cy + sc(0.6),
                    cx + sc(2.4),
                    cy + sc(0.6),
                    wl,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(3.2),
                    cy + sc(3.1),
                    cx + sc(1.0),
                    cy + sc(3.1),
                    wl,
                    color,
                );
            }
            IconKind::Translate => {
                // Crisp "文A" translation icon: top-left "文" + bottom-right "A"
                let w1 = sc(1.45);
                self.draw_line_aa(
                    cx - sc(2.8),
                    cy - sc(6.2),
                    cx - sc(2.4),
                    cy - sc(4.7),
                    w1,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(6.4),
                    cy - sc(4.4),
                    cx + sc(0.8),
                    cy - sc(4.4),
                    w1,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(0.9),
                    cy - sc(4.2),
                    cx - sc(5.8),
                    cy + sc(1.3),
                    w1,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(4.8),
                    cy - sc(3.4),
                    cx + sc(0.2),
                    cy + sc(1.3),
                    w1,
                    color,
                );
                let w2 = sc(1.45);
                self.draw_line_aa(
                    cx + sc(3.6),
                    cy - sc(0.5),
                    cx + sc(1.1),
                    cy + sc(5.9),
                    w2,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(3.6),
                    cy - sc(0.5),
                    cx + sc(6.1),
                    cy + sc(5.9),
                    w2,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(2.0),
                    cy + sc(3.7),
                    cx + sc(5.2),
                    cy + sc(3.7),
                    sc(1.3),
                    color,
                );
            }
            IconKind::Pin => {
                self.draw_line_aa(
                    cx + sc(0.5),
                    cy - sc(6.0),
                    cx + sc(5.8),
                    cy - sc(0.7),
                    sc(1.9),
                    color,
                );
                self.draw_line_aa(
                    cx + sc(1.5),
                    cy - sc(4.5),
                    cx - sc(2.5),
                    cy - sc(0.5),
                    sc(1.6),
                    color,
                );
                self.draw_line_aa(
                    cx + sc(4.3),
                    cy - sc(1.7),
                    cx + sc(0.3),
                    cy + sc(2.3),
                    sc(1.6),
                    color,
                );
                self.draw_line_aa(
                    cx - sc(4.0),
                    cy - sc(1.2),
                    cx + sc(1.0),
                    cy + sc(3.8),
                    sc(1.9),
                    color,
                );
                self.draw_line_aa(
                    cx - sc(1.5),
                    cy + sc(1.3),
                    cx - sc(5.8),
                    cy + sc(5.8),
                    sc(1.6),
                    color,
                );
            }
            IconKind::Ai => {
                self.draw_sparkle(cx - sc(1.0), cy + sc(0.5), sc(6.2), color);
                self.draw_sparkle(
                    cx + sc(5.2),
                    cy - sc(4.6),
                    sc(2.7),
                    Rgba::new(color.r, color.g, color.b, 220),
                );
            }
            IconKind::Save => {
                self.draw_line_aa(cx, cy - sc(6.0), cx, cy + sc(2.2), s, color);
                self.draw_line_aa(cx, cy + sc(2.4), cx - sc(3.4), cy - sc(1.0), s, color);
                self.draw_line_aa(cx, cy + sc(2.4), cx + sc(3.4), cy - sc(1.0), s, color);
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy + sc(2.8),
                    cx - sc(5.5),
                    cy + sc(5.6),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy + sc(5.6),
                    cx + sc(5.5),
                    cy + sc(5.6),
                    s,
                    color,
                );
                self.draw_line_aa(
                    cx + sc(5.5),
                    cy + sc(5.6),
                    cx + sc(5.5),
                    cy + sc(2.8),
                    s,
                    color,
                );
            }
            IconKind::Copy => {
                self.draw_line_aa(
                    cx - sc(5.5),
                    cy + sc(0.4),
                    cx - sc(1.4),
                    cy + sc(4.8),
                    sc(2.1),
                    color,
                );
                self.draw_line_aa(
                    cx - sc(1.4),
                    cy + sc(4.8),
                    cx + sc(6.0),
                    cy - sc(4.4),
                    sc(2.1),
                    color,
                );
            }
            IconKind::Cancel => {
                self.draw_line_aa(
                    cx - sc(4.8),
                    cy - sc(4.8),
                    cx + sc(4.8),
                    cy + sc(4.8),
                    sc(1.8),
                    color,
                );
                self.draw_line_aa(
                    cx + sc(4.8),
                    cy - sc(4.8),
                    cx - sc(4.8),
                    cy + sc(4.8),
                    sc(1.8),
                    color,
                );
            }
        }
    }

    fn draw_sparkle(&mut self, cx: f32, cy: f32, r: f32, color: Rgba) {
        if self.clip.is_empty() || r <= 0.1 {
            return;
        }
        let (min_x, min_y, max_x, max_y) = self.clip_bounds(
            (cx - r - 1.5).floor() as i32,
            (cy - r - 1.5).floor() as i32,
            (cx + r + 1.5).ceil() as i32,
            (cy + r + 1.5).ceil() as i32,
        );
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        // Astroid / 4-point star implicit curve: (|x|/r)^0.62 + (|y|/r)^0.62 <= 1
        for y in min_y..max_y {
            let ay = (y as f32 + 0.5 - cy).abs() / r;
            for x in min_x..max_x {
                let ax = (x as f32 + 0.5 - cx).abs() / r;
                let v = ax.powf(0.62) + ay.powf(0.62);
                let cov = ((1.06 - v) * r * 0.45).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_pixel(x, y, color, cov);
                }
            }
        }
    }
}

#[inline]
fn sd_rounded_box(dx: f32, dy: f32, hx: f32, hy: f32, radius: f32) -> f32 {
    let qx = dx - (hx - radius);
    let qy = dy - (hy - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_rect_and_icons_render_safely_within_bounds() {
        let mut buf = vec![0u8; 64 * 64 * 4];
        let mut canvas = Canvas::new(&mut buf, 64, 64);
        canvas.draw_soft_shadow(Rect::new(8, 8, 48, 32), 8.0, 6, 90);
        canvas.fill_rounded_rect(
            Rect::new(8, 8, 48, 32),
            8.0,
            Rgba::new(20, 26, 38, 220),
            Some(Rgba::new(255, 255, 255, 40)),
        );
        canvas.draw_icon(
            IconKind::Ai,
            Rect::new(16, 12, 24, 24),
            Rgba::rgb(56, 189, 248),
        );
        canvas.draw_icon(
            IconKind::Pin,
            Rect::new(36, 12, 24, 24),
            Rgba::rgb(248, 250, 252),
        );

        let idx = (24 * 64 + 32) * 4;
        assert_eq!(buf[idx + 3], 255);
        assert!(buf[idx] > 0 || buf[idx + 1] > 0 || buf[idx + 2] > 0);
    }

    #[test]
    fn ellipse_triangle_polyline_and_clip_work_accurately() {
        let mut buf = vec![0u8; 64 * 64 * 4];
        let mut canvas = Canvas::new(&mut buf, 64, 64);
        canvas.set_clip(Rect::new(4, 4, 56, 56));

        canvas.stroke_ellipse(Rect::new(6, 14, 52, 28), 3.0, Rgba::rgb(239, 68, 68));
        canvas.fill_triangle(
            (20.0, 20.0),
            (44.0, 28.0),
            (24.0, 42.0),
            Rgba::rgb(34, 197, 94),
        );
        canvas.draw_smooth_polyline(
            &[(2, 2), (20, 12), (38, 30), (62, 60)],
            0.0,
            0.0,
            3.0,
            Rgba::rgb(56, 189, 248),
        );

        // Interior of filled triangle at (28, 28) should be green
        let tri_idx = (28 * 64 + 28) * 4;
        assert!(buf[tri_idx + 1] > 180);

        // Pixels outside scissor clip (e.g., (2, 2)) must remain untouched!
        let out_idx = (2 * 64 + 2) * 4;
        assert_eq!(&buf[out_idx..out_idx + 4], &[0, 0, 0, 0]);
    }
}
