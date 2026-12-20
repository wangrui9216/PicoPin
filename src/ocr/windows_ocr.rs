//! Zero-memory-overhead Windows 10/11 native OCR backed by `Windows.Media.Ocr.OcrEngine`.
//! Runs on a short-lived MTA worker thread so the UI message loop never blocks or deadlocks,
//! and adds 0 bytes of embedded OCR model weights to PicoPin.exe.

use crate::geometry::{Bitmap, Rect};
use crate::ocr::{OcrOutput, OcrWordBox};
use std::time::Instant;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

/// Executes Windows built-in OCR synchronously on the calling thread (recommended: call from a worker thread).
pub fn recognize_bitmap(bmp: &Bitmap) -> Result<OcrOutput, String> {
    let start = Instant::now();

    // Initialize WinRT MTA for this worker thread (if already initialized in STA/MTA, S_FALSE or RPC_E_CHANGED_MODE is safe).
    let ro_init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let need_uninit = ro_init.is_ok();

    let result = recognize_inner(bmp, start);

    if need_uninit {
        unsafe {
            RoUninitialize();
        }
    }
    result
}

fn recognize_inner(bmp: &Bitmap, start: Instant) -> Result<OcrOutput, String> {
    // Upscale very small selections 2x so Windows OCR accurately reads compact UI labels/numbers.
    let (scale, work_w, work_h, work_bgra): (f32, u32, u32, Vec<u8>) =
        if bmp.width < 160 || bmp.height < 56 {
            let (uw, uh, up) = upscale_2x(bmp);
            (2.0, uw, uh, up)
        } else {
            (1.0, bmp.width, bmp.height, bmp.bgra.clone())
        };

    let ibuf = CryptographicBuffer::CreateFromByteArray(&work_bgra)
        .map_err(|e| format!("创建 OCR 图像缓冲失败: {e}"))?;
    let sw_bmp = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        work_w as i32,
        work_h as i32,
    )
    .map_err(|e| format!("创建 SoftwareBitmap 失败: {e}"))?;

    let engine = create_best_ocr_engine()?;
    let async_op = engine
        .RecognizeAsync(&sw_bmp)
        .map_err(|e| format!("调用 Windows OCR 失败: {e}"))?;
    let ocr_res = async_op
        .get()
        .map_err(|e| format!("等待 Windows OCR 结果失败: {e}"))?;

    let lines = ocr_res
        .Lines()
        .map_err(|e| format!("读取 OCR 文本行失败: {e}"))?;

    let mut words_out = Vec::new();
    let line_count = lines.Size().unwrap_or(0);
    for line_idx in 0..line_count {
        let Ok(line) = lines.GetAt(line_idx) else {
            continue;
        };
        let Ok(words) = line.Words() else {
            continue;
        };
        let word_count = words.Size().unwrap_or(0);
        for w_idx in 0..word_count {
            let Ok(word) = words.GetAt(w_idx) else {
                continue;
            };
            let text = word.Text().map(|s| s.to_string_lossy()).unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            let rect = match word.BoundingRect() {
                Ok(br) => Rect::new(
                    (br.X / scale).floor() as i32,
                    (br.Y / scale).floor() as i32,
                    (br.Width / scale).ceil().max(1.0) as i32,
                    (br.Height / scale).ceil().max(1.0) as i32,
                ),
                Err(_) => Rect::default(),
            };
            words_out.push(OcrWordBox {
                text,
                line_idx: line_idx as usize,
                rect,
            });
        }
    }

    Ok(OcrOutput::from_words(
        words_out,
        start.elapsed().as_secs_f64() * 1000.0,
    ))
}

fn create_best_ocr_engine() -> Result<OcrEngine, String> {
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }

    let langs = OcrEngine::AvailableRecognizerLanguages()
        .map_err(|e| format!("未检测到系统 OCR 语言包: {e}"))?;
    let count = langs.Size().unwrap_or(0);
    if count == 0 {
        return Err(
            "Windows 未安装任何系统 OCR 语言包，请在 Windows 设置 → 时间和语言 → 语言中安装中文或英文语言包。"
                .to_string(),
        );
    }

    // Prefer Simplified Chinese or English if user profile lookup failed.
    for i in 0..count {
        if let Ok(lang) = langs.GetAt(i) {
            let tag = lang
                .LanguageTag()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if (tag.starts_with("zh") || tag.starts_with("en"))
                && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang)
            {
                return Ok(engine);
            }
        }
    }

    let first = langs
        .GetAt(0)
        .map_err(|e| format!("读取可用 OCR 语言失败: {e}"))?;
    OcrEngine::TryCreateFromLanguage(&first)
        .map_err(|e| format!("初始化 Windows OCR 引擎失败: {e}"))
}

fn upscale_2x(bmp: &Bitmap) -> (u32, u32, Vec<u8>) {
    let nw = bmp.width * 2;
    let nh = bmp.height * 2;
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    for y in 0..bmp.height as usize {
        for x in 0..bmp.width as usize {
            let src = (y * bmp.width as usize + x) * 4;
            let px = &bmp.bgra[src..src + 4];
            for dy in 0..2 {
                for dx in 0..2 {
                    let dst = ((y * 2 + dy) * nw as usize + (x * 2 + dx)) * 4;
                    out[dst..dst + 4].copy_from_slice(px);
                }
            }
        }
    }
    (nw, nh, out)
}
