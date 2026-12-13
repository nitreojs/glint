//! Copy text: what a shot, a pinned grab or a saved screenshot shows as text, or what the QR codes
//! it shows hold, read on this PC and put on the clipboard as text. Nothing found leaves the
//! clipboard as it was.

use std::path::Path;

use glint_core::qr::{self, Found};
use glint_core::text::{self, Page};
use glint_shell::{clipboard, ocr};
use windows::Win32::Foundation::HWND;

/// What reading found and copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Copied {
    /// Text, with how many lines it has.
    Text { text: String, lines: usize, codes: Vec<String> },
    /// The codes' contents, a code a line.
    Codes(Vec<String>),
    Nothing,
}

/// Reads `w`×`h` 0xAARRGGBB rows: their QR codes, and their text unless the codes are most of the
/// picture. With `alpha`, transparent parts read as white. Slow for big pictures: call it off the
/// UI thread.
pub(crate) fn read(px: &[u32], w: u32, h: u32, alpha: bool) -> Result<Found, ocr::Error> {
    let flat: Vec<u32>;
    let px = if alpha {
        flat = px.iter().map(|p| text::on_white(*p)).collect();
        &flat
    } else {
        px
    };
    let codes = qr::find(px, w, h);
    let page = if qr::mostly(&codes, (w, h)) {
        Page::default()
    } else {
        match ocr::read(px, w, h) {
            Ok(page) => page,
            Err(_) if !codes.is_empty() => Page::default(),
            Err(e) => return Err(e),
        }
    };

    Ok(qr::found(codes, &page, (w, h)))
}

/// Reads a saved picture.
pub(crate) fn read_file(path: &Path) -> Result<Found, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't open {}: {e}", path.display()))?;
    let (w, h, px) = glint_media::image::decode(&bytes)?;
    read(&px, w, h, true).map_err(|e| e.message())
}

/// Puts what `found` holds on the clipboard, owned by `owner`.
pub(crate) fn copy(found: Found, owner: Option<HWND>) -> Result<Copied, String> {
    let (copied, text) = match found {
        Found::Nothing => return Ok(Copied::Nothing),
        Found::Codes(codes) => {
            let text = codes.join("\n");
            (Copied::Codes(codes), text)
        }
        Found::Text { text, codes } => {
            let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
            (Copied::Text { text: text.clone(), lines, codes }, text)
        }
    };
    clipboard::copy_text(owner, &text)?;

    Ok(copied)
}

/// `text` cut to `max` characters at a word, with an ellipsis when cut.
pub(crate) fn preview(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head).trim_end_matches([',', '.', ':', ';']);

    format!("{cut}…")
}

/// "1 line", "12 lines".
pub(crate) fn lines(n: usize) -> String {
    if n == 1 { "1 line".into() } else { format!("{n} lines") }
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
