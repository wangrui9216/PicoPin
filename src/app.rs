//! Application controller hosting the hidden Win32 message window, hotkeys, tray,
//! capture overlay lifecycle, pin manager, native OCR, disk history, settings, and AI vision panel.

use crate::config::{AppConfig, HotkeySpec};
use crate::geometry::{Bitmap, ColorFormat, Rect};
use crate::history;
use crate::platform::windows::capture::capture_virtual_screen;
use crate::platform::windows::clipboard::{
    copy_bitmap_to_clipboard, copy_text_to_clipboard, read_bitmap_from_clipboard,
    save_png_with_dialog,
};
use crate::platform::windows::hotkey::{
    HOTKEY_ID_CAPTURE, HOTKEY_ID_HISTORY, HOTKEY_ID_PIN, HotkeyManager,
};
use crate::platform::windows::memory::{query_memory_stats, trim_working_set};
use crate::platform::windows::single_instance::SingleInstanceGuard;
use crate::platform::windows::tray::{
    MENU_CAPTURE, MENU_CLOSE_ALL_PINS, MENU_EXIT, MENU_HISTORY, MENU_MEMORY_STATS,
    MENU_OPEN_CONFIG, MENU_PIN_CLIPBOARD, MENU_SETTINGS, TrayIcon, WM_TRAY_ICON,
    register_taskbar_created_msg, show_tray_context_menu,
};
use crate::platform::windows::util::{
    current_module, notify_shell_icon_refresh, open_path_in_shell, show_error_box, show_info_box,
    to_wide_null,
};
use crate::ui::ai_panel::{WM_APP_AI_PANEL_CLOSED, open_ai_panel, open_translate_panel};
use crate::ui::history_panel::{
    HistoryActionPayload, WM_APP_HISTORY_AI, WM_APP_HISTORY_CLOSED, WM_APP_HISTORY_PIN,
    open_history_window,
};
use crate::ui::longshot::{LongShotOutcome, WM_APP_LONGSHOT_DONE, open_longshot_session};
use crate::ui::overlay::{CaptureOutcome, WM_APP_CAPTURE_OUTCOME, open_overlay};
use crate::ui::pin::{
    PinAiPayload, PinInitMode, PinManager, PinToastPayload, WM_APP_PIN_AI_REQUEST,
    WM_APP_PIN_CLOSE_ALL, WM_APP_PIN_CLOSED, WM_APP_PIN_TOAST, WM_APP_PIN_TRANSLATE_REQUEST,
    create_pin_window,
};
use crate::ui::settings::{
    WM_APP_CONFIG_SAVED, WM_APP_HOTKEYS_RESUME, WM_APP_HOTKEYS_SUSPEND, WM_APP_SETTINGS_CLOSED,
    is_hotkey_recording, open_settings_window,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GA_ROOT, GetAncestor,
    GetCursorPos, GetMessageW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetForegroundWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSEXW,
};
use windows::core::PCWSTR;

const CONTROLLER_CLASS: &str = "PicoPinControllerWindowClass";

static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

struct AppState {
    hwnd: HWND,
    config: AppConfig,
    config_path: PathBuf,
    tray: Option<TrayIcon>,
    hotkeys: HotkeyManager,
    overlay_hwnd: Option<HWND>,
    longshot_hwnd: Option<HWND>,
    history_hwnd: Option<HWND>,
    settings_hwnd: Option<HWND>,
    pin_manager: PinManager,
    ai_panels: Vec<HWND>,
    last_capture_ms: Option<f64>,
}

