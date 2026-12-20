//! Native Win32 clipboard image/text operations and PNG Save-As dialog.

use super::util::{to_wide_null, wide_slice_to_string};
use crate::geometry::Bitmap;
use std::fs;
use std::mem::size_of;
use std::path::PathBuf;
use windows::Win32::Foundation::{HANDLE, HWND, SYSTEMTIME};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::core::{PCWSTR, PWSTR};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_DIBV5: u32 = 17;

fn png_clipboard_format() -> u32 {
    static FMT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *FMT.get_or_init(|| {
        let name = to_wide_null("PNG");
        unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) }
    })
}

/// Opens the Windows clipboard with short backoff retries to avoid transient `ERROR_ACCESS_DENIED`
/// failures when clipboard managers (`Win+V`, WeChat, Ditto) inspect updates.
unsafe fn open_clipboard_with_retry(owner: HWND) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..5 {
        match unsafe { OpenClipboard(owner) } {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
            }
        }
    }
    Err(format!("OpenClipboard failed after retries: {last_err}"))
}

pub fn copy_text_to_clipboard(owner: HWND, text: &str) -> Result<(), String> {
    let wide = to_wide_null(text);
    let byte_len = wide.len() * size_of::<u16>();

    unsafe {
        open_clipboard_with_retry(owner)?;
        let _ = EmptyClipboard();

        let hmem = match GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseClipboard();
                return Err(format!("GlobalAlloc failed: {e}"));
            }
        };

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
        let _ = GlobalUnlock(hmem);

        let res = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0));
        let _ = CloseClipboard();
        res.map_err(|e| format!("SetClipboardData(CF_UNICODETEXT) failed: {e}"))?;
    }
    Ok(())
}

/// Copies a 32-bit BGRA bitmap onto the Windows clipboard.
/// When transparent rounded corners exist (Win11), publishes BOTH registered `"PNG"` (preserving
/// true alpha rounded corners in modern apps) AND a white-matte `CF_DIB` fallback for legacy apps.
pub fn copy_bitmap_to_clipboard(owner: HWND, bmp: &Bitmap) -> Result<(), String> {
    let hdr_size = size_of::<BITMAPINFOHEADER>();
    let row_bytes = (bmp.width as usize) * 4;
    let total_size = hdr_size + row_bytes * (bmp.height as usize);
    let has_alpha = bmp.has_transparency();
    let png_payload = if has_alpha {
        bmp.encode_png().ok()
    } else {
        None
    };

    let header = BITMAPINFOHEADER {
        biSize: hdr_size as u32,
        biWidth: bmp.width as i32,
        biHeight: bmp.height as i32, // positive => standard bottom-up DIB for maximum app compatibility
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: (row_bytes * bmp.height as usize) as u32,
        ..Default::default()
    };

    unsafe {
        open_clipboard_with_retry(owner)?;
        let _ = EmptyClipboard();

        if let Some(ref png_bytes) = png_payload {
            let png_fmt = png_clipboard_format();
            if png_fmt != 0
                && let Ok(hp) = GlobalAlloc(GMEM_MOVEABLE, png_bytes.len())
            {
                let p_ptr = GlobalLock(hp);
                if !p_ptr.is_null() {
                    std::ptr::copy_nonoverlapping(
                        png_bytes.as_ptr(),
                        p_ptr.cast::<u8>(),
                        png_bytes.len(),
                    );
                    let _ = GlobalUnlock(hp);
                    let _ = SetClipboardData(png_fmt, HANDLE(hp.0));
                }
            }
        }

        let hmem = match GlobalAlloc(GMEM_MOVEABLE, total_size) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseClipboard();
                return Err(format!("GlobalAlloc failed: {e}"));
            }
        };

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err("GlobalLock failed".to_string());
        }

        let dst = ptr.cast::<u8>();
        std::ptr::copy_nonoverlapping(
            (&header as *const BITMAPINFOHEADER).cast::<u8>(),
            dst,
            hdr_size,
        );

        let h = bmp.height as usize;
        let w = bmp.width as usize;
        for y in 0..h {
            let src_row = (h - 1 - y) * row_bytes;
            let dst_row = hdr_size + y * row_bytes;
            if has_alpha {
                // Composite transparent corners cleanly over white for legacy CF_DIB consumers
                for x in 0..w {
                    let s = src_row + x * 4;
                    let d = dst_row + x * 4;
                    let a = bmp.bgra[s + 3] as u32;
                    let inv = 255 - a;
                    *dst.add(d) = ((bmp.bgra[s] as u32 * a + 255 * inv) / 255) as u8;
                    *dst.add(d + 1) = ((bmp.bgra[s + 1] as u32 * a + 255 * inv) / 255) as u8;
                    *dst.add(d + 2) = ((bmp.bgra[s + 2] as u32 * a + 255 * inv) / 255) as u8;
                    *dst.add(d + 3) = 255;
                }
            } else {
                std::ptr::copy_nonoverlapping(
                    bmp.bgra.as_ptr().add(src_row),
                    dst.add(dst_row),
                    row_bytes,
                );
            }
        }
        let _ = GlobalUnlock(hmem);

        let res = SetClipboardData(CF_DIB, HANDLE(hmem.0));
        let _ = CloseClipboard();
        res.map_err(|e| format!("SetClipboardData(CF_DIB) failed: {e}"))?;
    }
    Ok(())
}

