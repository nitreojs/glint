//! Scrolling captures: settled frames of a fixed region are placed on the image stitched so
//! far, and the rows they add are appended (or prepended when scrolling above the start).
//!
//! Rows that stay put between frames (a sticky header or footer) are kept once, the header from
//! the first frame and the footer from the last. A frame is placed by the exact hashes of its
//! rows, falling back to a coarse luminance profile per row for apps that re-render text a
//! little differently after a smooth scroll. Rows that match nothing (an element that appears
//! only after scrolling, a video) don't sink a placement that the others vouch for.

use std::collections::HashMap;
use std::ops::Range;

use rows::{Info, OPAQUE, Profile, RGB};

pub mod auto;
pub mod settle;
pub mod thumb;

mod rows;
#[cfg(test)]
mod tests;

/// The smallest moving part of a frame that can be placed.
const MIN_BAND: usize = 16;
/// The share of compared rows a placement must match.
const ACCEPT: f32 = 0.5;
const MIN_MATCHED: u32 = 5;
/// Rows that must show a column staying put while the content moved for it to count as static.
const MIN_STILL: u32 = 8;
/// Coarse profiles of different text rows look alike, so a tolerant match has to be stricter.
const ACCEPT_TOLERANT: f32 = 0.75;
const MIN_MATCHED_TOLERANT: u32 = 12;
/// Fewer matching rows than this leave the placement uncertain.
const WEAK_MATCHED: u32 = 20;
const RIVAL_GAP: f32 = 0.1;
/// A hash shared by more rows than this is a repeating row, not evidence of an offset.
const MAX_BUCKET: usize = 32;
const TOP: usize = 12;
const ANCHORS: usize = 48;

/// What a frame did to the stitched image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The first frame: the image starts from it.
    Seeded,
    /// Nothing moved (small changes in place are taken over).
    Unchanged,
    /// The frame sits `shift` rows below the previous one (negative: above) and added `added`
    /// rows; none when it lies within what's known.
    Placed { shift: i32, added: usize, uncertain: bool },
    /// No placement could be found; the image is as it was.
    Lost,
    /// The height limit stopped the frame from adding all its rows.
    Full,
}

/// Where rows were added to the stitched image, and whether the placement was a guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seam {
    pub row: usize,
    pub uncertain: bool,
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    y: i32,
    matched: u32,
    compared: u32,
}

impl Candidate {
    fn score(&self) -> f32 {
        self.matched as f32 / self.compared.max(1) as f32
    }

    fn accepted(&self, tolerant: bool) -> bool {
        if tolerant {
            self.matched >= MIN_MATCHED_TOLERANT && self.score() >= ACCEPT_TOLERANT
        } else {
            self.matched >= MIN_MATCHED && self.score() >= ACCEPT
        }
    }
}

pub struct Stitcher {
    w: usize,
    h: usize,
    max_rows: usize,
    pixels: Vec<u32>,
    info: Info,
    index: HashMap<u64, Vec<u32>>,
    last: Vec<u32>,
    last_info: Info,
    /// The row of the stitched image that the last frame's first row lies on.
    y: i32,
    header: usize,
    footer: usize,
    footer_pixels: Vec<u32>,
    shift: Option<i32>,
    seams: Vec<Seam>,
    edits: u32,
    retaken: Option<usize>,
    /// Frames in a row that contradicted the header found.
    contradicted: u8,
    /// The columns matched on: all but the static bands at the edges.
    cols: Range<usize>,
    edge: (usize, usize),
    edge_seen: Option<(usize, usize)>,
    crop_up_to: usize,
}

impl Stitcher {
    /// Frames are `w`x`h`; the image stops growing at `max_rows`.
    pub fn new(w: usize, h: usize, max_rows: usize) -> Stitcher {
        Stitcher {
            w,
            h,
            max_rows,
            pixels: Vec::new(),
            info: Info { hash: Vec::new(), flat: Vec::new() },
            index: HashMap::new(),
            last: Vec::new(),
            last_info: Info { hash: Vec::new(), flat: Vec::new() },
            y: 0,
            header: 0,
            footer: 0,
            footer_pixels: Vec::new(),
            shift: None,
            seams: Vec::new(),
            edits: 0,
            retaken: None,
            contradicted: 0,
            cols: 0..w,
            edge: (0, 0),
            edge_seen: None,
            crop_up_to: 0,
        }
    }

