//! Pure-Rust 8×8 supersampled analytical SDF icon generator for PicoPin Logo Option B
//! ("Space-Gray Geometric P-Pin").
//!
//! Generates a multi-resolution 32-bit RGBA `assets/picopin.ico` containing:
//! - `16×16`, `20×20`, `24×24` (optically tuned high-contrast tray layers for 100%/125%/150% DPI)
//! - `32×32`, `48×48`, `64×64` (crisp uncompressed 32-bit RGBA + AND-mask DIB frames)
//! - `256×256` (lossless RGBA PNG-compressed Vista/Win11 high-res frame)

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

/// Exact SDF to the geometric "P" folded loop ribbon (in 0..256 design coordinates):
/// Top arm `(x_left..arc_cx)` at `y_top`, right 180° semicircular arc centered at `(arc_cx, arc_cy)`
/// with centerline radius `arc_r`, and bottom arm `(x_bot_left..arc_cx)` at `y_bot`,
/// with flat vertical end-caps at `x_left` and `x_bot_left`.
#[allow(clippy::too_many_arguments)]
fn sd_p_ribbon(
    px: f32,
    py: f32,
    x_left: f32,
    x_bot_left: f32,
    arc_cx: f32,
    arc_cy: f32,
    arc_r: f32,
    half_t: f32,
) -> f32 {
    let y_top = arc_cy - arc_r;
    let y_bot = arc_cy + arc_r;

    // 1. Top horizontal rectangle: [x_left, arc_cx] x [y_top - half_t, y_top + half_t]
    let top_cx = (x_left + arc_cx) * 0.5;
    let top_hx = (arc_cx - x_left) * 0.5;
    let d_top = sd_rounded_box(px, py, top_cx, y_top, top_hx, half_t, 0.0);

    // 2. Bottom horizontal rectangle: [x_bot_left, arc_cx] x [y_bot - half_t, y_bot + half_t]
    let bot_cx = (x_bot_left + arc_cx) * 0.5;
    let bot_hx = (arc_cx - x_bot_left) * 0.5;
    let d_bot = sd_rounded_box(px, py, bot_cx, y_bot, bot_hx, half_t, 0.0);

    // 3. Right semicircular ring: x >= arc_cx, annulus around (arc_cx, arc_cy) with radius `arc_r` and half-width `half_t`
    let d_arc = if px >= arc_cx {
        let r = (px - arc_cx).hypot(py - arc_cy);
        (r - arc_r).abs() - half_t
    } else {
        // Distance to the two vertical cut faces at x = arc_cx
        let d_cap_top = sd_segment(px, py, arc_cx, y_top - half_t, arc_cx, y_top + half_t);
        let d_cap_bot = sd_segment(px, py, arc_cx, y_bot - half_t, arc_cx, y_bot + half_t);
        d_cap_top.min(d_cap_bot)
    };

    d_top.min(d_bot).min(d_arc)
}

/// Exact SDF to the vertical pin stem + rounded top head + sharp tapered needle tip.
#[allow(clippy::too_many_arguments)]
fn sd_pin_stem(
    px: f32,
    py: f32,
    x0: f32,
    x1: f32,
    y_top: f32,
    y_shoulder: f32,
    y_tip: f32,
    top_r: f32,
) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let hx = (x1 - x0) * 0.5;
    // Top rounded-corner cap box covering [y_top .. y_top + top_r * 2.5]
    let cap_h = (top_r * 1.4).max(14.0);
    let d_top_cap = sd_rounded_box(px, py, cx, y_top + cap_h, hx, cap_h, top_r);

    // Lower body + tapered needle pentagon from `y_top + top_r` down to `y_tip`
    let body_top = y_top + top_r;
    let verts = [
        (x0, body_top),
        (x1, body_top),
        (x1, y_shoulder),
        (cx, y_tip),
        (x0, y_shoulder),
    ];
    let d_body = sd_polygon(px, py, &verts);
    d_top_cap.min(d_body)
}

/// Smooth 4-point AI star SDF (matching `M cx (cy-r) Q cx cy (cx+r) cy ...`).
fn sd_four_point_star(px: f32, py: f32, cx: f32, cy: f32, r: f32) -> f32 {
    let ax = (px - cx).abs() / r;
    let ay = (py - cy).abs() / r;
    // Implicit astroid curve: ax^0.60 + ay^0.60 = 1.0
    let f = ax.powf(0.60) + ay.powf(0.60) - 1.0;
    f * r * 0.55
}

