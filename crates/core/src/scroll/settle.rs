//! Telling when a scrolled region has stopped moving: two grabs alike, or alike but for a small
//! patch that keeps changing (a caret, a spinner, a gif), else a timeout.

use super::rows::RGB;

/// What counts as a small patch: the share of the frame its bounding box covers.
const SMALL_AREA: f32 = 0.04;
/// Grabs after the first without big changes before the frame counts as settled.
const QUIET: u32 = 1;
/// A region that never settles gives its latest frame after this long.
const TIMEOUT_MS: u64 = 1500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Still changing.
    Moving,
    /// Settled on something new: this frame is for the stitcher.
    Settled,
    /// Settled on what was already handed over.
    Idle,
}

pub struct Settle {
    w: usize,
    previous: Vec<u32>,
    handed: Vec<u32>,
    quiet: u32,
    need: u32,
    since_ms: u64,
}

impl Settle {
    pub fn new(w: usize) -> Settle {
        Settle { w, previous: Vec::new(), handed: Vec::new(), quiet: 0, need: QUIET, since_ms: 0 }
    }

    /// Takes `n` grabs in a row without big changes, instead of the usual one, as settled.
    pub fn set_quiet(&mut self, n: u32) {
        self.need = n;
    }

    /// Forgets what was handed over, so the next settled frame is handed over again (after the
    /// target was scrolled, say).
    pub fn rearm(&mut self, now_ms: u64) {
        self.handed.clear();
        self.quiet = 0;
        self.since_ms = now_ms;
    }

    /// Judges the next grab, taken `now_ms` after some fixed start.
    pub fn feed(&mut self, frame: &[u32], now_ms: u64) -> Verdict {
        if self.previous.is_empty() {
            self.previous = frame.to_vec();
            self.since_ms = now_ms;
            return Verdict::Moving;
        }
        let change = self.change(&self.previous, frame);
        self.quiet = if change.is_none_or(|area| area <= SMALL_AREA) { self.quiet + 1 } else { 0 };
        self.previous.clear();
        self.previous.extend_from_slice(frame);
        let timed_out = now_ms.saturating_sub(self.since_ms) >= TIMEOUT_MS;
        if self.quiet < self.need && !timed_out {
            return Verdict::Moving;
        }
        let new = self.handed.is_empty() || self.change(&self.handed, frame).is_some_and(|area| area > SMALL_AREA);
        self.since_ms = now_ms;
        if !new {
            return Verdict::Idle;
        }
        self.handed.clear();
        self.handed.extend_from_slice(frame);
        Verdict::Settled
    }

    /// The share of the frame covered by the bounding box of what differs; none if nothing does.
    fn change(&self, a: &[u32], b: &[u32]) -> Option<f32> {
        let w = self.w;
        let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
        for (y, (ra, rb)) in a.chunks_exact(w).zip(b.chunks_exact(w)).enumerate() {
            let Some(first) = ra.iter().zip(rb).position(|(p, q)| (p ^ q) & RGB != 0) else { continue };
            let last = ra.iter().zip(rb).rposition(|(p, q)| (p ^ q) & RGB != 0).unwrap_or(first);
            x0 = x0.min(first);
            x1 = x1.max(last);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        (x0 != usize::MAX).then(|| ((x1 - x0 + 1) * (y1 - y0 + 1)) as f32 / a.len() as f32)
    }
}

#[cfg(test)]
#[path = "settle_tests.rs"]
mod tests;