    /// Bands at the left or right edge that stay put while the content scrolls (a scrollbar) and
    /// are at most `px` wide are left out of the finished image.
    pub fn crop_edges_up_to(mut self, px: usize) -> Stitcher {
        self.crop_up_to = px;
        self
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn frame_height(&self) -> usize {
        self.h
    }

    /// Rows of the finished image: everything seen, then the last footer.
    pub fn height(&self) -> usize {
        self.info.len() + self.footer
    }

    pub fn is_empty(&self) -> bool {
        self.info.len() == 0
    }

    /// The rows the stitched image may still grow by.
    pub fn room(&self) -> usize {
        self.max_rows.saturating_sub(self.height())
    }

    /// The first row retaken in place since the last call, which anything derived from rows
    /// at or after it must redo.
    pub fn take_retaken(&mut self) -> Option<usize> {
        self.retaken.take()
    }

    /// Counts the changes that touched rows already in the image (inserted above, cut off at the
    /// bottom or retaken), which anything derived from those rows must start over for.
    pub fn edits(&self) -> u32 {
        self.edits
    }

    pub fn seams(&self) -> &[Seam] {
        &self.seams
    }

    /// The last frame's shift against the one before it, when that wasn't zero.
    pub fn shift(&self) -> Option<i32> {
        self.shift
    }

    /// The sticky rows found so far at the top and the bottom of every frame.
    pub fn sticky(&self) -> (usize, usize) {
        (self.header, self.footer)
    }

    /// The moving part of a frame, in the frame's own rows.
    pub fn band(&self) -> Range<usize> {
        self.header..self.h - self.footer
    }

    pub fn row(&self, i: usize) -> &[u32] {
        let body = self.info.len();
        if i < body { &self.pixels[i * self.w..(i + 1) * self.w] } else { &self.footer_pixels[(i - body) * self.w..(i - body + 1) * self.w] }
    }

    /// The bands cropped from the finished image, left and right.
    pub fn cropped(&self) -> (usize, usize) {
        let keep = |band: usize| if band <= self.crop_up_to { band } else { 0 };
        (keep(self.edge.0), keep(self.edge.1))
    }

    /// How wide the finished image is: a frame, less the bands cropped.
    pub fn output_width(&self) -> usize {
        let (left, right) = self.cropped();
        self.w - left - right
    }

    /// The finished image as opaque 0xFFRRGGBB rows, [`Stitcher::output_width`] wide.
    pub fn image(&self) -> Vec<u32> {
        let (left, right) = self.cropped();
        let mut image = Vec::with_capacity(self.height() * self.output_width());
        for row in self.pixels.chunks_exact(self.w).chain(self.footer_pixels.chunks_exact(self.w)) {
            image.extend_from_slice(&row[left..self.w - right]);
        }
        image
    }

    /// [`Stitcher::image`], moving the rows out instead of copying them.
    pub fn into_image(mut self) -> Vec<u32> {
        let footer = std::mem::take(&mut self.footer_pixels);
        self.pixels.extend_from_slice(&footer);
        let (left, right) = self.cropped();
        if left + right > 0 {
            let (w, keep) = (self.w, self.output_width());
            for row in 0..self.pixels.len() / w {
                self.pixels.copy_within(row * w + left..row * w + left + keep, row * keep);
            }
            self.pixels.truncate(self.pixels.len() / w * keep);
        }
        self.pixels
    }

    /// Places the next settled `frame`. `hint` is the shift expected from it (negative: up),
    /// else the last one is.
    pub fn push(&mut self, frame: &[u32], hint: Option<i32>) -> Outcome {
        assert_eq!(frame.len(), self.w * self.h, "a frame is as big as the first one");
        let info = Info::of(frame, self.w, &self.cols);
        if self.is_empty() {
            self.seed(frame, info);
            return Outcome::Seeded;
        }
        if info.hash == self.last_info.hash {
            return Outcome::Unchanged;
        }
        let (header, footer, contradicts) = self.sticky_rows(&info);
        let band = header..self.h - footer;
        if band.len() < MIN_BAND.min(self.h) {
            return Outcome::Lost;
        }
        let expect = hint.filter(|&s| s != 0).or(self.shift);
        let known = self.info.len() - (footer - self.footer.min(footer)).min(self.info.len());
        let Some((found, uncertain)) = self.place(frame, &info, &band, known, expect) else { return Outcome::Lost };
        let moved = found.y != self.y;
        let sticky = if moved { (header, footer) } else { (self.header, self.footer) };
        self.contradicted = if moved && contradicts { self.contradicted + 1 } else { 0 };
        let sticky = if self.contradicted >= 2 { self.shed_header(&info, sticky) } else { sticky };
        let info = if moved && !uncertain { self.watch_edges(frame, &band, found.y - self.y, info) } else { info };
        self.commit(frame, info, sticky, found, uncertain)
    }

    fn seed(&mut self, frame: &[u32], info: Info) {
        self.pixels.extend(frame.iter().map(|p| p | OPAQUE));
        self.info = Info { hash: info.hash.clone(), flat: info.flat.clone() };
        self.last = frame.to_vec();
        self.last_info = info;
        self.rebuild_index();
    }

    fn rebuild_index(&mut self) {
        self.index.clear();
        for (row, (&hash, &flat)) in self.info.hash.iter().zip(&self.info.flat).enumerate() {
            if !flat {
                self.index.entry(hash).or_default().push(row as u32);
            }
        }
    }

    fn at_end(&self) -> bool {
        self.y + (self.h - self.footer) as i32 == self.info.len() as i32
    }

    /// The sticky rows at the top and the bottom as of `info` against the last frame: rows that
    /// stayed put, up to the last one with anything on it; and whether the header found before
    /// no longer stayed put.
    fn sticky_rows(&self, info: &Info) -> (usize, usize, bool) {
        let last = &self.last_info;
        let mut top = 0;
        for r in (0..self.h).take_while(|&r| info.hash[r] == last.hash[r]) {
            if !info.flat[r] {
                top = r + 1;
            }
        }
        let mut bottom = 0;
        for r in (0..self.h).rev().take_while(|&r| info.hash[r] == last.hash[r]) {
            if !info.flat[r] {
                bottom = self.h - r;
            }
        }
        let header = self.header.max(top);
        let footer = if self.at_end() { self.footer.max(bottom) } else { self.footer };
        let contradicts = top < self.header;
        if header + footer > self.h / 2 { (self.header, self.footer, contradicts) } else { (header, footer, contradicts) }
    }

    /// Looks for bands at the edges that stayed put while the content moved by `shift`, and once
    /// two frames in a row find the same ones, matches without them from then on. Returns the
    /// fingerprints of `frame` over the columns now matched on.
    fn watch_edges(&mut self, frame: &[u32], band: &Range<usize>, shift: i32, info: Info) -> Info {
        let found = self.static_edges(frame, band, shift);
        let confirmed = self.edge_seen == Some(found);
        self.edge_seen = Some(found);
        if !confirmed || found == self.edge {
            return info;
        }
        self.edge = found;
        self.cols = found.0..self.w - found.1;
        self.info = Info::of(&self.pixels, self.w, &self.cols);
        self.last_info = Info::of(&self.last, self.w, &self.cols);
        self.rebuild_index();
        self.edits += 1;
        Info::of(frame, self.w, &self.cols)
    }

    /// The widths of the bands at the left and right edge whose columns follow the screen rather
    /// than the content: they equal the last frame where they are, and not where the content
    /// went. Columns that are the same everywhere prove nothing, and end a band.
    fn static_edges(&self, frame: &[u32], band: &Range<usize>, shift: i32) -> (usize, usize) {
        let w = self.w;
        let mut still = vec![0u32; w];
        let mut moved = vec![0u32; w];
        for r in band.clone() {
            let q = r as i32 + shift;
            if q < band.start as i32 || q >= band.end as i32 {
                continue;
            }
            let (now, same, shifted) = (&frame[r * w..(r + 1) * w], &self.last[r * w..(r + 1) * w], &self.last[q as usize * w..(q as usize + 1) * w]);
            for x in 0..w {
                let (here, there) = ((now[x] ^ same[x]) & RGB == 0, (now[x] ^ shifted[x]) & RGB == 0);
                still[x] += (here && !there) as u32;
                moved[x] += (there && !here) as u32;
            }
        }
        let kind = |x: usize| match (still[x] >= MIN_STILL && still[x] >= 4 * moved[x], still[x] == 0 && moved[x] == 0) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        };
        let reach = |from_left: bool| {
            let mut last_static = 0;
            for (i, x) in (0..w).map(|i| if from_left { i } else { w - 1 - i }).enumerate() {
                match kind(x) {
                    Some(true) => last_static = i + 1,
                    Some(false) => {}
                    None => break,
                }
            }
            last_static
        };
        let (left, right) = (reach(true), reach(false));
        if left + right > w / 2 { (0, 0) } else { (left, right) }
    }

