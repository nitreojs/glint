//! Pictures off the UI thread: WIC reads screenshots and gifs' first frames, scaled while it
//! decodes, and the thumbnail cache's files. The calling thread needs COM.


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
