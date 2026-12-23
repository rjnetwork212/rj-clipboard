//! RJ Clipboard: clipboard history manager. The core is shared; Linux has its own
//! window and daemon here, macOS has the app in `macos/`.
pub mod compose;
pub mod config;
#[cfg(target_os = "linux")]
pub mod daemon;
#[cfg(target_os = "linux")]
pub mod hotkey;
pub mod ipc;
#[cfg(target_os = "linux")]
pub mod paste;
pub mod store;
pub mod sync;
pub mod transform;
#[cfg(target_os = "linux")]
pub mod ui;
#[cfg(target_os = "linux")]
pub mod x11;
