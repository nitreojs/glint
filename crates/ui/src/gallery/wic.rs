use std::path::Path;

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat32bppBGRA, IWICBitmapDecoder, IWICBitmapSource,
    IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface};

use super::Pixels;

pub(in crate::gallery) struct Wic(IWICImagingFactory);

impl Wic {
    pub fn new() -> Result<Wic, String> {
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map(Wic)
            .map_err(|e| format!("WIC: {e}"))
    }

    /// `path`'s first frame at `fit(its size)`, and its own size.
    pub fn file(&self, path: &Path, fit: impl FnOnce(u32, u32) -> (u32, u32)) -> Result<(Pixels, (u32, u32)), String> {
        let name = HSTRING::from(path.as_os_str());
        let decoder = unsafe {
            self.0.CreateDecoderFromFilename(&name, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
        }
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        self.frame(&decoder, fit)
    }

    /// An encoded image (a cache file's).
    pub fn memory(&self, bytes: &[u8]) -> Result<Pixels, String> {
        self.memory_fit(bytes, |w, h| (w, h))
    }

    /// An encoded image at `fit(its size)`.
    pub fn memory_fit(&self, bytes: &[u8], fit: impl FnOnce(u32, u32) -> (u32, u32)) -> Result<Pixels, String> {
        unsafe {
            let stream = self.0.CreateStream().map_err(|e| e.to_string())?;
            stream.InitializeFromMemory(bytes).map_err(|e| e.to_string())?;
            let decoder = self
                .0
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .map_err(|e| e.to_string())?;
            self.frame(&decoder, fit).map(|(p, _)| p)
        }
    }

    fn frame(&self, decoder: &IWICBitmapDecoder, fit: impl FnOnce(u32, u32) -> (u32, u32)) -> Result<(Pixels, (u32, u32)), String> {
        let err = |e: windows::core::Error| e.message();
        unsafe {
            let frame = decoder.GetFrame(0).map_err(err)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h).map_err(err)?;
            let (tw, th) = fit(w, h);
            let frame: IWICBitmapSource = frame.cast().map_err(err)?;
            let scale = |src: &IWICBitmapSource| -> Result<IWICBitmapSource, String> {
                if (tw, th) == (w, h) {
                    return Ok(src.clone());
                }
                let scaler = self.0.CreateBitmapScaler().map_err(err)?;
                scaler.Initialize(src, tw, th, WICBitmapInterpolationModeFant).map_err(err)?;
                scaler.cast().map_err(err)
            };
            let convert = |src: &IWICBitmapSource| -> Result<IWICBitmapSource, String> {
                let conv = self.0.CreateFormatConverter().map_err(err)?;
                let palette = None::<&IWICPalette>;
                conv.Initialize(src, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, palette, 0.0, WICBitmapPaletteTypeCustom)
                    .map_err(err)?;
                conv.cast().map_err(err)
            };
            // jpeg decodes straight to a smaller size when the scaler sits right on it
            let jpeg = decoder.GetContainerFormat().is_ok_and(|f| f == GUID_ContainerFormatJpeg);
            let out = if jpeg { convert(&scale(&frame)?)? } else { scale(&convert(&frame)?)? };
            let mut bgra = vec![0u8; tw as usize * th as usize * 4];
            out.CopyPixels(std::ptr::null(), tw * 4, &mut bgra).map_err(err)?;
            Ok((Pixels { w: tw, h: th, bgra }, (w, h)))
        }
    }
}
