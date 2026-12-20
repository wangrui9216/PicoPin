//! Zero-copy multi-monitor virtual desktop capture, per-monitor physical bounds + DPI discovery,
//! and Z-order visible window rectangle snapping.

use crate::geometry::{Bitmap, ColorRgb, Rect};
use crate::platform::windows::util::to_wide_null;
use std::ffi::c_void;
use std::mem::size_of;
use std::time::Instant;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetMonitorInfoW, HBITMAP,
    HDC, HGDIOBJ, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetSystemMetrics, GetWindowLongW, GetWindowRect, IsIconic,
    IsWindowVisible, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    WS_EX_TOOLWINDOW,
};
use windows::core::{PCSTR, PCWSTR};

/// Direct 32-bit top-down BGRA Win32 DIB surface with safe zero-copy pixel slice access.
pub struct DibSurface {
    pub dc: HDC,
    pub bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    len: usize,
    pub width: u32,
    pub height: u32,
}

impl DibSurface {
    pub fn new_blank(width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err(format!("Invalid DibSurface size: {width}x{height}"));
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "DibSurface byte size overflow".to_string())?;

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // negative => top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        unsafe {
            let dc = CreateCompatibleDC(HDC::default());
            if dc.is_invalid() {
                return Err("CreateCompatibleDC failed".to_string());
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) if !bits.is_null() => b,
                Ok(_) => {
                    let _ = DeleteDC(dc);
                    return Err("CreateDIBSection returned null pixel pointer".to_string());
                }
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(format!("CreateDIBSection failed: {e}"));
                }
            };
            let old_obj = SelectObject(dc, bitmap);
            Ok(Self {
                dc,
                bitmap,
                old_obj,
                bits: bits.cast::<u8>(),
                len,
                width,
                height,
            })
        }
    }

    #[allow(dead_code)]
    pub fn from_bgra_checked(width: u32, height: u32, bgra: &[u8]) -> Result<Self, String> {
        let mut surf = Self::new_blank(width, height)?;
        if bgra.len() != surf.len {
            return Err(format!(
                "DibSurface slice length mismatch: got {}, expected {}",
                bgra.len(),
                surf.len
            ));
        }
        surf.pixels_mut().copy_from_slice(bgra);
        Ok(surf)
    }

    #[inline]
    pub fn pixels(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, self.len) }
    }

    #[inline]
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) }
    }

    #[inline]
    pub fn pixel_rgb(&self, x: i32, y: i32) -> Option<ColorRgb> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let px = self.pixels();
        Some(ColorRgb {
            b: px[idx],
            g: px[idx + 1],
            r: px[idx + 2],
        })
    }

    /// Crops ONLY the selected rectangle into an owned `Bitmap`, normalizing alpha=255 only on
    /// the cropped region (saving ~40x work vs scanning the entire multi-monitor frame).
    pub fn crop_to_bitmap(&self, rect: Rect) -> Option<Bitmap> {
        let bounds = Rect::new(0, 0, self.width as i32, self.height as i32);
        let clipped = rect.clamp_to(bounds);
        if clipped.is_empty() {
            return None;
        }
        let w = clipped.width as usize;
        let h = clipped.height as usize;
        let src_stride = (self.width as usize) * 4;
        let dst_stride = w * 4;
        let src_buf = self.pixels();
        let mut out = vec![0u8; dst_stride * h];
        for row in 0..h {
            let src_y = (clipped.y as usize) + row;
            let src_start = src_y * src_stride + (clipped.x as usize) * 4;
            let dst_start = row * dst_stride;
            out[dst_start..dst_start + dst_stride]
                .copy_from_slice(&src_buf[src_start..src_start + dst_stride]);
        }
        for px in out.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Bitmap::new(clipped.width as u32, clipped.height as u32, out)
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_obj);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.dc);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MonitorRegion {
    /// Monitor bounds in overlay-local coordinates.
    pub rect: Rect,
    pub dpi: u32,
}

pub struct CapturedScreen {
    pub origin_x: i32,
    pub origin_y: i32,
    pub surface: DibSurface,
    pub monitors: Vec<MonitorRegion>,
    pub window_rects: Vec<Rect>,
    pub capture_ms: f64,
}

