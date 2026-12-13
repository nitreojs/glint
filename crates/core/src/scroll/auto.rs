//! Sizing the steps of an automatic scroll and telling when it is over.

use super::Outcome;

/// How much of the moving part of the frame each step should bring in.
const TARGET: f32 = 0.65;
/// A step after an uncertain placement stays shorter, so the next one overlaps more.
const CAUTIOUS: f32 = 0.45;
const MAX_NOTCHES: i32 = 40;
/// Steps in a row that change nothing before the scroll counts as over.
const STALLS: u32 = 2;
/// How long a step may take to show once a notch's distance is known, and before.
const GRACE_MS: u64 = 140;
const FIRST_GRACE_MS: u64 = 700;

/// What an automatic scroll does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Scroll down by this many wheel notches.
    Wheel(i32),
    /// The region stopped changing after scrolling: the end of the content.
    End,
    /// The very first steps changed nothing: the target takes no posted wheel messages.
    Unsupported,
    /// The frame couldn't be placed, or the content moved the wrong way.
    Lost,
    /// The height limit was reached.
    Limit,
}

pub struct Auto {
    notch: Option<f32>,
    sent: i32,
    /// Notches posted since a step last moved the content, resends included.
    pending: i32,
    stalls: u32,
}

impl Default for Auto {
    fn default() -> Auto {
        Auto::new()
    }
}

impl Auto {
    pub fn new() -> Auto {
        Auto { notch: None, sent: 1, pending: 1, stalls: 0 }
    }

    /// How long to wait for a step to show before taking it for a stall: a target that has never
    /// moved may start slowly.
    pub fn grace_ms(&self) -> u64 {
        if self.notch.is_some() { GRACE_MS } else { FIRST_GRACE_MS }
    }

    /// The first step is a single notch, which tells how far one goes.
    pub fn first(&mut self) -> Step {
        self.sent = 1;
        self.pending = 1;
        self.stalls = 0;
        Step::Wheel(1)
    }

    /// The shift expected from the step just sent, once a notch's distance is known.
    pub fn expected(&self) -> Option<i32> {
        self.notch.map(|n| (n * self.pending as f32).round() as i32)
    }

    pub fn pixels_per_notch(&self) -> Option<f32> {
        self.notch
    }

    /// What follows the step just sent, given what its settled frame did to the image.
    /// `band` is how tall the moving part of the frames is now.
    pub fn settled(&mut self, outcome: Outcome, band: usize) -> Step {
        match outcome {
            Outcome::Placed { shift, uncertain, .. } if shift > 0 => {
                self.stalls = 0;
                self.learn(shift);
                let share = if uncertain { CAUTIOUS } else { TARGET };
                self.sent = ((band as f32 * share / self.notch.unwrap_or(1.0)).round() as i32).clamp(1, MAX_NOTCHES);
                self.pending = self.sent;
                Step::Wheel(self.sent)
            }
            Outcome::Placed { .. } | Outcome::Lost => Step::Lost,
            Outcome::Full => Step::Limit,
            Outcome::Unchanged => {
                self.stalls += 1;
                match (self.stalls >= STALLS, self.notch) {
                    (false, _) => {
                        self.pending += self.sent;
                        Step::Wheel(self.sent)
                    }
                    (true, Some(_)) => Step::End,
                    (true, None) => Step::Unsupported,
                }
            }
            Outcome::Seeded => self.first(),
        }
    }

    /// A shift shorter than expected is the end of the content nearing, not a shorter notch.
    fn learn(&mut self, shift: i32) {
        let per_notch = shift as f32 / self.pending.max(1) as f32;
        self.notch = match self.notch {
            None => Some(per_notch),
            Some(known) if per_notch >= known * 0.8 => Some((known + per_notch) / 2.0),
            known => known,
        };
    }
}

#[cfg(test)]
#[path = "auto_tests.rs"]
mod tests;
