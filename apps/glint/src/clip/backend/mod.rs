use std::sync::atomic::{AtomicBool, AtomicU32};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod local;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub(super) use macos::*;
#[cfg(windows)]
pub(super) use local::local_file;

#[cfg(windows)]
pub(super) use windows::*;

pub(crate) struct Progress<'a> {
    pub permille: &'a AtomicU32,
    pub cancel: &'a AtomicBool,
}

pub(crate) trait Rows {
    fn row(&self, y: usize) -> &[u8];
}
