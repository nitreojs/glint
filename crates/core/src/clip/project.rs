//! Several videos on one timeline, like an editor with stacked video tracks.
//!
//! A project holds video tracks, top first. Each track holds clips: a source video, where it starts
//! on the project's clock, and its own [`Edit`] (trim, cut pieces, speed, sound lanes), so
//! everything the single-video editor does still happens inside a clip. A clip on a track can
//! overlap the end of the clip before it there, partly (never covering it), and the overlap is a
//! crossfade: the picture blends from the earlier clip into the later one and their sounds fade
//! across. No more than two clips on a track ever play at once. Where clips on different tracks
//! overlap, the one on the higher track is the one shown (like a full-opacity track over
//! another); every clip's sound plays.

use serde::{Deserialize, Serialize};

use super::edit::{Edit, Speed, TimedRange};
use super::math::Range;

mod fades;
pub mod file;
mod sound;

pub use fades::{FadePiece, SoundFades, fade_level};

/// A video on the project's timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    /// Stays with the clip as it moves, unlike its [`ClipId`].
    pub key: u32,
    /// Which of the project's source videos this shows.
    pub source: usize,
    /// Where its first kept frame plays, on the project's clock.
    pub at: i64,
    /// What's kept of the source and how it plays.
    pub edit: Edit,
    #[serde(default)]
    pub sound_fades: (i64, i64),
}

impl Clip {
    pub fn new(source: usize, at: i64, edit: Edit) -> Self {
        Clip {
            key: 0,
            source,
            at: at.max(0),
            edit,
            sound_fades: (0, 0),
        }
    }

    /// How long it plays.
    pub fn len(&self) -> i64 {
        self.edit.timed().iter().map(|p| p.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }

    pub fn end(&self) -> i64 {
        self.at + self.len()
    }

    pub fn span(&self) -> Range {
        Range { start: self.at, end: self.end() }
    }

    /// Where source time `source` plays on the project's clock: within a kept piece, or at the
    /// start of the next one after a cut.
    pub fn project_at(&self, source: i64) -> i64 {
        let mut offset = 0;
        for TimedRange { range, speed } in self.edit.timed() {
            if source < range.end {
                return self.at + offset + speed.output_delta((source - range.start).max(0));
            }
            offset += speed.output_len(range.len());
        }
        self.at + offset
    }

    /// The source time shown `t` into the project, when the clip is playing then.
    pub fn source_at(&self, t: i64) -> Option<i64> {
        let mut offset = t.checked_sub(self.at)?;
        if offset < 0 {
            return None;
        }
        for TimedRange { range, speed } in self.edit.timed() {
            let len = speed.output_len(range.len());
            if offset < len {
                return Some((range.start + speed.source_delta(offset)).min(range.end - 1));
            }
            offset -= len;
        }
        None
    }
}

/// One row of video. Its clips are kept in time order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoTrack {
    #[serde(default)]
    pub number: u32,
    pub clips: Vec<Clip>,
    /// Hidden tracks aren't shown or exported, and let the tracks under them through.
    pub hidden: bool,
}

impl VideoTrack {
    fn new(number: u32, clip: Clip) -> Self {
        Self {
            number,
            clips: vec![clip],
            hidden: false,
        }
    }

    /// Whether `span` fits among the clips but `except`: clear of them, or crossfading with one
    /// before it and one after it. A crossfade overlaps part of a clip, never covers it, and the
    /// clips either side of `span` can't overlap each other, so no more than two ever play at once.
    fn fits(&self, span: Range, except: Option<usize>) -> bool {
        let others = self.clips.iter().enumerate().filter_map(|(i, clip)| {
            (Some(i) != except).then_some(clip)
        });

        Self::fits_among(span, others)
    }

    fn fits_among<'a>(span: Range, others: impl Iterator<Item = &'a Clip>) -> bool {
        let (mut before, mut after): (Option<&Clip>, Option<&Clip>) = (None, None);
        for c in others {
            if c.is_empty() || span.end <= c.at || c.end() <= span.start {
                continue;
            }
            let side = if c.at < span.start && c.end() < span.end {
                &mut before
            } else if span.start < c.at && span.end < c.end() {
                &mut after
            } else {
                return false;
            };
            if side.replace(c).is_some() {
                return false;
            }
        }
        match (before, after) {
            (Some(b), Some(a)) => b.end() <= a.at,
            _ => true,
        }
    }

    fn insert(&mut self, clip: Clip) -> usize {
        let i = self.clips.partition_point(|c| c.at <= clip.at);
        self.clips.insert(i, clip);
        i
    }

    pub fn clip_at(&self, t: i64) -> Option<usize> {
        self.clips.iter().position(|c| c.at <= t && t < c.end())
    }

    /// The clip on view at `t`, and during a crossfade the clip coming in over it with the
    /// crossfade's stretch. A clip covered by another (only an edit made in the editor below can
    /// do that) doesn't crossfade: the earlier one shows.
    fn on_view(&self, t: i64) -> Option<(usize, Option<(usize, Range)>)> {
        let a = self.clip_at(t)?;
        let (ca, rest) = (&self.clips[a], &self.clips[a + 1..]);
        let b = rest.iter().position(|c| c.at <= t && t < c.end()).map(|i| a + 1 + i);
        let fade = b.filter(|&b| self.clips[b].at > ca.at && self.clips[b].end() > ca.end());
        Some((a, fade.map(|b| (b, Range { start: self.clips[b].at, end: ca.end() }))))
    }

    /// How long clip `i` crossfades in from the clip before it, and out into the one after.
    fn fades(&self, i: usize) -> (i64, i64) {
        let Some(c) = self.clips.get(i) else { return (0, 0) };
        let others = || self.clips.iter().enumerate().filter(move |(j, o)| *j != i && !o.is_empty());
        let fade_in = others().filter(|(_, o)| o.at < c.at && o.end() < c.end()).map(|(_, o)| o.end() - c.at).max();
        let fade_out = others().filter(|(_, o)| o.at > c.at && o.end() > c.end()).map(|(_, o)| c.end() - o.at).max();
        (fade_in.unwrap_or(0).max(0), fade_out.unwrap_or(0).max(0))
    }
}

/// How far through a crossfade over `range` time `t` is: 0 at its start, 1 at its end.
pub fn fade_k(range: Range, t: i64) -> f32 {
    ((t - range.start) as f64 / range.len().max(1) as f64).clamp(0.0, 1.0) as f32
}

/// A sound's level `k` of the way into a crossfade (0 silent, 1 full): equal power, so two
/// unrelated sounds crossing keep their loudness through the middle. The one going out is at
/// `crossfade_gain(1 - k)`.
pub fn crossfade_gain(k: f32) -> f32 {
    (k.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin()
}

/// Two clips on one track overlapping: the clip on view fades out while `into` fades in, across
/// `range`, the whole of the overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fade {
    pub into: ClipId,
    pub range: Range,
}

impl Fade {
    /// How much of `into` shows at `t`, from 0 to 1.
    pub fn k(&self, t: i64) -> f32 {
        fade_k(self.range, t)
    }
}

/// Where a clip is: its track (0 is the top) and its place on that track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClipId {
    pub track: usize,
    pub clip: usize,
}

/// A stretch of the project's timeline showing one thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    pub range: Range,
    /// The clip on view, or none for black.
    pub clip: Option<ClipId>,
    /// The clip crossfading in over it, through all of this stretch.
    pub fade: Option<Fade>,
}

/// What's on view at some time: a clip's frame and, during a crossfade, the frame of the clip
/// coming in, shown over it at some opacity (0 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub frame: Frame,
    pub into: Option<(Frame, f32)>,
}

impl View {
    /// The frame that shows most: the one coming in, from halfway through a crossfade.
    pub fn main(&self) -> Frame {
        match self.into {
            Some((f, k)) if k >= 0.5 => f,
            _ => self.frame,
        }
    }
}

/// A source video's frame showing at some project time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: ClipId,
    pub source: usize,
    /// The time in the source video.
    pub t: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Top first: a clip covers the ones on the tracks after its own.
    pub tracks: Vec<VideoTrack>,
    pub sound_order: Vec<String>,
    pub sounds: Vec<Clip>,
    #[serde(skip)]
    next_key: u32,
}