thread_local! {
    static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

pub fn run() -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let _guard = match SingleInstanceGuard::acquire() {
        Some(g) => g,
        None => {
            show_info_box(
                HWND::default(),
                "PicoPin",
                "PicoPin 已在系统托盘中运行（按 F1 截屏，F3 贴图，Shift+F3 历史回溯）。",
            );
            return Ok(());
        }
    };

    let (config, config_path) = AppConfig::load_or_init();
    TASKBAR_CREATED_MSG.store(register_taskbar_created_msg(), Ordering::Relaxed);
    let hwnd = create_controller_window()?;

    let mut hotkeys = HotkeyManager::new(hwnd);
    let warnings = register_configured_hotkeys(&mut hotkeys, &config);

    let tray = TrayIcon::create(hwnd, &config.hotkeys.capture, &config.hotkeys.pin)?;
    if !warnings.is_empty() {
        tray.show_balloon("PicoPin 热键提示", &warnings.join("\n"));
    }
    notify_shell_icon_refresh();

    APP_STATE.with(|slot| {
        *slot.borrow_mut() = Some(AppState {
            hwnd,
            config,
            config_path,
            tray: Some(tray),
            hotkeys,
            overlay_hwnd: None,
            longshot_hwnd: None,
            history_hwnd: None,
            settings_hwnd: None,
            pin_manager: PinManager::default(),
            ai_panels: Vec::new(),
            last_capture_ms: None,
        });
    });

    trim_working_set();

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN && msg.wParam.0 as u16 == VK_ESCAPE.0 {
                let root = GetAncestor(msg.hwnd, GA_ROOT);
                let close_on_esc = APP_STATE.with(|slot| {
                    slot.borrow().as_ref().is_some_and(|st| {
                        st.ai_panels.contains(&root)
                            || st.history_hwnd == Some(root)
                            || (st.settings_hwnd == Some(root) && !is_hotkey_recording())
                    })
                });
                if close_on_esc {
                    let _ = PostMessageW(root, WM_CLOSE, WPARAM(0), LPARAM(0));
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let shutdown_state = APP_STATE.with(|slot| slot.borrow_mut().take());
    if let Some(mut st) = shutdown_state {
        if let Some(ls) = st.longshot_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(ls);
            }
        }
        if let Some(h) = st.history_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        if let Some(s) = st.settings_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(s);
            }
        }
        for panel in st.ai_panels.drain(..) {
            unsafe {
                let _ = DestroyWindow(panel);
            }
        }
        for pin_hwnd in st.pin_manager.take_all_hwnds() {
            unsafe {
                let _ = DestroyWindow(pin_hwnd);
            }
        }
        st.hotkeys.unregister_all();
        st.tray.take();
        unsafe {
            let _ = DestroyWindow(st.hwnd);
        }
    }

    Ok(())
}

fn register_configured_hotkeys(hotkeys: &mut HotkeyManager, config: &AppConfig) -> Vec<String> {
    hotkeys.unregister_all();
    let mut warnings = Vec::new();
    let entries = [
        (HOTKEY_ID_CAPTURE, "截屏", config.hotkeys.capture.as_str()),
        (HOTKEY_ID_PIN, "贴图", config.hotkeys.pin.as_str()),
        (
            HOTKEY_ID_HISTORY,
            "历史回溯",
            config.hotkeys.history.as_str(),
        ),
    ];
    for (id, name, raw) in entries {
        let spec_str = raw.trim();
        if spec_str.is_empty() {
            continue;
        }
        match HotkeySpec::parse(spec_str) {
            Ok(spec) => {
                if let Err(e) = hotkeys.register(id, spec) {
                    warnings.push(format!("{name}快捷键 {spec_str} 注册失败: {e}"));
                }
            }
            Err(e) => warnings.push(format!("{name}快捷键配置无效: {e}")),
        }
    }
    warnings
}

pub fn print_self_check() {
    let (config, path) = AppConfig::load_or_init();
    trim_working_set();
    let mem = query_memory_stats();
    println!(
        "PicoPin v{} self-check OK\n  config       : {}\n  hotkeys      : capture={}, pin={}, history={}\n  history      : enabled={}, max_items={}\n  ai.model     : {} ({})\n  working_set  : {:.2} MB\n  private_mem  : {:.2} MB",
        env!("CARGO_PKG_VERSION"),
        path.display(),
        config.hotkeys.capture,
        config.hotkeys.pin,
        config.hotkeys.history,
        config.history.enabled,
        config.history.max_items,
        config.ai.model,
        config.ai.base_url,
        mem.working_set_mb(),
        mem.private_mb(),
    );
}

