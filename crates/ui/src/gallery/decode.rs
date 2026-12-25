//! Off-thread picture and thumbnail decoding. Only Windows (WIC) needs COM.

#[cfg(any(target_os = "macos", target_os = "linux"))]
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct Decoder;

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Decoder {
    pub fn new() -> Result<Self, String> {
        Ok(Self)
    }

    pub fn file(&self, path: &Path, fit: impl FnOnce(u32, u32) -> (u32, u32)) -> Result<(Pixels, (u32, u32)), String> {
        // The JPEG decoder buffers the compressed input before applying its allocation limit.
        #[cfg(target_os = "linux")]
        if std::fs::metadata(path).map_err(|error| error.to_string())?.len() > 128 * 1024 * 1024 {
            return Err("image file exceeds 128 MiB".into());
        }
        let reader = image::ImageReader::open(path).map_err(|error| error.to_string())?;
        Self::decode(reader).map(|image| Self::scaled(image, fit))
    }

    pub fn memory(&self, bytes: &[u8]) -> Result<Pixels, String> {
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|error| error.to_string())?;
        Self::decode(reader).map(|image| Self::scaled(image, |w, h| (w, h)).0)
    }

    fn decode(reader: image::ImageReader<impl std::io::BufRead + std::io::Seek>) -> Result<image::DynamicImage, String> {
        #[cfg(target_os = "linux")]
        let reader = {
            if !matches!(reader.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
                return Err("expected a png or jpeg".into());
            }
            // Each thumbnail worker decodes the original before shrinking it.
            let mut reader = reader;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(16_384);
            limits.max_image_height = Some(16_384);
            limits.max_alloc = Some(128 * 1024 * 1024);
            reader.limits(limits);
            reader
        };
        reader.decode().map_err(|error| error.to_string())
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn oversized_png_is_rejected_before_scaling() {
        let path = std::env::temp_dir().join(format!("glint-wide-{}.png", std::process::id()));
        image::GrayImage::new(16_385, 1).save(&path).unwrap();
        let decoder = Decoder::new().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let result = decoder.file(&path, |_, _| (1, 1));
        std::fs::remove_file(path).unwrap();
        assert!(result.is_err());
        assert!(decoder.memory(&bytes).is_err());
    }

    #[test]
    fn oversized_input_is_rejected_even_for_a_tiny_image() {
        let path = std::env::temp_dir().join(format!("glint-large-{}.png", std::process::id()));
        image::GrayImage::new(1, 1).save(&path).unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(128 * 1024 * 1024 + 1).unwrap();
        let result = Decoder::new().unwrap().file(&path, |w, h| (w, h));
        std::fs::remove_file(path).unwrap();
        assert!(result.is_err());
    }

    #[test]
    fn jpeg_preview_keeps_native_size_and_bgra_order() {
        let path = std::env::temp_dir().join(format!("glint-preview-{}.jpg", std::process::id()));
        image::RgbImage::from_pixel(8, 4, image::Rgb([255, 0, 0])).save(&path).unwrap();
        let (pixels, native) = Decoder::new().unwrap().file(&path, |_, _| (2, 1)).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(native, (8, 4));
        assert_eq!((pixels.w, pixels.h), (2, 1));
        assert!(pixels.bgra[0] < 5 && pixels.bgra[2] > 250);
        assert!(!pixels.alpha());
    }
}
