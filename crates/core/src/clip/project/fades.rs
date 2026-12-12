use std::sync::Arc;

use super::{Clip, Range, crossfade_gain, fade_k};
use crate::clip::edit::{Edit, Lane, TimedRange};
use crate::clip::info::Track;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundFades {
    pub fade_in: i64,
    pub fade_out: i64,
    pub cross_in: bool,
    pub cross_out: bool,
}

impl SoundFades {
    pub fn new(
        (start, end): (i64, i64),
        (mut fade_in, mut fade_out): (i64, i64),
        len: i64,
    ) -> Self {
        let (cross_in, cross_out) = (fade_in > 0, fade_out > 0);
        if !cross_in {
            fade_in = start.clamp(0, (len - fade_out).max(0));
        }

        if !cross_out {
            fade_out = end.clamp(0, (len - fade_in).max(0));
        }

        Self {
            fade_in,
            fade_out,
            cross_in,
            cross_out,
        }
    }

    pub fn level(self, span: Range, t: i64) -> f32 {
        fade_level(span, t, self.fade_in, self.fade_out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FadePiece {
    pub piece: TimedRange,
    span: Range,
    fades: SoundFades,
}

impl FadePiece {
    pub fn envelope_at(self, at: i64) -> (Range, SoundFades) {
        let span = Range {
            start: at + self.span.start,
            end: at + self.span.end,
        };

        (span, self.fades)
    }

    pub fn level(self, source: i64) -> f32 {
        let offset = self
            .piece
            .speed
            .output_delta(source - self.piece.range.start);

        self.fades.level(self.span, offset)
    }
}

impl Edit {
    pub fn fade_pieces(&self, lane: &Lane, cross: (i64, i64)) -> Arc<[FadePiece]> {
        if lane.fades == (0, 0) {
            return lane.joined_fades.clone();
        }

        let pieces = self.timed();
        let len = pieces.iter().map(|piece| piece.len()).sum();
        let mut fades = SoundFades::new(lane.fades, cross, len);
        if fades.cross_in {
            fades.fade_in = 0;
        }

        if fades.cross_out {
            fades.fade_out = 0;
        }

        let mut at = 0;
        let mut result = Vec::new();
        for piece in pieces {
            let span = Range {
                start: -at,
                end: len - at,
            };
            at += piece.len();
            if span.start > -fades.fade_in || at > len - fades.fade_out {
                result.push(FadePiece { piece, span, fades });
            }
        }

        result.into()
    }
}

pub(super) fn trim_fades(fades: &mut (i64, i64), start: bool, len: i64) {
    let (near, far) = if start {
        (&mut fades.0, &mut fades.1)
    } else {
        (&mut fades.1, &mut fades.0)
    };
    *far = (*far).min(len);
    *near = (*near).min(len - *far);
}

impl Clip {
    pub fn sound_fades_among<'a>(
        &'a self,
        others: impl IntoIterator<Item = &'a Self>,
        end: i64,
        tracks: impl Fn(usize) -> &'a [Track] + Copy,
    ) -> SoundFades {
        let Some(row) = self.sound_name(tracks) else {
            return SoundFades::default();
        };

        let until = self.at.saturating_add(self.edit.range.len());
        let stop = until.min(end);
        if stop <= self.at {
            return SoundFades::default();
        }

        let (mut fade_in, mut fade_out) = (0, 0);
        for other in others {
            let other_end = other.at.saturating_add(other.edit.range.len());
            if other.key == self.key
                || other.at >= stop
                || other_end <= self.at
                || other.sound_name(tracks) != Some(row)
                || other.edit.lanes[0].muted
            {
                continue;
            }

            if other.at < self.at && other_end < until {
                fade_in = fade_in.max(other_end.min(end) - self.at);
            } else if other.at > self.at && other_end > until {
                fade_out = fade_out.max(stop - other.at);
            }
        }

        SoundFades::new(self.sound_fades, (fade_in, fade_out), stop - self.at)
    }
}

pub fn fade_level(span: Range, t: i64, fade_in: i64, fade_out: i64) -> f32 {
    let mut level = 1.0;
    if fade_in > 0 && t < span.start + fade_in {
        let range = Range {
            start: span.start,
            end: span.start + fade_in,
        };
        level *= crossfade_gain(fade_k(range, t));
    }

    if fade_out > 0 && t >= span.end - fade_out {
        let range = Range {
            start: span.end - fade_out,
            end: span.end,
        };
        level *= crossfade_gain(1.0 - fade_k(range, t));
    }

    level
}
