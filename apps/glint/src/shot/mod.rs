pub(crate) mod editor;
#[cfg(windows)]
pub(crate) mod pin;
#[cfg(windows)]
pub(crate) mod read;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{Shot, deliver};

/// A cursor image as premultiplied 0xAARRGGBB rows, and its hotspot.
#[derive(Debug, Default)]
pub(crate) struct CursorImage {
    pub w: i32,
    pub h: i32,
    pub hot: (i32, i32),
    pub px: Vec<u32>,
}