pub fn run_memory_benchmark() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let _ = AppConfig::load_or_init();
    // Warm up GDI/shcore once (simulating resident tray daemon), then trim to idle state.
    if let Ok(warmup) = capture_virtual_screen(false) {
        drop(warmup);
    }
    trim_working_set();
    let idle = query_memory_stats();

    let mut pins = Vec::with_capacity(10);
    let (capture_label, after_capture) = match capture_virtual_screen(true) {
        Ok(screen) => {
            let stats = query_memory_stats();
            let sw = screen.width() as i32;
            let sh = screen.height() as i32;
            for i in 0..10 {
                let ox = (i * 40) % (sw - 600).max(1);
                let oy = (i * 30) % (sh - 400).max(1);
                if let Some(crop) = screen.surface.crop_to_bitmap(Rect::new(ox, oy, 600, 400)) {
                    pins.push(crop);
                }
            }
            let label = format!(
                "{}x{} zero-copy DIB in {:.1} ms ({} windows, {} monitors)",
                screen.width(),
                screen.height(),
                screen.capture_ms,
                screen.window_rects.len(),
                screen.monitors.len(),
            );
            drop(screen);
            (label, stats)
        }
        Err(e) => {
            let synthetic = Bitmap::new(3840, 2160, vec![128u8; 3840 * 2160 * 4]).unwrap();
            let stats = query_memory_stats();
            for i in 0..10 {
                let ox = (i * 40) % (3840 - 600);
                let oy = (i * 30) % (2160 - 400);
                if let Some(crop) = synthetic.crop(Rect::new(ox, oy, 600, 400)) {
                    pins.push(crop);
                }
            }
            drop(synthetic);
            (format!("3840x2160 synthetic fallback ({e})"), stats)
        }
    };
    let pin_bytes: usize = pins.iter().map(Bitmap::byte_len).sum();
    trim_working_set();
    let with_10_pins = query_memory_stats();

    pins.clear();
    drop(pins);
    trim_working_set();
    let after_close = query_memory_stats();

    println!(
        "PicoPin v{} Memory & Capture Benchmark\n\
         --------------------------------------------------------\n\
         Capture       : {}\n\
         1. Idle       : WorkingSet = {:5.2} MB | Private = {:5.2} MB\n\
         2. Full Frame : WorkingSet = {:5.2} MB | Private = {:5.2} MB\n\
         3. 10 Pins    : WorkingSet = {:5.2} MB | Private = {:5.2} MB (raw pin pixels = {:.2} MB)\n\
         4. After Drop : WorkingSet = {:5.2} MB | Private = {:5.2} MB",
        env!("CARGO_PKG_VERSION"),
        capture_label,
        idle.working_set_mb(),
        idle.private_mb(),
        after_capture.working_set_mb(),
        after_capture.private_mb(),
        with_10_pins.working_set_mb(),
        with_10_pins.private_mb(),
        pin_bytes as f64 / (1024.0 * 1024.0),
        after_close.working_set_mb(),
        after_close.private_mb(),
    );
}

fn create_controller_window() -> Result<HWND, String> {
    let class_name = to_wide_null(CONTROLLER_CLASS);
    let hinst = current_module();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(controller_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW failed for controller window".to_string());
        }
        let title = to_wide_null("PicoPin");
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("CreateWindowExW failed: {e}"))
    }
}

unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_ID_CAPTURE => handle_trigger_capture(),
                HOTKEY_ID_PIN => handle_trigger_pin_clipboard(hwnd),
                HOTKEY_ID_HISTORY => handle_open_history(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_RBUTTONUP => {
                    // Snapshot menu strings and release `APP_STATE` borrow BEFORE calling
                    // `SetForegroundWindow` / `TrackPopupMenu` (which dispatch re-entrant messages!).
                    let menu_ctx = APP_STATE.with(|slot| {
                        slot.borrow().as_ref().and_then(|st| {
                            st.tray.as_ref().map(|_| {
                                (
                                    st.config.hotkeys.capture.clone(),
                                    st.config.hotkeys.pin.clone(),
                                    st.config.hotkeys.history.clone(),
                                    st.pin_manager.active_count(),
                                )
                            })
                        })
                    });
                    if let Some((cap, pin, hist, count)) = menu_ctx {
                        show_tray_context_menu(hwnd, &cap, &pin, &hist, count);
                    }
                }
                WM_LBUTTONDBLCLK => handle_trigger_capture(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_CAPTURE_OUTCOME => {
            let ptr = lparam.0 as *mut CaptureOutcome;
            if !ptr.is_null() {
                let outcome = unsafe { *Box::from_raw(ptr) };
                handle_capture_outcome(hwnd, outcome);
            }
            LRESULT(0)
        }
        WM_APP_LONGSHOT_DONE => {
            let ptr = lparam.0 as *mut LongShotOutcome;
            if !ptr.is_null() {
                let outcome = unsafe { *Box::from_raw(ptr) };
                handle_longshot_outcome(hwnd, outcome);
            }
            LRESULT(0)
        }
        WM_APP_PIN_CLOSED => {
            let closed_hwnd = HWND(wparam.0 as *mut std::ffi::c_void);
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.pin_manager.on_pin_closed(closed_hwnd);
                }
            });
            trim_working_set();
            LRESULT(0)
        }
        WM_APP_PIN_CLOSE_ALL => {
            close_all_pins();
            LRESULT(0)
        }
        WM_APP_PIN_TOAST => {
            let ptr = lparam.0 as *mut PinToastPayload;
            if !ptr.is_null() {
                let payload = unsafe { *Box::from_raw(ptr) };
                show_tray_balloon(&payload.title, &payload.message);
            }
            LRESULT(0)
        }
        WM_APP_PIN_AI_REQUEST => {
            let ptr = lparam.0 as *mut PinAiPayload;
            if !ptr.is_null() {
                let payload = unsafe { *Box::from_raw(ptr) };
                launch_ai_panel(hwnd, payload.bitmap, payload.anchor_rect);
            }
            LRESULT(0)
        }
        WM_APP_PIN_TRANSLATE_REQUEST => {
            let ptr = lparam.0 as *mut PinAiPayload;
            if !ptr.is_null() {
                let payload = unsafe { *Box::from_raw(ptr) };
                launch_translate_panel(hwnd, payload.bitmap, payload.anchor_rect);
            }
            LRESULT(0)
        }
        WM_APP_AI_PANEL_CLOSED => {
            let closed_hwnd = HWND(wparam.0 as *mut std::ffi::c_void);
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.ai_panels.retain(|&h| h != closed_hwnd);
                }
            });
            trim_working_set();
            LRESULT(0)
        }
        WM_APP_HISTORY_CLOSED => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.history_hwnd = None;
                }
            });
            trim_working_set();
            LRESULT(0)
        }
        WM_APP_HISTORY_PIN => {
            let ptr = lparam.0 as *mut HistoryActionPayload;
            if !ptr.is_null() {
                let payload = unsafe { *Box::from_raw(ptr) };
                spawn_pin_window(
                    hwnd,
                    payload.bitmap,
                    (payload.anchor_rect.x, payload.anchor_rect.y),
                    PinInitMode::Normal,
                );
            }
            LRESULT(0)
        }
        WM_APP_HISTORY_AI => {
            let ptr = lparam.0 as *mut HistoryActionPayload;
            if !ptr.is_null() {
                let payload = unsafe { *Box::from_raw(ptr) };
                launch_ai_panel(hwnd, payload.bitmap, payload.anchor_rect);
            }
            LRESULT(0)
        }
        WM_APP_SETTINGS_CLOSED => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.settings_hwnd = None;
                }
            });
            trim_working_set();
            LRESULT(0)
        }
        WM_APP_CONFIG_SAVED => {
            reload_runtime_config();
            LRESULT(0)
        }
        WM_APP_HOTKEYS_SUSPEND => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.hotkeys.unregister_all();
                }
            });
            LRESULT(0)
        }
        WM_APP_HOTKEYS_RESUME => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    let _ = register_configured_hotkeys(&mut st.hotkeys, &st.config);
                }
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                MENU_CAPTURE => handle_trigger_capture(),
                MENU_PIN_CLIPBOARD => handle_trigger_pin_clipboard(hwnd),
                MENU_HISTORY => handle_open_history(hwnd),
                MENU_CLOSE_ALL_PINS => close_all_pins(),
                MENU_SETTINGS => handle_open_settings(hwnd),
                MENU_OPEN_CONFIG => {
                    let path = APP_STATE
                        .with(|slot| slot.borrow().as_ref().map(|st| st.config_path.clone()));
                    if let Some(p) = path {
                        open_path_in_shell(&p);
                    }
                }
                MENU_MEMORY_STATS => show_memory_dialog(hwnd),
                MENU_EXIT => unsafe {
                    PostQuitMessage(0);
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => {
            let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
            if tb_msg != 0 && msg == tb_msg {
                APP_STATE.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut()
                        && let Some(st) = borrow.as_mut()
                    {
                        let cap = st.config.hotkeys.capture.clone();
                        let pin = st.config.hotkeys.pin.clone();
                        if let Some(ref mut tray) = st.tray {
                            tray.recreate(&cap, &pin);
                        }
                    }
                });
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

fn reload_runtime_config() {
    let new_cfg = AppConfig::reload_from_disk();
    let warnings = APP_STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return Vec::new();
        };
        let warns = register_configured_hotkeys(&mut st.hotkeys, &new_cfg);
        if let Some(ref tray) = st.tray {
            tray.update_tooltip(&new_cfg.hotkeys.capture, &new_cfg.hotkeys.pin);
        }
        st.config = new_cfg;
        warns
    });
    if warnings.is_empty() {
        show_tray_balloon(
            "PicoPin 设置已生效",
            "快捷键、历史缓存与 AI 配置已完成热重载。",
        );
    } else {
        show_tray_balloon("PicoPin 热键提示", &warnings.join("\n"));
    }
}