impl CapturedScreen {
    pub fn width(&self) -> u32 {
        self.surface.width
    }

    pub fn height(&self) -> u32 {
        self.surface.height
    }

    pub fn local_bounds(&self) -> Rect {
        Rect::new(0, 0, self.surface.width as i32, self.surface.height as i32)
    }

    pub fn to_screen_rect(&self, local: Rect) -> Rect {
        Rect::new(
            local.x + self.origin_x,
            local.y + self.origin_y,
            local.width,
            local.height,
        )
    }

    /// Finds the single physical monitor containing `(local_x, local_y)` so floating UI never
    /// straddles across multi-monitor bezel seams and scales cleanly to that monitor's DPI.
    pub fn monitor_at(&self, local_x: i32, local_y: i32) -> MonitorRegion {
        if let Some(m) = self
            .monitors
            .iter()
            .copied()
            .find(|m| m.rect.contains(local_x, local_y))
        {
            return m;
        }
        self.monitors.first().copied().unwrap_or(MonitorRegion {
            rect: self.local_bounds(),
            dpi: unsafe { GetDpiForSystem().max(96) },
        })
    }
}

/// Captures the entire virtual desktop directly into a single `DibSurface` with ZERO intermediate
/// `Vec<u8>` copies or full-screen CPU pixel loops.
pub fn capture_virtual_screen(collect_windows: bool) -> Result<CapturedScreen, String> {
    let start = Instant::now();

    let raw_monitors = enumerate_physical_monitors();
    let (origin_x, origin_y, width, height) = if !raw_monitors.is_empty() {
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_r = i32::MIN;
        let mut max_b = i32::MIN;
        for &(r, _) in &raw_monitors {
            min_x = min_x.min(r.x);
            min_y = min_y.min(r.y);
            max_r = max_r.max(r.right());
            max_b = max_b.max(r.bottom());
        }
        (min_x, min_y, max_r - min_x, max_b - min_y)
    } else {
        unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    };

    if width <= 0 || height <= 0 {
        return Err(format!(
            "Invalid virtual screen dimensions: {width}x{height}"
        ));
    }

    let monitors: Vec<MonitorRegion> = raw_monitors
        .into_iter()
        .map(|(r, dpi)| MonitorRegion {
            rect: Rect::new(r.x - origin_x, r.y - origin_y, r.width, r.height),
            dpi,
        })
        .collect();

    let window_rects = if collect_windows {
        collect_visible_window_rects(origin_x, origin_y, width, height)
    } else {
        Vec::new()
    };

    let screen_dc = unsafe { GetDC(HWND::default()) };
    if screen_dc.is_invalid() {
        return Err("GetDC(NULL) failed".to_string());
    }

    let surface = match DibSurface::new_blank(width as u32, height as u32) {
        Ok(s) => s,
        Err(e) => {
            unsafe {
                ReleaseDC(HWND::default(), screen_dc);
            }
            return Err(e);
        }
    };

    let blt_res = unsafe {
        BitBlt(
            surface.dc, 0, 0, width, height, screen_dc, origin_x, origin_y, SRCCOPY,
        )
    };
    unsafe {
        ReleaseDC(HWND::default(), screen_dc);
    }
    blt_res.map_err(|e| format!("BitBlt virtual screen failed: {e}"))?;

    Ok(CapturedScreen {
        origin_x,
        origin_y,
        surface,
        monitors,
        window_rects,
        capture_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Captures ONLY `screen_rect` (virtual desktop coordinates) directly into an existing reusable
/// `DibSurface` of matching dimensions (~0.8–2 ms, zero full-screen memory allocation).
pub fn capture_screen_rect_into(screen_rect: Rect, surface: &mut DibSurface) -> Result<(), String> {
    if screen_rect.width <= 0
        || screen_rect.height <= 0
        || surface.width != screen_rect.width as u32
        || surface.height != screen_rect.height as u32
    {
        return Err("capture_screen_rect_into: dimension mismatch".to_string());
    }
    let screen_dc = unsafe { GetDC(HWND::default()) };
    if screen_dc.is_invalid() {
        return Err("GetDC(NULL) failed".to_string());
    }
    let res = unsafe {
        BitBlt(
            surface.dc,
            0,
            0,
            screen_rect.width,
            screen_rect.height,
            screen_dc,
            screen_rect.x,
            screen_rect.y,
            SRCCOPY,
        )
    };
    unsafe {
        ReleaseDC(HWND::default(), screen_dc);
    }
    res.map_err(|e| format!("BitBlt region failed: {e}"))
}

/// Captures `screen_rect` into a fresh opaque 32-bit BGRA `Bitmap`.
pub fn capture_screen_rect_bitmap(screen_rect: Rect) -> Result<Bitmap, String> {
    if screen_rect.width <= 0 || screen_rect.height <= 0 {
        return Err("capture_screen_rect_bitmap: empty rect".to_string());
    }
    let mut surf = DibSurface::new_blank(screen_rect.width as u32, screen_rect.height as u32)?;
    capture_screen_rect_into(screen_rect, &mut surf)?;
    surf.crop_to_bitmap(Rect::new(0, 0, screen_rect.width, screen_rect.height))
        .ok_or_else(|| "crop_to_bitmap failed".to_string())
}

fn enumerate_physical_monitors() -> Vec<(Rect, u32)> {
    let mut list: Vec<(Rect, u32)> = Vec::with_capacity(4);
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(monitor_enum_proc),
            LPARAM((&mut list as *mut Vec<(Rect, u32)>) as isize),
        );
    }
    list
}

unsafe extern "system" fn monitor_enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<(Rect, u32)>) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
        let r = Rect::new(
            mi.rcMonitor.left,
            mi.rcMonitor.top,
            mi.rcMonitor.right - mi.rcMonitor.left,
            mi.rcMonitor.bottom - mi.rcMonitor.top,
        );
        if !r.is_empty() {
            let dpi = query_monitor_dpi(hmon);
            list.push((r, dpi));
        }
    }
    BOOL(1)
}

