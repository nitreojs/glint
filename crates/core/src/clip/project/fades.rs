use super::{Clip, Range, crossfade_gain, fade_k};
use crate::clip::info::Track;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundFades {
    pub fade_in: i64,
    pub fade_out: i64,
    pub cross_in: bool,
    pub cross_out: bool,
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

        let (cross_in, cross_out) = (fade_in > 0, fade_out > 0);
        let len = stop - self.at;
        if !cross_in {
            fade_in = self.sound_fades.0.clamp(0, len - fade_out);
        }

        if !cross_out {
            fade_out = self.sound_fades.1.clamp(0, len - fade_in);
        }

        SoundFades {
            fade_in,
            fade_out,
            cross_in,
            cross_out,
        }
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
