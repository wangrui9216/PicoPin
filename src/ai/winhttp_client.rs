//! Zero-bloat Windows native WinHTTP streaming client for OpenAI-compatible vision & reasoning
//! endpoints (DeepSeek, Gemini, OpenAI, Qwen-VL, Ollama).
//! Features:
//! - Shared WinHTTP session reuse (TLS/DNS/keep-alive connection pooling).
//! - Instant `<1 ms` request cancellation (`CancelToken::cancel()` closes active `HINTERNET` handle
//!   safely with single-close RAII ownership so worker threads never hang in the background).
//! - Automatic zero-memory native Windows OCR fallback for text-only models (`deepseek-reasoner`).

use crate::ai::protocol::{
    ChatTurn, InlineThinkFilter, ParsedEndpoint, SseEvent, SseStreamParser,
    build_batch_translate_body, build_multimodal_chat_body, build_text_fallback_chat_body,
    extract_http_error, is_image_unsupported_error, is_unsupported_thinking_param_error,
    parse_numbered_translation_line,
};
use crate::config::AiConfig;
use crate::geometry::Bitmap;
use crate::ocr::windows_ocr::recognize_bitmap;
use crate::platform::windows::util::to_wide_null;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

/// Thread-safe instant cancellation handle that both flips an atomic flag AND safely closes the
/// in-flight WinHTTP request handle at most once, aborting blocked DNS/TLS/socket reads in `<1 ms`.
#[derive(Default)]
pub struct CancelToken {
    cancelled: AtomicBool,
    active_request: Mutex<Option<usize>>,
}

impl CancelToken {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let handle = self
            .active_request
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(raw) = handle {
            unsafe {
                let _ = WinHttpCloseHandle(raw as *mut c_void);
            }
        }
    }

    fn bind_request<'a>(&'a self, raw: *mut c_void) -> Result<ScopedRequestGuard<'a>, ()> {
        let mut slot = self
            .active_request
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.cancelled.load(Ordering::SeqCst) {
            drop(slot);
            unsafe {
                let _ = WinHttpCloseHandle(raw);
            }
            return Err(());
        }
        *slot = Some(raw as usize);
        Ok(ScopedRequestGuard { token: self })
    }
}

struct ScopedRequestGuard<'a> {
    token: &'a CancelToken,
}

impl Drop for ScopedRequestGuard<'_> {
    fn drop(&mut self) {
        let handle = self
            .token
            .active_request
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(raw) = handle {
            unsafe {
                let _ = WinHttpCloseHandle(raw as *mut c_void);
            }
        }
    }
}

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn new(raw: *mut c_void, label: &str) -> Result<Self, String> {
        if raw.is_null() {
            let err = windows::core::Error::from_win32();
            Err(format!("{label} 失败: {err}"))
        } else {
            Ok(Self(raw))
        }
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

enum SessionRef {
    Shared(usize),
    Owned(WinHttpHandle),
}

impl SessionRef {
    fn raw(&self) -> *mut c_void {
        match self {
            Self::Shared(raw) => *raw as *mut c_void,
            Self::Owned(h) => h.raw(),
        }
    }
}

fn acquire_session(proxy_clean: &str, is_localhost: bool) -> Result<SessionRef, String> {
    static AUTO_PROXY_SESSION: OnceLock<usize> = OnceLock::new();
    static NO_PROXY_SESSION: OnceLock<usize> = OnceLock::new();

    let ua = to_wide_null("PicoPin/0.3");
    if is_localhost {
        if let Some(&s) = NO_PROXY_SESSION.get() {
            return Ok(SessionRef::Shared(s));
        }
        let raw = unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if raw.is_null() {
            let err = windows::core::Error::from_win32();
            return Err(format!("WinHttpOpen (NO_PROXY) 失败: {err}"));
        }
        let val = raw as usize;
        if NO_PROXY_SESSION.set(val).is_err() {
            unsafe {
                let _ = WinHttpCloseHandle(raw);
            }
            return Ok(SessionRef::Shared(*NO_PROXY_SESSION.get().unwrap()));
        }
        return Ok(SessionRef::Shared(val));
    }

    if proxy_clean.is_empty() {
        if let Some(&s) = AUTO_PROXY_SESSION.get() {
            return Ok(SessionRef::Shared(s));
        }
        let raw = unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if raw.is_null() {
            let err = windows::core::Error::from_win32();
            return Err(format!("WinHttpOpen (AUTOMATIC_PROXY) 失败: {err}"));
        }
        let val = raw as usize;
        if AUTO_PROXY_SESSION.set(val).is_err() {
            unsafe {
                let _ = WinHttpCloseHandle(raw);
            }
            return Ok(SessionRef::Shared(*AUTO_PROXY_SESSION.get().unwrap()));
        }
        return Ok(SessionRef::Shared(val));
    }

    let proxy_w = to_wide_null(proxy_clean);
    let bypass_w = to_wide_null("localhost;127.0.0.1;<local>");
    let raw = unsafe {
        WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_NAMED_PROXY,
            PCWSTR(proxy_w.as_ptr()),
            PCWSTR(bypass_w.as_ptr()),
            0,
        )
    };
    Ok(SessionRef::Owned(WinHttpHandle::new(
        raw,
        "WinHttpOpen (NAMED_PROXY)",
    )?))
}

