use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{BOOL, HSTRING, w};

use glint_shell::gfx::Canvas;

use super::{Align, Back, Style, byte_at, draw_backdrop, utf16_len};

const FORMATS: usize = 32;
const LAYOUTS: usize = 24;
/// Font list rows kept laid out; past this the cache starts over.
const PREVIEWS: usize = 256;
/// How long one paint may spend laying font list rows out in their own faces; the rest wait for
/// the next frame, in the UI's face meanwhile.
const PREVIEW_BUDGET: std::time::Duration = std::time::Duration::from_millis(4);
/// Wider than any text: lines are only broken at newlines unless a mark has a width.
const UNBOUNDED: f32 = 100_000.0;

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    style: Style,
    px: u32,
    width: Option<u32>,
}

struct Laid {
    key: LayoutKey,
    layout: IDWriteTextLayout,
    /// The text's box: width (the wrap width when it has one) and height.
    size: (f32, f32),
}

/// A text format's family, bold, italic and size (its bits).
type FormatKey = (Arc<str>, bool, bool, u32);

/// Lays out and draws mark text with DirectWrite. Layouts are kept for the last few texts, so
/// measuring, the caret, hit tests and drawing the same text share one.
pub(in crate::shot::editor) struct Typesetter {
    dwrite: IDWriteFactory,
    formats: RefCell<Vec<(FormatKey, IDWriteTextFormat)>>,
    layouts: RefCell<Vec<Laid>>,
    /// Font list rows: each family's name laid out in its own face, or the UI's.
    previews: RefCell<HashMap<PreviewKey, IDWriteTextLayout>>,
    /// When this paint's font list started, and whether it left rows for the next frame.
    preview_frame: Cell<Option<std::time::Instant>>,
    deferred: Cell<bool>,
}

/// A font list row: the family, whether it's in its own face, and the size and box (their bits).
type PreviewKey = (Arc<str>, bool, [u32; 3]);

impl Typesetter {
    pub(in crate::shot::editor) fn new() -> Typesetter {
        // the shared factory is a process singleton the picker's painter has already created
        let dwrite = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.expect("DirectWrite shared factory");
        let (formats, layouts, previews, preview_frame, deferred) = Default::default();
        Typesetter { dwrite, formats, layouts, previews, preview_frame, deferred }
    }

