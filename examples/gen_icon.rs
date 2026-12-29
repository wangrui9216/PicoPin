//! Pure-Rust 8×8 supersampled analytical SDF icon generator for PicoPin Logo V2
//! ("Swiss Geometric Monogram P").
//!
//! Generates:
//! - `assets/picopin.ico`: multi-resolution 32-bit RGBA icon containing
//!   `16×16`, `20×20`, `24×24`, `32×32`, `48×48`, `64×64` (uncompressed 32-bit DIB + AND mask)
//!   and `256×256` (lossless PNG-compressed Vista/Win11 frame).
//! - `assets/logo.png`: razor-sharp `512×512` transparent RGBA PNG for GitHub README & docs.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

#[derive(Clone, Copy)]
struct RgbaF {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl RgbaF {
    const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_color(c0: RgbaF, c1: RgbaF, t: f32) -> RgbaF {
    let t = t.clamp(0.0, 1.0);
    RgbaF {
        r: lerp(c0.r, c1.r, t),
        g: lerp(c0.g, c1.g, t),
        b: lerp(c0.b, c1.b, t),
        a: lerp(c0.a, c1.a, t),
    }
}

#[inline]
fn gradient_3(c0: RgbaF, c_mid: RgbaF, mid_pos: f32, c1: RgbaF, t: f32) -> RgbaF {
    let t = t.clamp(0.0, 1.0);
    if t <= mid_pos {
        lerp_color(c0, c_mid, t / mid_pos.max(1e-4))
    } else {
        lerp_color(c_mid, c1, (t - mid_pos) / (1.0 - mid_pos).max(1e-4))
    }
}

#[inline]
fn linear_t(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = (dx * dx + dy * dy).max(1e-6);
    (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0)
}

/// Premultiplied source-over blend onto `(dr, dg, db, da)`.
#[inline]
fn blend_over(dst: &mut (f32, f32, f32, f32), src: RgbaF, coverage: f32) {
    let sa = (src.a * coverage).clamp(0.0, 1.0);
    if sa <= 1e-5 {
        return;
    }
    let inv = 1.0 - sa;
    dst.0 = src.r * sa + dst.0 * inv;
    dst.1 = src.g * sa + dst.1 * inv;
    dst.2 = src.b * sa + dst.2 * inv;
    dst.3 = sa + dst.3 * inv;
}

#[inline]
fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let dx = (px - cx).abs() - (hx - r);
    let dy = (py - cy).abs() - (hy - r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

#[inline]
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let t = (((px - ax) * vx + (py - ay) * vy) / (vx * vx + vy * vy).max(1e-6)).clamp(0.0, 1.0);
    (px - (ax + vx * t)).hypot(py - (ay + vy * t))
}

/// Exact SDF to a convex or simple polygon (negative inside, positive outside).
fn sd_polygon(px: f32, py: f32, verts: &[(f32, f32)]) -> f32 {
    let n = verts.len();
    let mut min_d2 = f32::MAX;
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = verts[i];
        let (xj, yj) = verts[j];
        let ex = xj - xi;
        let ey = yj - yi;
        let wx = px - xi;
        let wy = py - yi;
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey).max(1e-6)).clamp(0.0, 1.0);
        let dx = wx - ex * t;
        let dy = wy - ey * t;
        let d2 = dx * dx + dy * dy;
        if d2 < min_d2 {
            min_d2 = d2;
        }
        if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    let d = min_d2.sqrt();
    if inside { -d } else { d }
}

