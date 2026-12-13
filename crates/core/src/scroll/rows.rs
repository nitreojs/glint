//! Per-row fingerprints: exact hashes for the fast path and coarse luminance profiles for
//! frames an app re-rendered slightly differently.

use std::ops::Range;

pub(super) const RGB: u32 = 0x00FF_FFFF;
pub(super) const OPAQUE: u32 = 0xFF00_0000;
const BINS: usize = 16;
/// A row whose luminance spans less than this carries no evidence for the tolerant match.
const FLAT_CONTRAST: u8 = 24;
const CLOSE_SUM: i32 = 64;
const CLOSE_MAX: i32 = 24;

pub(super) struct Info {
    pub hash: Vec<u64>,
    /// The row is a single colour, so it matches anywhere.
    pub flat: Vec<bool>,
}

impl Info {
    /// The fingerprints of `pixels`' rows, `w` wide, over the columns `cols` only.
    pub fn of(pixels: &[u32], w: usize, cols: &Range<usize>) -> Info {
        let rows = pixels.len() / w;
        let mut info = Info { hash: Vec::with_capacity(rows), flat: Vec::with_capacity(rows) };
        for row in pixels.chunks_exact(w) {
            let (hash, flat) = hash_row(&row[cols.clone()]);
            info.hash.push(hash);
            info.flat.push(flat);
        }
        info
    }

    pub fn len(&self) -> usize {
        self.hash.len()
    }
}

pub(super) fn hash_row(row: &[u32]) -> (u64, bool) {
    let first = row[0] & RGB;
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    let mut flat = true;
    for &p in row {
        let p = p & RGB;
        flat &= p == first;
        hash = (hash ^ p as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }
    (hash, flat)
}

#[derive(Clone, Copy)]
pub(super) struct Profile {
    bins: [u8; BINS],
    contrast: u8,
}

impl Profile {
    pub fn of(row: &[u32]) -> Profile {
        let w = row.len();
        let mut sums = [0u32; BINS];
        let mut counts = [0u32; BINS];
        let (mut lo, mut hi) = (255u32, 0u32);
        for (x, &p) in row.iter().enumerate() {
            let luma = luma(p);
            lo = lo.min(luma);
            hi = hi.max(luma);
            let bin = x * BINS / w;
            sums[bin] += luma;
            counts[bin] += 1;
        }
        let mut bins = [0u8; BINS];
        for ((bin, sum), count) in bins.iter_mut().zip(sums).zip(counts) {
            *bin = (sum / count.max(1)) as u8;
        }
        Profile { bins, contrast: (hi - lo) as u8 }
    }

    pub fn flat(&self) -> bool {
        self.contrast < FLAT_CONTRAST
    }

    pub fn close(&self, other: &Profile) -> bool {
        let mut sum = 0;
        for (a, b) in self.bins.iter().zip(&other.bins) {
            let d = (*a as i32 - *b as i32).abs();
            if d > CLOSE_MAX {
                return false;
            }
            sum += d;
        }
        sum <= CLOSE_SUM
    }
}

fn luma(p: u32) -> u32 {
    let (r, g, b) = ((p >> 16) & 255, (p >> 8) & 255, p & 255);
    (r * 54 + g * 183 + b * 19) >> 8
}