enum PostOutcome {
    Ok,
    HttpError { status: u32, raw_body: String },
}

/// Helper that attempts a fast no-thinking request first and transparently retries without the
/// extra thinking-control field if a strict OpenAI-compatible proxy rejects it with HTTP 400/422.
fn post_with_no_thinking_fallback<B, F>(
    config: &AiConfig,
    endpoint: &ParsedEndpoint,
    mut build_body: B,
    cancel: &Arc<CancelToken>,
    on_event: &mut F,
) -> Result<PostOutcome, String>
where
    B: FnMut(bool) -> Result<String, String>,
    F: FnMut(SseEvent),
{
    let fast_body = build_body(true)?;
    if cancel.is_cancelled() {
        return Ok(PostOutcome::Ok);
    }
    match send_and_stream(config, endpoint, &fast_body, cancel, on_event)? {
        PostOutcome::Ok => Ok(PostOutcome::Ok),
        PostOutcome::HttpError { status, raw_body }
            if is_unsupported_thinking_param_error(status, &raw_body) =>
        {
            if cancel.is_cancelled() {
                return Ok(PostOutcome::Ok);
            }
            let plain_body = build_body(false)?;
            send_and_stream(config, endpoint, &plain_body, cancel, on_event)
        }
        other => Ok(other),
    }
}

/// Streams a single-turn or multi-turn vision/chat completion request synchronously on a worker thread.
/// Automatically suppresses server-side thinking where supported, and if `cached_ocr` is populated
/// (or if the model rejects `image_url` with HTTP 400/422), falls back to native zero-memory Windows OCR.
pub fn stream_chat_completion<F>(
    config: &AiConfig,
    turns: &[ChatTurn],
    png_bytes: &[u8],
    cached_ocr: &mut Option<String>,
    cancel: &Arc<CancelToken>,
    mut on_event: F,
) -> Result<(), String>
where
    F: FnMut(SseEvent),
{
    let endpoint = ParsedEndpoint::parse_chat_completions(&config.base_url)?;
    if config.api_key.trim().is_empty() && !endpoint.is_localhost {
        return Err(
            "未配置 AI API Key。\n请点击上方「配置」打开设置填写 DeepSeek / Gemini / OpenAI / 通义千问的 API Key，或切换为本地 Ollama (http://localhost:11434/v1) 后点击「重新分析」。"
                .to_string(),
        );
    }

    if cancel.is_cancelled() {
        return Ok(());
    }

    // If a prior turn on this model already triggered OCR text-only fallback, reuse `cached_ocr` directly!
    if let Some(ref ocr_text) = *cached_ocr {
        return match post_with_no_thinking_fallback(
            config,
            &endpoint,
            |no_think| {
                build_text_fallback_chat_body(
                    &config.base_url,
                    &config.model,
                    turns,
                    ocr_text,
                    no_think,
                )
            },
            cancel,
            &mut on_event,
        )? {
            PostOutcome::Ok => Ok(()),
            PostOutcome::HttpError { status, raw_body } => {
                Err(extract_http_error(status, &raw_body))
            }
        };
    }

    match post_with_no_thinking_fallback(
        config,
        &endpoint,
        |no_think| {
            build_multimodal_chat_body(&config.base_url, &config.model, turns, png_bytes, no_think)
        },
        cancel,
        &mut on_event,
    )? {
        PostOutcome::Ok => Ok(()),
        PostOutcome::HttpError { status, raw_body } => {
            if is_image_unsupported_error(status, &raw_body) {
                let bmp = Bitmap::decode_png(png_bytes)?;
                let ocr = recognize_bitmap(&bmp)?;
                drop(bmp);
                if ocr.full_text.trim().is_empty() {
                    return Err(format!(
                        "模型 {} 不支持直接传入图片，且本地 OCR 未检测到文字。\n如使用 DeepSeek 识图，建议将模型改为 deepseek-flash。",
                        config.model
                    ));
                }
                let ocr_text = ocr.full_text;
                *cached_ocr = Some(ocr_text.clone());
                match post_with_no_thinking_fallback(
                    config,
                    &endpoint,
                    |no_think| {
                        build_text_fallback_chat_body(
                            &config.base_url,
                            &config.model,
                            turns,
                            &ocr_text,
                            no_think,
                        )
                    },
                    cancel,
                    &mut on_event,
                )? {
                    PostOutcome::Ok => Ok(()),
                    PostOutcome::HttpError {
                        status: st2,
                        raw_body: body2,
                    } => Err(extract_http_error(st2, &body2)),
                }
            } else {
                Err(extract_http_error(status, &raw_body))
            }
        }
    }
}