/// Exact SDF to the Swiss interlocking "P" right lobe (in `0..256` coordinates):
/// flat vertical left cut at `x_left`, top & bottom arms extending to `arc_cx`,
/// closed by a crisp 180° semicircular annulus centered at `(arc_cx, arc_cy)`.
fn sd_swiss_lobe(
    px: f32,
    py: f32,
    x_left: f32,
    arc_cx: f32,
    arc_cy: f32,
    arc_r: f32,
    half_t: f32,
) -> f32 {
    let y_top = arc_cy - arc_r;
    let y_bot = arc_cy + arc_r;

    let arm_cx = (x_left + arc_cx) * 0.5;
    let arm_hx = (arc_cx - x_left) * 0.5;
    let d_top = sd_rounded_box(px, py, arm_cx, y_top, arm_hx, half_t, 0.0);
    let d_bot = sd_rounded_box(px, py, arm_cx, y_bot, arm_hx, half_t, 0.0);

    let d_arc = if px >= arc_cx {
        let r = (px - arc_cx).hypot(py - arc_cy);
        (r - arc_r).abs() - half_t
    } else {
        let d_cap_top = sd_segment(px, py, arc_cx, y_top - half_t, arc_cx, y_top + half_t);
        let d_cap_bot = sd_segment(px, py, arc_cx, y_bot - half_t, arc_cx, y_bot + half_t);
        d_cap_top.min(d_cap_bot)
    };

    d_top.min(d_bot).min(d_arc)
}

/// Evaluates a single sub-pixel sample at `(px, py)` in `0..256` Swiss design space.
/// Optically tuned for `16×16` / `20×20` / `24×24` Windows tray clarity as well as `512×512` display.
fn sample_swiss_monogram(px: f32, py: f32, size: u32) -> (f32, f32, f32, f32) {
    let small_tray = size <= 20;
    let medium_tray = size == 24;
    let mut out = (0.0f32, 0.0f32, 0.0f32, 0.0f32);

    // 1. Squircle housing geometry (slightly fuller fill on tiny tray icons)
    let (sq_margin, sq_radius) = if small_tray {
        (8.0, 56.0)
    } else if medium_tray {
        (11.0, 56.0)
    } else {
        (14.0, 55.0)
    };
    let sq_half = 128.0 - sq_margin;

    // Subtle grounded shadow only on desktop/large icon sizes (`>= 32px`)
    if size >= 32 {
        let d_sh = sd_rounded_box(px, py - 3.0, 128.0, 128.0, sq_half, sq_half, sq_radius);
        if d_sh < 9.0 {
            let t = (1.0 - (d_sh.max(0.0) / 9.0)).clamp(0.0, 1.0);
            blend_over(&mut out, RgbaF::rgba(0, 0, 0, 0.24), t * t);
        }
    }

    // 2. Matte Obsidian-Navy Squircle (`#18202E -> #111621 -> #0C1018`)
    let d_bg = sd_rounded_box(px, py, 128.0, 128.0, sq_half, sq_half, sq_radius);
    if d_bg <= 0.0 {
        let t_bg = linear_t(px, py, 24.0, 14.0, 232.0, 242.0);
        let bg_col = gradient_3(
            RgbaF::rgb(26, 34, 48),
            RgbaF::rgb(17, 22, 33),
            0.52,
            RgbaF::rgb(11, 15, 23),
            t_bg,
        );
        blend_over(&mut out, bg_col, 1.0);

        // Restrained architectural hairline inner rim (brightest along top bevel)
        let rim_thick = if small_tray {
            7.5
        } else if medium_tray {
            5.0
        } else {
            2.6
        };
        let rim_d = (d_bg + rim_thick * 0.6).abs() - rim_thick * 0.5;
        if rim_d <= 0.0 {
            let top_factor = linear_t(px, py, 128.0, 14.0, 128.0, 242.0);
            let rim_alpha = if small_tray {
                lerp(0.42, 0.22, top_factor)
            } else {
                lerp(0.32, 0.12, top_factor)
            };
            blend_over(&mut out, RgbaF::rgba(148, 163, 184, rim_alpha), 1.0);
        }

        // 3. Swiss Monogram "P" geometry (optically adjusted for tray vs display sizes)
        let (stem_x0, stem_x1, gap_w, top_y, cut_y, tip_y, arc_cx, arc_r, half_t, dot_half) =
            if small_tray {
                (70.0, 105.0, 9.0, 44.0, 173.0, 208.0, 134.0, 40.5, 18.0, 8.0)
            } else if medium_tray {
                (73.0, 106.0, 8.0, 47.0, 173.0, 206.0, 133.0, 39.0, 16.5, 7.5)
            } else {
                (76.0, 108.0, 7.0, 50.0, 174.0, 206.0, 132.0, 37.5, 15.5, 7.0)
            };

        let lobe_x_left = stem_x1 + gap_w;
        let arc_cy = top_y + arc_r + half_t;

        // 3a. Optical-white vertical pin blade with exact 45° bottom needle cut
        let stem_verts = [
            (stem_x0, top_y),
            (stem_x1, top_y),
            (stem_x1, tip_y),
            (stem_x0, cut_y),
        ];
        if sd_polygon(px, py, &stem_verts) <= 0.0 {
            let ts = linear_t(px, py, stem_x0, top_y, stem_x1, tip_y);
            let white = lerp_color(RgbaF::rgb(255, 255, 255), RgbaF::rgb(241, 245, 249), ts);
            blend_over(&mut out, white, 1.0);
        }

        // 3b. Interlocking electric-cyan upper-right geometric lobe
        if sd_swiss_lobe(px, py, lobe_x_left, arc_cx, arc_cy, arc_r, half_t) <= 0.0 {
            let tc = linear_t(
                px,
                py,
                lobe_x_left,
                top_y,
                arc_cx + arc_r + half_t,
                arc_cy + arc_r,
            );
            let cyan = lerp_color(RgbaF::rgb(56, 189, 248), RgbaF::rgb(14, 165, 233), tc);
            blend_over(&mut out, cyan, 1.0);
        }

        // 3c. Single crisp electric-cyan locked pixel square inside the counter-space
        let dot_cx = (lobe_x_left + (arc_cx + arc_r - half_t)) * 0.5 - 3.0;
        let d_dot = sd_rounded_box(px, py, dot_cx, arc_cy, dot_half, dot_half, 0.0);
        if d_dot <= 0.0 {
            blend_over(&mut out, RgbaF::rgb(56, 189, 248), 1.0);
        }
    }

    out
}

