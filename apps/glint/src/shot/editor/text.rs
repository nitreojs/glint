use std::sync::{Arc, Mutex};

use super::native::{Canvas, PaintColor, rgba};

const SHADE: PaintColor = rgba(0, 0, 0, 0.6);
const PILL: PaintColor = rgba(12, 12, 16, 0.62);

pub(super) const UI_FONT: &str = if cfg!(target_os = "macos") { "Helvetica Neue" } else { "Segoe UI" };

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use self::windows::Typesetter;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use self::macos::Typesetter;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub(super) enum Align {
    #[default]
    Left,
    Centre,
    Right,
}

impl Align {
    pub(super) fn next(self) -> Align {
        match self {
            Align::Left => Align::Centre,
            Align::Centre => Align::Right,
            Align::Right => Align::Left,
        }
    }
}

/// Where the lines sit in a text box taller than they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub(super) enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

impl VAlign {
    pub(super) fn next(self) -> VAlign {
        match self {
            VAlign::Top => VAlign::Middle,
            VAlign::Middle => VAlign::Bottom,
            VAlign::Bottom => VAlign::Top,
        }
    }
}

/// How far down a box `height` tall (none: as tall as the text) its `lines` tall text starts.
pub(super) fn valign_offset(valign: VAlign, lines: f32, height: Option<f32>) -> f32 {
    let room = (height.unwrap_or(lines) - lines).max(0.0);
    match valign {
        VAlign::Top => 0.0,
        VAlign::Middle => (room / 2.0).round(),
        VAlign::Bottom => room,
    }
}

/// What keeps a text readable over a busy screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub(super) enum Back {
    /// A dark outline around the letters.
    #[default]
    Outline,
    /// A dark translucent pill behind the text.
    Shade,
    /// A pill in the text's colour, the letters in black or white on it.
    Tag,
    None,
}

impl Back {
    pub(super) fn next(self) -> Back {
        match self {
            Back::Outline => Back::Shade,
            Back::Shade => Back::Tag,
            Back::Tag => Back::None,
            Back::None => Back::Outline,
        }
    }
}

/// How a whole text mark looks, besides its colour and size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Style {
    pub(super) font: Arc<str>,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) strike: bool,
    pub(super) align: Align,
    pub(super) valign: VAlign,
    pub(super) back: Back,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            font: Arc::from(UI_FONT),
            bold: true,
            italic: false,
            underline: false,
            strike: false,
            align: Align::Left,
            valign: VAlign::Top,
            back: Back::Outline,
        }
    }
}

/// The style and size the last text had: new texts start with them, in this shot and the next.
static LAST: Mutex<Option<(Style, f32)>> = Mutex::new(None);

pub(super) fn last_style() -> Option<(Style, f32)> {
    LAST.lock().ok()?.clone()
}

pub(super) fn remember_style(style: &Style, size: f32) {
    if let Ok(mut last) = LAST.lock() {
        *last = Some((style.clone(), size));
    }
}

/// Space between a pill's edge and its text, for a font of `px` physical pixels.
pub(super) fn padding(back: Back, px: f32) -> (f32, f32) {
    match back {
        Back::Shade | Back::Tag => ((px * 0.34).round().max(3.0), (px * 0.14).round().max(2.0)),
        Back::Outline | Back::None => (0.0, 0.0),
    }
}

/// How far the dark outline around text reaches, for a font of `px` physical pixels.
pub(super) fn outline(px: f32) -> f32 {
    (px / 14.0).round().max(1.0)
}

// --- editing: byte offsets into the text, always on char boundaries ---

pub(super) fn line_start(t: &str, at: usize) -> usize {
    t[..at].rfind('\n').map_or(0, |i| i + 1)
}

pub(super) fn line_end(t: &str, at: usize) -> usize {
    t[at..].find('\n').map_or(t.len(), |i| at + i)
}

pub(super) fn prev(t: &str, at: usize) -> usize {
    t[..at].char_indices().next_back().map_or(0, |(i, _)| i)
}