/// Streams a fast, CoT-free batch text translation directly from the user's configured LLM API,
/// invoking `on_block(block_index, translated_text)` live as each numbered line finishes streaming.
pub fn stream_batch_translation<F>(
    config: &AiConfig,
    source_blocks: &[String],
    target_lang: &str,
    cancel: &Arc<CancelToken>,
    mut on_block: F,
) -> Result<usize, String>
where
    F: FnMut(usize, String),
{
    if source_blocks.is_empty() {
        return Ok(0);
    }
    let endpoint = ParsedEndpoint::parse_chat_completions(&config.base_url)?;
    if config.api_key.trim().is_empty() && !endpoint.is_localhost {
        return Err(
            "未配置 AI API Key，请先右键托盘打开「设置」填写 API Key 或配置本地 Ollama。"
                .to_string(),
        );
    }
    if cancel.is_cancelled() {
        return Ok(0);
    }

    let total = source_blocks.len();
    let mut think_filter = InlineThinkFilter::default();
    let mut line_buf = String::new();
    let mut translated_flags = vec![false; total];
    let mut emitted_count = 0usize;

    let mut emit_line = |raw_line: &str| {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            return;
        }
        if let Some((idx, text)) = parse_numbered_translation_line(trimmed)
            && idx < total
        {
            if !translated_flags[idx] {
                translated_flags[idx] = true;
                emitted_count += 1;
            }
            on_block(idx, text);
            return;
        }
        // Fallback when model omits `[1]` (especially on single-block screenshots)
        if let Some(next_idx) = translated_flags.iter().position(|&done| !done) {
            translated_flags[next_idx] = true;
            emitted_count += 1;
            on_block(next_idx, trimmed.to_string());
        }
    };

    let outcome = post_with_no_thinking_fallback(
        config,
        &endpoint,
        |no_think| {
            build_batch_translate_body(
                &config.base_url,
                &config.model,
                source_blocks,
                target_lang,
                no_think,
            )
        },
        cancel,
        &mut |ev| {
            if cancel.is_cancelled() {
                return;
            }
            if let SseEvent::Delta(chunk) = ev {
                let clean = think_filter.filter_chunk(&chunk);
                if clean.is_empty() {
                    return;
                }
                line_buf.push_str(&clean);
                while let Some(nl) = line_buf.find('\n') {
                    let line: String = line_buf.drain(..=nl).collect();
                    emit_line(&line);
                }
            }
        },
    )?;

    if !cancel.is_cancelled() && !line_buf.trim().is_empty() {
        let rest = std::mem::take(&mut line_buf);
        emit_line(&rest);
    }

    match outcome {
        PostOutcome::Ok => Ok(emitted_count),
        PostOutcome::HttpError { status, raw_body } => Err(extract_http_error(status, &raw_body)),
    }
}