    /// Lets the header shrink to what still stays put once frames keep contradicting it.
    fn shed_header(&mut self, info: &Info, (header, footer): (usize, usize)) -> (usize, usize) {
        let last = &self.last_info;
        let mut kept = 0;
        for r in (0..header).take_while(|&r| info.hash[r] == last.hash[r]) {
            if !info.flat[r] {
                kept = r + 1;
            }
        }
        self.contradicted = 0;
        self.header = kept;
        (kept, footer)
    }

    fn place(&self, frame: &[u32], info: &Info, band: &Range<usize>, known: usize, expect: Option<i32>) -> Option<(Candidate, bool)> {
        let mut found = if self.edge == (0, 0) { self.central(frame, band, known, expect) } else { Vec::new() };
        if found.is_empty() {
            found = self.exact(info, band, known, expect);
        }
        if found.is_empty() {
            found = self.tolerant(frame, band, known, expect);
        }
        self.choose(found, expect)
    }

    fn exact(&self, info: &Info, band: &Range<usize>, known: usize, expect: Option<i32>) -> Vec<Candidate> {
        let mut votes: HashMap<i32, u32> = HashMap::new();
        for r in band.clone().filter(|&r| !info.flat[r]) {
            if let Some(rows) = self.index.get(&info.hash[r]).filter(|rows| rows.len() <= MAX_BUCKET) {
                for &j in rows.iter().filter(|&&j| (j as usize) < known) {
                    *votes.entry(j as i32 - r as i32).or_default() += 1;
                }
            }
        }
        let mut top: Vec<(i32, u32)> = votes.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut ys: Vec<i32> = top.into_iter().take(TOP).map(|(y, _)| y).collect();
        self.add_expected(&mut ys, expect);
        let rows = known;
        ys.into_iter()
            .map(|y| {
                let mut c = Candidate { y, matched: 0, compared: 0 };
                for r in overlap(band, y, self.header, rows) {
                    let j = (y + r as i32) as usize;
                    if info.flat[r] && self.info.flat[j] {
                        continue;
                    }
                    c.compared += 1;
                    c.matched += (info.hash[r] == self.info.hash[j]) as u32;
                }
                c
            })
            .filter(|c| c.accepted(false))
            .collect()
    }