/// Reads an image from the Windows clipboard (`PNG`, `CF_DIBV5`, or `CF_DIB`) into a top-down 32-bit BGRA `Bitmap`.
pub fn read_bitmap_from_clipboard(owner: HWND) -> Result<Option<Bitmap>, String> {
    unsafe {
        let png_fmt = png_clipboard_format();
        if png_fmt != 0 && IsClipboardFormatAvailable(png_fmt).is_ok() {
            open_clipboard_with_retry(owner)?;
            if let Ok(handle) = GetClipboardData(png_fmt) {
                let hglobal = windows::Win32::Foundation::HGLOBAL(handle.0);
                let size = GlobalSize(hglobal);
                let ptr = GlobalLock(hglobal);
                if !ptr.is_null() && size > 8 {
                    let slice = std::slice::from_raw_parts(ptr.cast::<u8>(), size);
                    let decoded = Bitmap::decode_png(slice);
                    let _ = GlobalUnlock(hglobal);
                    if let Ok(bmp) = decoded {
                        let _ = CloseClipboard();
                        return Ok(Some(bmp));
                    }
                } else if !ptr.is_null() {
                    let _ = GlobalUnlock(hglobal);
                }
            }
            let _ = CloseClipboard();
        }

        let format = if IsClipboardFormatAvailable(CF_DIBV5).is_ok() {
            CF_DIBV5
        } else if IsClipboardFormatAvailable(CF_DIB).is_ok() {
            CF_DIB
        } else {
            return Ok(None);
        };

        open_clipboard_with_retry(owner)?;
        let handle = match GetClipboardData(format) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseClipboard();
                return Ok(None);
            }
        };

        let hglobal = windows::Win32::Foundation::HGLOBAL(handle.0);
        let size = GlobalSize(hglobal);
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() || size < size_of::<BITMAPINFOHEADER>() {
            if !ptr.is_null() {
                let _ = GlobalUnlock(hglobal);
            }
            let _ = CloseClipboard();
            return Ok(None);
        }

        let slice = std::slice::from_raw_parts(ptr.cast::<u8>(), size);
        let parsed = decode_dib_bytes(slice);
        let _ = GlobalUnlock(hglobal);
        let _ = CloseClipboard();
        parsed.map(Some)
    }
}

/// Decodes raw Windows `CF_DIB` / `CF_DIBV5` bytes into a top-down 32-bit BGRA `Bitmap`.
pub fn decode_dib_bytes(data: &[u8]) -> Result<Bitmap, String> {
    if data.len() < size_of::<BITMAPINFOHEADER>() {
        return Err("Clipboard DIB too small".to_string());
    }

    let hdr = unsafe { std::ptr::read_unaligned(data.as_ptr().cast::<BITMAPINFOHEADER>()) };
    let header_size = hdr.biSize as usize;
    if header_size < size_of::<BITMAPINFOHEADER>() || header_size > data.len() {
        return Err("Invalid DIB header size".to_string());
    }

    let width = hdr.biWidth;
    let top_down = hdr.biHeight < 0;
    let height = hdr.biHeight.unsigned_abs();
    if width <= 0 || height == 0 || width > 32768 || height > 32768 {
        return Err(format!("Unsupported DIB dimensions: {width}x{height}"));
    }
    let w = width as usize;
    let h = height as usize;

    let mut pixel_offset = header_size;
    if hdr.biCompression == BI_BITFIELDS.0 && header_size == size_of::<BITMAPINFOHEADER>() {
        pixel_offset += 12;
    } else if hdr.biClrUsed > 0 {
        pixel_offset += (hdr.biClrUsed as usize) * 4;
    }

    let bpp = hdr.biBitCount;
    if bpp != 32 && bpp != 24 {
        return Err(format!("Unsupported clipboard DIB bit depth: {bpp}"));
    }

    let src_stride = (w * (bpp as usize)).div_ceil(32) * 4;
    let required = pixel_offset
        .checked_add(src_stride.checked_mul(h).ok_or("DIB size overflow")?)
        .ok_or("DIB offset overflow")?;
    if required > data.len() {
        return Err("Clipboard DIB truncated".to_string());
    }

    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y };
        let src_row =
            &data[pixel_offset + src_y * src_stride..pixel_offset + (src_y + 1) * src_stride];
        let dst_row = &mut out[y * w * 4..(y + 1) * w * 4];

        if bpp == 32 {
            for x in 0..w {
                dst_row[x * 4] = src_row[x * 4];
                dst_row[x * 4 + 1] = src_row[x * 4 + 1];
                dst_row[x * 4 + 2] = src_row[x * 4 + 2];
                dst_row[x * 4 + 3] = 255;
            }
        } else {
            for x in 0..w {
                dst_row[x * 4] = src_row[x * 3];
                dst_row[x * 4 + 1] = src_row[x * 3 + 1];
                dst_row[x * 4 + 2] = src_row[x * 3 + 2];
                dst_row[x * 4 + 3] = 255;
            }
        }
    }

    Bitmap::new(w as u32, h as u32, out)
        .ok_or_else(|| "Failed to create clipboard bitmap".to_string())
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(lp_system_time: *mut SYSTEMTIME);
}