fn send_and_stream<F>(
    config: &AiConfig,
    endpoint: &ParsedEndpoint,
    body: &str,
    cancel: &Arc<CancelToken>,
    on_event: &mut F,
) -> Result<PostOutcome, String>
where
    F: FnMut(SseEvent),
{
    let session = acquire_session(config.proxy.trim(), endpoint.is_localhost)?;

    let host_w = to_wide_null(&endpoint.host);
    let connect_raw =
        unsafe { WinHttpConnect(session.raw(), PCWSTR(host_w.as_ptr()), endpoint.port, 0) };
    let connect = WinHttpHandle::new(connect_raw, "WinHttpConnect")?;

    let verb_w = to_wide_null("POST");
    let path_w = to_wide_null(&endpoint.path);
    let flags = if endpoint.is_https {
        WINHTTP_FLAG_SECURE
    } else {
        Default::default()
    };

    let req_raw = unsafe {
        WinHttpOpenRequest(
            connect.raw(),
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    if req_raw.is_null() {
        let err = windows::core::Error::from_win32();
        return Err(format!("WinHttpOpenRequest 失败: {err}"));
    }

    // Bind `req_raw` to `CancelToken` before any blocking network I/O so `cancel.cancel()` aborts instantly!
    let Ok(_req_guard) = cancel.bind_request(req_raw) else {
        return Ok(PostOutcome::Ok);
    };

    let timeout_ms = (config.timeout_secs.clamp(5, 300) as i32) * 1000;
    unsafe {
        let _ = WinHttpSetTimeouts(req_raw, 15_000, 15_000, timeout_ms, timeout_ms);
    }

    let mut headers =
        String::from("Content-Type: application/json\r\nAccept: text/event-stream\r\n");
    if !config.api_key.trim().is_empty() {
        headers.push_str(&format!(
            "Authorization: Bearer {}\r\n",
            config.api_key.trim()
        ));
    }
    let headers_w: Vec<u16> = headers.encode_utf16().collect();
    let body_bytes = body.as_bytes();

    unsafe {
        if let Err(e) = WinHttpSendRequest(
            req_raw,
            Some(&headers_w),
            Some(body_bytes.as_ptr().cast()),
            body_bytes.len() as u32,
            body_bytes.len() as u32,
            0,
        ) {
            if cancel.is_cancelled() {
                return Ok(PostOutcome::Ok);
            }
            return Err(format!(
                "发送 AI 请求失败（请检查网络/代理或本地 Ollama 状态）: {e}"
            ));
        }

        if let Err(e) = WinHttpReceiveResponse(req_raw, std::ptr::null_mut()) {
            if cancel.is_cancelled() {
                return Ok(PostOutcome::Ok);
            }
            return Err(format!("等待 AI 响应超时或连接中断: {e}"));
        }
    }

    let mut status_code: u32 = 0;
    let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
    unsafe {
        let _ = WinHttpQueryHeaders(
            req_raw,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast()),
            &mut status_size,
            std::ptr::null_mut(),
        );
    }

    if !(200..300).contains(&status_code) {
        if cancel.is_cancelled() {
            return Ok(PostOutcome::Ok);
        }
        let err_body = read_all_bytes(req_raw, cancel, 64 * 1024);
        let raw_body = String::from_utf8_lossy(&err_body).into_owned();
        return Ok(PostOutcome::HttpError {
            status: status_code,
            raw_body,
        });
    }

    let mut parser = SseStreamParser::default();
    let mut read_buf = vec![0u8; 4096];

    loop {
        if cancel.is_cancelled() {
            return Ok(PostOutcome::Ok);
        }

        let mut avail: u32 = 0;
        unsafe {
            if let Err(e) = WinHttpQueryDataAvailable(req_raw, &mut avail) {
                if cancel.is_cancelled() {
                    return Ok(PostOutcome::Ok);
                }
                return Err(format!("读取响应流失败: {e}"));
            }
        }
        if avail == 0 {
            break;
        }

        let to_read = (avail as usize).min(read_buf.len());
        let mut read_len: u32 = 0;
        unsafe {
            if let Err(e) = WinHttpReadData(
                req_raw,
                read_buf.as_mut_ptr().cast(),
                to_read as u32,
                &mut read_len,
            ) {
                if cancel.is_cancelled() {
                    return Ok(PostOutcome::Ok);
                }
                return Err(format!("读取响应数据失败: {e}"));
            }
        }
        if read_len == 0 {
            break;
        }

        for ev in parser.push_bytes(&read_buf[..read_len as usize]) {
            match ev {
                SseEvent::Done => return Ok(PostOutcome::Ok),
                SseEvent::Error(err) => return Err(format!("模型返回错误: {err}")),
                other => on_event(other),
            }
        }
    }

    for ev in parser.finish() {
        match ev {
            SseEvent::Done => break,
            SseEvent::Error(err) => return Err(format!("模型返回错误: {err}")),
            other => on_event(other),
        }
    }

    Ok(PostOutcome::Ok)
}

fn read_all_bytes(req: *mut c_void, cancel: &Arc<CancelToken>, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while out.len() < max_bytes && !cancel.is_cancelled() {
        let mut avail: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(req, &mut avail).is_err() } || avail == 0 {
            break;
        }
        let mut read_len: u32 = 0;
        let to_read = (avail as usize).min(buf.len()).min(max_bytes - out.len());
        if unsafe {
            WinHttpReadData(req, buf.as_mut_ptr().cast(), to_read as u32, &mut read_len).is_err()
        } || read_len == 0
        {
            break;
        }
        out.extend_from_slice(&buf[..read_len as usize]);
    }
    out
}
