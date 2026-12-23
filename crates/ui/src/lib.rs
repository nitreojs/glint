#[cfg(windows)]
pub mod audio;
#[cfg(windows)]
pub mod capture;
#[cfg(any(windows, target_os = "macos"))]
pub mod diagnostics;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod gallery;
pub mod launch;
pub mod naming;
pub mod screenshot;
pub mod settings;
pub mod theme;
#[cfg(windows)]
pub mod updates;
pub mod widgets;
#[cfg(windows)]
pub mod window;