/// Renders an exact `size × size` straight-alpha RGBA8 buffer using `8×8` stratified supersampling.
fn render_rgba_icon(size: u32) -> Vec<u8> {
    const SS: u32 = 8;
    let inv_ss = 1.0 / (SS as f32);
    let scale_256 = 256.0 / (size as f32);
    let samples_f = (SS * SS) as f32;

    let mut rgba = vec![0u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let mut sum_pr = 0.0f32;
            let mut sum_pg = 0.0f32;
            let mut sum_pb = 0.0f32;
            let mut sum_a = 0.0f32;

            for sy in 0..SS {
                let py = ((y as f32) + ((sy as f32) + 0.5) * inv_ss) * scale_256;
                for sx in 0..SS {
                    let px = ((x as f32) + ((sx as f32) + 0.5) * inv_ss) * scale_256;
                    let (pr, pg, pb, a) = sample_swiss_monogram(px, py, size);
                    sum_pr += pr;
                    sum_pg += pg;
                    sum_pb += pb;
                    sum_a += a;
                }
            }

            let avg_a = (sum_a / samples_f).clamp(0.0, 1.0);
            let idx = ((y * size + x) * 4) as usize;
            if avg_a > 1e-4 {
                let r = ((sum_pr / samples_f) / avg_a).clamp(0.0, 1.0);
                let g = ((sum_pg / samples_f) / avg_a).clamp(0.0, 1.0);
                let b = ((sum_pb / samples_f) / avg_a).clamp(0.0, 1.0);
                rgba[idx] = (r * 255.0).round() as u8;
                rgba[idx + 1] = (g * 255.0).round() as u8;
                rgba[idx + 2] = (b * 255.0).round() as u8;
                rgba[idx + 3] = (avg_a * 255.0).round() as u8;
            }
        }
    }

    rgba
}

fn encode_rgba_png(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(Cursor::new(&mut out), size, size);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Best);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(rgba).expect("png data");
    }
    out
}

