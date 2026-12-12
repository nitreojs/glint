use std::sync::atomic::{AtomicBool, AtomicU32};

#[cfg(windows)]
mod local;
#[cfg(windows)]
mod windows;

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
