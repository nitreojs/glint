//! HTTP transport used by uploaders and update checks.

#[cfg(windows)]
pub mod http;
#[cfg(windows)]
pub mod proxy;