    fn format(&self, font: &Arc<str>, bold: bool, italic: bool, px: f32) -> Option<IDWriteTextFormat> {
        let key = (font.clone(), bold, italic, px.to_bits());
        let mut formats = self.formats.borrow_mut();
        if let Some(i) = formats.iter().position(|(k, _)| *k == key) {
            let entry = formats.remove(i);
            let f = entry.1.clone();
            formats.push(entry);
            return Some(f);
        }
        let f = unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(
                    &HSTRING::from(&*key.0),
                    None,
                    if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
                    if italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
                    DWRITE_FONT_STRETCH_NORMAL,
                    px,
                    w!("en-us"),
                )
                .ok()?;
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            f
        };
        if formats.len() == FORMATS {
            formats.remove(0);
        }
        formats.push((key, f.clone()));
        Some(f)
    }

    /// The layout of `text` in `style` at `px` physical pixels, `width` wide when it wraps, and the
    /// size of its box.
    fn laid<R>(&self, text: &str, style: &Style, px: f32, width: Option<f32>, f: impl FnOnce(&IDWriteTextLayout, (f32, f32)) -> R) -> Option<R> {
        let key = LayoutKey { text: text.to_owned(), style: style.clone(), px: px.to_bits(), width: width.map(f32::to_bits) };
        {
            let mut layouts = self.layouts.borrow_mut();
            if let Some(i) = layouts.iter().position(|l| l.key == key) {
                let l = layouts.remove(i);
                let out = f(&l.layout, l.size);
                layouts.push(l);
                return Some(out);
            }
        }
        let format = self.format(&style.font, style.bold, style.italic, px)?;
        let s: Vec<u16> = text.encode_utf16().collect();
        let (layout, size) = unsafe {
            let layout = self.dwrite.CreateTextLayout(&s, &format, width.unwrap_or(UNBOUNDED), UNBOUNDED).ok()?;
            let all = DWRITE_TEXT_RANGE { startPosition: 0, length: s.len() as u32 };
            if style.underline {
                let _ = layout.SetUnderline(true, all);
            }
            if style.strike {
                let _ = layout.SetStrikethrough(true, all);
            }
            if width.is_some() {
                let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m).ok()?;
            let w = width.unwrap_or(m.widthIncludingTrailingWhitespace);
            // lines line up with each other inside the box
            let _ = layout.SetMaxWidth(w.max(1.0));
            let _ = layout.SetTextAlignment(match style.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Centre => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            (layout, (w, m.height))
        };
        let out = f(&layout, size);
        let mut layouts = self.layouts.borrow_mut();
        if layouts.len() == LAYOUTS {
            layouts.remove(0);
        }
        layouts.push(Laid { key, layout, size });
        Some(out)
    }

    /// Width and height of the text's box (without padding); an empty text is one line high.
    pub(in crate::shot::editor) fn extent(&self, text: &str, style: &Style, px: f32, width: Option<f32>) -> (f32, f32) {
        self.laid(text, style, px, width, |_, size| size).unwrap_or((width.unwrap_or(0.0), px))
    }

    /// Left and top of the caret before byte `caret`, and its height, relative to the text's corner.
    pub(in crate::shot::editor) fn caret(&self, text: &str, style: &Style, px: f32, width: Option<f32>, caret: usize) -> (f32, f32, f32) {
        self.laid(text, style, px, width, |layout, _| {
            let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
            match unsafe { layout.HitTestTextPosition(utf16_len(&text[..caret]), false, &mut x, &mut y, &mut m) } {
                Ok(()) => (x, m.top, m.height),
                Err(_) => (0.0, 0.0, px),
            }
        })
        .unwrap_or((0.0, 0.0, px))
    }

    /// The byte offset a click at `(x, y)` (relative to the text's corner) puts the caret at.
    pub(in crate::shot::editor) fn hit(&self, text: &str, style: &Style, px: f32, width: Option<f32>, (x, y): (f32, f32)) -> usize {
        self.laid(text, style, px, width, |layout, _| {
            let (mut trailing, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
            match unsafe { layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut m) } {
                Ok(()) => byte_at(text, m.textPosition + if trailing.as_bool() { m.length } else { 0 }),
                Err(_) => text.len(),
            }
        })
        .unwrap_or(text.len())
    }

    /// The boxes (relative to the text's corner) the bytes `from..to` cover, one per line.
    pub(in crate::shot::editor) fn range(&self, text: &str, style: &Style, px: f32, width: Option<f32>, (from, to): (usize, usize)) -> Vec<[f32; 4]> {
        if from >= to {
            return Vec::new();
        }
        self.laid(text, style, px, width, |layout, _| unsafe {
            let (start, len) = (utf16_len(&text[..from]), utf16_len(&text[from..to]));
            let mut n = 0;
            let _ = layout.HitTestTextRange(start, len, 0.0, 0.0, None, &mut n);
            let mut boxes = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
            if layout.HitTestTextRange(start, len, 0.0, 0.0, Some(&mut boxes), &mut n).is_err() {
                return Vec::new();
            }
            // an empty line still shows that it's selected
            boxes.iter().map(|m| [m.left, m.top, m.width.max(px / 4.0), m.height]).collect()
        })
        .unwrap_or_default()
    }

    /// Draws a text mark's box at `at`: its backing (filling the box `height` tall, when it's
    /// taller than the text), then the letters, placed in it by the style's vertical alignment.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shot::editor) fn draw(
        &self,
        c: &Canvas,
        text: &str,
        style: &Style,
        px: f32,
        (width, height): (Option<f32>, Option<f32>),
        at: (f32, f32),
        color: D2D1_COLOR_F,
        ink_on_color: D2D1_COLOR_F,
    ) {
        self.laid(text, style, px, width, |layout, (w, h)| {
            draw_backdrop(c, !text.is_empty(), style, px, (w, h), height, at, color, ink_on_color,
                |origin, ink| c.text_layout(layout, origin, ink));
        });
    }

    /// One line of `text` in `font`, left-aligned and vertically centred in `[x, y, w, h]`, cut off
    /// at the box's right edge.
    pub(in crate::shot::editor) fn draw_line(&self, c: &Canvas, text: &str, style: &Style, px: f32, [x, y, w, h]: [f32; 4], color: D2D1_COLOR_F) {
        let plain = Style { align: Align::Left, back: Back::None, ..style.clone() };
        let Some(format) = self.format(&plain.font, plain.bold, plain.italic, px) else { return };
        let s: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&s, &format, w.max(1.0), h.max(1.0)) else { return };
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let all = DWRITE_TEXT_RANGE { startPosition: 0, length: s.len() as u32 };
            if style.underline {
                let _ = layout.SetUnderline(true, all);
            }
            if style.strike {
                let _ = layout.SetStrikethrough(true, all);
            }
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            let _ = layout.SetTrimming(&trim, None);
            c.text_layout(&layout, (x, y), color);
        }
    }

    pub(in crate::shot::editor) fn draw_centred(&self, c: &Canvas, text: &str, px: f32, centre: (f32, f32), color: D2D1_COLOR_F) {
        if let Some(format) = self.format(&Arc::from("Segoe UI"), true, false, px) {
            c.text_centred(text, &format, centre, color);
        }
    }

    /// A short `text` in `style`'s font, weight and slant, its ink centred on `centre`.
    pub(in crate::shot::editor) fn draw_glyph(&self, c: &Canvas, text: &str, style: &Style, px: f32, centre: (f32, f32), color: D2D1_COLOR_F) {
        if let Some(format) = self.format(&style.font, style.bold, style.italic, px) {
            c.text_centred(text, &format, centre, color);
        }
    }

    /// Width of one line of `text` in the UI's face at `px`.
    pub(in crate::shot::editor) fn measure(&self, text: &str, px: f32) -> f32 {
        let style = Style { bold: false, ..Style::default() };
        self.extent(text, &style, px, None).0
    }

    /// A paint of the font list starts: its rows get [`PREVIEW_BUDGET`] to lay out new faces.
    pub(in crate::shot::editor) fn begin_previews(&self) {
        self.preview_frame.set(Some(std::time::Instant::now()));
    }

    /// The last paint left font list rows in the UI's face for lack of time.
    pub(in crate::shot::editor) fn previews_deferred(&self) -> bool {
        self.deferred.get()
    }

    /// [`Typesetter::previews_deferred`], and forget it: the next paint tries those rows again.
    pub(in crate::shot::editor) fn take_deferred(&self) -> bool {
        self.deferred.replace(false)
    }

    /// A font list row: `name` left-aligned and vertically centred in `[x, y, w, h]`, cut off at the
    /// box's right edge, in its own face when `own` (the family is loaded) and the UI's otherwise.
    /// Rows are laid out once and kept; a paint that has used its time leaves new faces for later.
    pub(in crate::shot::editor) fn draw_preview(&self, c: &Canvas, name: &Arc<str>, own: bool, px: f32, [x, y, w, h]: [f32; 4], color: D2D1_COLOR_F) {
        let key = (name.clone(), own, [px.to_bits(), w.to_bits(), h.to_bits()]);
        let cached = self.previews.borrow().get(&key).cloned();
        let layout = match cached {
            Some(l) => l,
            None if own && self.preview_frame.get().is_some_and(|at| at.elapsed() >= PREVIEW_BUDGET) => {
                self.deferred.set(true);
                return self.draw_preview(c, name, false, px, [x, y, w, h], color);
            }
            None => {
                let face = if own { name.clone() } else { Arc::from("Segoe UI") };
                let Some(format) = self.format(&face, false, false, px) else { return };
                let s: Vec<u16> = name.encode_utf16().collect();
                let Ok(layout) = (unsafe { self.dwrite.CreateTextLayout(&s, &format, w.max(1.0), h.max(1.0)) }) else { return };
                unsafe {
                    let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                    let _ = layout.SetTrimming(&trim, None);
                }
                let mut previews = self.previews.borrow_mut();
                if previews.len() >= PREVIEWS {
                    previews.clear();
                }
                previews.insert(key, layout.clone());
                layout
            }
        };
        c.text_layout(&layout, (x, y), color);
    }
}
