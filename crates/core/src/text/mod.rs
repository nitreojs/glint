//! Text read off a picture: words and where they sit, grouped into lines in reading order. How a
//! page of them reads as plain text ([`Page::text`]), how a picture is cut into the passes an
//! engine can take ([`passes`]) and put back together ([`merge`]), and which of several engines'
//! readings of a line is likelier ([`script`]).

use crate::geom::rect::Rect;

pub mod script;
pub mod sensitive;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// Where it is in the picture, in the picture's pixels.
    pub rect: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub words: Vec<Word>,
}

/// What an engine read in a picture, line by line in reading order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub lines: Vec<Line>,
}

/// A gap between words this many times the line's height or wider reads as a tab: columns of a
/// table, not words of a sentence.
const TAB_GAP: f32 = 2.5;
/// A gap between words this many times the line's height or narrower is a space within a line.
const WORD_GAP: f32 = 0.8;
const SPACE_GAPS: f32 = 1.5;
const MOST_SPACE: f32 = 1.2;
const DROPPED_GAPS: f32 = 3.0;
const MOST_DROPPED: f32 = 3.6;
const LONG_ROW: usize = 4;
const NEIGHBOURS: f32 = 1.5;
/// A gap between lines this many times their height or taller starts a new paragraph.
const PARAGRAPH_GAP: f32 = 0.8;

fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_points(a.x.min(b.x), a.y.min(b.y), a.right().max(b.right()), a.bottom().max(b.bottom()))
}

/// Scripts written without spaces between words.
fn unspaced(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F | 0x0E00..=0x0E7F

    )
}

impl Line {
    pub fn rect(&self) -> Rect {
        self.words.iter().map(|w| w.rect).reduce(union).unwrap_or_default()
    }

    /// Its words' height, typically: a tall capital or a low comma doesn't skew it.
    pub fn height(&self) -> i32 {
        let mut heights: Vec<i32> = self.words.iter().map(|w| w.rect.h).collect();
        heights.sort_unstable();

        heights.get(heights.len() / 2).copied().unwrap_or(0)
    }

    fn word_gap(&self) -> i32 {
        let height = self.rect().h.max(1);
        let mut gaps: Vec<i32> = self
            .words
            .windows(2)
            .map(|p| p[1].rect.x - p[0].rect.right())
            .filter(|g| *g > 0 && (*g as f32) < TAB_GAP * height as f32)
            .collect();
        gaps.sort_unstable();

        if gaps.len() < 2 { 0 } else { gaps[gaps.len() / 2].min(height) }
    }

    pub fn text(&self) -> String {
        let height = self.height().max(1) as f32;
        let mut out = String::new();
        for (i, word) in self.words.iter().enumerate() {
            if i > 0 {
                let before = &self.words[i - 1];
                let gap = (word.rect.x - before.rect.right()) as f32;
                let joined = before.text.chars().last().is_some_and(unspaced) && word.text.chars().next().is_some_and(unspaced);
                if gap >= TAB_GAP * height {
                    out.push('\t');
                } else if !joined {
                    out.push(' ');
                }
            }
            out.push_str(&word.text);
        }

        out
    }
}

impl Page {
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.words.iter().all(|w| w.text.trim().is_empty()))
    }

    pub fn words(&self) -> impl Iterator<Item = &Word> {
        self.lines.iter().flat_map(|l| &l.words)
    }

    /// Its lines, with pieces of one row joined left to right: engines read a table's cells, a
    /// list's numbers and items, or the halves of lines repeated down a page as lines of their
    /// own. A line joins the row just before it when it sits beside it, and an earlier row only
    /// when a word space parts them, so columns of text keep their reading order.
    pub fn rows(&self) -> Vec<Line> {
        let mut rows: Vec<Line> = Vec::new();
        for line in self.lines.iter().filter(|l| !l.words.is_empty()) {
            let r = line.rect();
            let joins = match rows.last() {
                Some(row) if beside(row.rect(), r) && (row.word_gap() == 0 || tab_apart(row, line) || spaced(row, line)) => Some(rows.len() - 1),
                _ => rows
                    .iter()
                    .rposition(|row| beside(row.rect(), r) && spaced(row, line))
                    .or_else(|| rows.iter().rposition(|row| beside(row.rect(), r) && dropped(row, line) && self.isolated(row, line))),
            };
            match joins {
                Some(i) => {
                    rows[i].words.extend(line.words.iter().cloned());
                    rows[i].words.sort_by_key(|w| w.rect.x);
                }
                None => rows.push(line.clone()),
            }
        }

        rows
    }

    fn isolated(&self, row: &Line, line: &Line) -> bool {
        let (rr, r) = (row.rect(), line.rect());
        let height = line.height().max(1) as f32;
        let tolerance = (height / 2.0).max(2.0) as i32;
        let pitch = NEIGHBOURS * 1.3 * height;

        self.lines.iter().filter(|o| !std::ptr::eq(*o, line)).all(|o| {
            let q = o.rect();
            let same_row = beside(r, q);
            let between = same_row && q.x >= rr.right() && q.right() <= r.x;
            let neighbour = !same_row && (q.x - r.x).abs() <= tolerance && ((q.y + q.h / 2 - r.y - r.h / 2).abs() as f32) <= pitch;

            !between && !neighbour
        })
    }

    /// The page as plain text: a row per line, an empty line between paragraphs and columns.
    pub fn text(&self) -> String {
        let rows = self.rows();
        let mut out = String::new();
        let mut last: Option<&Line> = None;
        for line in &rows {
            if let Some(before) = last {
                let (a, b) = (before.rect(), line.rect());
                let height = before.height().max(line.height()).max(1) as f32;
                let gap = (b.y - a.bottom()) as f32;
                let back_up = b.y + b.h / 2 < a.y;
                out.push_str(if back_up || beside(a, b) || gap >= PARAGRAPH_GAP * height { "\n\n" } else { "\n" });
            }
            out.push_str(&line.text());
            last = Some(line);
        }

        out
    }
}