/// Evaluates a single sample at `(px, py)` in `0..256` space, using `aa_px` (1 target pixel width
/// in `256`-space = `256.0 / size as f32`) for analytical edge anti-aliasing.
fn sample_logo_b(px: f32, py: f32, size: u32) -> (f32, f32, f32, f32) {
    let small_tray = size <= 20;
    let medium_tray = size == 24;
    let mut out = (0.0f32, 0.0f32, 0.0f32, 0.0f32);

    // Outer squircle parameters (slightly fuller silhouette at 16-24px tray sizes!)
    let (sq_margin, sq_radius) = if small_tray {
        (10.0, 58.0)
    } else if medium_tray {
        (13.0, 56.0)
    } else {
        (16.0, 54.0)
    };
    let sq_half = 128.0 - sq_margin;

    // 1. Subtle ambient drop shadow under squircle (for >= 32px desktop/taskbar icons)
    if size >= 32 {
        let d_sh = sd_rounded_box(px, py - 3.5, 128.0, 128.0, sq_half, sq_half, sq_radius);
        if d_sh < 10.0 {
            let t = (1.0 - (d_sh.max(0.0) / 10.0)).clamp(0.0, 1.0);
            blend_over(&mut out, RgbaF::rgba(0, 0, 0, 0.26), t * t);
        }
    }

    // 2. Space-Gray squircle base (`#2B303C -> #1B1E26 -> #101218`)
    let d_bg = sd_rounded_box(px, py, 128.0, 128.0, sq_half, sq_half, sq_radius);
    if d_bg < 1.5 {
        let cov = if d_bg <= 0.0 { 1.0 } else { 0.0 };
        if cov > 0.0 {
            let t_bg = linear_t(px, py, 20.0, 12.0, 236.0, 244.0);
            let bg_col = gradient_3(
                RgbaF::rgb(45, 51, 64),
                RgbaF::rgb(27, 30, 38),
                0.55,
                RgbaF::rgb(16, 18, 24),
                t_bg,
            );
            blend_over(&mut out, bg_col, 1.0);

            // Inner metallic specular rim (`#CBD5E1` top-left -> `#64748B` bottom-right)
            let rim_thick = if small_tray {
                10.0
            } else if medium_tray {
                6.5
            } else {
                4.2
            };
            let rim_d = (d_bg + rim_thick * 0.65).abs() - rim_thick * 0.5;
            if rim_d <= 0.0 {
                let rim_alpha = if small_tray {
                    lerp(0.55, 0.34, t_bg)
                } else {
                    lerp(0.36, 0.16, t_bg)
                };
                let rim_col = lerp_color(
                    RgbaF::rgba(203, 213, 225, rim_alpha),
                    RgbaF::rgba(148, 163, 184, rim_alpha),
                    t_bg,
                );
                blend_over(&mut out, rim_col, 1.0);
            }

            // 3. Precision crop corner L-ticks (shown on >= 32px icons, with clean breathing gap around stem)
            if size >= 32 {
                let d_tl = sd_segment(px, py, 50.0, 76.0, 50.0, 50.0)
                    .min(sd_segment(px, py, 50.0, 50.0, 71.0, 50.0))
                    - 4.0;
                let d_tr = sd_segment(px, py, 185.0, 50.0, 206.0, 50.0)
                    .min(sd_segment(px, py, 206.0, 50.0, 206.0, 76.0))
                    - 4.0;
                if d_tl.min(d_tr) <= 0.0 {
                    blend_over(&mut out, RgbaF::rgba(56, 189, 248, 0.58), 1.0);
                }
            }

            // 4. Geometric "P" folded glass ribbon (`#67E8F9 -> #0EA5E9 -> #2563EB`)
            let (p_x_left, p_x_bot, arc_cx, arc_cy, arc_r, p_half_t) = if small_tray {
                (92.0, 108.0, 152.0, 108.0, 34.0, 19.0)
            } else if medium_tray {
                (94.0, 110.0, 151.0, 109.0, 32.5, 17.5)
            } else {
                (96.0, 112.0, 151.0, 109.0, 31.0, 16.0)
            };

            // Soft drop shadow beneath P-ribbon
            let d_p_sh = sd_p_ribbon(
                px,
                py - 4.0,
                p_x_left,
                p_x_bot,
                arc_cx,
                arc_cy,
                arc_r,
                p_half_t + 2.0,
            );
            if d_p_sh <= 0.0 {
                blend_over(&mut out, RgbaF::rgba(0, 0, 0, 0.28), 1.0);
            }

            let d_p = sd_p_ribbon(px, py, p_x_left, p_x_bot, arc_cx, arc_cy, arc_r, p_half_t);
            if d_p <= 0.0 {
                let tp = linear_t(px, py, 72.0, 54.0, 196.0, 156.0);
                let p_col = gradient_3(
                    RgbaF::rgb(103, 232, 249),
                    RgbaF::rgb(14, 165, 233),
                    0.52,
                    RgbaF::rgb(37, 99, 235),
                    tp,
                );
                blend_over(&mut out, p_col, 1.0);

                // Subtle contact shadow cast by vertical white pin stem onto the P-ribbon
                let stem_right = if small_tray { 116.0 } else { 114.0 };
                if px >= stem_right && px <= stem_right + 12.0 {
                    let s_t = 1.0 - ((px - stem_right) / 12.0);
                    blend_over(&mut out, RgbaF::rgba(12, 22, 44, 0.30 * s_t), 1.0);
                }
            }

            // 5. Vertical Silver-White Pin Stem + Needle Tip (`#FFFFFF -> #BAE6FD -> #38BDF8`)
            let (st_x0, st_x1, st_top, st_sh, st_tip, st_r) = if small_tray {
                (76.0, 116.0, 48.0, 178.0, 222.0, 11.0)
            } else if medium_tray {
                (80.0, 115.0, 49.0, 176.0, 215.0, 11.0)
            } else {
                (82.0, 114.0, 50.0, 176.0, 212.0, 11.0)
            };

            let d_st_sh = sd_pin_stem(
                px - 2.0,
                py - 4.0,
                st_x0,
                st_x1,
                st_top,
                st_sh,
                st_tip,
                st_r,
            );
            if d_st_sh <= 0.0 {
                blend_over(&mut out, RgbaF::rgba(0, 0, 0, 0.32), 1.0);
            }

            let d_stem = sd_pin_stem(px, py, st_x0, st_x1, st_top, st_sh, st_tip, st_r);
            if d_stem <= 0.0 {
                let ts = linear_t(px, py, 88.0, 56.0, 112.0, 212.0);
                let stem_col = if small_tray {
                    lerp_color(RgbaF::rgb(255, 255, 255), RgbaF::rgb(224, 242, 254), ts)
                } else {
                    gradient_3(
                        RgbaF::rgb(255, 255, 255),
                        RgbaF::rgb(204, 238, 254),
                        0.72,
                        RgbaF::rgb(86, 200, 250),
                        ts,
                    )
                };
                blend_over(&mut out, stem_col, 1.0);
            }

            // 6. AI 4-point star sparkle in bottom-right (`>= 24px`)
            if size >= 24 {
                let star_r = if medium_tray { 19.0 } else { 16.5 };
                let d_star = sd_four_point_star(px, py, 180.0, 186.0, star_r);
                if d_star <= 0.0 {
                    let core = ((-d_star) / (star_r * 0.45)).clamp(0.0, 1.0);
                    let star_col =
                        lerp_color(RgbaF::rgb(56, 189, 248), RgbaF::rgb(186, 230, 253), core);
                    blend_over(&mut out, star_col, 1.0);
                }
            }
        }
    }

    out
}

