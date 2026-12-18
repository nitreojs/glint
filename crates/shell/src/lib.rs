//! What a Windows tray app of ours is made of, shared by glint and afterglow: the hidden main
//! window and its message loop, one instance at a time, the notification-area icon and its
//! menu, global hotkeys, launch at sign-in, the log file, monitors and local time, the clipboard,
//! reading text in pictures, dragging files out, HTTP, updating itself, and what glint and afterglow say to each other.

#[cfg(windows)]
pub mod afterglow;
#[cfg(windows)]
pub mod autostart;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod drag;
#[cfg(windows)]
pub mod explorer;
#[cfg(windows)]
pub mod file_menu;
pub mod files;
#[cfg(windows)]
pub mod gfx;
#[cfg(windows)]
pub mod hotkey;
#[cfg(windows)]
pub mod icon;
#[cfg(windows)]
pub mod identity;
#[cfg(windows)]
pub mod indexing;
#[cfg(windows)]
pub mod instance;
pub mod log;
#[cfg(windows)]
pub mod menu;
#[cfg(windows)]
pub mod monitors;
pub mod net;
#[cfg(windows)]
pub mod ocr;
#[cfg(windows)]
pub mod paste;
#[cfg(windows)]
pub mod start_menu;
#[cfg(windows)]
pub mod time;
#[cfg(unix)]
#[path = "time/unix.rs"]
pub mod time;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod update;
#[cfg(windows)]
pub mod window;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
pub mod linux;