fn record_history_if_enabled(bmp: &Bitmap) {
    let (enabled, max_items) = APP_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| (st.config.history.enabled, st.config.history.max_items))
            .unwrap_or((false, 0))
    });
    if enabled && max_items > 0 {
        history::record_async(bmp.clone(), enabled, max_items);
    }
}

fn handle_trigger_capture() {
    let params = APP_STATE.with(|slot| {
        let borrow = slot.borrow();
        let st = borrow.as_ref()?;
        if st.overlay_hwnd.is_some() || st.longshot_hwnd.is_some() {
            return None;
        }
        Some((
            st.hwnd,
            st.config.capture.window_snap,
            ColorFormat::parse(&st.config.capture.color_format),
        ))
    });

    let Some((controller_hwnd, window_snap, color_format)) = params else {
        return;
    };

    let screen = match capture_virtual_screen(window_snap) {
        Ok(s) => s,
        Err(e) => {
            show_tray_balloon("PicoPin 截屏失败", &e);
            return;
        }
    };
    let capture_ms = screen.capture_ms;

    match open_overlay(controller_hwnd, screen, window_snap, color_format) {
        Ok(ov_hwnd) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.overlay_hwnd = Some(ov_hwnd);
                    st.last_capture_ms = Some(capture_ms);
                }
            });
        }
        Err(e) => {
            show_tray_balloon("PicoPin 截屏窗口创建失败", &e);
            trim_working_set();
        }
    }
}