/// Renders an exact `size × size` straight-alpha RGBA8 buffer using `8×8` stratified supersampling
/// (64 sub-pixel samples per output pixel for ultra-clean curves and thin hairlines at every DPI).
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
                    let (pr, pg, pb, a) = sample_logo_b(px, py, size);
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

fn build_multi_size_ico(sizes: &[u32]) -> (Vec<u8>, Vec<u8>) {
    let mut payloads: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());
    let mut png_256 = Vec::new();

    for &sz in sizes {
        let rgba = render_rgba_icon(sz);
        let bytes = if sz >= 256 {
            let p = encode_rgba_png(sz, &rgba);
            png_256 = p.clone();
            p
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

    (ico, png_256)
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ico_path = root.join("assets").join("picopin.ico");
    let sizes = [16, 20, 24, 32, 48, 64, 256];

    let (ico_bytes, png_256) = build_multi_size_ico(&sizes);
    fs::write(&ico_path, &ico_bytes).expect("failed to write assets/picopin.ico");

    if let Some(preview_arg) = std::env::args().nth(1) {
        fs::write(&preview_arg, &png_256).expect("failed to write preview png");
    }

    println!(
        "Generated {} ({} bytes, {} layers: {:?})",
        ico_path.display(),
        ico_bytes.len(),
        sizes.len(),
        sizes
    );
}