    fn add_expected(&self, ys: &mut Vec<i32>, expect: Option<i32>) {
        for y in [Some(self.y), expect.map(|e| self.y + e)].into_iter().flatten() {
            if !ys.contains(&y) {
                ys.push(y);
            }
        }
    }

    /// [`Stitcher::exact`] on the middle half of the columns only, near where the frame was: until
    /// static bands at the edges (a scrollbar, a sidebar) are known, they would otherwise pull the
    /// choice between look-alike placements towards no movement.
    fn central(&self, frame: &[u32], band: &Range<usize>, known: usize, expect: Option<i32>) -> Vec<Candidate> {
        let w = self.w;
        if w < 64 {
            return Vec::new();
        }
        let cols = w / 4..w - w / 4;
        let lo = (self.y - self.h as i32).clamp(0, known as i32) as usize;
        let hi = (self.y + 2 * self.h as i32).clamp(0, known as i32) as usize;
        let mine = Info::of(&frame[band.start * w..band.end * w], w, &cols);
        let theirs = Info::of(&self.pixels[lo * w..hi * w], w, &cols);
        let mut rows: HashMap<u64, Vec<usize>> = HashMap::new();
        for (k, (&hash, &flat)) in theirs.hash.iter().zip(&theirs.flat).enumerate() {
            if !flat {
                rows.entry(hash).or_default().push(lo + k);
            }
        }
        let mut votes: HashMap<i32, u32> = HashMap::new();
        for (i, (&hash, &flat)) in mine.hash.iter().zip(&mine.flat).enumerate() {
            if let Some(list) = rows.get(&hash).filter(|list| !flat && list.len() <= MAX_BUCKET) {
                for &j in list {
                    *votes.entry(j as i32 - (band.start + i) as i32).or_default() += 1;
                }
            }
        }
        let mut top: Vec<(i32, u32)> = votes.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut ys: Vec<i32> = top.into_iter().take(TOP).map(|(y, _)| y).collect();
        self.add_expected(&mut ys, expect);
        ys.into_iter()
            .map(|y| {
                let mut c = Candidate { y, matched: 0, compared: 0 };
                for r in overlap(band, y, self.header, known) {
                    let j = (y + r as i32) as usize;
                    if !(lo..hi).contains(&j) {
                        continue;
                    }
                    let (flat_mine, flat_theirs) = (mine.flat[r - band.start], theirs.flat[j - lo]);
                    if flat_mine && flat_theirs {
                        continue;
                    }
                    c.compared += 1;
                    c.matched += (mine.hash[r - band.start] == theirs.hash[j - lo]) as u32;
                }
                c
            })
            .filter(|c| c.accepted(false))
            .collect()
    }

