#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod app;
mod config;
mod geometry;
mod history;
mod ocr;
mod platform;
mod stitch;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--bench-mem") {
        attach_parent_console_if_needed();
        app::run_memory_benchmark();
        return;
    }
    if args.iter().any(|a| a == "--self-check" || a == "--version") {
        attach_parent_console_if_needed();
        app::print_self_check();
        return;
    }

    if let Err(err) = app::run() {
        app::report_fatal(&err);
    }
}

#[cfg(windows)]
fn attach_parent_console_if_needed() {
    #[cfg(not(debug_assertions))]
    unsafe {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