fn handle_capture_outcome(hwnd: HWND, outcome: CaptureOutcome) {
    APP_STATE.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.overlay_hwnd = None;
        }
    });

    match outcome {
        CaptureOutcome::Cancel => {}
        CaptureOutcome::CopyBitmap(bmp) => {
            record_history_if_enabled(&bmp);
            if let Err(e) = copy_bitmap_to_clipboard(hwnd, &bmp) {
                show_tray_balloon("复制截图失败", &e);
            }
            drop(bmp);
        }
        CaptureOutcome::SaveBitmap(bmp) => {
            record_history_if_enabled(&bmp);
            match save_png_with_dialog(hwnd, &bmp) {
                Ok(Some(path)) => {
                    show_tray_balloon("截图已保存", &path.display().to_string());
                }
                Ok(None) => {}
                Err(e) => show_tray_balloon("保存截图失败", &e),
            }
            drop(bmp);
        }
        CaptureOutcome::CopyColor(text) => match copy_text_to_clipboard(hwnd, &text) {
            Ok(()) => show_tray_balloon("已复制色值", &text),
            Err(e) => show_tray_balloon("复制色值失败", &e),
        },
        CaptureOutcome::PinBitmap {
            bitmap,
            screen_rect,
        } => {
            record_history_if_enabled(&bitmap);
            spawn_pin_window(
                hwnd,
                bitmap,
                (screen_rect.x, screen_rect.y),
                PinInitMode::Normal,
            );
        }
        CaptureOutcome::OcrBitmap {
            bitmap,
            screen_rect,
        } => {
            record_history_if_enabled(&bitmap);
            spawn_pin_window(
                hwnd,
                bitmap,
                (screen_rect.x, screen_rect.y),
                PinInitMode::AutoOcr,
            );
        }
        CaptureOutcome::TranslateBitmap {
            bitmap,
            screen_rect,
        } => {
            record_history_if_enabled(&bitmap);
            spawn_pin_window(
                hwnd,
                bitmap,
                (screen_rect.x, screen_rect.y),
                PinInitMode::AutoTranslate,
            );
        }
        CaptureOutcome::AiAnalyze {
            bitmap,
            screen_rect,
        } => {
            record_history_if_enabled(&bitmap);
            launch_ai_panel(hwnd, bitmap, screen_rect);
        }
        CaptureOutcome::StartLongShot { screen_rect } => {
            launch_longshot_session(hwnd, screen_rect);
            return;
        }
    }

    trim_working_set();
}

fn launch_longshot_session(controller_hwnd: HWND, screen_rect: Rect) {
    match open_longshot_session(controller_hwnd, screen_rect) {
        Ok(hud_hwnd) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.longshot_hwnd = Some(hud_hwnd);
                }
            });
        }
        Err(e) => {
            show_tray_balloon("启动截长图失败", &e);
            trim_working_set();
        }
    }
}

fn handle_longshot_outcome(hwnd: HWND, outcome: LongShotOutcome) {
    APP_STATE.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.longshot_hwnd = None;
        }
    });

    match outcome {
        LongShotOutcome::Cancel => {}
        LongShotOutcome::Copy(bmp) => {
            let (w, h) = (bmp.width, bmp.height);
            record_history_if_enabled(&bmp);
            match copy_bitmap_to_clipboard(hwnd, &bmp) {
                Ok(()) => show_tray_balloon("长截图已复制", &format!("尺寸：{w} × {h} px")),
                Err(e) => show_tray_balloon("复制长截图失败", &e),
            }
            drop(bmp);
        }
        LongShotOutcome::Save(bmp) => {
            record_history_if_enabled(&bmp);
            match save_png_with_dialog(hwnd, &bmp) {
                Ok(Some(path)) => show_tray_balloon("长截图已保存", &path.display().to_string()),
                Ok(None) => {}
                Err(e) => show_tray_balloon("保存长截图失败", &e),
            }
            drop(bmp);
        }
        LongShotOutcome::Pin {
            bitmap,
            screen_rect,
        } => {
            record_history_if_enabled(&bitmap);
            spawn_pin_window(
                hwnd,
                bitmap,
                (screen_rect.x, screen_rect.y),
                PinInitMode::Normal,
            );
        }
        LongShotOutcome::AiAnalyze {
            bitmap,
            screen_rect,
        } => {
            record_history_if_enabled(&bitmap);
            launch_ai_panel(hwnd, bitmap, screen_rect);
        }
    }

    trim_working_set();
}

fn handle_open_history(controller_hwnd: HWND) {
    let existing = APP_STATE.with(|slot| slot.borrow().as_ref().and_then(|st| st.history_hwnd));
    if let Some(h) = existing {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    match open_history_window(controller_hwnd) {
        Ok(h) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.history_hwnd = Some(h);
                }
            });
        }
        Err(e) => show_tray_balloon("打开历史窗口失败", &e),
    }
}

