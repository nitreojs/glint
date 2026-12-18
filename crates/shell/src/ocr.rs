//! Reading text in pictures on this PC with Windows' own engine (Windows.Media.Ocr): nothing goes
//! over the network. Each language the user added that Windows can read text in is an engine, one
//! per script; the first reads the picture, and the others are asked about the lines it read
//! doubtfully ([`glint_core::text::script`]).

use glint_core::geom::rect::Rect;
use glint_core::text::{self, Line, Page, Pass, Word, script};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::System::UserProfile::GlobalizationPreferences;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx};
use windows::core::HSTRING;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// None of the user's languages can be read: Windows needs one with text recognition.
    NoLanguage,
    Failed(String),
}

impl Error {
    pub fn message(&self) -> String {
        match self {
            Error::NoLanguage => {
                "Windows can't read text in any of your languages yet. Add one under Settings → Time & language → Language & region.".into()
            }
            Error::Failed(why) => why.clone(),
        }
    }
}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Error {
        Error::Failed(format!("text recognition failed: {}", e.message()))
    }
}

/// An engine for each script among the user's languages, in their order.
fn engines() -> Result<Vec<OcrEngine>, Error> {
    let mut engines = Vec::new();
    let mut scripts: Vec<HSTRING> = Vec::new();
    for tag in GlobalizationPreferences::Languages()? {
        let Ok(lang) = Language::CreateLanguage(&tag) else { continue };
        if !OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
            continue;
        }
        let script = lang.Script().unwrap_or_default();
        if scripts.contains(&script) {
            continue;
        }
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            scripts.push(script);
            engines.push(engine);
        }
    }
    if engines.is_empty() {
        engines.extend(OcrEngine::TryCreateFromUserProfileLanguages().ok());
    }

    if engines.is_empty() { Err(Error::NoLanguage) } else { Ok(engines) }
}

// windows-core caches agile factories in statics (imp/factory_cache.rs): a torn-down mta would unload them
fn keep_mta_alive() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
}

/// Whether Windows can read text in one of the user's languages. Call it off the UI thread: it
/// joins its thread to COM's multithreaded apartment.
pub fn available() -> bool {
    keep_mta_alive();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    engines().is_ok()
}

/// Reads the text in `w`×`h` opaque 0xAARRGGBB rows (alpha ignored). Slow for big pictures: call
/// it off the UI thread.
pub fn read(px: &[u32], w: u32, h: u32) -> Result<Page, Error> {
    keep_mta_alive();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let engines = engines()?;
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600);
    let plan = text::passes(w, h, max);
    let read_with = |engine: &OcrEngine| -> Result<Page, Error> {
        let mut read = Vec::with_capacity(plan.len());
        for pass in &plan {
            read.push((*pass, run(engine, px, w, *pass)?));
        }
        Ok(text::merge(read))
    };
    let first = read_with(&engines[0])?;
    let mut readings = vec![first];
    if script::doubtful(&readings[0]) {
        for engine in &engines[1..] {
            readings.push(read_with(engine)?);
        }
    }

    Ok(script::pick(readings))
}

/// One pass: `pass.crop` of the picture, enlarged, through `engine`; in the enlarged crop's pixels.
fn run(engine: &OcrEngine, px: &[u32], w: u32, pass: Pass) -> Result<Page, Error> {
    let Pass { crop, scale } = pass;
    let mut part = Vec::with_capacity((crop.w * crop.h) as usize);
    for y in crop.y..crop.bottom() {
        let row = y as usize * w as usize;
        part.extend_from_slice(&px[row + crop.x as usize..row + crop.right() as usize]);
    }
    let k = scale.max(1) as usize;
    let levels = text::enlarge(&part, crop.w as usize, crop.h as usize, k);
    drop(part);
    let bytes: Vec<u8> = levels.iter().flat_map(|&v| [v, v, v, 0xFF]).collect();
    drop(levels);
    let writer = DataWriter::new()?;
    writer.WriteBytes(&bytes)?;
    let buffer = writer.DetachBuffer()?;
    let (bw, bh) = (crop.w * k as i32, crop.h * k as i32);
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, bw, bh)?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut page = Page::default();
    for line in result.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            let rect = Rect::from_points(r.X.floor() as i32, r.Y.floor() as i32, (r.X + r.Width).ceil() as i32, (r.Y + r.Height).ceil() as i32);
            words.push(Word { text: word.Text()?.to_string_lossy(), rect });
        }
        if !words.is_empty() {
            page.lines.push(Line { words });
        }
    }

    Ok(page)
}

#[cfg(test)]
#[path = "ocr_tests.rs"]
mod tests;
