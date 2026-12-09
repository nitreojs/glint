//! Pictures off the UI thread: WIC reads screenshots and gifs' first frames, scaled while it
//! decodes, and the thumbnail cache's files. The calling thread needs COM.

#[cfg(target_os = "macos")]
use std::path::Path;

use eframe::egui::{Color32, ColorImage};
#[cfg(windows)]
pub(super) use windows_decode::Wic as Decoder;

/// Straight-alpha BGRA rows.
pub(super) struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

impl Pixels {
    pub fn alpha(&self) -> bool {
        self.bgra.chunks_exact(4).any(|p| p[3] != 255)
    }

    pub fn image(&self) -> ColorImage {
        let px = self.bgra.chunks_exact(4).map(|p| Color32::from_rgba_unmultiplied(p[2], p[1], p[0], p[3])).collect();
        ColorImage::new([self.w as usize, self.h as usize], px)
    }

    /// As 0xAARRGGBB, what the encoder and the clipboard take.
    #[cfg(windows)]
    pub fn argb(&self) -> Vec<u32> {
        self.bgra.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect()
    }

    /// Frames decoded as BGRX (a video's): the fourth byte is padding.
    #[cfg(windows)]
    pub fn opaque(w: u32, h: u32, mut bgrx: Vec<u8>) -> Pixels {
        bgrx.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        Pixels { w, h, bgra: bgrx }
    }
}

#[cfg(windows)]
#[path = "wic.rs"]
mod windows_decode;

#[cfg(target_os = "macos")]
pub(super) struct Decoder;

#[cfg(target_os = "macos")]
impl Decoder {
    pub fn new() -> Result<Self, String> {
        Ok(Self)
    }

    pub fn file(&self, path: &Path, fit: impl FnOnce(u32, u32) -> (u32, u32)) -> Result<(Pixels, (u32, u32)), String> {
        image::open(path).map(|image| Self::scaled(image, fit)).map_err(|error| error.to_string())
    }

    pub fn memory(&self, bytes: &[u8]) -> Result<Pixels, String> {
        image::load_from_memory(bytes).map(|image| Self::scaled(image, |w, h| (w, h)).0).map_err(|error| error.to_string())
    }

    fn scaled(image: image::DynamicImage, fit: impl FnOnce(u32, u32) -> (u32, u32)) -> (Pixels, (u32, u32)) {
        let size = (image.width(), image.height());
        let (w, h) = fit(size.0, size.1);
        let image = if (w, h) == size { image } else { image.resize_exact(w, h, image::imageops::FilterType::Triangle) };
        let mut bgra = image.into_rgba8().into_raw();
        for p in bgra.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        (Pixels { w, h, bgra }, size)
    }
}