/// Encodes a classic 32-bit bottom-up BGRA + 1-bit AND mask ICO DIB frame (used for `<= 64×64`
/// for maximum Win32 `LoadImageW` / `Shell_NotifyIconW` compatibility across all Windows builds).
fn encode_ico_dib_frame(size: u32, rgba: &[u8]) -> Vec<u8> {
    let and_row_stride = (size as usize).div_ceil(32) * 4;
    let xor_bytes = (size * size * 4) as usize;
    let and_bytes = and_row_stride * (size as usize);
    let mut buf = Vec::with_capacity(40 + xor_bytes + and_bytes);

    // BITMAPINFOHEADER (40 bytes), biHeight = size * 2 (XOR + AND masks)
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&(size as i32).to_le_bytes());
    buf.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // biPlanes = 1
    buf.extend_from_slice(&32u16.to_le_bytes()); // biBitCount = 32
    buf.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    buf.extend_from_slice(&(xor_bytes as u32).to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA XOR mask
    for y in (0..size).rev() {
        for x in 0..size {
            let src = ((y * size + x) * 4) as usize;
            buf.push(rgba[src + 2]); // B
            buf.push(rgba[src + 1]); // G
            buf.push(rgba[src]); // R
            buf.push(rgba[src + 3]); // A
        }
    }

    // Bottom-up 1-bit AND mask (bit = 1 where alpha == 0)
    for y in (0..size).rev() {
        let mut row = vec![0u8; and_row_stride];
        for x in 0..size {
            let a = rgba[((y * size + x) * 4 + 3) as usize];
            if a == 0 {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
        buf.extend_from_slice(&row);
    }

    buf
}

fn build_multi_size_ico(sizes: &[u32]) -> Vec<u8> {
    let mut payloads: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());

    for &sz in sizes {
        let rgba = render_rgba_icon(sz);
        let bytes = if sz >= 256 {
            encode_rgba_png(sz, &rgba)
        } else {
            encode_ico_dib_frame(sz, &rgba)
        };
        payloads.push((sz, bytes));
    }

    let count = payloads.len() as u16;
    let header_len = 6 + (payloads.len() * 16);
    let total_payload: usize = payloads.iter().map(|(_, b)| b.len()).sum();
    let mut ico = Vec::with_capacity(header_len + total_payload);

    // ICONDIR header
    ico.extend_from_slice(&0u16.to_le_bytes()); // Reserved = 0
    ico.extend_from_slice(&1u16.to_le_bytes()); // Type = 1 (ICO)
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_len as u32;
    for (sz, bytes) in &payloads {
        let dim_byte = if *sz >= 256 { 0u8 } else { *sz as u8 };
        ico.push(dim_byte); // bWidth
        ico.push(dim_byte); // bHeight
        ico.push(0); // bColorCount
        ico.push(0); // bReserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // wPlanes = 1
        ico.extend_from_slice(&32u16.to_le_bytes()); // wBitCount = 32
        ico.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += bytes.len() as u32;
    }

    for (_, bytes) in payloads {
        ico.extend_from_slice(&bytes);
    }

    ico
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ico_path = root.join("assets").join("picopin.ico");
    let logo_png_path = root.join("assets").join("logo.png");
    let sizes = [16, 20, 24, 32, 48, 64, 256];

    let ico_bytes = build_multi_size_ico(&sizes);
    fs::write(&ico_path, &ico_bytes).expect("failed to write assets/picopin.ico");

    let rgba_512 = render_rgba_icon(512);
    let png_512 = encode_rgba_png(512, &rgba_512);
    fs::write(&logo_png_path, &png_512).expect("failed to write assets/logo.png");

    if let Some(preview_arg) = std::env::args().nth(1) {
        fs::write(&preview_arg, &png_512).expect("failed to write preview png");
    }

    println!(
        "Generated {} ({} bytes, {} layers: {:?}) and {} ({} bytes)",
        ico_path.display(),
        ico_bytes.len(),
        sizes.len(),
        sizes,
        logo_png_path.display(),
        png_512.len()
    );
}
