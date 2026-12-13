//! Sizing the steps of an automatic scroll and telling when it is over.

use super::Outcome;

/// How much of the moving part of the frame each step should bring in.
const TARGET: f32 = 0.65;
/// A step after an uncertain placement stays shorter, so the next one overlaps more.
const CAUTIOUS: f32 = 0.45;
const MAX_NOTCHES: i32 = 40;
/// Steps in a row that change nothing before the scroll counts as over.
const STALLS: u32 = 2;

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
    band: i32,
    notch: Option<f32>,
    sent: i32,
    stalls: u32,
}

impl Auto {
    /// For frames whose moving part is `band` rows tall.
    pub fn new(band: usize) -> Auto {
        Auto { band: band as i32, notch: None, sent: 1, stalls: 0 }
    }

    /// The first step is a single notch, which tells how far one goes.
    pub fn first(&mut self) -> Step {
        self.sent = 1;
        self.stalls = 0;
        Step::Wheel(1)
    }

    /// The shift expected from the step just sent, once a notch's distance is known.
    pub fn expected(&self) -> Option<i32> {
        self.notch.map(|n| (n * self.sent as f32).round() as i32)
    }

    pub fn pixels_per_notch(&self) -> Option<f32> {
        self.notch
    }

    /// What follows the step just sent, given what its settled frame did to the image.
    pub fn settled(&mut self, outcome: Outcome) -> Step {
        match outcome {
            Outcome::Placed { shift, uncertain, .. } if shift > 0 => {
                self.stalls = 0;
                self.learn(shift);
                let share = if uncertain { CAUTIOUS } else { TARGET };
                self.sent = ((self.band as f32 * share / self.notch.unwrap_or(1.0)).round() as i32).clamp(1, MAX_NOTCHES);
                Step::Wheel(self.sent)
            }
            Outcome::Placed { .. } | Outcome::Lost => Step::Lost,
            Outcome::Full => Step::Limit,
            Outcome::Unchanged => {
                self.stalls += 1;
                match (self.stalls >= STALLS, self.notch) {
                    (false, _) => Step::Wheel(self.sent),
                    (true, Some(_)) => Step::End,
                    (true, None) => Step::Unsupported,
                }
            }
            Outcome::Seeded => self.first(),
        }
    }

    /// A shift shorter than expected is the end of the content nearing, not a shorter notch.
    fn learn(&mut self, shift: i32) {
        let per_notch = shift as f32 / self.sent as f32;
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