fn handle_open_settings(controller_hwnd: HWND) {
    let (existing, initial_registered) = APP_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| {
                (
                    st.settings_hwnd,
                    [
                        st.hotkeys.is_registered(HOTKEY_ID_CAPTURE),
                        st.hotkeys.is_registered(HOTKEY_ID_PIN),
                        st.hotkeys.is_registered(HOTKEY_ID_HISTORY),
                    ],
                )
            })
            .unwrap_or((None, [false; 3]))
    });
    if let Some(h) = existing {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    match open_settings_window(controller_hwnd, initial_registered) {
        Ok(h) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.settings_hwnd = Some(h);
                }
            });
        }
        Err(e) => show_tray_balloon("打开设置窗口失败", &e),
    }
}

fn launch_ai_panel(controller_hwnd: HWND, bitmap: Bitmap, anchor_rect: Rect) {
    match open_ai_panel(controller_hwnd, bitmap, anchor_rect) {
        Ok(panel_hwnd) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.ai_panels.push(panel_hwnd);
                }
            });
        }
        Err(e) => {
            show_tray_balloon("打开 AI 视觉解析失败", &e);
        }
    }
}

fn launch_translate_panel(controller_hwnd: HWND, bitmap: Bitmap, anchor_rect: Rect) {
    match open_translate_panel(controller_hwnd, bitmap, anchor_rect) {
        Ok(panel_hwnd) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.ai_panels.push(panel_hwnd);
                }
            });
        }
        Err(e) => {
            show_tray_balloon("打开截图翻译失败", &e);
        }
    }
}

fn handle_trigger_pin_clipboard(hwnd: HWND) {
    match read_bitmap_from_clipboard(hwnd) {
        Ok(Some(bmp)) => {
            record_history_if_enabled(&bmp);
            let mut cur = POINT::default();
            let pos = if unsafe { GetCursorPos(&mut cur).is_ok() } {
                (
                    cur.x - (bmp.width as i32) / 2,
                    cur.y - (bmp.height as i32) / 2,
                )
            } else {
                (120, 120)
            };
            spawn_pin_window(hwnd, bmp, pos, PinInitMode::Normal);
        }
        Ok(None) => {
            show_tray_balloon(
                "PicoPin 贴图",
                "剪贴板中没有图片，请先按 F1 截屏或复制图片。",
            );
        }
        Err(e) => {
            show_tray_balloon("读取剪贴板图片失败", &e);
        }
    }
}

fn spawn_pin_window(
    controller_hwnd: HWND,
    bitmap: Bitmap,
    pos: (i32, i32),
    init_mode: PinInitMode,
) {
    let pin_opts = APP_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| (st.config.pin.default_opacity, st.config.pin.show_border))
    });
    let Some((default_opacity, show_border)) = pin_opts else {
        return;
    };

    match create_pin_window(
        controller_hwnd,
        bitmap,
        pos,
        default_opacity,
        show_border,
        init_mode,
    ) {
        Ok(entry) => {
            APP_STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.pin_manager.register(entry);
                }
            });
        }
        Err(e) => {
            show_tray_balloon("创建贴图窗口失败", &e);
        }
    }
}

fn close_all_pins() {
    let hwnds = APP_STATE.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .map(|st| st.pin_manager.take_all_hwnds())
            .unwrap_or_default()
    });
    for h in hwnds {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
    trim_working_set();
}

fn show_tray_balloon(title: &str, msg: &str) {
    APP_STATE.with(|slot| {
        if let Some(st) = slot.borrow().as_ref()
            && let Some(tray) = st.tray.as_ref()
        {
            tray.show_balloon(title, msg);
        }
    });
}

fn show_memory_dialog(owner: HWND) {
    let mem = query_memory_stats();
    let hist_count = history::list_entries().len();
    let (cfg_path, capture_info, pin_count, pin_mb, ai_count) = APP_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| {
                let cap = st
                    .last_capture_ms
                    .map(|ms| format!("{ms:.1} ms"))
                    .unwrap_or_else(|| "尚未截屏".to_string());
                let count = st.pin_manager.active_count();
                let mb = st.pin_manager.total_bitmap_bytes() as f64 / (1024.0 * 1024.0);
                (
                    st.config_path.display().to_string(),
                    cap,
                    count,
                    mb,
                    st.ai_panels.len(),
                )
            })
            .unwrap_or_default()
    });
    let body = format!(
        "PicoPin v{}\n\n工作集内存 (Working Set): {:.2} MB\n专用内存 (Private Bytes): {:.2} MB\n最近截屏采集耗时: {}\n活动贴图数量: {} 个（位图净占 {:.2} MB）\n打开的 AI 浮窗: {} 个\n磁盘历史缓存: {} 条（内存占用 0 MB）\n\n便携配置路径:\n{}",
        env!("CARGO_PKG_VERSION"),
        mem.working_set_mb(),
        mem.private_mb(),
        capture_info,
        pin_count,
        pin_mb,
        ai_count,
        hist_count,
        cfg_path,
    );
    show_info_box(owner, "PicoPin 内存统计", &body);
}