/// `a` and `b` are parted by no more than a space between words.
fn spaced(a: &Line, b: &Line) -> bool {
    let height = a.height().min(b.height()).max(1) as f32;
    let tall = a.rect().h.min(b.rect().h).max(1) as f32;

    gap_between(a, b) <= (WORD_GAP * height).max((SPACE_GAPS * a.word_gap() as f32).min(MOST_SPACE * tall))
}

fn tab_apart(a: &Line, b: &Line) -> bool {
    gap_between(a, b) >= TAB_GAP * a.height().min(b.height()).max(1) as f32
}

fn dropped(a: &Line, b: &Line) -> bool {
    let height = a.height().max(b.height()).max(1) as f32;
    let (ra, rb) = (a.rect(), b.rect());

    a.words.len() >= LONG_ROW && a.word_gap() > 0 && rb.x >= ra.right() && gap_between(a, b) <= (DROPPED_GAPS * a.word_gap() as f32).min(MOST_DROPPED * height)
}

fn gap_between(a: &Line, b: &Line) -> f32 {
    let (ra, rb) = (a.rect(), b.rect());

    (rb.x - ra.right()).max(ra.x - rb.right()) as f32
}

/// `b` sits on `a`'s row, left or right of it: their heights mostly overlap, their widths don't.
fn beside(a: Rect, b: Rect) -> bool {
    let shared = a.bottom().min(b.bottom()) - a.y.max(b.y);
    let apart = b.x >= a.right() || b.right() <= a.x;

    apart && 2 * shared >= a.h.min(b.h)
}

/// One run of an engine over part of a picture: `crop` of it, enlarged `scale` times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pass {
    pub crop: Rect,
    pub scale: u32,
}

/// Pictures up to this many pixels are read enlarged twice: text a dozen pixels high reads much
/// better that way.
const ENLARGE_UP_TO: i64 = 6_000_000;
/// The most pixels one pass hands the engine, enlarged.
const PASS_PIXELS: i64 = 24_000_000;
/// How far neighbouring passes overlap, in the picture's pixels: more than a line of text, so a
/// line one pass cuts is whole in the other.
const OVERLAP: i32 = 160;

/// How to read a `w`×`h` picture with an engine that takes at most `max` pixels a side: enlarged
/// when that fits, in overlapping bands when it's too big for one pass.
pub fn passes(w: u32, h: u32, max: u32) -> Vec<Pass> {
    let (w, h, max) = (w as i32, h as i32, max.max(2 * OVERLAP as u32 + 2) as i32);
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let enlarge = w as i64 * h as i64 <= ENLARGE_UP_TO && 2 * w <= max;
    let scale = if enlarge { 2 } else { 1 };
    let side = max / scale;
    let tall = ((PASS_PIXELS / (scale * scale) as i64) / w.min(side) as i64).max(2 * OVERLAP as i64 + 2).min(side as i64) as i32;
    let spans = |len: i32, step: i32| -> Vec<(i32, i32)> {
        if len <= step {
            return vec![(0, len)];
        }
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            let end = (at + step).min(len);
            out.push((at, end));
            if end == len {
                break out;
            }
            at = end - OVERLAP;
        }
    };
    let mut out = Vec::new();
    for (y0, y1) in spans(h, tall) {
        for (x0, x1) in spans(w, side) {
            out.push(Pass { crop: Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }, scale: scale as u32 });
        }
    }

    out
}

