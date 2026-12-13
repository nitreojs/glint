//! QR codes in a picture, read on this PC: dark on light or light on dark (dark themes), and small
//! ones a screen draws with a pixel or two per module.

use crate::geom::rect::Rect;
use crate::text::{Page, grey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// What it holds: UTF-8 when it is, otherwise each byte as Latin-1 (what QR codes default to).
    pub text: String,
    /// Where it is in the picture.
    pub rect: Rect,
}

/// Pictures with a side this short or shorter are also read enlarged, for codes drawn with a
/// pixel or two per module.
const ENLARGE_UP_TO: usize = 1400;

/// Every QR code in `w`×`h` 0xAARRGGBB rows, top to bottom.
pub fn find(px: &[u32], w: u32, h: u32) -> Vec<Code> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || px.len() < w * h {
        return Vec::new();
    }
    let levels: Vec<u8> = px[..w * h].iter().map(|p| grey(*p)).collect();
    let mut found: Vec<Code> = Vec::new();
    let enlarge = if w.min(h) <= ENLARGE_UP_TO { 2 } else { 1 };
    for scale in (1..=enlarge).rev() {
        for invert in [false, true] {
            for code in scan(&levels, w, h, scale, invert) {
                if !found.iter().any(|c| c.text == code.text && c.rect.intersect(&code.rect).is_some()) {
                    found.push(code);
                }
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    found.sort_by_key(|c| (c.rect.y, c.rect.x));

    found
}

fn scan(levels: &[u8], w: usize, h: usize, scale: usize, invert: bool) -> Vec<Code> {
    let level = |x: usize, y: usize| {
        let v = levels[(y / scale) * w + x / scale];
        if invert { 255 - v } else { v }
    };
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(w * scale, h * scale, level);
    let mut out = Vec::new();
    for grid in image.detect_grids() {
        let mut bytes = Vec::new();
        if grid.decode_to(&mut bytes).is_err() || bytes.is_empty() {
            continue;
        }
        let text = String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect());
        let xs = grid.bounds.map(|p| p.x / scale as i32);
        let ys = grid.bounds.map(|p| p.y / scale as i32);
        let (x0, x1) = (*xs.iter().min().unwrap_or(&0), *xs.iter().max().unwrap_or(&0));
        let (y0, y1) = (*ys.iter().min().unwrap_or(&0), *ys.iter().max().unwrap_or(&0));
        out.push(Code { text, rect: Rect::from_points(x0, y0, x1 + 1, y1 + 1) });
    }

    out
}

/// Codes covering this much of a picture make it a picture of codes.
const MOSTLY: f32 = 0.2;

/// What reading `w`×`h` gives: its codes' contents when it's mostly codes or has no other text,
/// otherwise its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Codes(Vec<String>),
    Text(String),
    Nothing,
}

pub fn found(codes: Vec<Code>, page: &Page, (w, h): (u32, u32)) -> Found {
    let covered: i64 = codes.iter().map(|c| c.rect.w as i64 * c.rect.h as i64).sum();
    let area = (w as i64 * h as i64).max(1);
    let outside = page.words().any(|word| {
        let r = word.rect;
        !word.text.trim().is_empty() && !codes.iter().any(|c| c.rect.inflate(8).contains(r.x + r.w / 2, r.y + r.h / 2))
    });
    if !codes.is_empty() && (covered as f32 / area as f32 >= MOSTLY || !outside) {
        return Found::Codes(codes.into_iter().map(|c| c.text).collect());
    }
    if page.is_empty() { Found::Nothing } else { Found::Text(page.text()) }
}

#[cfg(test)]
#[path = "qr_tests.rs"]
mod tests;