    fn tolerant(&self, frame: &[u32], band: &Range<usize>, known: usize, expect: Option<i32>) -> Vec<Candidate> {
        let w = self.w;
        let rows = known;
        let profiles: Vec<Profile> = band.clone().map(|r| Profile::of(&frame[r * w + self.cols.start..r * w + self.cols.end])).collect();
        let lo = (self.y - self.h as i32).clamp(0, rows as i32) as usize;
        let hi = (self.y + 2 * self.h as i32).clamp(0, rows as i32) as usize;
        let body: Vec<Profile> = (lo..hi).map(|j| Profile::of(&self.pixels[j * w + self.cols.start..j * w + self.cols.end])).collect();
        let mut distinct: Vec<usize> = (0..profiles.len()).filter(|&i| !profiles[i].flat()).collect();
        if distinct.len() > ANCHORS {
            let stride = distinct.len() / ANCHORS + 1;
            distinct = distinct.into_iter().step_by(stride).collect();
        }
        let mut votes: HashMap<i32, u32> = HashMap::new();
        for i in distinct {
            for (k, p) in body.iter().enumerate() {
                if profiles[i].close(p) {
                    *votes.entry((lo + k) as i32 - (band.start + i) as i32).or_default() += 1;
                }
            }
        }
        let mut top: Vec<(i32, u32)> = votes.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut ys: Vec<i32> = top.into_iter().take(TOP).map(|(y, _)| y).collect();
        self.add_expected(&mut ys, expect);
        ys.into_iter()
            .map(|y| {
                let mut c = Candidate { y, matched: 0, compared: 0 };
                for r in overlap(band, y, self.header, rows) {
                    let j = (y + r as i32) as usize;
                    let mine = &profiles[r - band.start];
                    let theirs = if (lo..hi).contains(&j) { body[j - lo] } else { Profile::of(&self.pixels[j * w + self.cols.start..j * w + self.cols.end]) };
                    if mine.flat() && theirs.flat() {
                        continue;
                    }
                    c.compared += 1;
                    c.matched += mine.close(&theirs) as u32;
                }
                c
            })
            .filter(|c| c.accepted(true))
            .collect()
    }

    /// The best placement, and whether it's a guess: weakly evidenced, or one of several that fit
    /// with none of them the step that was expected.
    fn choose(&self, mut found: Vec<Candidate>, expect: Option<i32>) -> Option<(Candidate, bool)> {
        found.sort_by(|a, b| b.score().total_cmp(&a.score()).then(b.matched.cmp(&a.matched)));
        let best = *found.first()?;
        let weak = |c: &Candidate| c.matched < WEAK_MATCHED;
        let shift = |c: &Candidate| c.y - self.y;
        let near = |c: &Candidate| {
            expect.is_some_and(|e| shift(c).signum() == e.signum() && (shift(c) - e).abs() <= (e.abs() / 4).max(6))
        };
        let close = |c: &Candidate| c.score() >= best.score() - RIVAL_GAP;
        let rivals: Vec<Candidate> = found[1..]
            .iter()
            .copied()
            .filter(|c| close(c) && (c.matched * 2 >= best.matched || near(c) && c.matched >= WEAK_MATCHED / 2))
            .collect();
        if rivals.is_empty() {
            return Some((best, weak(&best)));
        }
        let Some(expected) = expect else { return Some((best, true)) };
        let mut agreeing: Vec<Candidate> = std::iter::once(best).chain(rivals).filter(near).collect();
        agreeing.sort_by_key(|c| (shift(c) - expected).abs());
        match agreeing.as_slice() {
            [only] => Some((*only, weak(only))),
            [first, ..] => Some((*first, true)),
            [] => Some((best, true)),
        }
    }

