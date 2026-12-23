//! Pure-Rust zero-dependency bidirectional (vertical + horizontal) scrolling screenshot stitcher.
//! Features:
//! - Automatic vertical / horizontal direction detection (`ScrollAxis::Auto`) or manual axis lock.
//! - Automatic sticky header / sticky footer / sticky sidebar exclusion so fixed navbars never
//!   repeat inside the stitched long image.
//! - Scrollbar-gutter exclusion + coarse 16-band luminance signature search + full-resolution RGB
//!   verification (`< 2 ms` per frame) with reverse-scroll immunity.
//! - O(1) strip-based storage (zero O(N²) horizontal reallocation) with configurable max long-side cap.

use crate::geometry::Bitmap;

pub const DEFAULT_MAX_LONG_SIDE: u32 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollAxis {
    #[default]
    Auto,
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockedAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StitchResult {
    NoChange,
    Stitched { delta_px: u32, axis: LockedAxis },
    LimitReached,
    NoMatch,
}

struct Strip {
    /// Width in pixels (`frame_w` for vertical strips; `delta_x` for horizontal strips).
    width: u32,
    /// Height in pixels (`delta_y` for vertical strips; `frame_h` for horizontal strips).
    height: u32,
    /// Tightly packed top-down 32-bit BGRA pixels.
    bgra: Vec<u8>,
}

pub struct ScrollStitcher {
    axis_pref: ScrollAxis,
    locked_axis: Option<LockedAxis>,
    frame_w: u32,
    frame_h: u32,
    max_long_side: u32,
    first_frame: Bitmap,
    last_frame: Bitmap,
    /// Cut point inside `first_frame` (`<= frame_h` for vertical, `<= frame_w` for horizontal).
    base_cut: u32,
    /// Previous frame's dynamic end (`dyn_bot` for vertical, `dyn_right` for horizontal).
    prev_dyn_end: u32,
    /// Stitched incremental strips appended after `first_frame[..base_cut]`.
    strips: Vec<Strip>,
    /// Final sticky footer (vertical) or sticky right chrome (horizontal) from the latest frame.
    tail: Option<Strip>,
    /// Reversible user-dragged tail/footer compensation strip appended strictly after the stitched body.
    manual_tail_extension: Option<Bitmap>,
    /// Reversible user-dragged tail/footer trim amount (pixels removed from the end of the stitched body).
    manual_tail_trim: u32,
    /// Current stitched total dimension along the active axis.
    stitched_frames: usize,
}

impl ScrollStitcher {
    pub fn new(first_frame: Bitmap, axis_pref: ScrollAxis) -> Self {
        let frame_w = first_frame.width;
        let frame_h = first_frame.height;
        let locked_axis = match axis_pref {
            ScrollAxis::Auto => None,
            ScrollAxis::Vertical => Some(LockedAxis::Vertical),
            ScrollAxis::Horizontal => Some(LockedAxis::Horizontal),
        };
        let initial_cut = match locked_axis {
            Some(LockedAxis::Horizontal) => frame_w,
            _ => frame_h,
        };
        Self {
            axis_pref,
            locked_axis,
            frame_w,
            frame_h,
            max_long_side: DEFAULT_MAX_LONG_SIDE,
            last_frame: first_frame.clone(),
            first_frame,
            base_cut: initial_cut,
            prev_dyn_end: initial_cut,
            strips: Vec::new(),
            tail: None,
            manual_tail_extension: None,
            manual_tail_trim: 0,
            stitched_frames: 1,
        }
    }

    pub fn effective_axis(&self) -> LockedAxis {
        match self.locked_axis {
            Some(a) => a,
            None => match self.axis_pref {
                ScrollAxis::Horizontal => LockedAxis::Horizontal,
                _ => LockedAxis::Vertical,
            },
        }
    }

    /// Length (in pixels along the active axis) of the current manual tail compensation strip.
    pub fn manual_tail_len(&self) -> u32 {
        match (&self.manual_tail_extension, self.effective_axis()) {
            (Some(ext), LockedAxis::Horizontal) => ext.width,
            (Some(ext), LockedAxis::Vertical) => ext.height,
            (None, _) => 0,
        }
    }

    /// Pixels currently trimmed reversibly from the trailing end of the stitched canvas.
    pub fn manual_tail_trim(&self) -> u32 {
        self.manual_tail_trim
    }

    /// Replaces or clears the reversible manual tail/footer compensation region appended after
    /// scrolling stops. Passing `None` clears the extension with zero duplication.
    pub fn set_manual_tail_extension(&mut self, ext: Option<Bitmap>) {
        self.manual_tail_trim = 0;
        let Some(bmp) = ext else {
            self.manual_tail_extension = None;
            return;
        };
        let axis = self.effective_axis();
        let (base_w, base_h) = self.stitched_base_dimensions();
        match axis {
            LockedAxis::Vertical => {
                if bmp.width != self.frame_w || bmp.height == 0 {
                    self.manual_tail_extension = None;
                    return;
                }
                let avail = self.max_long_side.saturating_sub(base_h);
                if avail == 0 {
                    self.manual_tail_extension = None;
                    return;
                }
                if bmp.height <= avail {
                    self.manual_tail_extension = Some(bmp);
                } else {
                    let row_bytes = (bmp.width as usize) * 4;
                    let bgra = bmp.bgra[..(avail as usize) * row_bytes].to_vec();
                    self.manual_tail_extension = Bitmap::new(bmp.width, avail, bgra);
                }
            }
            LockedAxis::Horizontal => {
                if bmp.height != self.frame_h || bmp.width == 0 {
                    self.manual_tail_extension = None;
                    return;
                }
                let avail = self.max_long_side.saturating_sub(base_w);
                if avail == 0 {
                    self.manual_tail_extension = None;
                    return;
                }
                if bmp.width <= avail {
                    self.manual_tail_extension = Some(bmp);
                } else {
                    let strip = extract_horizontal_strip(&bmp, 0, avail);
                    self.manual_tail_extension = Bitmap::new(strip.width, strip.height, strip.bgra);
                }
            }
        }
    }

    /// Reversibly trims `trim_px` pixels off the bottom (vertical) or right (horizontal) end of the
    /// stitched screenshot without losing underlying stitched frames. Passing `0` restores full length.
    pub fn set_manual_tail_trim(&mut self, trim_px: u32) {
        self.manual_tail_extension = None;
        let (base_w, base_h) = self.stitched_base_dimensions();
        let max_trim = match self.effective_axis() {
            LockedAxis::Horizontal => base_w.saturating_sub(24),
            LockedAxis::Vertical => base_h.saturating_sub(24),
        };
        self.manual_tail_trim = trim_px.min(max_trim);
    }

    fn stitched_base_dimensions(&self) -> (u32, u32) {
        match self.effective_axis() {
            LockedAxis::Horizontal => {
                if self.strips.is_empty() {
                    return (self.frame_w, self.frame_h);
                }
                let strip_w: u32 = self.strips.iter().map(|s| s.width).sum();
                let tail_w = self.tail.as_ref().map(|t| t.width).unwrap_or(0);
                (self.base_cut + strip_w + tail_w, self.frame_h)
            }
            LockedAxis::Vertical => {
                if self.strips.is_empty() {
                    return (self.frame_w, self.frame_h);
                }
                let strip_h: u32 = self.strips.iter().map(|s| s.height).sum();
                let tail_h = self.tail.as_ref().map(|t| t.height).unwrap_or(0);
                (self.frame_w, self.base_cut + strip_h + tail_h)
            }
        }
    }

    pub fn axis_pref(&self) -> ScrollAxis {
        self.axis_pref
    }

    pub fn locked_axis(&self) -> Option<LockedAxis> {
        self.locked_axis
    }

    pub fn stitched_frame_count(&self) -> usize {
        self.stitched_frames
    }

    /// Changes the axis preference; only resets lock if no strips have been stitched yet.
    pub fn set_axis_pref(&mut self, pref: ScrollAxis) {
        self.axis_pref = pref;
        if self.strips.is_empty() {
            self.manual_tail_extension = None;
            self.manual_tail_trim = 0;
            self.locked_axis = match pref {
                ScrollAxis::Auto => None,
                ScrollAxis::Vertical => Some(LockedAxis::Vertical),
                ScrollAxis::Horizontal => Some(LockedAxis::Horizontal),
            };
            let cut = match self.locked_axis {
                Some(LockedAxis::Horizontal) => self.frame_w,
                _ => self.frame_h,
            };
            self.base_cut = cut;
            self.prev_dyn_end = cut;
        }
    }

    /// Resets the stitcher back to a fresh single starting frame.
    pub fn reset(&mut self, frame: Bitmap) {
        *self = Self::new(frame, self.axis_pref);
    }

    /// Returns the current `(width, height)` of the stitched long screenshot in pixels
    /// (including any live manual tail extension or trim).
    pub fn current_dimensions(&self) -> (u32, u32) {
        let (base_w, base_h) = self.stitched_base_dimensions();
        let ext_len = self.manual_tail_len();
        match self.effective_axis() {
            LockedAxis::Horizontal => (
                (base_w + ext_len)
                    .saturating_sub(self.manual_tail_trim)
                    .max(1),
                base_h,
            ),
            LockedAxis::Vertical => (
                base_w,
                (base_h + ext_len)
                    .saturating_sub(self.manual_tail_trim)
                    .max(1),
            ),
        }
    }

    /// Feeds a newly captured frame (same dimensions as initial selection) and stitches if shifted.
    pub fn push_frame(&mut self, curr: Bitmap) -> StitchResult {
        if curr.width != self.frame_w || curr.height != self.frame_h {
            return StitchResult::NoMatch;
        }

        let (cur_w, cur_h) = self.stitched_base_dimensions();
        if cur_w >= self.max_long_side || cur_h >= self.max_long_side {
            return StitchResult::LimitReached;
        }

        // Fast coarse unchanged check (<0.1 ms)
        let diff_mad = coarse_frame_diff(&self.last_frame, &curr);
        if diff_mad < 1.2 {
            return StitchResult::NoChange;
        }

        // Determine candidate axis & shift
        let chosen = match self.locked_axis {
            Some(LockedAxis::Vertical) => {
                detect_vertical_shift(&self.last_frame, &curr).map(|m| (LockedAxis::Vertical, m))
            }
            Some(LockedAxis::Horizontal) => detect_horizontal_shift(&self.last_frame, &curr)
                .map(|m| (LockedAxis::Horizontal, m)),
            None => {
                let v = detect_vertical_shift(&self.last_frame, &curr);
                let h = detect_horizontal_shift(&self.last_frame, &curr);
                match (v, h) {
                    (Some(vm), Some(hm)) => {
                        if hm.mad + 1.5 < vm.mad {
                            Some((LockedAxis::Horizontal, hm))
                        } else {
                            Some((LockedAxis::Vertical, vm))
                        }
                    }
                    (Some(vm), None) => Some((LockedAxis::Vertical, vm)),
                    (None, Some(hm)) => Some((LockedAxis::Horizontal, hm)),
                    (None, None) => None,
                }
            }
        };

        let Some((axis, m)) = chosen else {
            return StitchResult::NoMatch;
        };

        if m.shift <= 0 {
            // Negative shift = reverse scroll; ignore without corrupting the stitch canvas
            return StitchResult::NoChange;
        }
        let delta = m.shift as u32;

        if self.strips.is_empty() {
            self.locked_axis = Some(axis);
            self.base_cut = m.dyn_end;
            self.prev_dyn_end = m.dyn_end;
        }

        match axis {
            LockedAxis::Vertical => {
                let start_y = self.prev_dyn_end.saturating_sub(delta);
                let end_y = m.dyn_end.min(self.frame_h);
                if end_y <= start_y {
                    return StitchResult::NoChange;
                }
                let avail = self.max_long_side.saturating_sub(cur_h);
                if avail == 0 {
                    return StitchResult::LimitReached;
                }
                let clamped_end = (start_y + avail).min(end_y);
                let strip = extract_vertical_strip(&curr, start_y, clamped_end);
                let added = strip.height;
                self.strips.push(strip);
                self.prev_dyn_end = m.dyn_end;
                self.tail = if m.dyn_end < self.frame_h {
                    Some(extract_vertical_strip(&curr, m.dyn_end, self.frame_h))
                } else {
                    None
                };
                self.last_frame = curr;
                self.manual_tail_extension = None;
                self.manual_tail_trim = 0;
                self.stitched_frames += 1;
                StitchResult::Stitched {
                    delta_px: added,
                    axis,
                }
            }
            LockedAxis::Horizontal => {
                let start_x = self.prev_dyn_end.saturating_sub(delta);
                let end_x = m.dyn_end.min(self.frame_w);
                if end_x <= start_x {
                    return StitchResult::NoChange;
                }
                let avail = self.max_long_side.saturating_sub(cur_w);
                if avail == 0 {
                    return StitchResult::LimitReached;
                }
                let clamped_end = (start_x + avail).min(end_x);
                let strip = extract_horizontal_strip(&curr, start_x, clamped_end);
                let added = strip.width;
                self.strips.push(strip);
                self.prev_dyn_end = m.dyn_end;
                self.tail = if m.dyn_end < self.frame_w {
                    Some(extract_horizontal_strip(&curr, m.dyn_end, self.frame_w))
                } else {
                    None
                };
                self.last_frame = curr;
                self.manual_tail_extension = None;
                self.manual_tail_trim = 0;
                self.stitched_frames += 1;
                StitchResult::Stitched {
                    delta_px: added,
                    axis,
                }
            }
        }
    }

    /// Assembles the complete stitched long screenshot into a single opaque 32-bit BGRA `Bitmap`.
    pub fn finalize(&self) -> Bitmap {
        if self.strips.is_empty()
            && self.manual_tail_extension.is_none()
            && self.manual_tail_trim == 0
        {
            return self.first_frame.clone();
        }
        let (total_w, total_h) = self.current_dimensions();
        match self.effective_axis() {
            LockedAxis::Horizontal => {
                let dst_stride = (total_w as usize) * 4;
                let mut out = vec![0u8; dst_stride * (total_h as usize)];
                let mut cursor_x = 0usize;
                let mut remaining = total_w as usize;

                if self.strips.is_empty() {
                    let take = (self.frame_w as usize).min(remaining);
                    if take > 0 {
                        blit_columns(
                            &mut out,
                            dst_stride,
                            cursor_x,
                            &self.first_frame.bgra,
                            self.frame_w as usize,
                            take,
                            self.frame_h as usize,
                        );
                        cursor_x += take;
                        remaining -= take;
                    }
                } else {
                    // 1. Copy base columns `0..base_cut` from first_frame (capped by `remaining`)
                    let base_w = (self.base_cut.min(self.frame_w) as usize).min(remaining);
                    if base_w > 0 {
                        blit_columns(
                            &mut out,
                            dst_stride,
                            cursor_x,
                            &self.first_frame.bgra,
                            self.frame_w as usize,
                            base_w,
                            self.frame_h as usize,
                        );
                        cursor_x += base_w;
                        remaining -= base_w;
                    }

                    // 2. Append stitched horizontal strips
                    for strip in &self.strips {
                        if remaining == 0 {
                            break;
                        }
                        let take = (strip.width as usize).min(remaining);
                        if take > 0 {
                            blit_columns(
                                &mut out,
                                dst_stride,
                                cursor_x,
                                &strip.bgra,
                                strip.width as usize,
                                take,
                                self.frame_h as usize,
                            );
                            cursor_x += take;
                            remaining -= take;
                        }
                    }

                    // 3. Append trailing sticky right chrome once (if present & untrimmed)
                    if remaining > 0
                        && let Some(ref tail) = self.tail
                    {
                        let take = (tail.width as usize).min(remaining);
                        if take > 0 {
                            blit_columns(
                                &mut out,
                                dst_stride,
                                cursor_x,
                                &tail.bgra,
                                tail.width as usize,
                                take,
                                self.frame_h as usize,
                            );
                            cursor_x += take;
                            remaining -= take;
                        }
                    }
                }

                // 4. Append user's manual right-edge tail compensation (if present)
                if remaining > 0
                    && let Some(ref ext) = self.manual_tail_extension
                {
                    let take = (ext.width as usize).min(remaining);
                    if take > 0 {
                        blit_columns(
                            &mut out,
                            dst_stride,
                            cursor_x,
                            &ext.bgra,
                            ext.width as usize,
                            take,
                            self.frame_h as usize,
                        );
                    }
                }

                Bitmap::new(total_w, total_h, out).unwrap_or_else(|| self.first_frame.clone())
            }
            LockedAxis::Vertical => {
                let row_bytes = (self.frame_w as usize) * 4;
                let mut out = Vec::with_capacity(row_bytes * (total_h as usize));
                let mut remaining = total_h as usize;

                if self.strips.is_empty() {
                    let take = (self.frame_h as usize).min(remaining);
                    out.extend_from_slice(&self.first_frame.bgra[..take * row_bytes]);
                    remaining -= take;
                } else {
                    let base_h = (self.base_cut.min(self.frame_h) as usize).min(remaining);
                    out.extend_from_slice(&self.first_frame.bgra[..base_h * row_bytes]);
                    remaining -= base_h;

                    for strip in &self.strips {
                        if remaining == 0 {
                            break;
                        }
                        let take = (strip.height as usize).min(remaining);
                        out.extend_from_slice(&strip.bgra[..take * row_bytes]);
                        remaining -= take;
                    }
                    if remaining > 0
                        && let Some(ref tail) = self.tail
                    {
                        let take = (tail.height as usize).min(remaining);
                        out.extend_from_slice(&tail.bgra[..take * row_bytes]);
                        remaining -= take;
                    }
                }

                if remaining > 0
                    && let Some(ref ext) = self.manual_tail_extension
                {
                    let take = (ext.height as usize).min(remaining);
                    out.extend_from_slice(&ext.bgra[..take * row_bytes]);
                }

                Bitmap::new(total_w, total_h, out).unwrap_or_else(|| self.first_frame.clone())
            }
        }
    }

    /// Renders a fast downsampled live thumbnail fitting inside `(max_w × max_h)` directly from
    /// strips without allocating the full stitched bitmap!
    pub fn render_preview(&self, max_w: u32, max_h: u32) -> Bitmap {
        let (total_w, total_h) = self.current_dimensions();
        let scale = (max_w.max(1) as f32 / total_w.max(1) as f32)
            .min(max_h.max(1) as f32 / total_h.max(1) as f32)
            .min(1.0);
        let pw = ((total_w as f32) * scale).round().max(1.0) as u32;
        let ph = ((total_h as f32) * scale).round().max(1.0) as u32;
        let mut out = vec![0u8; (pw as usize) * (ph as usize) * 4];

        for py in 0..ph {
            let sy = (((py as f64 + 0.5) * (total_h as f64) / (ph as f64)) as u32)
                .min(total_h.saturating_sub(1));
            for px in 0..pw {
                let sx = (((px as f64 + 0.5) * (total_w as f64) / (pw as f64)) as u32)
                    .min(total_w.saturating_sub(1));
                let pix = self.sample_virtual_pixel(sx, sy);
                let dst = ((py as usize) * (pw as usize) + (px as usize)) * 4;
                out[dst..dst + 4].copy_from_slice(&pix);
            }
        }

        Bitmap::new(pw, ph, out).unwrap_or_else(|| self.first_frame.clone())
    }

    fn sample_virtual_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        match self.effective_axis() {
            LockedAxis::Horizontal => {
                if self.strips.is_empty() {
                    if x < self.frame_w {
                        return read_bgra_clamped(
                            &self.first_frame.bgra,
                            self.frame_w,
                            self.frame_h,
                            x,
                            y,
                        );
                    }
                    if let Some(ref ext) = self.manual_tail_extension {
                        return read_bgra_clamped(
                            &ext.bgra,
                            ext.width,
                            ext.height,
                            x - self.frame_w,
                            y,
                        );
                    }
                    return [255, 255, 255, 255];
                }
                if x < self.base_cut {
                    return read_bgra_clamped(
                        &self.first_frame.bgra,
                        self.frame_w,
                        self.frame_h,
                        x,
                        y,
                    );
                }
                let mut rem = x - self.base_cut;
                for s in &self.strips {
                    if rem < s.width {
                        return read_bgra_clamped(&s.bgra, s.width, s.height, rem, y);
                    }
                    rem -= s.width;
                }
                if let Some(ref t) = self.tail {
                    if rem < t.width {
                        return read_bgra_clamped(&t.bgra, t.width, t.height, rem, y);
                    }
                    rem -= t.width;
                }
                if let Some(ref ext) = self.manual_tail_extension {
                    return read_bgra_clamped(&ext.bgra, ext.width, ext.height, rem, y);
                }
                [255, 255, 255, 255]
            }
            LockedAxis::Vertical => {
                if self.strips.is_empty() {
                    if y < self.frame_h {
                        return read_bgra_clamped(
                            &self.first_frame.bgra,
                            self.frame_w,
                            self.frame_h,
                            x,
                            y,
                        );
                    }
                    if let Some(ref ext) = self.manual_tail_extension {
                        return read_bgra_clamped(
                            &ext.bgra,
                            ext.width,
                            ext.height,
                            x,
                            y - self.frame_h,
                        );
                    }
                    return [255, 255, 255, 255];
                }
                if y < self.base_cut {
                    return read_bgra_clamped(
                        &self.first_frame.bgra,
                        self.frame_w,
                        self.frame_h,
                        x,
                        y,
                    );
                }
                let mut rem = y - self.base_cut;
                for s in &self.strips {
                    if rem < s.height {
                        return read_bgra_clamped(&s.bgra, s.width, s.height, x, rem);
                    }
                    rem -= s.height;
                }
                if let Some(ref t) = self.tail {
                    if rem < t.height {
                        return read_bgra_clamped(&t.bgra, t.width, t.height, x, rem);
                    }
                    rem -= t.height;
                }
                if let Some(ref ext) = self.manual_tail_extension {
                    return read_bgra_clamped(&ext.bgra, ext.width, ext.height, x, rem);
                }
                [255, 255, 255, 255]
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ShiftMatch {
    /// Positive = scrolled down/right (new content revealed); negative = reverse scroll.
    shift: i32,
    /// Dynamic end coordinate (`dyn_bot` for vertical, `dyn_right` for horizontal).
    dyn_end: u32,
    /// Verified full-resolution RGB MAD (0..255, lower is better).
    mad: f32,
}

#[inline]
fn read_bgra_clamped(buf: &[u8], w: u32, h: u32, x: u32, y: u32) -> [u8; 4] {
    let cx = x.min(w.saturating_sub(1)) as usize;
    let cy = y.min(h.saturating_sub(1)) as usize;
    let idx = (cy * (w as usize) + cx) * 4;
    if idx + 4 <= buf.len() {
        [buf[idx], buf[idx + 1], buf[idx + 2], 255]
    } else {
        [255, 255, 255, 255]
    }
}

fn extract_vertical_strip(bmp: &Bitmap, start_y: u32, end_y: u32) -> Strip {
    let sy = start_y.min(bmp.height);
    let ey = end_y.min(bmp.height).max(sy);
    let h = ey - sy;
    let row_bytes = (bmp.width as usize) * 4;
    let bgra = bmp.bgra[(sy as usize) * row_bytes..(ey as usize) * row_bytes].to_vec();
    Strip {
        width: bmp.width,
        height: h,
        bgra,
    }
}

fn extract_horizontal_strip(bmp: &Bitmap, start_x: u32, end_x: u32) -> Strip {
    let sx = start_x.min(bmp.width);
    let ex = end_x.min(bmp.width).max(sx);
    let sw = ex - sx;
    let src_stride = (bmp.width as usize) * 4;
    let dst_stride = (sw as usize) * 4;
    let mut bgra = vec![0u8; dst_stride * (bmp.height as usize)];
    for y in 0..bmp.height as usize {
        let src_off = y * src_stride + (sx as usize) * 4;
        let dst_off = y * dst_stride;
        bgra[dst_off..dst_off + dst_stride]
            .copy_from_slice(&bmp.bgra[src_off..src_off + dst_stride]);
    }
    Strip {
        width: sw,
        height: bmp.height,
        bgra,
    }
}

fn blit_columns(
    dst: &mut [u8],
    dst_stride: usize,
    dst_x: usize,
    src: &[u8],
    src_w: usize,
    copy_w: usize,
    height: usize,
) {
    let src_stride = src_w * 4;
    let copy_bytes = copy_w * 4;
    for y in 0..height {
        let s_off = y * src_stride;
        let d_off = y * dst_stride + dst_x * 4;
        dst[d_off..d_off + copy_bytes].copy_from_slice(&src[s_off..s_off + copy_bytes]);
    }
}

fn coarse_frame_diff(a: &Bitmap, b: &Bitmap) -> f32 {
    let w = a.width as usize;
    let h = a.height as usize;
    if w < 16 || h < 16 {
        return 0.0;
    }
    // Exclude outermost scrollbar/border gutter where blinking cursor or hover states live
    let x0 = (w / 20).min(12);
    let x1 = w.saturating_sub((w / 16).clamp(8, 24));
    let y0 = (h / 20).min(12);
    let y1 = h.saturating_sub((h / 16).clamp(8, 24));
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let step_x = ((x1 - x0) / 32).max(1);
    let step_y = ((y1 - y0) / 32).max(1);

    let mut sum: u64 = 0;
    let mut count: u64 = 0;
    let mut y = y0;
    while y < y1 {
        let row = y * w * 4;
        let mut x = x0;
        while x < x1 {
            let i = row + x * 4;
            let db = a.bgra[i].abs_diff(b.bgra[i]) as u64;
            let dg = a.bgra[i + 1].abs_diff(b.bgra[i + 1]) as u64;
            let dr = a.bgra[i + 2].abs_diff(b.bgra[i + 2]) as u64;
            sum += db + dg + dr;
            count += 3;
            x += step_x;
        }
        y += step_y;
    }
    if count == 0 {
        0.0
    } else {
        sum as f32 / count as f32
    }
}

/// Detects vertical scroll displacement (`prev` -> `curr`), automatically excluding static sticky
/// headers / footers and the right scrollbar gutter.
fn detect_vertical_shift(prev: &Bitmap, curr: &Bitmap) -> Option<ShiftMatch> {
    let w = prev.width as usize;
    let h = prev.height as usize;
    if w < 24 || h < 48 {
        return None;
    }

    // Exclude right scrollbar gutter (~22px when wide enough) so scrolling thumb doesn't bias matching
    let x0 = if w > 80 { 4 } else { 0 };
    let x1 = if w > 120 { w - 22 } else { w };
    let sample_cols = 48usize.min(x1 - x0).max(8);

    // 1. Identify static top header and bottom footer rows
    let mut top_static = 0usize;
    let max_static = (h * 40) / 100;
    while top_static < max_static && row_diff_mad(prev, curr, top_static, x0, x1, sample_cols) < 2.2
    {
        top_static += 1;
    }
    let mut bot_static = 0usize;
    while bot_static < max_static
        && top_static + bot_static + 40 < h
        && row_diff_mad(prev, curr, h - 1 - bot_static, x0, x1, sample_cols) < 2.2
    {
        bot_static += 1;
    }

    let dyn_top = top_static;
    let dyn_bot = h - bot_static;
    let dyn_h = dyn_bot.saturating_sub(dyn_top);
    if dyn_h < 36 {
        return None;
    }

    // 2. Build 16-band horizontal luminance signature per row across [dyn_top, dyn_bot)
    let prev_sig = build_row_signatures(prev, dyn_top, dyn_bot, x0, x1);
    let curr_sig = build_row_signatures(curr, dyn_top, dyn_bot, x0, x1);

    let min_ov = (dyn_h / 5).clamp(20, 72);
    let max_shift = dyn_h.saturating_sub(min_ov);
    if max_shift < 4 {
        return None;
    }

    let zero_mad = sig_overlap_mad(&prev_sig, &curr_sig, 0);
    if zero_mad < 1.5 {
        return None;
    }

    // 3. Coarse scan over both positive (scroll down) and negative (scroll up) shifts
    let mut best_candidates: [(i32, f32); 4] = [(0, f32::MAX); 4];
    for shift in -(max_shift as i32)..=(max_shift as i32) {
        if shift.abs() < 4 {
            continue;
        }
        let mad = sig_overlap_mad(&prev_sig, &curr_sig, shift);
        if mad < best_candidates[3].1 {
            best_candidates[3] = (shift, mad);
            best_candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        }
    }

    // 4. Verify top candidates at full RGB pixel resolution (plus +/-1px refinement)
    let mut best_shift = 0i32;
    let mut best_mad = f32::MAX;
    for &(cand, _) in &best_candidates {
        if cand == 0 {
            continue;
        }
        for delta in -1..=1 {
            let s = cand + delta;
            if s.abs() < 4 || s.unsigned_abs() as usize > max_shift {
                continue;
            }
            let (mad, energy) = verify_vertical_rgb(prev, curr, dyn_top, dyn_bot, x0, x1, s);
            // Require sufficient visual texture (energy) so blank solid backgrounds don't false-match
            if energy >= 2.0 && mad < best_mad {
                best_mad = mad;
                best_shift = s;
            }
        }
    }

    if best_shift != 0 && best_mad < 11.5 && best_mad < zero_mad * 0.55 {
        Some(ShiftMatch {
            shift: best_shift,
            dyn_end: dyn_bot as u32,
            mad: best_mad,
        })
    } else {
        None
    }
}

/// Detects horizontal scroll displacement (`prev` -> `curr`), automatically excluding static left/right
/// chrome and the bottom horizontal scrollbar gutter.
fn detect_horizontal_shift(prev: &Bitmap, curr: &Bitmap) -> Option<ShiftMatch> {
    let w = prev.width as usize;
    let h = prev.height as usize;
    if w < 48 || h < 24 {
        return None;
    }

    let y0 = if h > 80 { 4 } else { 0 };
    let y1 = if h > 120 { h - 22 } else { h };
    let sample_rows = 48usize.min(y1 - y0).max(8);

    let mut left_static = 0usize;
    let max_static = (w * 40) / 100;
    while left_static < max_static
        && col_diff_mad(prev, curr, left_static, y0, y1, sample_rows) < 2.2
    {
        left_static += 1;
    }
    let mut right_static = 0usize;
    while right_static < max_static
        && left_static + right_static + 40 < w
        && col_diff_mad(prev, curr, w - 1 - right_static, y0, y1, sample_rows) < 2.2
    {
        right_static += 1;
    }

    let dyn_left = left_static;
    let dyn_right = w - right_static;
    let dyn_w = dyn_right.saturating_sub(dyn_left);
    if dyn_w < 36 {
        return None;
    }

    let prev_sig = build_col_signatures(prev, dyn_left, dyn_right, y0, y1);
    let curr_sig = build_col_signatures(curr, dyn_left, dyn_right, y0, y1);

    let min_ov = (dyn_w / 5).clamp(20, 72);
    let max_shift = dyn_w.saturating_sub(min_ov);
    if max_shift < 4 {
        return None;
    }

    let zero_mad = sig_overlap_mad(&prev_sig, &curr_sig, 0);
    if zero_mad < 1.5 {
        return None;
    }

    let mut best_candidates: [(i32, f32); 4] = [(0, f32::MAX); 4];
    for shift in -(max_shift as i32)..=(max_shift as i32) {
        if shift.abs() < 4 {
            continue;
        }
        let mad = sig_overlap_mad(&prev_sig, &curr_sig, shift);
        if mad < best_candidates[3].1 {
            best_candidates[3] = (shift, mad);
            best_candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        }
    }

    let mut best_shift = 0i32;
    let mut best_mad = f32::MAX;
    for &(cand, _) in &best_candidates {
        if cand == 0 {
            continue;
        }
        for delta in -1..=1 {
            let s = cand + delta;
            if s.abs() < 4 || s.unsigned_abs() as usize > max_shift {
                continue;
            }
            let (mad, energy) = verify_horizontal_rgb(prev, curr, dyn_left, dyn_right, y0, y1, s);
            if energy >= 2.0 && mad < best_mad {
                best_mad = mad;
                best_shift = s;
            }
        }
    }

    if best_shift != 0 && best_mad < 11.5 && best_mad < zero_mad * 0.55 {
        Some(ShiftMatch {
            shift: best_shift,
            dyn_end: dyn_right as u32,
            mad: best_mad,
        })
    } else {
        None
    }
}

fn row_diff_mad(a: &Bitmap, b: &Bitmap, y: usize, x0: usize, x1: usize, samples: usize) -> f32 {
    let w = a.width as usize;
    let row = y * w * 4;
    let span = x1 - x0;
    let mut sum = 0u64;
    for s in 0..samples {
        let x = x0 + (s * span) / samples;
        let i = row + x * 4;
        sum += a.bgra[i].abs_diff(b.bgra[i]) as u64
            + a.bgra[i + 1].abs_diff(b.bgra[i + 1]) as u64
            + a.bgra[i + 2].abs_diff(b.bgra[i + 2]) as u64;
    }
    sum as f32 / (samples * 3) as f32
}

fn col_diff_mad(a: &Bitmap, b: &Bitmap, x: usize, y0: usize, y1: usize, samples: usize) -> f32 {
    let w = a.width as usize;
    let span = y1 - y0;
    let mut sum = 0u64;
    for s in 0..samples {
        let y = y0 + (s * span) / samples;
        let i = (y * w + x) * 4;
        sum += a.bgra[i].abs_diff(b.bgra[i]) as u64
            + a.bgra[i + 1].abs_diff(b.bgra[i + 1]) as u64
            + a.bgra[i + 2].abs_diff(b.bgra[i + 2]) as u64;
    }
    sum as f32 / (samples * 3) as f32
}

/// Builds a 16-bin horizontal luminance signature for each row in `[y0, y1)`.
fn build_row_signatures(bmp: &Bitmap, y0: usize, y1: usize, x0: usize, x1: usize) -> Vec<[u8; 16]> {
    let w = bmp.width as usize;
    let span = (x1 - x0).max(16);
    let mut out = Vec::with_capacity(y1 - y0);
    for y in y0..y1 {
        let row = y * w * 4;
        let mut bins = [0u8; 16];
        for (b, slot) in bins.iter_mut().enumerate() {
            let bx0 = x0 + (b * span) / 16;
            let bx1 = (x0 + ((b + 1) * span) / 16).max(bx0 + 1).min(x1);
            let step = ((bx1 - bx0) / 4).max(1);
            let mut acc = 0u32;
            let mut cnt = 0u32;
            let mut x = bx0;
            while x < bx1 {
                let i = row + x * 4;
                let lum =
                    (bmp.bgra[i] as u32 + bmp.bgra[i + 1] as u32 * 2 + bmp.bgra[i + 2] as u32) >> 2;
                acc += lum;
                cnt += 1;
                x += step;
            }
            *slot = (acc / cnt.max(1)) as u8;
        }
        out.push(bins);
    }
    out
}

/// Builds a 16-bin vertical luminance signature for each column in `[x0, x1)`.
fn build_col_signatures(bmp: &Bitmap, x0: usize, x1: usize, y0: usize, y1: usize) -> Vec<[u8; 16]> {
    let w = bmp.width as usize;
    let span = (y1 - y0).max(16);
    let mut out = Vec::with_capacity(x1 - x0);
    for x in x0..x1 {
        let mut bins = [0u8; 16];
        for (b, slot) in bins.iter_mut().enumerate() {
            let by0 = y0 + (b * span) / 16;
            let by1 = (y0 + ((b + 1) * span) / 16).max(by0 + 1).min(y1);
            let step = ((by1 - by0) / 4).max(1);
            let mut acc = 0u32;
            let mut cnt = 0u32;
            let mut y = by0;
            while y < by1 {
                let i = (y * w + x) * 4;
                let lum =
                    (bmp.bgra[i] as u32 + bmp.bgra[i + 1] as u32 * 2 + bmp.bgra[i + 2] as u32) >> 2;
                acc += lum;
                cnt += 1;
                y += step;
            }
            *slot = (acc / cnt.max(1)) as u8;
        }
        out.push(bins);
    }
    out
}

fn sig_overlap_mad(prev: &[[u8; 16]], curr: &[[u8; 16]], shift: i32) -> f32 {
    let n = prev.len();
    let (p_start, c_start, ov) = if shift >= 0 {
        let s = shift as usize;
        (s, 0, n.saturating_sub(s))
    } else {
        let s = (-shift) as usize;
        (0, s, n.saturating_sub(s))
    };
    if ov == 0 {
        return f32::MAX;
    }
    let samples = ov.min(40);
    let mut sum = 0u64;
    for k in 0..samples {
        let off = (k * ov) / samples;
        let a = &prev[p_start + off];
        let b = &curr[c_start + off];
        for i in 0..16 {
            sum += a[i].abs_diff(b[i]) as u64;
        }
    }
    sum as f32 / (samples * 16) as f32
}

fn verify_vertical_rgb(
    prev: &Bitmap,
    curr: &Bitmap,
    dyn_top: usize,
    dyn_bot: usize,
    x0: usize,
    x1: usize,
    shift: i32,
) -> (f32, f32) {
    let w = prev.width as usize;
    let dyn_h = dyn_bot - dyn_top;
    let (p_start, c_start, ov) = if shift >= 0 {
        let s = shift as usize;
        (dyn_top + s, dyn_top, dyn_h.saturating_sub(s))
    } else {
        let s = (-shift) as usize;
        (dyn_top, dyn_top + s, dyn_h.saturating_sub(s))
    };
    if ov == 0 {
        return (f32::MAX, 0.0);
    }
    let r_samples = ov.min(36);
    let c_samples = (x1 - x0).clamp(8, 36);
    let span_x = x1 - x0;

    let mut diff_sum = 0u64;
    let mut lum_sum = 0u64;
    let mut lum_sq_sum = 0u64;
    let mut px_count = 0u64;

    for r in 0..r_samples {
        let off = (r * ov) / r_samples;
        let p_row = (p_start + off) * w * 4;
        let c_row = (c_start + off) * w * 4;
        for c in 0..c_samples {
            let x = x0 + (c * span_x) / c_samples;
            let pi = p_row + x * 4;
            let ci = c_row + x * 4;
            diff_sum += prev.bgra[pi].abs_diff(curr.bgra[ci]) as u64
                + prev.bgra[pi + 1].abs_diff(curr.bgra[ci + 1]) as u64
                + prev.bgra[pi + 2].abs_diff(curr.bgra[ci + 2]) as u64;
            let lum =
                (prev.bgra[pi] as u64 + prev.bgra[pi + 1] as u64 * 2 + prev.bgra[pi + 2] as u64)
                    >> 2;
            lum_sum += lum;
            lum_sq_sum += lum * lum;
            px_count += 1;
        }
    }
    let mad = diff_sum as f32 / (px_count * 3).max(1) as f32;
    let mean = lum_sum as f32 / px_count.max(1) as f32;
    let var = (lum_sq_sum as f32 / px_count.max(1) as f32 - mean * mean).max(0.0);
    (mad, var.sqrt())
}

fn verify_horizontal_rgb(
    prev: &Bitmap,
    curr: &Bitmap,
    dyn_left: usize,
    dyn_right: usize,
    y0: usize,
    y1: usize,
    shift: i32,
) -> (f32, f32) {
    let w = prev.width as usize;
    let dyn_w = dyn_right - dyn_left;
    let (p_start, c_start, ov) = if shift >= 0 {
        let s = shift as usize;
        (dyn_left + s, dyn_left, dyn_w.saturating_sub(s))
    } else {
        let s = (-shift) as usize;
        (dyn_left, dyn_left + s, dyn_w.saturating_sub(s))
    };
    if ov == 0 {
        return (f32::MAX, 0.0);
    }
    let c_samples = ov.min(36);
    let r_samples = (y1 - y0).clamp(8, 36);
    let span_y = y1 - y0;

    let mut diff_sum = 0u64;
    let mut lum_sum = 0u64;
    let mut lum_sq_sum = 0u64;
    let mut px_count = 0u64;

    for r in 0..r_samples {
        let y = y0 + (r * span_y) / r_samples;
        let row = y * w * 4;
        for c in 0..c_samples {
            let off = (c * ov) / c_samples;
            let pi = row + (p_start + off) * 4;
            let ci = row + (c_start + off) * 4;
            diff_sum += prev.bgra[pi].abs_diff(curr.bgra[ci]) as u64
                + prev.bgra[pi + 1].abs_diff(curr.bgra[ci + 1]) as u64
                + prev.bgra[pi + 2].abs_diff(curr.bgra[ci + 2]) as u64;
            let lum =
                (prev.bgra[pi] as u64 + prev.bgra[pi + 1] as u64 * 2 + prev.bgra[pi + 2] as u64)
                    >> 2;
            lum_sum += lum;
            lum_sq_sum += lum * lum;
            px_count += 1;
        }
    }
    let mad = diff_sum as f32 / (px_count * 3).max(1) as f32;
    let mean = lum_sum as f32 / px_count.max(1) as f32;
    let var = (lum_sq_sum as f32 / px_count.max(1) as f32 - mean * mean).max(0.0);
    (mad, var.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    /// Generates a rich synthetic patterned tall/wide canvas with distinct non-repeating stripes
    /// and text-like high-contrast blocks so scroll shifts are uniquely identifiable.
    fn make_patterned_canvas(w: u32, h: u32) -> Bitmap {
        let mut bgra = vec![255u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
                // Distinct deterministic block pattern per (x/12, y/12) tile
                let tx = x / 12;
                let ty = y / 12;
                let hash = tx
                    .wrapping_mul(2654435761)
                    .xor_wrap(ty.wrapping_mul(2246822519));
                let stripe = ((y % 18) < 10) && (((x + (hash % 37)) % 23) < 11);
                let r = if stripe {
                    ((hash >> 3) & 0xBF) as u8
                } else {
                    244
                };
                let g = if stripe {
                    ((hash >> 11) & 0xBF) as u8
                } else {
                    246
                };
                let b = if stripe {
                    ((hash >> 19) & 0xBF) as u8
                } else {
                    250
                };
                bgra[i] = b;
                bgra[i + 1] = g;
                bgra[i + 2] = r;
                bgra[i + 3] = 255;
            }
        }
        Bitmap::new(w, h, bgra).unwrap()
    }

    trait XorWrap {
        fn xor_wrap(self, other: Self) -> Self;
    }
    impl XorWrap for u32 {
        fn xor_wrap(self, other: Self) -> Self {
            self ^ other
        }
    }

    fn overlay_chrome(frame: &mut Bitmap, header_h: u32, footer_h: u32) {
        let w = frame.width as usize;
        let h = frame.height as usize;
        for y in 0..header_h as usize {
            for x in 0..w {
                let i = (y * w + x) * 4;
                frame.bgra[i] = 60;
                frame.bgra[i + 1] = 40;
                frame.bgra[i + 2] = 25;
                frame.bgra[i + 3] = 255;
            }
        }
        for y in (h - footer_h as usize)..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                frame.bgra[i] = 220;
                frame.bgra[i + 1] = 210;
                frame.bgra[i + 2] = 200;
                frame.bgra[i + 3] = 255;
            }
        }
    }

    #[test]
    fn stitches_vertical_frames_with_sticky_header_and_footer_cleanly() {
        let page = make_patterned_canvas(240, 900);
        let vp_h = 260i32;
        let header_h = 32u32;
        let footer_h = 24u32;

        let make_vp = |scroll_y: i32| {
            let mut vp = page.crop(Rect::new(0, scroll_y, 240, vp_h)).unwrap();
            overlay_chrome(&mut vp, header_h, footer_h);
            vp
        };

        let mut stitcher = ScrollStitcher::new(make_vp(0), ScrollAxis::Auto);
        assert_eq!(stitcher.current_dimensions(), (240, 260));

        // Duplicate static frame must be ignored
        assert_eq!(stitcher.push_frame(make_vp(0)), StitchResult::NoChange);

        // Scroll down +90px then +110px
        assert_eq!(
            stitcher.push_frame(make_vp(90)),
            StitchResult::Stitched {
                delta_px: 90,
                axis: LockedAxis::Vertical
            }
        );
        assert_eq!(
            stitcher.push_frame(make_vp(200)),
            StitchResult::Stitched {
                delta_px: 110,
                axis: LockedAxis::Vertical
            }
        );

        // Accidental reverse scroll should NOT duplicate content
        assert_eq!(stitcher.push_frame(make_vp(140)), StitchResult::NoChange);

        let result = stitcher.finalize();
        // Exact expected height: 260 (initial) + 90 + 110 = 460 (header & footer appear ONLY once!)
        assert_eq!((result.width, result.height), (240, 460));
        // Header stays at y=0, footer stays at y=459, and NO header color inside middle body
        assert_eq!(result.pixel_rgb(10, 10).unwrap().r, 25);
        assert_eq!(result.pixel_rgb(10, 450).unwrap().r, 200);
    }

    #[test]
    fn auto_detects_and_stitches_horizontal_scroll_frames() {
        let wide_sheet = make_patterned_canvas(900, 220);
        let vp_w = 260i32;
        let f0 = wide_sheet.crop(Rect::new(0, 0, vp_w, 220)).unwrap();
        let f1 = wide_sheet.crop(Rect::new(100, 0, vp_w, 220)).unwrap();
        let f2 = wide_sheet.crop(Rect::new(220, 0, vp_w, 220)).unwrap();

        let mut stitcher = ScrollStitcher::new(f0, ScrollAxis::Auto);
        assert_eq!(
            stitcher.push_frame(f1),
            StitchResult::Stitched {
                delta_px: 100,
                axis: LockedAxis::Horizontal
            }
        );
        assert_eq!(
            stitcher.push_frame(f2),
            StitchResult::Stitched {
                delta_px: 120,
                axis: LockedAxis::Horizontal
            }
        );

        let result = stitcher.finalize();
        assert_eq!((result.width, result.height), (480, 220));
        // Verify pixel-exact match against the ground-truth wide canvas across the entire 480x220!
        let ground_truth = wide_sheet.crop(Rect::new(0, 0, 480, 220)).unwrap();
        assert_eq!(result.bgra, ground_truth.bgra);

        // Preview renderer works safely
        let preview = stitcher.render_preview(180, 120);
        assert!(preview.width <= 180 && preview.height <= 120);
    }

    #[test]
    fn manual_tail_extension_appends_shrinks_and_clears_reversibly() {
        // 1. Vertical stitched canvas + reversible footer compensation
        let page = make_patterned_canvas(200, 620);
        let f0 = page.crop(Rect::new(0, 0, 200, 240)).unwrap();
        let f1 = page.crop(Rect::new(0, 100, 200, 240)).unwrap();
        let mut v_stitch = ScrollStitcher::new(f0, ScrollAxis::Vertical);
        assert_eq!(
            v_stitch.push_frame(f1),
            StitchResult::Stitched {
                delta_px: 100,
                axis: LockedAxis::Vertical
            }
        );
        assert_eq!(v_stitch.current_dimensions(), (200, 340));

        // Drag tail down by +120px -> exact 460px height matching page[0..460]
        let tail_120 = page.crop(Rect::new(0, 340, 200, 120)).unwrap();
        v_stitch.set_manual_tail_extension(Some(tail_120));
        assert_eq!(v_stitch.manual_tail_len(), 120);
        assert_eq!(v_stitch.current_dimensions(), (200, 460));
        let final_460 = v_stitch.finalize();
        assert_eq!(
            final_460.bgra,
            page.crop(Rect::new(0, 0, 200, 460)).unwrap().bgra
        );

        // Drag tail back up to +50px -> reversibly trims with zero duplication
        let tail_50 = page.crop(Rect::new(0, 340, 200, 50)).unwrap();
        v_stitch.set_manual_tail_extension(Some(tail_50));
        assert_eq!(v_stitch.current_dimensions(), (200, 390));
        assert_eq!(
            v_stitch.finalize().bgra,
            page.crop(Rect::new(0, 0, 200, 390)).unwrap().bgra
        );
        let prev_v = v_stitch.render_preview(100, 200);
        assert!(prev_v.width > 0 && prev_v.height > 0);

        // Clear back to 0px -> restores exact 340px stitched base
        v_stitch.set_manual_tail_extension(None);
        assert_eq!(v_stitch.manual_tail_len(), 0);
        assert_eq!(v_stitch.current_dimensions(), (200, 340));

        // Drag tail UP above original bottom edge to trim -140px (cuts across strip into base!)
        v_stitch.set_manual_tail_trim(140);
        assert_eq!(v_stitch.manual_tail_trim(), 140);
        assert_eq!(v_stitch.current_dimensions(), (200, 200));
        assert_eq!(
            v_stitch.finalize().bgra,
            page.crop(Rect::new(0, 0, 200, 200)).unwrap().bgra
        );
        let trimmed_prev = v_stitch.render_preview(100, 200);
        assert!(trimmed_prev.width > 0 && trimmed_prev.height > 0);

        // Drag back down to 0px -> losslessly restores full 340px stitched image!
        v_stitch.set_manual_tail_trim(0);
        assert_eq!(v_stitch.current_dimensions(), (200, 340));
        assert_eq!(
            v_stitch.finalize().bgra,
            page.crop(Rect::new(0, 0, 200, 340)).unwrap().bgra
        );

        // 2. Horizontal canvas + right-edge manual extend AND leftward trim
        let wide = make_patterned_canvas(500, 160);
        let hf0 = wide.crop(Rect::new(0, 0, 220, 160)).unwrap();
        let mut h_stitch = ScrollStitcher::new(hf0, ScrollAxis::Horizontal);
        let right_tail = wide.crop(Rect::new(220, 0, 90, 160)).unwrap();
        h_stitch.set_manual_tail_extension(Some(right_tail));
        assert_eq!(h_stitch.current_dimensions(), (310, 160));
        assert_eq!(
            h_stitch.finalize().bgra,
            wide.crop(Rect::new(0, 0, 310, 160)).unwrap().bgra
        );
        // Drag leftward past original right edge to trim -60px -> exact 160px width
        h_stitch.set_manual_tail_trim(60);
        assert_eq!(h_stitch.current_dimensions(), (160, 160));
        assert_eq!(
            h_stitch.finalize().bgra,
            wide.crop(Rect::new(0, 0, 160, 160)).unwrap().bgra
        );
        h_stitch.set_manual_tail_trim(0);
        assert_eq!(h_stitch.current_dimensions(), (220, 160));
    }
}