/// What `passes` read put back into the whole picture's pixels. Where passes overlap, a line
/// belongs to the pass whose own half of the overlap its middle is in, so nothing is read twice
/// and no line is taken from a pass that cut it.
pub fn merge(read: Vec<(Pass, Page)>) -> Page {
    let crops: Vec<Rect> = read.iter().map(|(p, _)| p.crop).collect();
    let half = OVERLAP / 2;
    let own = |crop: Rect| {
        let near: Vec<Rect> = crops.iter().copied().filter(|c| *c != crop && c.intersect(&crop).is_some()).collect();
        let x0 = if near.iter().any(|c| c.x < crop.x) { crop.x + half } else { i32::MIN };
        let y0 = if near.iter().any(|c| c.y < crop.y) { crop.y + half } else { i32::MIN };
        let x1 = if near.iter().any(|c| c.right() > crop.right()) { crop.right() - half } else { i32::MAX };
        let y1 = if near.iter().any(|c| c.bottom() > crop.bottom()) { crop.bottom() - half } else { i32::MAX };
        move |x: i32, y: i32| x >= x0 && x < x1 && y >= y0 && y < y1
    };
    let mut lines = Vec::new();
    for (pass, page) in read {
        let inside = own(pass.crop);
        let k = pass.scale.max(1) as f32;
        let place = |r: Rect| {
            let x0 = pass.crop.x + (r.x as f32 / k).floor() as i32;
            let y0 = pass.crop.y + (r.y as f32 / k).floor() as i32;
            let x1 = pass.crop.x + (r.right() as f32 / k).ceil() as i32;
            let y1 = pass.crop.y + (r.bottom() as f32 / k).ceil() as i32;
            Rect::from_points(x0, y0, x1, y1)
        };
        for line in page.lines {
            let words: Vec<Word> = line.words.into_iter().map(|w| Word { rect: place(w.rect), text: w.text }).collect();
            let line = Line { words };
            let r = line.rect();
            if inside(r.x + r.w / 2, r.y + r.h / 2) {
                lines.push(line);
            }
        }
    }
    Page { lines }
}

/// The grey level of a 0xAARRGGBB pixel (Rec. 709 weights).
pub fn grey(p: u32) -> u8 {
    let (r, g, b) = ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF);

    ((r * 54 + g * 183 + b * 19 + 128) >> 8) as u8
}

/// A premultiplied 0xAARRGGBB pixel over white, opaque: what a cut-out shot's transparent parts
/// should read as, not black.
pub fn on_white(p: u32) -> u32 {
    let a = p >> 24;
    if a == 0xFF {
        return p;
    }
    let lift = |shift: u32| (((p >> shift) & 0xFF) + 0xFF - a).min(0xFF) << shift;

    0xFF00_0000 | lift(16) | lift(8) | lift(0)
}

/// `w`×`h` 0xAARRGGBB rows as grey levels, enlarged `k` times smoothly (Catmull-Rom), as
/// engines read best.
pub fn enlarge(px: &[u32], w: usize, h: usize, k: usize) -> Vec<u8> {
    let k = k.max(1);
    if k == 1 {
        return px.iter().map(|p| grey(*p)).collect();
    }
    let cubic = |x: f32| {
        let x = x.abs();
        if x < 1.0 {
            1.5 * x * x * x - 2.5 * x * x + 1.0
        } else if x < 2.0 {
            -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
        } else {
            0.0
        }
    };
    let taps: Vec<(isize, [f32; 4])> = (0..k)
        .map(|i| {
            let at = (i as f32 + 0.5) / k as f32 - 0.5;
            let t = at - at.floor();
            (at.floor() as isize, [cubic(1.0 + t), cubic(t), cubic(1.0 - t), cubic(2.0 - t)])
        })
        .collect();
    let gray: Vec<f32> = px.iter().map(|p| grey(*p) as f32).collect();
    let (ow, oh) = (w * k, h * k);
    let mut rows = vec![0f32; ow * h];
    for y in 0..h {
        let src = &gray[y * w..(y + 1) * w];
        for (ox, out) in rows[y * ow..(y + 1) * ow].iter_mut().enumerate() {
            let (offset, wt) = taps[ox % k];
            let base = (ox / k) as isize + offset;
            *out = (0..4).map(|j| wt[j] * src[(base - 1 + j as isize).clamp(0, w as isize - 1) as usize]).sum();
        }
    }
    let mut out = vec![0u8; ow * oh];
    for oy in 0..oh {
        let (offset, wt) = taps[oy % k];
        let base = (oy / k) as isize + offset;
        let src: [&[f32]; 4] = std::array::from_fn(|j| {
            let sy = (base - 1 + j as isize).clamp(0, h as isize - 1) as usize;
            &rows[sy * ow..(sy + 1) * ow]
        });
        for (ox, level) in out[oy * ow..(oy + 1) * ow].iter_mut().enumerate() {
            let v = wt[0] * src[0][ox] + wt[1] * src[1][ox] + wt[2] * src[2][ox] + wt[3] * src[3][ox];
            *level = v.round().clamp(0.0, 255.0) as u8;
        }
    }

    out
}

#[cfg(test)]
mod tests;