pub fn query_monitor_dpi(hmon: HMONITOR) -> u32 {
    type GetDpiForMonitorFn =
        unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> windows::core::HRESULT;

    static FN_CACHE: std::sync::OnceLock<Option<GetDpiForMonitorFn>> = std::sync::OnceLock::new();
    let func_opt = FN_CACHE.get_or_init(|| {
        let dll = to_wide_null("shcore.dll");
        unsafe {
            let module = LoadLibraryW(PCWSTR(dll.as_ptr())).ok()?;
            let proc = GetProcAddress(module, PCSTR(c"GetDpiForMonitor".as_ptr().cast()))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                GetDpiForMonitorFn,
            >(proc))
        }
    });

    unsafe {
        if let Some(func) = *func_opt {
            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            // MDT_EFFECTIVE_DPI = 0
            if func(hmon, 0, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x >= 72 {
                return dpi_x;
            }
        }
        GetDpiForSystem().max(96)
    }
}

struct WindowEnumCtx {
    origin_x: i32,
    origin_y: i32,
    bounds: Rect,
    rects: Vec<Rect>,
}

fn collect_visible_window_rects(
    origin_x: i32,
    origin_y: i32,
    screen_w: i32,
    screen_h: i32,
) -> Vec<Rect> {
    let mut ctx = WindowEnumCtx {
        origin_x,
        origin_y,
        bounds: Rect::new(0, 0, screen_w, screen_h),
        rects: Vec::with_capacity(32),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM((&mut ctx as *mut WindowEnumCtx) as isize),
        );
    }
    ctx.rects
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut WindowEnumCtx) };

    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let mut win_rect = RECT::default();
        let has_dwm = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut win_rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok();
        if !has_dwm && GetWindowRect(hwnd, &mut win_rect).is_err() {
            return BOOL(1);
        }

        let local = Rect::new(
            win_rect.left - ctx.origin_x,
            win_rect.top - ctx.origin_y,
            win_rect.right - win_rect.left,
            win_rect.bottom - win_rect.top,
        )
        .clamp_to(ctx.bounds);

        if local.width >= 24 && local.height >= 24 {
            ctx.rects.push(local);
        }
    }

    BOOL(1)
}
