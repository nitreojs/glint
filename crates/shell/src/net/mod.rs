//! HTTP transport used by uploaders and update checks.

#[cfg(target_os = "macos")]
#[path = "../macos/http.rs"]
pub mod http;
#[cfg(windows)]
pub mod http;
#[cfg(windows)]
pub mod proxy;