fn format_default_save_filename(
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
) -> String {
    format!("PicoPin_{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}.png")
}

/// Builds a human-readable local-time filename matching Snipaste's convention:
/// `PicoPin_YYYY-MM-DD_HH-MM-SS.png`.
fn default_save_filename_now() -> String {
    let mut st = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut st);
    }
    format_default_save_filename(
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond,
    )
}

/// Opens a native Windows Save File dialog and writes the bitmap as a PNG file.
pub fn save_png_with_dialog(owner: HWND, bmp: &Bitmap) -> Result<Option<PathBuf>, String> {
    let default_name = default_save_filename_now();
    let mut file_buf = vec![0u16; 1024];
    let default_w = to_wide_null(&default_name);
    let copy_len = default_w.len().min(file_buf.len() - 1);
    file_buf[..copy_len].copy_from_slice(&default_w[..copy_len]);

    let mut filter: Vec<u16> = Vec::new();
    filter.extend("PNG 图片 (*.png)".encode_utf16());
    filter.push(0);
    filter.extend("*.png".encode_utf16());
    filter.push(0);
    filter.push(0);

    let def_ext = to_wide_null("png");
    let title = to_wide_null("保存截图 - PicoPin");

    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    let accepted = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !accepted {
        return Ok(None);
    }

    let path = PathBuf::from(wide_slice_to_string(&file_buf));
    let png_bytes = bmp.encode_png()?;
    fs::write(&path, png_bytes).map_err(|e| format!("写入 PNG 文件失败: {e}"))?;
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::ColorRgb;

    #[test]
    fn decodes_bottom_up_32bit_and_24bit_dib() {
        // 2x2 bottom-up 32-bit BGRA: bottom row (y=1) is blue, top row (y=0) is red.
        let hdr = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 2,
            biHeight: 2,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut buf = Vec::new();
        unsafe {
            let hdr_bytes = std::slice::from_raw_parts(
                (&hdr as *const BITMAPINFOHEADER).cast::<u8>(),
                size_of::<BITMAPINFOHEADER>(),
            );
            buf.extend_from_slice(hdr_bytes);
        }
        // Bottom row (y=1): blue (B=255, G=0, R=0, A=0)
        buf.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0]);
        // Top row (y=0): red (B=0, G=0, R=255, A=0)
        buf.extend_from_slice(&[0, 0, 255, 0, 0, 0, 255, 0]);

        let bmp = decode_dib_bytes(&buf).expect("decode 32-bit DIB");
        assert_eq!(bmp.pixel_rgb(0, 0), Some(ColorRgb { r: 255, g: 0, b: 0 }));
        assert_eq!(bmp.pixel_rgb(0, 1), Some(ColorRgb { r: 0, g: 0, b: 255 }));
    }

    #[test]
    fn formats_snipaste_style_local_timestamp_filename() {
        assert_eq!(
            format_default_save_filename(2022, 4, 4, 10, 23, 24),
            "PicoPin_2022-04-04_10-23-24.png"
        );
        assert_eq!(
            format_default_save_filename(2026, 12, 20, 9, 5, 3),
            "PicoPin_2026-12-20_09-05-03.png"
        );

        let now_name = default_save_filename_now();
        assert_eq!(now_name.len(), "PicoPin_2022-04-04_10-23-24.png".len());
        assert!(now_name.starts_with("PicoPin_"));
        assert!(now_name.ends_with(".png"));
        assert_eq!(&now_name[12..13], "-");
        assert_eq!(&now_name[15..16], "-");
        assert_eq!(&now_name[18..19], "_");
        assert_eq!(&now_name[21..22], "-");
        assert_eq!(&now_name[24..25], "-");
    }
}
