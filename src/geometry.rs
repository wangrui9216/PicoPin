//! Platform-independent geometry, color formatting, and 32-bit BGRA bitmap utilities.

use std::io::Cursor;

/// Screen-space rectangle using top-left origin and non-negative width/height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Interactive resize handle on a selection rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    Move,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_points(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        let left = x1.min(x2);
        let top = y1.min(y2);
        let right = x1.max(x2);
        let bottom = y1.max(y2);
        Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub const fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    /// Returns the union bounding rectangle covering both `self` and `other` (ignoring empty rects).
    pub fn union(self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Rect::from_points(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    /// Returns the intersection of `self` and `other`, or an empty `Rect` if disjoint.
    pub fn intersect(self, other: Rect) -> Rect {
        if self.is_empty() || other.is_empty() {
            return Rect::default();
        }
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            Rect::default()
        } else {
            Rect::new(left, top, right - left, bottom - top)
        }
    }

    /// Expands all 4 sides by `pad` pixels, clamped to `bounds`.
    pub fn inflate_clamped(self, pad: i32, bounds: Rect) -> Rect {
        if self.is_empty() {
            return self;
        }
        Rect::from_points(
            self.x - pad,
            self.y - pad,
            self.right() + pad,
            self.bottom() + pad,
        )
        .clamp_to(bounds)
    }

    pub fn clamp_to(self, bounds: Rect) -> Rect {
        let left = self.x.clamp(bounds.x, bounds.right());
        let top = self.y.clamp(bounds.y, bounds.bottom());
        let right = self.right().clamp(bounds.x, bounds.right());
        let bottom = self.bottom().clamp(bounds.y, bounds.bottom());
        Rect::from_points(left, top, right, bottom)
    }

    pub fn translate_clamped(self, dx: i32, dy: i32, bounds: Rect) -> Rect {
        let max_x = (bounds.right() - self.width).max(bounds.x);
        let max_y = (bounds.bottom() - self.height).max(bounds.y);
        Rect {
            x: (self.x + dx).clamp(bounds.x, max_x),
            y: (self.y + dy).clamp(bounds.y, max_y),
            width: self.width,
            height: self.height,
        }
    }

    /// Hit-tests the 8 border handles and interior move area of this rectangle.
    pub fn hit_test(self, px: i32, py: i32, grip: i32) -> Option<ResizeHandle> {
        if self.is_empty() {
            return None;
        }
        let near_l = (px - self.x).abs() <= grip;
        let near_r = (px - self.right()).abs() <= grip;
        let near_t = (py - self.y).abs() <= grip;
        let near_b = (py - self.bottom()).abs() <= grip;
        let in_x = px >= self.x - grip && px <= self.right() + grip;
        let in_y = py >= self.y - grip && py <= self.bottom() + grip;

        if near_l && near_t {
            Some(ResizeHandle::TopLeft)
        } else if near_r && near_t {
            Some(ResizeHandle::TopRight)
        } else if near_r && near_b {
            Some(ResizeHandle::BottomRight)
        } else if near_l && near_b {
            Some(ResizeHandle::BottomLeft)
        } else if near_t && in_x {
            Some(ResizeHandle::Top)
        } else if near_b && in_x {
            Some(ResizeHandle::Bottom)
        } else if near_l && in_y {
            Some(ResizeHandle::Left)
        } else if near_r && in_y {
            Some(ResizeHandle::Right)
        } else if self.contains(px, py) {
            Some(ResizeHandle::Move)
        } else {
            None
        }
    }

    /// Applies a drag delta to an initial rectangle based on the active handle.
    pub fn apply_drag(self, handle: ResizeHandle, dx: i32, dy: i32, bounds: Rect) -> Rect {
        match handle {
            ResizeHandle::Move => self.translate_clamped(dx, dy, bounds),
            ResizeHandle::TopLeft => {
                Rect::from_points(self.x + dx, self.y + dy, self.right(), self.bottom())
                    .clamp_to(bounds)
            }
            ResizeHandle::Top => {
                Rect::from_points(self.x, self.y + dy, self.right(), self.bottom()).clamp_to(bounds)
            }
            ResizeHandle::TopRight => {
                Rect::from_points(self.x, self.y + dy, self.right() + dx, self.bottom())
                    .clamp_to(bounds)
            }
            ResizeHandle::Right => {
                Rect::from_points(self.x, self.y, self.right() + dx, self.bottom()).clamp_to(bounds)
            }
            ResizeHandle::BottomRight => {
                Rect::from_points(self.x, self.y, self.right() + dx, self.bottom() + dy)
                    .clamp_to(bounds)
            }
            ResizeHandle::Bottom => {
                Rect::from_points(self.x, self.y, self.right(), self.bottom() + dy).clamp_to(bounds)
            }
            ResizeHandle::BottomLeft => {
                Rect::from_points(self.x + dx, self.y, self.right(), self.bottom() + dy)
                    .clamp_to(bounds)
            }
            ResizeHandle::Left => {
                Rect::from_points(self.x + dx, self.y, self.right(), self.bottom()).clamp_to(bounds)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFormat {
    Hex,
    Rgb,
}

impl ColorFormat {
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("rgb") {
            Self::Rgb
        } else {
            Self::Hex
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Hex => Self::Rgb,
            Self::Rgb => Self::Hex,
        }
    }
}

impl ColorRgb {
    pub fn format(self, fmt: ColorFormat) -> String {
        match fmt {
            ColorFormat::Hex => format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b),
            ColorFormat::Rgb => format!("rgb({}, {}, {})", self.r, self.g, self.b),
        }
    }
}

/// Top-down 32-bit BGRA bitmap matching Windows DIB native layout (4 bytes/pixel: B, G, R, A).
#[derive(Clone)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32, bgra: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if bgra.len() != expected || width == 0 || height == 0 {
            return None;
        }
        Some(Self {
            width,
            height,
            bgra,
        })
    }

    pub fn byte_len(&self) -> usize {
        self.bgra.len()
    }

    pub fn has_transparency(&self) -> bool {
        self.bgra.as_chunks::<4>().0.iter().any(|px| px[3] < 255)
    }

    /// Applies smooth anti-aliased rounded corners of `radius` pixels (alpha-masked) to the 4
    /// corners of this bitmap. No-op when `radius < 1.0` (e.g. Windows 10 right-angled mode).
    pub fn apply_rounded_corners(&mut self, radius: f32) {
        if radius < 1.0 || self.width < 12 || self.height < 12 {
            return;
        }
        let w = self.width as i32;
        let h = self.height as i32;
        let rad = radius.min(w.min(h) as f32 * 0.25);
        let span = (rad.ceil() as i32 + 2).min(w / 2).min(h / 2);

        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let hx = cx;
        let hy = cy;

        let corner_ranges = [
            (0..span, 0..span),
            ((w - span)..w, 0..span),
            (0..span, (h - span)..h),
            ((w - span)..w, (h - span)..h),
        ];

        for (xs, ys) in corner_ranges {
            for y in ys {
                let dy = (y as f32 + 0.5 - cy).abs();
                for x in xs.clone() {
                    let dx = (x as f32 + 0.5 - cx).abs();
                    let qx = dx - (hx - rad);
                    let qy = dy - (hy - rad);
                    let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    if cov < 0.999 {
                        let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
                        self.bgra[idx + 3] = ((self.bgra[idx + 3] as f32) * cov).round() as u8;
                    }
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn pixel_rgb(&self, x: i32, y: i32) -> Option<ColorRgb> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        Some(ColorRgb {
            b: self.bgra[idx],
            g: self.bgra[idx + 1],
            r: self.bgra[idx + 2],
        })
    }

    /// Crops a sub-rectangle into a new tight `Bitmap` so the source full-screen buffer can be dropped.
    pub fn crop(&self, rect: Rect) -> Option<Self> {
        let bounds = Rect::new(0, 0, self.width as i32, self.height as i32);
        let clipped = rect.clamp_to(bounds);
        if clipped.is_empty() {
            return None;
        }
        let w = clipped.width as usize;
        let h = clipped.height as usize;
        let src_stride = (self.width as usize) * 4;
        let dst_stride = w * 4;
        let mut out = vec![0u8; dst_stride * h];
        for row in 0..h {
            let src_y = (clipped.y as usize) + row;
            let src_start = src_y * src_stride + (clipped.x as usize) * 4;
            let dst_start = row * dst_stride;
            out[dst_start..dst_start + dst_stride]
                .copy_from_slice(&self.bgra[src_start..src_start + dst_stride]);
        }
        Some(Self {
            width: clipped.width as u32,
            height: clipped.height as u32,
            bgra: out,
        })
    }

    /// Proportionally downsamples the bitmap using bilinear filtering if its longest side exceeds
    /// `max_side` (when `max_side > 0`). Preserves sharp text readability while shrinking 4K AI uploads.
    pub fn downsample_max_side(&self, max_side: u32) -> std::borrow::Cow<'_, Bitmap> {
        let longest = self.width.max(self.height);
        if max_side == 0 || longest <= max_side {
            return std::borrow::Cow::Borrowed(self);
        }
        let ratio = max_side as f64 / longest as f64;
        let nw = ((self.width as f64 * ratio).round() as u32).max(1);
        let nh = ((self.height as f64 * ratio).round() as u32).max(1);
        let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
        let sw = self.width as usize;
        let sh = self.height as usize;

        for dy in 0..nh as usize {
            let sy_f =
                ((dy as f64 + 0.5) * (sh as f64 / nh as f64) - 0.5).clamp(0.0, (sh - 1) as f64);
            let y0 = sy_f.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let fy = (sy_f - y0 as f64) as f32;

            for dx in 0..nw as usize {
                let sx_f =
                    ((dx as f64 + 0.5) * (sw as f64 / nw as f64) - 0.5).clamp(0.0, (sw - 1) as f64);
                let x0 = sx_f.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let fx = (sx_f - x0 as f64) as f32;

                let p00 = (y0 * sw + x0) * 4;
                let p10 = (y0 * sw + x1) * 4;
                let p01 = (y1 * sw + x0) * 4;
                let p11 = (y1 * sw + x1) * 4;
                let dst = (dy * nw as usize + dx) * 4;

                for c in 0..3 {
                    let top =
                        self.bgra[p00 + c] as f32 * (1.0 - fx) + self.bgra[p10 + c] as f32 * fx;
                    let bot =
                        self.bgra[p01 + c] as f32 * (1.0 - fx) + self.bgra[p11 + c] as f32 * fx;
                    out[dst + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                }
                out[dst + 3] = 255;
            }
        }

        std::borrow::Cow::Owned(Bitmap {
            width: nw,
            height: nh,
            bgra: out,
        })
    }

    /// Encodes the bitmap into a PNG byte buffer (compact 24-bit RGB when fully opaque on Win10,
    /// or 32-bit RGBA when Win11 rounded corners introduce transparent corner pixels).
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let has_alpha = self.has_transparency();
        let mut buf = Vec::new();
        if has_alpha {
            let mut rgba = Vec::with_capacity((self.width as usize) * (self.height as usize) * 4);
            for px in self.bgra.as_chunks::<4>().0 {
                rgba.push(px[2]); // R
                rgba.push(px[1]); // G
                rgba.push(px[0]); // B
                rgba.push(px[3]); // A
            }
            let mut encoder = png::Encoder::new(Cursor::new(&mut buf), self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder
                .write_header()
                .map_err(|e| format!("PNG header error: {e}"))?;
            writer
                .write_image_data(&rgba)
                .map_err(|e| format!("PNG encode error: {e}"))?;
        } else {
            let mut rgb = Vec::with_capacity((self.width as usize) * (self.height as usize) * 3);
            for px in self.bgra.as_chunks::<4>().0 {
                rgb.push(px[2]); // R
                rgb.push(px[1]); // G
                rgb.push(px[0]); // B
            }
            let mut encoder = png::Encoder::new(Cursor::new(&mut buf), self.width, self.height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder
                .write_header()
                .map_err(|e| format!("PNG header error: {e}"))?;
            writer
                .write_image_data(&rgb)
                .map_err(|e| format!("PNG encode error: {e}"))?;
        }
        Ok(buf)
    }

    /// Decodes a PNG byte slice (RGB, RGBA, Grayscale, or Grayscale+Alpha) into a top-down 32-bit BGRA `Bitmap`.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder
            .read_info()
            .map_err(|e| format!("PNG decode header error: {e}"))?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| format!("PNG decode frame error: {e}"))?;
        let src = &buf[..info.buffer_size()];
        let w = info.width;
        let h = info.height;
        let pixel_count = (w as usize) * (h as usize);
        let mut bgra = vec![0u8; pixel_count * 4];

        match info.color_type {
            png::ColorType::Rgb => {
                for (i, px) in src.as_chunks::<3>().0.iter().take(pixel_count).enumerate() {
                    bgra[i * 4] = px[2];
                    bgra[i * 4 + 1] = px[1];
                    bgra[i * 4 + 2] = px[0];
                    bgra[i * 4 + 3] = 255;
                }
            }
            png::ColorType::Rgba => {
                for (i, px) in src.as_chunks::<4>().0.iter().take(pixel_count).enumerate() {
                    bgra[i * 4] = px[2];
                    bgra[i * 4 + 1] = px[1];
                    bgra[i * 4 + 2] = px[0];
                    bgra[i * 4 + 3] = px[3];
                }
            }
            png::ColorType::Grayscale => {
                for (i, &g) in src.iter().take(pixel_count).enumerate() {
                    bgra[i * 4] = g;
                    bgra[i * 4 + 1] = g;
                    bgra[i * 4 + 2] = g;
                    bgra[i * 4 + 3] = 255;
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for (i, px) in src.as_chunks::<2>().0.iter().take(pixel_count).enumerate() {
                    bgra[i * 4] = px[0];
                    bgra[i * 4 + 1] = px[0];
                    bgra[i * 4 + 2] = px[0];
                    bgra[i * 4 + 3] = 255;
                }
            }
            other => return Err(format!("Unsupported PNG color type: {other:?}")),
        }

        Self::new(w, h, bgra).ok_or_else(|| "Invalid decoded PNG dimensions".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_normalization_clamp_and_drag() {
        let r = Rect::from_points(120, 80, 20, 30);
        assert_eq!(r, Rect::new(20, 30, 100, 50));
        assert!(r.contains(20, 30));
        assert!(!r.contains(120, 80));

        let bounds = Rect::new(0, 0, 200, 100);
        let moved = r.translate_clamped(500, -100, bounds);
        assert_eq!(moved, Rect::new(100, 0, 100, 50));

        assert_eq!(r.hit_test(20, 30, 6), Some(ResizeHandle::TopLeft));
        assert_eq!(r.hit_test(120, 80, 6), Some(ResizeHandle::BottomRight));
        assert_eq!(r.hit_test(70, 55, 6), Some(ResizeHandle::Move));
        assert_eq!(r.hit_test(0, 0, 6), None);

        let resized = r.apply_drag(ResizeHandle::BottomRight, 30, 10, bounds);
        assert_eq!(resized, Rect::new(20, 30, 130, 60));
    }

    #[test]
    fn color_formatting_and_toggle() {
        let c = ColorRgb {
            r: 56,
            g: 189,
            b: 248,
        };
        assert_eq!(c.format(ColorFormat::Hex), "#38BDF8");
        assert_eq!(c.format(ColorFormat::Rgb), "rgb(56, 189, 248)");
        assert_eq!(ColorFormat::parse("rgb"), ColorFormat::Rgb);
        assert_eq!(ColorFormat::Hex.toggle(), ColorFormat::Rgb);
    }

    #[test]
    fn bitmap_pixel_crop_and_png_encode() {
        // 4x4 top-down BGRA where pixel (2, 1) is R=10, G=20, B=30
        let mut bgra = vec![0u8; 4 * 4 * 4];
        let idx = (4 + 2) * 4;
        bgra[idx] = 30;
        bgra[idx + 1] = 20;
        bgra[idx + 2] = 10;
        bgra[idx + 3] = 255;

        let bmp = Bitmap::new(4, 4, bgra).expect("valid bitmap");
        assert_eq!(
            bmp.pixel_rgb(2, 1),
            Some(ColorRgb {
                r: 10,
                g: 20,
                b: 30
            })
        );
        assert_eq!(bmp.pixel_rgb(-1, 0), None);

        let cropped = bmp.crop(Rect::new(2, 1, 2, 2)).expect("valid crop");
        assert_eq!(cropped.width, 2);
        assert_eq!(cropped.height, 2);
        assert_eq!(
            cropped.pixel_rgb(0, 0),
            Some(ColorRgb {
                r: 10,
                g: 20,
                b: 30
            })
        );

        let png_bytes = cropped.encode_png().expect("png encode ok");
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn rect_union_intersect_and_bitmap_downsample_max_side() {
        let a = Rect::new(10, 20, 100, 80);
        let b = Rect::new(50, 40, 120, 90);
        assert_eq!(a.union(b), Rect::new(10, 20, 160, 110));
        assert_eq!(a.intersect(b), Rect::new(50, 40, 60, 60));
        assert!(a.intersect(Rect::new(300, 300, 10, 10)).is_empty());

        let big = Bitmap::new(3840, 2160, vec![180u8; 3840 * 2160 * 4]).unwrap();
        let down = big.downsample_max_side(1920);
        assert_eq!(down.width, 1920);
        assert_eq!(down.height, 1080);
        assert_eq!(
            down.pixel_rgb(500, 500),
            Some(ColorRgb {
                r: 180,
                g: 180,
                b: 180
            })
        );

        // No-op borrow when already within max_side
        let small = Bitmap::new(800, 600, vec![100u8; 800 * 600 * 4]).unwrap();
        assert!(matches!(
            small.downsample_max_side(1920),
            std::borrow::Cow::Borrowed(_)
        ));

        // Win11 rounded corners introduce transparent corner pixels and roundtrip cleanly via RGBA PNG
        let mut rounded = Bitmap::new(64, 48, vec![255u8; 64 * 48 * 4]).unwrap();
        assert!(!rounded.has_transparency());
        rounded.apply_rounded_corners(8.0);
        assert!(rounded.has_transparency());
        assert_eq!(rounded.bgra[3], 0); // outer (0, 0) spandrel pixel is transparent
        assert_eq!(rounded.bgra[(24 * 64 + 32) * 4 + 3], 255); // center pixel remains opaque

        let rgba_png = rounded.encode_png().expect("rgba png encode");
        let decoded = Bitmap::decode_png(&rgba_png).expect("rgba png decode");
        assert!(decoded.has_transparency());
        assert_eq!(decoded.bgra[3], 0);
        assert_eq!(decoded.bgra[(24 * 64 + 32) * 4 + 3], 255);
    }
}