impl Project {
    /// One video on one track, at the start: the single-video editor's timeline.
    pub fn single(edit: Edit) -> Self {
        let clip = Clip { key: 1, ..Clip::new(0, 0, edit) };
        Project {
            tracks: vec![VideoTrack::new(1, clip)],
            sound_order: Vec::new(),
            sounds: Vec::new(),
            next_key: 2,
        }
    }

    pub fn sound_rank(&self, name: &str) -> usize {
        self.sound_order.iter().position(|row| row == name).unwrap_or(usize::MAX)
    }

    fn keyed(&mut self, clip: Clip) -> Clip {
        self.next_key = self.next_key.max(1);
        let key = self.next_key;
        self.next_key += 1;
        Clip { key, ..clip }
    }

    pub fn find(&self, key: u32) -> Option<ClipId> {
        self.clips().find(|(_, c)| c.key == key).map(|(id, _)| id)
    }

    pub fn clip(&self, id: ClipId) -> Option<&Clip> {
        self.tracks.get(id.track)?.clips.get(id.clip)
    }

    pub fn clip_mut(&mut self, id: ClipId) -> Option<&mut Clip> {
        self.tracks.get_mut(id.track)?.clips.get_mut(id.clip)
    }

    pub fn clips(&self) -> impl Iterator<Item = (ClipId, &Clip)> + '_ {
        self.tracks.iter().enumerate().flat_map(|(track, t)| {
            t.clips.iter().enumerate().map(move |(clip, c)| (ClipId { track, clip }, c))
        })
    }

    pub fn all_clips(&self) -> impl Iterator<Item = &Clip> {
        self.clips().map(|(_, clip)| clip).chain(&self.sounds)
    }

    pub fn all_clips_mut(&mut self) -> impl Iterator<Item = &mut Clip> {
        self.tracks
            .iter_mut()
            .flat_map(|track| &mut track.clips)
            .chain(&mut self.sounds)
    }

    pub fn add_sound(&mut self, source: usize, at: i64, edit: Edit) -> Option<u32> {
        if edit.lanes.len() != 1 || edit.lanes[0].source != Some(0) {
            return None;
        }

        let clip = Clip::new(source, at, edit);
        if !clip.valid_sound_span() {
            return None;
        }

        let clip = self.keyed(clip);
        let key = clip.key;
        self.sounds.push(clip);

        Some(key)
    }

    /// Whether there's more than one clip, so the timeline is more than a single video.
    pub fn is_multi(&self) -> bool {
        !self.sounds.is_empty()
            || self.clips().nth(1).is_some()
            || self.tracks.iter().any(|track| track.hidden)
    }

    /// Where the last clip ends.
    pub fn duration(&self) -> i64 {
        self.all_clips().map(Clip::end).max().unwrap_or(0)
    }

    /// The clip on view at `t` on the highest shown track with a clip playing then, and the
    /// crossfade into the next one when it's in one.
    fn on_view(&self, t: i64) -> Option<(ClipId, Option<Fade>)> {
        self.tracks.iter().enumerate().filter(|(_, tr)| !tr.hidden).find_map(|(track, tr)| {
            let (clip, fade) = tr.on_view(t)?;
            let fade = fade.map(|(clip, range)| Fade { into: ClipId { track, clip }, range });
            Some((ClipId { track, clip }, fade))
        })
    }

    fn frame(&self, id: ClipId, t: i64) -> Option<Frame> {
        let c = self.clip(id)?;
        Some(Frame { id, source: c.source, t: c.source_at(t)? })
    }

    /// What's on view at `t`: the highest shown track's clip, blending into the next one on its
    /// track through a crossfade.
    pub fn view_at(&self, t: i64) -> Option<View> {
        let (id, fade) = self.on_view(t)?;
        let into = fade.and_then(|f| Some((self.frame(f.into, t)?, f.k(t))));
        Some(View { frame: self.frame(id, t)?, into })
    }

    /// The clip on view at `t`: the highest shown track with a clip playing then (through a
    /// crossfade, whichever of the two shows more).
    pub fn shown_at(&self, t: i64) -> Option<Frame> {
        self.view_at(t).map(|v| v.main())
    }

    /// Every clip playing at `t`, top first (and in time order on a track): all of them are heard.
    pub fn heard_at(&self, t: i64) -> Vec<Frame> {
        self.clips().filter_map(|(id, _)| self.frame(id, t)).collect()
    }

    /// How long clip `id` crossfades in from the clip before it on its track, and out into the
    /// one after.
    pub fn fades(&self, id: ClipId) -> (i64, i64) {
        self.tracks.get(id.track).map_or((0, 0), |t| t.fades(id.clip))
    }

    /// How loud clip `id`'s sound plays at `t` with its crossfades (1 outside them).
    pub fn level_at(&self, id: ClipId, t: i64) -> f32 {
        let (Some(c), (fade_in, fade_out)) = (self.clip(id), self.fades(id)) else { return 1.0 };

        fade_level(c.span(), t, fade_in, fade_out)
    }

    /// The timeline cut where what's on view changes, from 0 to the end; gaps are black.
    pub fn shots(&self) -> Vec<Shot> {
        let mut edges = vec![0, self.duration()];
        for (_, c) in self.clips() {
            if !c.is_empty() {
                edges.push(c.at);
                edges.push(c.end());
            }
        }
        edges.sort_unstable();
        edges.dedup();

        let mut out: Vec<Shot> = Vec::new();
        for w in edges.windows(2) {
            let range = Range { start: w[0], end: w[1] };
            let (clip, fade) = self.on_view(range.start).map_or((None, None), |(id, fade)| (Some(id), fade));
            match out.last_mut() {
                Some(last) if last.clip == clip && last.fade == fade => last.range.end = range.end,
                _ => out.push(Shot { range, clip, fade }),
            }
        }
        out
    }

    /// Clip edges and the start, for snapping a dragged clip; `except` leaves one clip out.
    pub fn edges(&self, except: Option<ClipId>) -> Vec<i64> {
        let mut out = vec![0];
        for (id, c) in self.clips() {
            if Some(id) != except {
                out.extend([c.at, c.end()]);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn next_track_number(&self) -> u32 {
        self.tracks.iter().map(|t| t.number).max().unwrap_or(0) + 1
    }

    /// Puts `clip` on a new track at the bottom, starting where the project ends.
    pub fn add_track(&mut self, source: usize, edit: Edit) -> ClipId {
        let at = self.duration();
        let clip = self.keyed(Clip::new(source, at, edit));
        self.tracks
            .push(VideoTrack::new(self.next_track_number(), clip));

        ClipId { track: self.tracks.len() - 1, clip: 0 }
    }

    /// Puts a clip on `track` at `at`, when it fits there.
    pub fn place(&mut self, track: usize, clip: Clip) -> Option<ClipId> {
        if !self.tracks.get(track)?.fits(clip.span(), None) {
            return None;
        }
        let clip = self.keyed(clip);
        Some(ClipId { track, clip: self.tracks[track].insert(clip) })
    }

    /// Whether `id` could move to `track` at `at` without covering a clip there.
    pub fn can_move(&self, id: ClipId, track: usize, at: i64) -> bool {
        let (Some(c), Some(t)) = (self.clip(id), self.tracks.get(track)) else { return false };
        let at = at.max(0);
        let except = (track == id.track).then_some(id.clip);
        t.fits(Range { start: at, end: at + c.len() }, except)
    }

    /// Moves a clip in time and, when given another, to another track. Its new place, or none
    /// when it would cover a clip there.
    pub fn move_clip(&mut self, id: ClipId, track: usize, at: i64) -> Option<ClipId> {
        if !self.can_move(id, track, at) {
            return None;
        }
        let mut c = self.tracks[id.track].clips.remove(id.clip);
        c.at = at.max(0);
        let clip = self.tracks[track].insert(c);
        // a track the move leaves empty goes
        if self.tracks[id.track].clips.is_empty() && id.track != track {
            self.tracks.remove(id.track);
            let track = if id.track < track { track - 1 } else { track };
            return Some(ClipId { track, clip });
        }
        Some(ClipId { track, clip })
    }

    /// Moves a clip to a new track of its own at the bottom, or at the top when `top`, starting
    /// at `at`, the way dropping it past the tracks does. The track it leaves goes when that
    /// leaves it empty. Its new place.
    pub fn move_to_new_track(&mut self, id: ClipId, at: i64, top: bool) -> Option<ClipId> {
        self.clip(id)?;
        let mut c = self.tracks[id.track].clips.remove(id.clip);
        c.at = at.max(0);
        let number = if self.tracks[id.track].clips.is_empty() {
            self.tracks.remove(id.track).number
        } else {
            self.next_track_number()
        };

        let track = VideoTrack::new(number, c);

        if top {
            self.tracks.insert(0, track);
            Some(ClipId { track: 0, clip: 0 })
        } else {
            self.tracks.push(track);
            Some(ClipId { track: self.tracks.len() - 1, clip: 0 })
        }
    }

    /// The nearest start to `at` where `id` fits on `track`, looking both ways, within `reach`.
    pub fn nearest_fit(&self, id: ClipId, track: usize, at: i64, reach: i64) -> Option<i64> {
        let c = self.clip(id)?;
        let len = c.len();
        let at = at.max(0);
        if self.can_move(id, track, at) {
            return Some(at);
        }
        let t = self.tracks.get(track)?;
        // A clip fits right before or after a neighbour, so those are the only starts to try.
        let mut tries: Vec<i64> = Vec::new();
        for (i, o) in t.clips.iter().enumerate() {
            if track == id.track && i == id.clip {
                continue;
            }
            tries.push(o.end());
            tries.push(o.at - len);
        }
        tries
            .into_iter()
            .filter(|&s| s >= 0 && (s - at).abs() <= reach && self.can_move(id, track, s))
            .min_by_key(|&s| (s - at).abs())
    }

    /// Takes a clip out and closes its gap; a track it leaves empty goes too while others remain.
    pub fn remove_clip(&mut self, id: ClipId) -> Option<Clip> {
        if self.clip(id).is_none() || self.clips().nth(1).is_none() {
            return None;
        }
        let c = self.tracks[id.track].clips.remove(id.clip);
        let clips = &mut self.tracks[id.track].clips;
        if let Some(next) = clips.get(id.clip).map(|n| n.at) {
            let prev_end = clips[..id.clip].iter().map(Clip::end).max().unwrap_or(c.at);
            let shift = (c.end().min(next) - c.at.max(prev_end)).max(0);
            for later in &mut clips[id.clip..] {
                later.at -= shift;
            }
        }
        if self.tracks[id.track].clips.is_empty() && self.tracks.len() > 1 {
            self.tracks.remove(id.track);
        }
        Some(c)
    }

    pub fn move_track(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tracks.len() || to >= self.tracks.len() || from == to {
            return false;
        }
        let t = self.tracks.remove(from);
        self.tracks.insert(to, t);
        true
    }

    pub fn set_hidden(&mut self, track: usize, hidden: bool) -> bool {
        let Some(t) = self.tracks.get_mut(track) else { return false };
        let changed = t.hidden != hidden;
        t.hidden = hidden;
        changed
    }

    /// The project as one edit of its one video, when it is just that: every clip from the same
    /// source on one shown track, from 0 and back to back (no gaps, overlaps or crossfades), its
    /// footage in the recording's order, with the same crop, sound lanes and overlays. Saving that
    /// edit keeps everything a single video's export does (copying losslessly, smart cuts, gifs);
    /// anything else needs putting together.
    pub fn as_one_edit(&self) -> Option<Edit> {
        if !self.sounds.is_empty() {
            return None;
        }

        let mut clips: Vec<&Clip> = self.clips().map(|(_, c)| c).filter(|c| !c.is_empty()).collect();
        clips.sort_by_key(|c| c.at);
        let first = *clips.first()?;
        let shown: Vec<&VideoTrack> = self.tracks.iter().filter(|t| t.clips.iter().any(|c| !c.is_empty())).collect();
        if shown.len() != 1 || shown[0].hidden || first.at != 0 {
            return None;
        }
        let same = |c: &Clip| {
            c.source == first.source
                && c.edit.crop == first.edit.crop
                && c.edit.clicks == first.edit.clicks
                && c.edit.keys == first.edit.keys
                && c.edit.lanes.len() == first.edit.lanes.len()
                && c.edit.lanes.iter().zip(&first.edit.lanes).all(|(a, b)| a.source == b.source && a.name == b.name && a.muted == b.muted && a.volume == b.volume)
        };
        if !clips.iter().all(|c| same(c)) {
            return None;
        }
        // back to back on the clock, and on in the recording
        let mut pieces: Vec<TimedRange> = Vec::new();
        let mut at = 0;
        for c in &clips {
            if c.at != at {
                return None;
            }
            for p in c.edit.timed() {
                if pieces.last().is_some_and(|last| p.range.start < last.range.end) {
                    return None;
                }
                pieces.push(p);
            }
            at = c.end();
        }
        let source_end = first.edit.segments.last().map_or(0, |s| s.end);
        // the kept pieces at their speeds, everything between them removed
        let mut segments = Vec::new();
        let mut t = 0;
        for p in &pieces {
            if p.range.start > t {
                segments.push(super::edit::Segment { start: t, end: p.range.start, removed: true, speed: Speed::NORMAL });
            }
            segments.push(super::edit::Segment { start: p.range.start, end: p.range.end, removed: false, speed: p.speed });
            t = p.range.end;
        }
        if t < source_end {
            segments.push(super::edit::Segment { start: t, end: source_end, removed: true, speed: Speed::NORMAL });
        }
        // each clip's sound pieces and markers over its own footage
        let mut edit = first.edit.clone();
        edit.range = Range { start: 0, end: source_end };
        edit.segments = segments;
        edit.markers = clips.iter().flat_map(|c| c.edit.markers.iter().copied()).collect();
        edit.markers.sort_unstable();
        edit.markers.dedup();
        for (k, lane) in edit.lanes.iter_mut().enumerate() {
            let mut gains = Vec::new();
            let mut cuts = Vec::new();
            let mut fades = Vec::new();
            for c in &clips {
                let own = &c.edit.lanes[k];
                fades.extend_from_slice(&c.edit.fade_pieces(own, (0, 0)));
                for r in c.edit.timed().iter().map(|p| p.range) {
                    gains.extend(own.gains.iter().filter_map(|g| {
                        let (start, end) = (g.range.start.max(r.start), g.range.end.min(r.end));
                        (start < end).then_some(super::edit::GainRange { range: Range { start, end }, ..*g })
                    }));
                    cuts.extend(own.cuts.iter().copied().filter(|&cut| r.start < cut && cut < r.end));
                }
            }
            gains.sort_by_key(|g| g.range.start);
            cuts.sort_unstable();
            cuts.dedup();
            lane.gains = gains.into();
            lane.cuts = cuts.into();
            lane.fades = (0, 0);
            lane.joined_fades = fades.into();
        }

        Some(edit)
    }

    /// Whether a source is still used by any clip.
    pub fn uses(&self, source: usize) -> bool {
        self.all_clips().any(|c| c.source == source)
    }

    /// Splits clip `id` in two at project time `t`, the way a timeline's split does: the footage
    /// before `t` stays the clip (its key and all), the rest becomes a clip of its own right after
    /// it on the same track. Its new place, or none when `t` isn't at least `min_len` inside.
    pub fn split_clip(&mut self, id: ClipId, t: i64, min_len: i64) -> Option<ClipId> {
        let c = self.clip(id)?;
        // not inside a crossfade: a part there would sit wholly under its neighbour
        let (fade_in, fade_out) = self.fades(id);
        if t < c.at + min_len.max(fade_in) || t > c.end() - min_len.max(fade_out) {
            return None;
        }
        let s = c.source_at(t)?;
        let (mut left, mut right) = (c.clone(), c.clone());
        left.edit.range.end = s;
        right.edit.range.start = s;
        if left.is_empty() || right.is_empty() {
            return None;
        }
        let (left_len, right_len) = (left.len(), right.len());
        for (a, b) in left.edit.lanes.iter_mut().zip(&mut right.edit.lanes) {
            a.fades = (a.fades.0.min(left_len), 0);
            b.fades = (0, b.fades.1.min(right_len));
        }

        right.at = left.end();
        let right = self.keyed(right);
        let track = &mut self.tracks[id.track];
        track.clips[id.clip] = left;
        track.clips.insert(id.clip + 1, right);
        Some(ClipId { track: id.track, clip: id.clip + 1 })
    }

    /// How far an edge of clip `id` can go: from the end of the clip before it on its track (or
    /// 0) to the start of the one after (or none). An edge inside a crossfade can go back towards
    /// its own clip, not further into the neighbour: moving the clip makes crossfades, trimming
    /// doesn't.
    pub fn room(&self, id: ClipId) -> (i64, Option<i64>) {
        let Some(t) = self.tracks.get(id.track) else { return (0, None) };
        let Some(c) = t.clips.get(id.clip) else { return (0, None) };
        let before = (t.clips.iter().enumerate())
            .filter(|(i, o)| *i != id.clip && o.at < c.at)
            .map(|(_, o)| o.end())
            .max()
            .unwrap_or(0);
        let after = (t.clips.iter().enumerate()).filter(|(i, o)| *i != id.clip && o.at >= c.at).map(|(_, o)| o.at).min();
        (before.min(c.at), after.map(|a| a.max(c.end())))
    }

    /// Stretches clip `id` by dragging its start (`start`) or its end to project time `to`: the same
    /// footage plays faster or slower to fill the new length (every kept piece's speed scaled
    /// alike, within the editor's 0.05×–16×), the other edge staying where it is. Its start can't
    /// run into the clip before it; its end carries the clips after it on its track along, so a
    /// piece between two others gets faster or slower without a gap or a collision.
    pub fn stretch_clip(&mut self, id: ClipId, start: bool, to: i64, min_len: i64) -> bool {
        let (before, _) = self.room(id);
        let Some(c) = self.clip(id).cloned() else { return false };
        let (at, end, len) = (c.at, c.end(), c.len());
        let want = if start { end - to.clamp(before, end - min_len) } else { to.max(at + min_len) - at };
        if want <= 0 || len <= 0 || want == len {
            return false;
        }
        let k = len as f64 / want as f64;
        let Some(clip) = self.clip_mut(id) else { return false };
        for s in clip.edit.segments.iter_mut().filter(|s| !s.removed) {
            s.speed = Speed::from_milli((s.speed.milli() as f64 * k).round().clamp(1.0, u32::MAX as f64) as u32);
        }
        // the speed limits can leave it short of the length asked for; the other edge stays put
        if start {
            clip.at = end - clip.len();
        }
        if clip.at < before {
            *clip = c;
            return false;
        }
        let new_len = clip.len();
        for lane in &mut clip.edit.lanes {
            fades::trim_fades(&mut lane.fades, start, new_len);
        }

        let (changed, moved) = (clip.edit.segments != c.edit.segments, clip.end() - end);
        if !start {
            for later in self.tracks[id.track].clips.iter_mut().skip(id.clip + 1) {
                later.at += moved;
            }
        }

        changed
    }

    /// Drags the start (`start`) or the end of clip `id` to project time `to`, the way a timeline
    /// trims an event: the other edge stays where it is, and what's under it is the same footage.
    /// It can't go past its source's ends, the clips beside it, or under `min_len`; a crossfade
    /// can get shorter, and an edge never passes the neighbour it crossfades with at its other end.
    pub fn trim_clip(&mut self, id: ClipId, start: bool, to: i64, min_len: i64) -> bool {
        let (before, after) = self.room(id);
        let (fade_in, fade_out) = self.fades(id);
        let Some(original) = self.clip(id).cloned() else { return false };
        // the start stays before the next clip's start, the end after the previous clip's end
        let (start_hi, end_lo) = (original.end() - min_len.max(fade_out + 1), original.at + min_len.max(fade_in + 1));
        let to = if start { to.min(start_hi).max(before) } else { to.max(end_lo).min(after.unwrap_or(i64::MAX)) };
        if !self.trim_edge(id, start, to, min_len) {
            return false;
        }
        let ok = self.clip(id).is_some_and(|c| self.tracks[id.track].fits(c.span(), Some(id.clip)));
        if !ok && let Some(c) = self.clip_mut(id) {
            *c = original;
        }
        ok
    }

    fn trim_edge(&mut self, id: ClipId, start: bool, to: i64, min_len: i64) -> bool {
        let Some(c) = self.clip_mut(id) else { return false };
        let source_end = c.edit.segments.last().map_or(0, |s| s.end);
        let pieces = c.edit.timed();
        let (Some(first), Some(last)) = (pieces.first().copied(), pieces.last().copied()) else { return false };
        let (at, end) = (c.at, c.end());
        let was = c.edit.range;
        if start {
            let to = to.min(end - min_len);
            if to >= at {
                // shorter: the footage at `to` becomes the first
                let Some(s) = c.source_at(to) else { return false };
                c.edit.range.start = s;
            } else {
                // longer: more of the source before, at the first piece's speed
                c.edit.range.start = (was.start - first.speed.source_delta(at - to)).max(0);
            }
            if c.edit.timed().is_empty() {
                c.edit.range = was;
                return false;
            }
            c.at = end - c.len();
        } else {
            let to = to.max(at + min_len);
            if to <= end {
                let Some(s) = c.source_at(to - 1) else { return false };
                c.edit.range.end = s + 1;
            } else {
                c.edit.range.end = (was.end + last.speed.source_delta(to - end)).min(source_end);
            }
            if c.edit.timed().is_empty() {
                c.edit.range = was;
                return false;
            }
        }
        let len = c.len();
        for lane in &mut c.edit.lanes {
            fades::trim_fades(&mut lane.fades, start, len);
        }

        c.edit.range != was
    }
}

#[cfg(test)]
mod tests {
    use super::super::edit::Speed;
    use super::super::math::SECOND;
    use super::*;

    const S: i64 = SECOND;

    fn r(start: i64, end: i64) -> Range {
        Range { start, end }
    }

    fn id(track: usize, clip: usize) -> ClipId {
        ClipId { track, clip }
    }

    fn two() -> Project {
        let mut p = Project::single(Edit::new(10 * S, 1));
        assert_eq!(p.add_track(1, Edit::new(4 * S, 1)), id(1, 0));
        p
    }

    #[test]
    fn a_single_video_is_one_clip_on_one_track() {
        let p = Project::single(Edit::new(10 * S, 2));
        assert_eq!(p.duration(), 10 * S);
        assert!(!p.is_multi());
        assert_eq!(p.shots(), [Shot { range: r(0, 10 * S), clip: Some(id(0, 0)), fade: None }]);
        assert_eq!(p.shown_at(3 * S), Some(Frame { id: id(0, 0), source: 0, t: 3 * S }));
        assert_eq!(p.shown_at(10 * S), None);
    }

    #[test]
    fn a_new_video_gets_its_own_track_after_the_end() {
        let p = two();
        assert!(p.is_multi());
        assert_eq!(p.tracks.len(), 2);
        assert_eq!(p.clip(id(1, 0)).unwrap().span(), r(10 * S, 14 * S));
        assert_eq!(p.duration(), 14 * S);
        assert_eq!(p.shown_at(11 * S), Some(Frame { id: id(1, 0), source: 1, t: S }));
        assert_eq!(
            p.shots(),
            [Shot { range: r(0, 10 * S), clip: Some(id(0, 0)), fade: None }, Shot { range: r(10 * S, 14 * S), clip: Some(id(1, 0)), fade: None }]
        );
    }

    #[test]
    fn the_top_track_covers_the_ones_under_it_and_all_are_heard() {
        let mut p = two();
        assert_eq!(p.move_clip(id(1, 0), 1, 3 * S), Some(id(1, 0)));
        // Track 0 is on top: its clip wins wherever both play.
        assert_eq!(p.shown_at(5 * S).unwrap().id, id(0, 0));
        assert_eq!(p.heard_at(5 * S).iter().map(|f| (f.id, f.t)).collect::<Vec<_>>(), [(id(0, 0), 5 * S), (id(1, 0), 2 * S)]);
        assert_eq!(p.shots(), [Shot { range: r(0, 10 * S), clip: Some(id(0, 0)), fade: None }]);

        // Swapped, the short clip shows through in the middle.
        assert!(p.move_track(1, 0));
        assert_eq!(
            p.shots(),
            [
                Shot { range: r(0, 3 * S), clip: Some(id(1, 0)), fade: None },
                Shot { range: r(3 * S, 7 * S), clip: Some(id(0, 0)), fade: None },
                Shot { range: r(7 * S, 10 * S), clip: Some(id(1, 0)), fade: None },
            ]
        );

        // Hiding the top track lets the one under it through.
        assert!(p.set_hidden(0, true) && !p.set_hidden(0, true));
        assert_eq!(p.shots(), [Shot { range: r(0, 10 * S), clip: Some(id(1, 0)), fade: None }]);
        assert_eq!(p.heard_at(5 * S).len(), 2, "a hidden track is still heard");
    }

    #[test]
    fn gaps_are_black() {
        let mut p = two();
        p.move_clip(id(1, 0), 1, 12 * S).unwrap();
        assert_eq!(
            p.shots(),
            [
                Shot { range: r(0, 10 * S), clip: Some(id(0, 0)), fade: None },
                Shot { range: r(10 * S, 12 * S), clip: None, fade: None },
                Shot { range: r(12 * S, 16 * S), clip: Some(id(1, 0)), fade: None },
            ]
        );
        p.move_clip(id(0, 0), 0, S).unwrap();
        assert_eq!(p.shots()[0], Shot { range: r(0, S), clip: None, fade: None });
        assert_eq!(p.shown_at(0), None);
    }

    #[test]
    fn a_clip_never_covers_another_on_its_track() {
        let mut p = two();
        // Both on track 0: the 4 s clip fits after the 10 s one (or crossfading into its end), not
        // inside it.
        assert!(!p.can_move(id(1, 0), 0, 5 * S));
        assert_eq!(p.move_clip(id(1, 0), 0, 5 * S), None);
        assert_eq!(p.nearest_fit(id(1, 0), 0, 5 * S, 6 * S), Some(10 * S));
        assert_eq!(p.nearest_fit(id(1, 0), 0, 5 * S, S), None);
        assert!(!p.can_move(id(1, 0), 0, 6 * S), "ending with it is covered too");
        assert!(!p.can_move(id(1, 0), 0, 0), "and so is starting with it");
        assert_eq!(p.move_clip(id(1, 0), 0, 10 * S), Some(id(0, 1)));
        assert_eq!(p.tracks.len(), 1, "the track it left was empty");
        // Moving a clip away doesn't trip over itself, and keeps the track in time order.
        assert_eq!(p.move_clip(id(0, 0), 0, 14 * S), Some(id(0, 1)));
        assert_eq!(p.tracks[0].clips.iter().map(|c| c.at).collect::<Vec<_>>(), [10 * S, 14 * S]);
        assert_eq!(p.move_clip(id(0, 0), 0, -S), Some(id(0, 0)));
        assert_eq!(p.tracks[0].clips[0].at, 0, "nothing starts before 0");
        assert_eq!(p.move_clip(id(0, 0), 7, 0), None);
    }

    #[test]
    fn a_clip_plays_its_own_cuts_and_speed() {
        let mut e = Edit::new(10 * S, 0);
        e.split(2 * S, 1);
        e.split(6 * S, 1);
        assert!(e.toggle_removed(1));
        assert!(e.set_speed(2, Speed::from_milli(2000)));
        e.range = r(S, 10 * S);
        // Kept: 1–2 s at 1× (1 s), then 6–10 s at 2× (2 s).
        let c = Clip::new(0, 5 * S, e);
        assert_eq!(c.len(), 3 * S);
        assert_eq!(c.source_at(5 * S), Some(S));
        assert_eq!(c.source_at(5 * S + S / 2), Some(S + S / 2));
        assert_eq!(c.source_at(6 * S), Some(6 * S));
        assert_eq!(c.source_at(7 * S), Some(8 * S));
        assert_eq!(c.source_at(8 * S), None);
        assert_eq!(c.source_at(4 * S), None);
    }

    #[test]
    fn source_times_map_onto_the_project_clock_and_keys_follow_clips() {
        let mut e = Edit::new(10 * S, 0);
        e.split(4 * S, 1);
        assert!(e.toggle_removed(0));
        let c = Clip::new(0, 2 * S, e);
        // kept: 4–10 s, from 2 s on the project
        assert_eq!(c.project_at(5 * S), 3 * S);
        assert_eq!(c.project_at(S), 2 * S, "a removed piece plays from the next kept one");
        assert_eq!(c.project_at(10 * S), 8 * S);

        let mut p = two();
        let (a, b) = (p.clip(id(0, 0)).unwrap().key, p.clip(id(1, 0)).unwrap().key);
        assert_ne!(a, b);
        let moved = p.move_clip(id(1, 0), 0, 10 * S).unwrap();
        assert_eq!(p.find(b), Some(moved));
        assert_eq!(p.find(a), Some(id(0, 0)));
        let placed = p.place(0, Clip::new(1, 20 * S, Edit::new(S, 0))).unwrap();
        assert!(![a, b].contains(&p.clip(placed).unwrap().key));
    }

    #[test]
    fn trimming_an_edge_keeps_the_other_one_and_the_footage_under_it() {
        // 0–10 s plays from 0; a 4 s clip after it, trimmed to 2–6 s of its source, from 10 s
        let mut p = Project::single(Edit::new(10 * S, 0));
        let mut e = Edit::new(8 * S, 0);
        e.range = r(2 * S, 6 * S);
        let b = p.place(0, Clip::new(1, 10 * S, e)).unwrap();
        assert_eq!(p.clip(b).unwrap().span(), r(10 * S, 14 * S));

        // the end in by a second: the start stays, the last second goes
        assert!(p.trim_clip(b, false, 13 * S, S / 30));
        assert_eq!((p.clip(b).unwrap().span(), p.clip(b).unwrap().edit.range), (r(10 * S, 13 * S), r(2 * S, 5 * S)));
        // and out past the source: it stops where the source does
        assert!(p.trim_clip(b, false, 30 * S, S / 30));
        assert_eq!((p.clip(b).unwrap().span(), p.clip(b).unwrap().edit.range), (r(10 * S, 16 * S), r(2 * S, 8 * S)));

        // the start later by a second: the end stays, the footage under it doesn't move
        assert!(p.trim_clip(b, true, 11 * S, S / 30));
        assert_eq!((p.clip(b).unwrap().span(), p.clip(b).unwrap().edit.range), (r(11 * S, 16 * S), r(3 * S, 8 * S)));
        assert_eq!(p.clip(b).unwrap().source_at(12 * S), Some(4 * S), "12 s still shows 4 s of the source");
        // and earlier: it stops at the clip before it on the track
        assert!(p.trim_clip(b, true, 5 * S, S / 30));
        assert_eq!((p.clip(b).unwrap().span(), p.clip(b).unwrap().edit.range), (r(10 * S, 16 * S), r(2 * S, 8 * S)));

        // the first clip's end can't run into the second
        let a = ClipId { track: 0, clip: 0 };
        assert!(!p.trim_clip(a, false, 12 * S, S / 30), "already against it");
        assert!(p.trim_clip(a, false, 9 * S, S / 30));
        assert_eq!(p.clip(a).unwrap().span(), r(0, 9 * S));
        // and nothing shrinks away
        assert!(p.trim_clip(a, true, 20 * S, S / 30));
        assert_eq!(p.clip(a).unwrap().len(), S / 30);
    }

    #[test]
    fn splitting_makes_two_clips_that_play_on_as_one_and_move_apart() {
        let mut e = Edit::new(20 * S, 1);
        e.range = r(2 * S, 12 * S);
        let mut p = Project::single(e);
        let a = ClipId { track: 0, clip: 0 };
        let key = p.clip(a).unwrap().key;
        assert_eq!(p.split_clip(a, S / 60, S / 30), None, "too near the start");
        let b = p.split_clip(a, 4 * S, S / 30).unwrap();
        assert_eq!(b, ClipId { track: 0, clip: 1 });
        let (l, rt) = (p.clip(a).unwrap(), p.clip(b).unwrap());
        assert_eq!((l.key, l.span(), l.edit.range), (key, r(0, 4 * S), r(2 * S, 6 * S)), "the first part keeps the clip's key");
        assert_eq!((rt.span(), rt.edit.range), (r(4 * S, 10 * S), r(6 * S, 12 * S)));
        assert_ne!(rt.key, key);
        // nothing changes on screen at the split
        assert_eq!(p.shown_at(4 * S - 1).map(|f| f.t), Some(6 * S - 1));
        assert_eq!(p.shown_at(4 * S).map(|f| (f.id, f.t)), Some((b, 6 * S)));
        // and the parts move on their own
        assert_eq!(p.move_clip(b, 0, 15 * S), Some(b));
        assert_eq!(p.clip(a).unwrap().span(), r(0, 4 * S));
    }

    #[test]
    fn stretching_an_edge_changes_the_speed_and_keeps_the_other_edge() {
        let mut p = Project::single(Edit::new(10 * S, 0));
        let a = ClipId { track: 0, clip: 0 };
        // the end out to 20 s: the same 10 s of footage at half speed
        assert!(p.stretch_clip(a, false, 20 * S, S / 30));
        let c = p.clip(a).unwrap();
        assert_eq!((c.span(), c.edit.range, c.edit.segments[0].speed.milli()), (r(0, 20 * S), r(0, 10 * S), 500));
        // the start in to 15 s: 5 s long, at 2×, ending where it did
        assert!(p.stretch_clip(a, true, 15 * S, S / 30));
        let c = p.clip(a).unwrap();
        assert_eq!((c.span(), c.edit.segments[0].speed.milli()), (r(15 * S, 20 * S), 2000));
        assert_eq!(c.source_at(17 * S + S / 2), Some(5 * S), "the middle of it is the middle of the footage");
        // past 16× it stops at 16×, still ending at 20 s
        assert!(p.stretch_clip(a, true, 20 * S - S / 100, S / 100));
        let c = p.clip(a).unwrap();
        assert_eq!((c.edit.segments[0].speed.milli(), c.end()), (16_000, 20 * S));
        assert!(!p.stretch_clip(ClipId { track: 3, clip: 0 }, true, 0, 1));
    }

    #[test]
    fn stretching_carries_the_clips_after_along_and_scales_every_piece() {
        let mut e = Edit::new(10 * S, 0);
        e.split(4 * S, 1);
        assert!(e.set_speed(1, Speed::from_milli(2000)));
        // 0–4 s at 1× and 4–10 s at 2×: 7 s long
        let mut p = Project::single(e);
        let a = ClipId { track: 0, clip: 0 };
        let b = p.place(0, Clip::new(1, 10 * S, Edit::new(5 * S, 0))).unwrap();
        assert_eq!(p.clip(a).unwrap().len(), 7 * S);
        // out to 14 s: twice as long, every piece half as fast, and the next clip 4 s later
        assert!(p.stretch_clip(a, false, 14 * S, S / 30));
        let c = p.clip(a).unwrap();
        assert_eq!(c.edit.segments.iter().map(|s| s.speed.milli()).collect::<Vec<_>>(), [500, 1000]);
        let end = c.end();
        assert_eq!(p.clip(b).unwrap().at, 10 * S + end - 7 * S, "it moved along with the end");
        // back in to 3.5 s: twice as fast, and the next clip follows it in
        assert!(p.stretch_clip(a, false, 3 * S + S / 2, S / 30));
        let c = p.clip(a).unwrap();
        assert_eq!(c.edit.segments.iter().map(|s| s.speed.milli()).collect::<Vec<_>>(), [2000, 4000]);
        assert_eq!(p.clip(b).unwrap().at, 10 * S + c.end() - 7 * S, "no gap left");
        // the start can't run into the clip before
        p.stretch_clip(b, true, 0, S / 30);
        assert_eq!(p.clip(b).unwrap().at, p.clip(a).unwrap().end());
    }

    #[test]
    fn one_recording_split_and_kept_in_order_is_one_edit_again() {
        let mut e = Edit::new(20 * S, 1);
        e.range = r(2 * S, 18 * S);
        let mut p = Project::single(e.clone());
        let a = ClipId { track: 0, clip: 0 };
        // a single clip is its own edit
        let one = p.as_one_edit().unwrap();
        assert_eq!(one.kept(), [r(2 * S, 18 * S)]);
        // split at 6 s (8 s of the source), the second part trimmed to start at 10 s and moved back
        let b = p.split_clip(a, 6 * S, S / 30).unwrap();
        assert!(p.trim_clip(b, true, 8 * S, S / 30));
        let b = p.find(p.clip(b).unwrap().key).unwrap();
        assert_eq!(p.clip(b).unwrap().span(), r(8 * S, 16 * S));
        assert!(p.as_one_edit().is_none(), "a gap from 6 to 8 s");
        assert_eq!(p.move_clip(b, 0, 6 * S), Some(b));
        let one = p.as_one_edit().unwrap();
        assert_eq!(one.kept(), [r(2 * S, 8 * S), r(10 * S, 18 * S)], "the cut out stretch is a removed piece");
        assert_eq!(one.timed().iter().map(|t| t.len()).sum::<i64>(), 14 * S);
        // a sound piece quieted in the second part comes along, on the source's clock
        let id = p.find(p.clips().nth(1).unwrap().1.key).unwrap();
        p.clip_mut(id).unwrap().edit.set_range_mix(0, r(12 * S, 14 * S), 50, false);
        assert_eq!(p.as_one_edit().unwrap().lanes[0].piece_mix(13 * S), (50, false));
    }

    #[test]
    fn anything_more_than_one_recording_in_order_needs_putting_together() {
        let mut p = Project::single(Edit::new(10 * S, 1));
        let a = ClipId { track: 0, clip: 0 };
        let b = p.split_clip(a, 5 * S, S / 30).unwrap();
        // the parts swapped: out of the recording's order
        let mut q = p.clone();
        let (ka, kb) = (q.clip(a).unwrap().key, q.clip(b).unwrap().key);
        q.move_clip(q.find(kb).unwrap(), 0, 20 * S).unwrap();
        q.move_clip(q.find(ka).unwrap(), 0, 25 * S).unwrap();
        let first = q.find(kb).unwrap();
        q.move_clip(first, 0, 0).unwrap();
        let second = q.find(ka).unwrap();
        q.move_clip(second, 0, 5 * S).unwrap();
        assert!(q.as_one_edit().is_none(), "out of order");
        // another video
        let mut q = p.clone();
        q.place(0, Clip::new(1, 10 * S, Edit::new(5 * S, 1))).unwrap();
        assert!(q.as_one_edit().is_none());
        // a part on a second track
        let mut q = p.clone();
        q.move_to_new_track(b, 5 * S, false).unwrap();
        assert!(q.as_one_edit().is_none());
        // a part muted differently
        let mut q = p.clone();
        q.clip_mut(b).unwrap().edit.set_muted(0, true);
        assert!(q.as_one_edit().is_none());
        // starting late: black first
        let mut q = Project::single(Edit::new(10 * S, 1));
        q.move_clip(a, 0, S).unwrap();
        assert!(q.as_one_edit().is_none());
    }

    #[test]
    fn trimming_follows_the_pieces_speed() {
        let mut e = Edit::new(20 * S, 0);
        assert!(e.set_speed(0, Speed::from_milli(2000)));
        e.range = r(4 * S, 12 * S);
        let mut p = Project::single(e);
        let a = ClipId { track: 0, clip: 0 };
        assert_eq!(p.clip(a).unwrap().span(), r(0, 4 * S));
        // a second more on the timeline is two of the source at 2×
        assert!(p.trim_clip(a, false, 5 * S, S / 30));
        assert_eq!(p.clip(a).unwrap().edit.range, r(4 * S, 14 * S));
    }

    #[test]
    fn removing_the_last_clip_of_a_track_removes_the_track_but_never_the_last_clip() {
        let mut p = two();
        assert!(p.remove_clip(id(1, 0)).is_some());
        assert_eq!(p.tracks.len(), 1);
        assert!(p.remove_clip(id(0, 0)).is_none());
        assert!(p.uses(0) && !p.uses(1));
    }

    fn three() -> Project {
        let mut p = Project::single(Edit::new(30 * S, 1));
        let b = p.split_clip(id(0, 0), 10 * S, S / 30).unwrap();
        p.split_clip(b, 20 * S, S / 30).unwrap();
        p
    }

    #[test]
    fn removing_the_middle_piece_closes_the_gap_on_its_track() {
        let mut p = three();
        let third = p.clip(id(0, 2)).unwrap().key;
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.tracks[0].clips.len(), 2);
        assert_eq!(p.find(third), Some(id(0, 1)));
        assert_eq!(p.clip(id(0, 1)).unwrap().span(), r(10 * S, 20 * S));
        assert_eq!(p.duration(), 20 * S);
    }

    #[test]
    fn removing_the_first_piece_pulls_the_rest_to_the_start() {
        let mut p = three();
        assert!(p.remove_clip(id(0, 0)).is_some());
        assert_eq!(p.clip(id(0, 0)).unwrap().span(), r(0, 10 * S));
        assert_eq!(p.clip(id(0, 1)).unwrap().span(), r(10 * S, 20 * S));
    }

    #[test]
    fn a_gap_left_on_purpose_after_the_removed_piece_stays() {
        let mut p = three();
        p.move_clip(id(0, 2), 0, 25 * S).unwrap();
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.clip(id(0, 0)).unwrap().span(), r(0, 10 * S));
        assert_eq!(p.clip(id(0, 1)).unwrap().span(), r(15 * S, 25 * S));
    }

    #[test]
    fn removing_a_piece_leaves_other_tracks_and_sounds_where_they_are() {
        let mut p = three();
        p.add_track(1, Edit::new(4 * S, 1));
        p.add_sound(1, 25 * S, Edit::new(3 * S, 1)).unwrap();
        let other = p.clip(id(1, 0)).unwrap().span();
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.clip(id(1, 0)).unwrap().span(), other);
        assert_eq!(p.sounds[0].at, 25 * S);
    }

    fn crossfaded(starts: &[i64]) -> Project {
        let mut p = Project::single(Edit::new(10 * S, 1));
        for (i, &at) in starts.iter().enumerate() {
            p.tracks[0].clips.push(Clip::new(0, at, Edit::new(12 * S, 1)));
            p.tracks[0].clips[i + 1].key = i as u32 + 10;
        }
        p
    }

    #[test]
    fn removing_the_first_of_a_crossfaded_pair_puts_the_second_at_the_start() {
        let mut p = crossfaded(&[8 * S]);
        assert!(p.remove_clip(id(0, 0)).is_some());
        assert_eq!(p.clip(id(0, 0)).unwrap().span(), r(0, 12 * S));
    }

    #[test]
    fn removing_the_middle_of_three_crossfaded_clips_butts_the_third_against_the_first() {
        let mut p = crossfaded(&[8 * S, 18 * S]);
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.clip(id(0, 1)).unwrap().span(), r(10 * S, 22 * S));
    }

    #[test]
    fn removing_a_clip_never_deepens_an_overlap_with_the_one_before() {
        let mut p = Project::single(Edit::new(30 * S, 1));
        p.tracks[0].clips.push(Clip::new(0, 28 * S, Edit::new(3 * S, 1)));
        p.tracks[0].clips.push(Clip::new(0, 29 * S, Edit::new(31 * S, 1)));
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.clip(id(0, 1)).unwrap().at, 29 * S);
    }

    #[test]
    fn a_gap_before_the_removed_clip_is_kept() {
        let mut p = three();
        p.move_clip(id(0, 1), 0, 13 * S).unwrap();
        p.move_clip(id(0, 2), 0, 23 * S).unwrap();
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.clip(id(0, 0)).unwrap().span(), r(0, 10 * S));
        assert_eq!(p.clip(id(0, 1)).unwrap().span(), r(13 * S, 23 * S));
    }

    #[test]
    fn a_clip_on_another_track_after_the_removed_one_stays() {
        let mut p = three();
        p.add_track(1, Edit::new(4 * S, 1));
        p.move_clip(id(1, 0), 1, 15 * S).unwrap();
        assert!(p.remove_clip(id(0, 1)).is_some());
        assert_eq!(p.clip(id(1, 0)).unwrap().span(), r(15 * S, 19 * S));
    }

    #[test]
    fn edges_snap_to_other_clips() {
        let p = two();
        assert_eq!(p.edges(None), [0, 10 * S, 14 * S]);
        assert_eq!(p.edges(Some(id(1, 0))), [0, 10 * S]);
    }

    #[test]
    fn a_clip_dropped_past_the_tracks_gets_a_new_one() {
        let mut p = two();
        assert_eq!(p.move_clip(id(1, 0), 0, 10 * S), Some(id(0, 1)), "both on one track");
        assert_eq!(p.tracks.len(), 1);
        // under the last track
        assert_eq!(p.move_to_new_track(id(0, 1), 2 * S, false), Some(id(1, 0)));
        assert_eq!(p.tracks.len(), 2);
        let c = p.clip(id(1, 0)).unwrap();
        assert_eq!((c.key, c.source, c.span()), (2, 1, r(2 * S, 6 * S)), "the clip keeps its key and its edit");
        assert_eq!(p.shown_at(3 * S).unwrap().id, id(0, 0), "a new bottom track is under the others");
        // over the first: it covers the rest
        assert_eq!(p.move_to_new_track(id(1, 0), 3 * S, true), Some(id(0, 0)));
        assert_eq!(p.tracks.len(), 2, "the track it left was emptied, so it went");
        assert_eq!(p.clip(id(0, 0)).unwrap().key, 2);
        assert_eq!(p.shown_at(4 * S).unwrap().id, id(0, 0));
        assert!(!p.tracks[0].hidden);
        // out of a hidden track: the new one shows
        p.set_hidden(1, true);
        assert_eq!(p.move_to_new_track(id(1, 0), 0, true), Some(id(0, 0)));
        assert_eq!(p.tracks.len(), 2);
        assert!(p.tracks.iter().all(|t| !t.hidden));
        assert_eq!(p.move_to_new_track(id(5, 0), 0, true), None);
        assert_eq!(p.move_to_new_track(id(0, 0), -S, false).map(|i| p.clip(i).unwrap().at), Some(0));
    }

    #[test]
    fn placing_respects_the_track() {
        let mut p = two();
        assert_eq!(p.place(0, Clip::new(1, 5 * S, Edit::new(S, 0))), None);
        assert_eq!(p.place(0, Clip::new(1, 10 * S, Edit::new(S, 0))), Some(id(0, 1)));
        assert_eq!(p.place(9, Clip::new(1, 0, Edit::new(S, 0))), None);
    }
    /// A 10 s clip, then a 4 s one on the same track crossfading into its last 2 s.
    fn crossfade() -> Project {
        let mut p = two();
        assert_eq!(p.move_clip(id(1, 0), 0, 8 * S), Some(id(0, 1)), "it may overlap the end of the clip before it");
        assert_eq!(p.tracks.len(), 1);
        p
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn overlapping_the_end_of_the_clip_before_is_a_crossfade() {
        let p = crossfade();
        let (a, b) = (id(0, 0), id(0, 1));
        assert_eq!(p.view_at(7 * S), Some(View { frame: Frame { id: a, source: 0, t: 7 * S }, into: None }));
        // through the overlap the first fades out as the second fades in, from its own start
        let at = |t: i64| p.view_at(t).unwrap();
        assert_eq!(at(8 * S).frame, Frame { id: a, source: 0, t: 8 * S });
        assert_eq!(at(8 * S).into, Some((Frame { id: b, source: 1, t: 0 }, 0.0)));
        let (f, k) = at(9 * S).into.unwrap();
        assert_eq!((f.t, k), (S, 0.5));
        assert!(close(at(10 * S - 1).into.unwrap().1, 1.0));
        assert_eq!(at(10 * S), View { frame: Frame { id: b, source: 1, t: 2 * S }, into: None });
        // the clip that shows more is the one "on view"
        assert_eq!(p.shown_at(9 * S - 1).map(|f| f.id), Some(a));
        assert_eq!(p.shown_at(9 * S).map(|f| f.id), Some(b));
        assert_eq!(
            p.shots(),
            [
                Shot { range: r(0, 8 * S), clip: Some(a), fade: None },
                Shot { range: r(8 * S, 10 * S), clip: Some(a), fade: Some(Fade { into: b, range: r(8 * S, 10 * S) }) },
                Shot { range: r(10 * S, 12 * S), clip: Some(b), fade: None },
            ]
        );
        assert_eq!(p.duration(), 12 * S);

        // both are heard through it, their sound crossing at equal power
        assert_eq!(p.heard_at(9 * S).iter().map(|f| f.id).collect::<Vec<_>>(), [a, b]);
        assert_eq!((p.fades(a), p.fades(b)), ((0, 2 * S), (2 * S, 0)));
        assert_eq!((p.level_at(a, 5 * S), p.level_at(b, 8 * S)), (1.0, 0.0));
        assert!(close(p.level_at(a, 8 * S), 1.0));
        for t in [8 * S + S / 3, 9 * S, 9 * S + S / 2] {
            let (la, lb) = (p.level_at(a, t), p.level_at(b, t));
            assert!(close(la * la + lb * lb, 1.0) && la > 0.0 && lb > 0.0, "{t}: {la} {lb}");
        }
        assert!(close(p.level_at(a, 9 * S), p.level_at(b, 9 * S)));
        assert!(p.level_at(a, 10 * S - 1) < 0.001 && close(p.level_at(b, 10 * S - 1), 1.0));
        assert_eq!(p.level_at(b, 11 * S), 1.0);
    }

    #[test]
    fn no_more_than_two_clips_play_at_once_on_a_track() {
        let mut p = crossfade();
        // a third clip can crossfade out of the second's end, clear of the first
        let c = p.place(0, Clip::new(1, 11 * S, Edit::new(4 * S, 0))).unwrap();
        assert_eq!(c, id(0, 2));
        assert_eq!(p.fades(id(0, 1)), (2 * S, S), "the middle one fades in and out");
        assert_eq!(p.view_at(11 * S + S / 2).map(|v| (v.frame.id, v.into.map(|(f, _)| f.id))), Some((id(0, 1), Some(c))));
        // but not over both
        assert_eq!(p.place(0, Clip::new(1, 9 * S + S / 2, Edit::new(3 * S, 0))), None);
        assert!(!p.can_move(c, 0, 9 * S), "moving it over both doesn't fit either");

        // a clip between two that crossfade with each other would make three at once
        let mut p = Project::single(Edit::new(10 * S, 0));
        p.place(0, Clip::new(0, 9 * S, Edit::new(11 * S, 0))).unwrap();
        assert_eq!(p.place(0, Clip::new(1, 5 * S, Edit::new(10 * S, 0))), None);
        // two clips clear of each other with one crossfading into both is fine
        let mut p = Project::single(Edit::new(10 * S, 0));
        p.place(0, Clip::new(0, 12 * S, Edit::new(8 * S, 0))).unwrap();
        assert_eq!(p.place(0, Clip::new(1, 9 * S, Edit::new(4 * S, 0))), Some(id(0, 1)));
        assert_eq!(p.fades(id(0, 1)), (S, S));
    }

    #[test]
    fn a_higher_track_over_a_crossfade_keeps_its_timing() {
        let mut p = crossfade();
        let t = p.add_track(1, Edit::new(S / 2, 0));
        let t = p.move_clip(t, 1, 9 * S).unwrap();
        assert!(p.move_track(t.track, 0));
        let (a, b, top) = (id(1, 0), id(1, 1), id(0, 0));
        let fade = Some(Fade { into: b, range: r(8 * S, 10 * S) });
        assert_eq!(
            p.shots(),
            [
                Shot { range: r(0, 8 * S), clip: Some(a), fade: None },
                Shot { range: r(8 * S, 9 * S), clip: Some(a), fade },
                Shot { range: r(9 * S, 9 * S + S / 2), clip: Some(top), fade: None },
                Shot { range: r(9 * S + S / 2, 10 * S), clip: Some(a), fade },
                Shot { range: r(10 * S, 12 * S), clip: Some(b), fade: None },
            ]
        );
        // the crossfade runs on under it: three quarters through after it
        assert_eq!(p.view_at(9 * S + S / 2).unwrap().into.unwrap().1, 0.75);
        // and hiding the clip's track hides the crossfade with it
        assert!(p.set_hidden(1, true));
        assert_eq!(p.view_at(8 * S + S / 2), None);
    }

    #[test]
    fn trimming_shortens_a_crossfade_but_never_grows_one_or_covers_a_clip() {
        let min = S / 30;
        let (a, b) = (id(0, 0), id(0, 1));
        let mut p = Project::single(Edit::new(10 * S, 0));
        let mut e = Edit::new(8 * S, 0);
        e.range = r(2 * S, 6 * S);
        assert_eq!(p.place(0, Clip::new(1, 8 * S, e)), Some(b));
        assert_eq!(p.room(b), (8 * S, None));
        assert_eq!(p.room(a), (0, Some(10 * S)));

        // into the clip before: no further
        assert!(!p.trim_clip(b, true, 5 * S, min));
        assert!(!p.trim_clip(a, false, 12 * S, min));
        // shorter: the crossfade is
        assert!(p.trim_clip(b, true, 9 * S, min));
        assert_eq!((p.clip(b).unwrap().span(), p.clip(b).unwrap().edit.range), (r(9 * S, 12 * S), r(3 * S, 6 * S)));
        assert_eq!(p.fades(a), (0, S));
        assert!(p.trim_clip(a, false, 9 * S + S / 2, min));
        assert_eq!(p.fades(b), (S / 2, 0));
        // and not back out: that would grow it
        assert!(!p.trim_clip(a, false, 11 * S, min));
        assert_eq!(p.clip(a).unwrap().end(), 9 * S + S / 2);

        // an edge stops short of the neighbour at the clip's other end: covering it would end
        // the crossfade on the wrong clip
        assert!(p.trim_clip(b, false, 0, min));
        assert_eq!(p.clip(b).unwrap().end(), 9 * S + S / 2 + 1);
        assert!(p.trim_clip(a, true, 11 * S, min));
        assert_eq!(p.clip(a).unwrap().at, 9 * S - 1);
        assert!(p.clips().all(|(_, c)| !c.is_empty()));
        assert!(p.view_at(9 * S + S / 4).unwrap().into.is_some(), "still a crossfade");

        // trimmed clear of each other, it's a cut again
        let mut p = crossfade();
        assert!(p.trim_clip(a, false, 7 * S, min));
        assert_eq!((p.fades(a), p.fades(b)), ((0, 0), (0, 0)));
        assert_eq!(p.shots()[1], Shot { range: r(7 * S, 8 * S), clip: None, fade: None });
    }

    #[test]
    fn splitting_inside_a_crossfade_is_refused() {
        let mut p = crossfade();
        assert_eq!(p.split_clip(id(0, 0), 9 * S, S / 30), None);
        assert_eq!(p.split_clip(id(0, 1), 9 * S, S / 30), None);
        assert_eq!(p.split_clip(id(0, 1), 11 * S, S / 30), Some(id(0, 2)));
        assert_eq!(p.split_clip(id(0, 0), 5 * S, S / 30), Some(id(0, 1)));
        assert_eq!(p.fades(id(0, 1)), (0, 2 * S), "the crossfade stays with the part at its end");
    }

    #[test]
    fn crossfades_run_from_nothing_to_all() {
        assert_eq!((fade_k(r(10, 20), 5), fade_k(r(10, 20), 15), fade_k(r(10, 20), 25)), (0.0, 0.5, 1.0));
        assert!(crossfade_gain(0.0) == 0.0 && close(crossfade_gain(1.0), 1.0));
        assert!(close(crossfade_gain(0.5), std::f32::consts::FRAC_1_SQRT_2));
    }
}
