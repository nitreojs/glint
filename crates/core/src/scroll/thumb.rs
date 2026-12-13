//! The stitched image scaled down to a fixed width, kept up to date as rows are added.

use super::Stitcher;

pub struct Thumb {
    src_w: usize,
    width: usize,
    scale: f32,
    pixels: Vec<u32>,
    done: usize,
    edits: u32,
    changed_from: usize,
}

impl Thumb {
    /// A thumbnail of `src_w`-wide rows at most `width` wide (never enlarged).
    pub fn new(src_w: usize, width: usize) -> Thumb {
        let scale = (width as f32 / src_w as f32).min(1.0);
        Thumb { src_w, width: ((src_w as f32 * scale).round() as usize).max(1), scale, pixels: Vec::new(), done: 0, edits: 0, changed_from: 0 }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn rows(&self) -> usize {
        self.pixels.len() / self.width
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// Copies the rows changed by the last [`Thumb::update`] into `other`, which has been given
    /// every update before it.
    pub fn mirror(&self, other: &mut Thumb) {
        other.pixels.truncate(self.changed_from * self.width);
        other.pixels.extend_from_slice(&self.pixels[self.changed_from * self.width..]);
    }

    /// The thumbnail row that source row `row` falls on.
    pub fn row_of(&self, row: usize) -> usize {
        (row as f32 * self.scale) as usize
    }

    /// Scales what `stitcher` gained since the last call; rows near the bottom are redone as
    /// the footer changes, all of them when rows above were touched.
    pub fn update(&mut self, stitcher: &mut Stitcher) {
        if self.edits != stitcher.edits() {
            self.edits = stitcher.edits();
            self.done = 0;
        }
        if let Some(row) = stitcher.take_retaken() {
            self.done = self.done.min(self.row_of(row));
        }
        self.changed_from = self.done;
        let height = stitcher.height();
        let total = ((height as f32 * self.scale).ceil() as usize).max(1);
        let stable = (((height - stitcher.sticky().1) as f32 * self.scale).floor() as usize).min(total);
        self.pixels.truncate(self.done * self.width);
        for y in self.done..total {
            let from = ((y as f32 / self.scale) as usize).min(height - 1);
            let to = (((y + 1) as f32 / self.scale).ceil() as usize).clamp(from + 1, height);
            let row = self.scale_row(stitcher, from, to);
            self.pixels.extend(row);
        }
        self.done = stable;
    }

    fn scale_row(&self, stitcher: &Stitcher, r0: usize, r1: usize) -> Vec<u32> {
        let mut sums = vec![[0u32; 3]; self.width];
        let mut counts = vec![0u32; self.width];
        for r in r0..r1 {
            for (x, &p) in stitcher.row(r).iter().enumerate().take(self.src_w) {
                let o = (x * self.width / self.src_w).min(self.width - 1);
                sums[o][0] += (p >> 16) & 255;
                sums[o][1] += (p >> 8) & 255;
                sums[o][2] += p & 255;
                counts[o] += 1;
            }
        }
        sums.iter()
            .zip(&counts)
            .map(|(s, &n)| {
                let n = n.max(1);
                0xFF00_0000 | ((s[0] / n) << 16) | ((s[1] / n) << 8) | (s[2] / n)
            })
            .collect()
    }
}
