#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod clip;
#[cfg(windows)]
pub mod gallery;
#[cfg(windows)]
mod indicator;
#[cfg(windows)]
mod picker;
mod output;
pub mod platform;
#[cfg(windows)]
pub mod settings;
#[cfg(windows)]
mod shot;
#[cfg(windows)]
mod upload;

#[cfg(target_os = "macos")]
#[path = "platform/macos/mod.rs"]
pub mod macos;