pub fn report_fatal(err: &str) {
    show_error_box(HWND::default(), "PicoPin 启动失败", err);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsWindow, PM_REMOVE, PeekMessageW, SendMessageW, WM_ACTIVATEAPP,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    #[test]
    fn controller_survives_reentrant_messages_and_pin_drag_plus_dblclk_close() {
        let hwnd = create_controller_window().expect("controller window");
        APP_STATE.with(|slot| {
            *slot.borrow_mut() = Some(AppState {
                hwnd,
                config: AppConfig::default(),
                config_path: PathBuf::from("picopin.toml"),
                tray: None,
                hotkeys: HotkeyManager::new(hwnd),
                overlay_hwnd: None,
                longshot_hwnd: None,
                history_hwnd: None,
                settings_hwnd: None,
                pin_manager: PinManager::default(),
                ai_panels: Vec::new(),
                last_capture_ms: None,
            });
        });

        // 1. Simulate synchronous re-entrant Win32 message (`WM_ACTIVATEAPP`) while `APP_STATE`
        //    is borrowed (exact trigger of the former v0.3.0 tray right-click & pin spawn crash!).
        APP_STATE.with(|slot| {
            let _guard = slot.borrow();
            unsafe {
                let _ = SendMessageW(hwnd, WM_ACTIVATEAPP, WPARAM(1), LPARAM(0));
            }
        });

        // 2. Spawn a real Pin window via `spawn_pin_window`, verify it registers & stays alive,
        //    simulate mouse drag (`WM_LBUTTONDOWN` + `WM_MOUSEMOVE` + `WM_LBUTTONUP`), and
        //    double-click (`WM_LBUTTONDBLCLK`) to close cleanly without `&mut` aliasing UB or crash!
        let bmp = Bitmap::new(120, 80, vec![220u8; 120 * 80 * 4]).unwrap();
        spawn_pin_window(hwnd, bmp, (200, 180), PinInitMode::Normal);

        let pin_hwnd = APP_STATE
            .with(|slot| {
                let borrow = slot.borrow();
                let st = borrow.as_ref().unwrap();
                assert_eq!(st.pin_manager.active_count(), 1);
                st.pin_manager.first_hwnd()
            })
            .expect("pin hwnd registered");

        unsafe {
            assert!(IsWindow(pin_hwnd).as_bool());
            let mut wr = RECT::default();
            assert!(GetWindowRect(pin_hwnd, &mut wr).is_ok());

            // Simulate drag press + move + release, then double-click to close
            let _ = SendMessageW(pin_hwnd, WM_LBUTTONDOWN, WPARAM(1), LPARAM((10 << 16) | 10));
            let _ = SendMessageW(pin_hwnd, WM_MOUSEMOVE, WPARAM(1), LPARAM((25 << 16) | 30));
            let _ = SendMessageW(pin_hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM((25 << 16) | 30));
            let _ = SendMessageW(
                pin_hwnd,
                WM_LBUTTONDBLCLK,
                WPARAM(1),
                LPARAM((10 << 16) | 10),
            );
            assert!(!IsWindow(pin_hwnd).as_bool());

            // Pump posted `WM_APP_PIN_CLOSED` message and verify `PinManager` reclaimed the slot
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let remaining = APP_STATE.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|st| st.pin_manager.active_count())
                .unwrap_or(99)
        });
        assert_eq!(remaining, 0);

        let taken = APP_STATE.with(|slot| slot.borrow_mut().take());
        drop(taken);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