pub(super) fn next(t: &str, at: usize) -> usize {
    t[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where Ctrl+Left lands: the start of the word before `at` (skipping the spaces in between).
pub(super) fn word_left(t: &str, at: usize) -> usize {
    let mut chars = t[..at].char_indices().rev().peekable();
    while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
    match chars.peek() {
        Some(&(_, c)) if is_word(c) => {
            let mut start = at;
            while let Some((i, _)) = chars.next_if(|(_, c)| is_word(*c)) {
                start = i;
            }
            start
        }
        Some(&(i, _)) => i,
        None => 0,
    }
}

/// Where Ctrl+Right lands: past the word at `at` and the spaces after it.
pub(super) fn word_right(t: &str, at: usize) -> usize {
    let mut chars = t[at..].char_indices().map(|(i, c)| (at + i, c)).peekable();
    match chars.peek() {
        Some(&(_, c)) if is_word(c) => while chars.next_if(|(_, c)| is_word(*c)).is_some() {},
        Some(_) => {
            chars.next();
        }
        None => return t.len(),
    }
    while chars.next_if(|(_, c)| c.is_whitespace() && *c != '\n').is_some() {}
    chars.peek().map_or(t.len(), |&(i, _)| i)
}

/// The word (or run of other characters) around `at`, for a double-click.
pub(super) fn word_at(t: &str, at: usize) -> (usize, usize) {
    let kind = |c: char| if is_word(c) { 0 } else if c.is_whitespace() { 1 } else { 2 };
    let Some(c) = t[at..].chars().next().or_else(|| t[..at].chars().next_back()) else { return (at, at) };
    let k = kind(c);
    let start = t[..at].char_indices().rev().take_while(|(_, c)| kind(*c) == k).last().map_or(at, |(i, _)| i);
    let end = t[at..].char_indices().find(|(_, c)| kind(*c) != k).map_or(t.len(), |(i, _)| at + i);
    (start, end)
}

fn utf16_len(s: &str) -> u32 {
    s.encode_utf16().count() as u32
}

/// Byte offset of UTF-16 position `pos` in `t`.
fn byte_at(t: &str, pos: u32) -> usize {
    let mut units = 0;
    for (i, c) in t.char_indices() {
        if units >= pos {
            return i;
        }
        units += c.len_utf16() as u32;
    }
    t.len()
}

#[allow(clippy::too_many_arguments)]
fn draw_backdrop(
    c: &Canvas, nonempty: bool, style: &Style, px: f32, (w, h): (f32, f32), height: Option<f32>,
    at: (f32, f32), color: PaintColor, ink_on_color: PaintColor,
    draw: impl Fn((f32, f32), PaintColor),
) {
    let (pad_x, pad_y) = padding(style.back, px);
    let origin = (at.0 + pad_x, at.1 + pad_y + valign_offset(style.valign, h, height));
    let (bw, bh) = (w + 2.0 * pad_x, h.max(height.unwrap_or(0.0)) + 2.0 * pad_y);
    let filled = nonempty || height.is_some();
    let pill = |fill| c.round_rect(at.0, at.1, bw, bh, (bh * 0.3).min(px * 0.6), fill);
    match style.back {
        Back::Outline => {
            let reach = outline(px);
            let d = reach * std::f32::consts::FRAC_1_SQRT_2;
            for (dx, dy) in [(reach, 0.0), (-reach, 0.0), (0.0, reach), (0.0, -reach), (d, d), (d, -d), (-d, d), (-d, -d)] {
                draw((origin.0 + dx, origin.1 + dy), SHADE);
            }
            draw(origin, color);
        }
        Back::Shade => {
            if filled {
                pill(PILL);
            }
            draw(origin, color);
        }
        Back::Tag => {
            if filled {
                pill(color);
            }
            draw(origin, if filled { ink_on_color } else { color });
        }
        Back::None => draw(origin, color),
    }
}

/// Where the families in `names` matching `query` (any case, anywhere in the name) sit, in
/// order; names starting with it come first.
pub(super) fn search_fonts(names: &[Arc<str>], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..names.len()).collect();
    }
    let (mut starts, mut inside) = (Vec::new(), Vec::new());
    for (i, n) in names.iter().enumerate() {
        let lower = n.to_lowercase();
        if lower.starts_with(&q) {
            starts.push(i);
        } else if lower.contains(&q) {
            inside.push(i);
        }
    }
    starts.extend(inside);
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_both_ways() {
        let t = "hello,  big world\nnext";
        assert_eq!(word_left(t, 13), 12, "back to the start of the word");
        assert_eq!(word_left(t, 12), 8, "over the space into the word before");
        assert_eq!(word_left(t, 8), 5, "over the spaces onto the comma");
        assert_eq!(word_left(t, 5), 0);
        assert_eq!(word_left(t, 0), 0);
        assert_eq!(word_right(t, 0), 5, "past hello");
        assert_eq!(word_right(t, 5), 8, "the comma and the spaces after it");
        assert_eq!(word_right(t, 8), 12);
        assert_eq!(word_right(t, 12), 17, "stops at the line's end");
        assert_eq!(word_right(t, t.len()), t.len());
        assert_eq!(word_at(t, 9), (8, 11));
        assert_eq!(word_at(t, 6), (6, 8), "a run of spaces");
        assert_eq!(word_at("ab", 2), (0, 2), "at the end, the word before");
        assert_eq!(word_left("é😀 x", 7), 2, "an emoji isn't part of a word");
    }

    #[test]
    fn lines_and_chars_step_on_boundaries() {
        let t = "first\nab\nthird";
        assert_eq!((line_start(t, 7), line_end(t, 7)), (6, 8));
        assert_eq!(prev("a😀b", 5), 1);
        assert_eq!(next("a😀b", 1), 5);
    }

    #[test]
    fn utf16_positions_map_to_bytes() {
        let t = "a😀é";
        assert_eq!(utf16_len(t), 4);
        assert_eq!(byte_at(t, 1), 1);
        assert_eq!(byte_at(t, 3), 5);
        assert_eq!(byte_at(t, 4), 7);
        assert_eq!(byte_at(t, 9), 7);
    }

    #[test]
    fn lines_sit_in_a_taller_box_as_aligned() {
        assert_eq!(valign_offset(VAlign::Top, 30.0, Some(100.0)), 0.0);
        assert_eq!(valign_offset(VAlign::Middle, 30.0, Some(100.0)), 35.0);
        assert_eq!(valign_offset(VAlign::Bottom, 30.0, Some(100.0)), 70.0);
        assert_eq!(valign_offset(VAlign::Bottom, 30.0, None), 0.0, "a box as tall as its text");
        assert_eq!(valign_offset(VAlign::Middle, 120.0, Some(100.0)), 0.0, "text taller than the box grows it");
        assert_eq!(VAlign::Top.next().next().next(), VAlign::Top);
    }

    #[test]
    fn styles_change_the_layout() {
        let ts = Typesetter::new();
        let plain = Style { bold: false, ..Style::default() };
        let bold = Style::default();
        let (w, h) = ts.extent("glint", &plain, 40.0, None);
        assert!(w > 40.0 && h >= 40.0, "{w} {h}");
        assert!(ts.extent("glint", &bold, 40.0, None).0 > w, "bold is wider");
        let wrapped = ts.extent("one two three four", &plain, 40.0, Some(120.0));
        assert_eq!(wrapped.0, 120.0, "a wrapping text's box is its width");
        assert!(wrapped.1 > 2.0 * h, "and it wraps onto more lines");
        let centred = Style { align: Align::Centre, ..plain.clone() };
        let (x, ..) = ts.caret("wide line\nab", &centred, 40.0, None, 10);
        assert!(x > 20.0, "a short line is centred under the long one: {x}");
        assert_eq!(ts.caret("wide line\nab", &plain, 40.0, None, 10).0, 0.0);
        let hit = ts.hit("abc", &plain, 40.0, None, (1000.0, 10.0));
        assert_eq!(hit, 3);
        let boxes = ts.range("ab\ncd", &plain, 40.0, None, (1, 4));
        assert_eq!(boxes.len(), 2, "one box per line");
    }
}