    fn commit(&mut self, frame: &[u32], info: Info, (header, footer): (usize, usize), found: Candidate, uncertain: bool) -> Outcome {
        let w = self.w;
        let shift = found.y - self.y;
        self.header = header;
        if footer > self.footer {
            let keep = self.info.len().saturating_sub(footer - self.footer);
            self.pixels.truncate(keep * w);
            self.info.hash.truncate(keep);
            self.info.flat.truncate(keep);
            self.seams.retain(|s| s.row < keep);
            self.footer = footer;
            self.edits += 1;
            self.rebuild_index();
        }
        let mut y = found.y;
        let mut added = 0;
        let mut full = false;
        if y < 0 {
            let want = (-y) as usize;
            let end = (header + want).min(self.h - footer);
            let take = want.min(self.room()).min(end.saturating_sub(header));
            let rows = &frame[(end - take) * w..end * w];
            self.pixels.splice(header * w..header * w, rows.iter().map(|p| p | OPAQUE));
            let new = Info::of(rows, w, &self.cols);
            self.info.hash.splice(header..header, new.hash);
            self.info.flat.splice(header..header, new.flat);
            for seam in self.seams.iter_mut().filter(|s| s.row >= header) {
                seam.row += take;
            }
            if take > 0 {
                self.seams.push(Seam { row: header, uncertain });
                self.seams.sort_by_key(|s| s.row);
            }
            self.edits += 1;
            self.rebuild_index();
            y += take as i32;
            added += take;
            full |= take < want;
        }
        let start = ((self.info.len() as i32 - y).max(0) as usize).max(header);
        let end = self.h - footer;
        if start < end {
            let take = (end - start).min(self.room());
            let at = self.info.len();
            let rows = &frame[start * w..(start + take) * w];
            self.pixels.extend(rows.iter().map(|p| p | OPAQUE));
            let new = Info::of(rows, w, &self.cols);
            for (k, (&hash, &flat)) in new.hash.iter().zip(&new.flat).enumerate() {
                if !flat {
                    self.index.entry(hash).or_default().push((at + k) as u32);
                }
            }
            self.info.hash.extend(new.hash);
            self.info.flat.extend(new.flat);
            if take > 0 {
                self.seams.push(Seam { row: at, uncertain });
            }
            added += take;
            full |= take < end - start;
        }
        if shift == 0 && !uncertain {
            self.refresh(frame, &info, header..end, y);
        }
        self.y = y;
        self.last.clear();
        self.last.extend_from_slice(frame);
        self.last_info = info;
        self.footer_pixels = frame[(self.h - footer) * w..].iter().map(|p| p | OPAQUE).collect();
        if shift != 0 {
            self.shift = Some(shift);
        }
        match (shift, added) {
            _ if full => Outcome::Full,
            (0, 0) => Outcome::Unchanged,
            _ => Outcome::Placed { shift, added, uncertain },
        }
    }

    /// Takes over what changed in place (an image that loaded, a progress bar).
    fn refresh(&mut self, frame: &[u32], info: &Info, band: Range<usize>, y: i32) {
        let w = self.w;
        let band_start = band.start;
        let mut changed = false;
        for r in band {
            let j = y + r as i32;
            if j < 0 || j as usize >= self.info.len() || self.info.hash[j as usize] == info.hash[r] {
                continue;
            }
            let j = j as usize;
            for (to, from) in self.pixels[j * w..(j + 1) * w].iter_mut().zip(&frame[r * w..(r + 1) * w]) {
                *to = from | OPAQUE;
            }
            if !self.info.flat[j] {
                self.unindex(self.info.hash[j], j as u32);
            }
            self.info.hash[j] = info.hash[r];
            self.info.flat[j] = info.flat[r];
            if !info.flat[r] {
                self.index.entry(info.hash[r]).or_default().push(j as u32);
            }
            changed = true;
        }
        if changed {
            let first = self.retaken.unwrap_or(usize::MAX);
            self.retaken = Some(first.min(y.max(0) as usize + band_start));
        }
    }

    fn unindex(&mut self, hash: u64, row: u32) {
        if let Some(rows) = self.index.get_mut(&hash) {
            rows.retain(|&r| r != row);
            if rows.is_empty() {
                self.index.remove(&hash);
            }
        }
    }
}

/// The frame rows of `band` that lie on the image's content (rows `top` to `rows`) when the
/// frame's first row is on row `y`.
fn overlap(band: &Range<usize>, y: i32, top: usize, rows: usize) -> Range<usize> {
    let lo = band.start.max((top as i32 - y).max(0) as usize);
    let hi = band.end.min((rows as i32 - y).max(0) as usize);
    lo..hi.max(lo)
}
