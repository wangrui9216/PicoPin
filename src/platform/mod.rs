//! Platform abstraction boundary. Currently implemented natively on Windows;
//! kept isolated so future macOS/Linux backends can plug in cleanly.

#[cfg(windows)]
pub mod windows;
