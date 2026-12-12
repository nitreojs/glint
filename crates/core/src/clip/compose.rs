//! Planning the export of a [`Project`] with more than one clip.
//!
//! Each clip is first exported on its own the way the single-video editor exports it (its trim,
//! cut pieces, speed, crop, sound lanes and burnt-in clicks and keys), kept close to lossless: a
//! part. The parts are then put together on the project's clock: the picture of the highest clip
//! playing at each moment, fitted onto one canvas with black around it when its shape differs, and
//! every part's sound mixed into the output track of the same name. Where two clips on one track
//! overlap the picture crossfades from one part to the other, and their sounds fade across.

use super::edit::{Lane, Speed};
use super::export::{
    self, AAC_BYTES_PER_SECOND, Compress, Format, KEEP_QP, MB, Settings, Source, Video, VideoJob, base_size, scaled,
};
use super::math::{Range, SECOND};
use super::project::{ClipId, Project, SoundFades};
use crate::record::Codec;

/// The quality a part is encoded at when it can't be copied: well above anything the final encode
/// keeps, so the second generation doesn't show.
pub const PART_QP: u32 = 14;

/// Where a part's picture sits on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// One clip exported on its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: ClipId,
    pub source: usize,
    /// Where it starts on the project's clock.
    pub at: i64,
    pub len: i64,
    pub job: VideoJob,
    /// Its picture on the canvas.
    pub place: Place,
    /// The output track each of the part's sound tracks (`job.tracks`, in order) goes into.
    pub sounds: Vec<usize>,
    pub lane_fades: Vec<SoundFades>,
    /// How long its sound fades in at its start and out at its end: its crossfades.
    pub fade_in: i64,
    pub fade_out: i64,
}

impl Part {
    pub fn span(&self) -> Range {
        Range { start: self.at, end: self.at + self.len }
    }
}

/// A stretch of the output showing one part, or black.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub range: Range,
    pub part: Option<usize>,
    /// The part crossfading in over it, and the whole crossfade's stretch (which can run past
    /// this cut's, when a higher track covers some of it).
    pub fade: Option<(usize, Range)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoundPart {
    pub source: usize,
    pub output: usize,
    pub at: i64,
    pub range: Range,
    pub lane: Lane,
    pub fade_in: i64,
    pub fade_out: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComposeJob {
    pub sounds: Vec<SoundPart>,
    pub parts: Vec<Part>,
    pub cuts: Vec<Cut>,
    pub size: (u32, u32),
    pub fps: f64,
    pub codec: Codec,
    pub bitrate: u32,
    /// With a qp the encoder holds that quality and `bitrate` only estimates the size.
    pub qp: Option<u32>,
    pub target: Option<u64>,
    /// The output's sound tracks by name.
    pub tracks: Vec<String>,
    pub len: i64,
}

impl ComposeJob {
    pub fn estimate(&self) -> u64 {
        let secs = self.len.max(0) as u128;
        let video = u128::from(self.bitrate) * secs / (8 * SECOND as u128);
        let audio = u128::from(AAC_BYTES_PER_SECOND) * self.tracks.len() as u128 * secs / SECOND as u128;
        u64::try_from(video + audio).unwrap_or(u64::MAX)
    }
}

fn even(v: f64) -> u32 {
    ((v.round() as u32) & !1).max(2)
}

/// `size` as large as it fits on `canvas` keeping its shape, centred.
pub fn fit(size: (u32, u32), canvas: (u32, u32)) -> Place {
    let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
    let k = (canvas.0 as f64 / w).min(canvas.1 as f64 / h);
    let (fw, fh) = (even(w * k).min(canvas.0), even(h * k).min(canvas.1));
    Place { x: ((canvas.0 - fw) / 2) & !1, y: ((canvas.1 - fh) / 2) & !1, w: fw, h: fh }
}

/// A part's own export: the clip's edit as the single-video editor would save it untouched, with
/// copies that would start early (on the keyframe before) or encodes made near lossless instead.
fn part_job(edit: &super::edit::Edit, s: &Settings, src: &Source) -> VideoJob {
    let plain = Settings { format: Format::Video, combine: false, clicks: s.clicks, keys: s.keys, ..Settings::default() };
    let job = |s: &Settings| match export::plan(edit, s, src) {
        export::Job::Video(v) => v,
        export::Job::Gif(_) => unreachable!("planned as a video"),
    };
    let mut v = job(&plain);
    // a copy can start on an earlier keyframe than planned; the composer measures and skips that
    // at a part's start, so a copy has to be one piece to have all of it there
    if v.video == Video::Copy && (v.pieces.len() > 1 || v.pieces.iter().any(|p| p.lead != p.start)) {
        v = job(&Settings { compress: Some(Compress::Light), ..plain });
    }
    if let Video::Encode { qp, .. } = &mut v.video {
        *qp = Some(PART_QP);
    }
    // empty lanes would only add silent tracks to the part
    v.tracks.retain(|t| t.source.is_some());
    v
}

fn order_sounds<'a>(
    project: &Project,
    names: &mut Vec<String>,
    channels: impl Iterator<Item = &'a mut usize>,
) {
    if project.sound_order.is_empty() {
        return;
    }

    let mut ordered: Vec<_> = names.drain(..).enumerate().collect();
    ordered.sort_by_key(|(_, name)| project.sound_rank(name));
    let mut remap = vec![0; ordered.len()];
    for (old, name) in ordered {
        remap[old] = names.len();
        names.push(name);
    }

    for channel in channels {
        *channel = remap[*channel];
    }
}

/// The project's export. Its canvas and frame rate are the first source video's (cropped as its
/// first clip is), lowered as `s` asks.
pub fn plan(project: &Project, s: &Settings, sources: &[Source]) -> Result<ComposeJob, String> {
    plan_with(project, s, sources, export::CompressionMode::Quality)
}

pub fn plan_with(project: &Project, s: &Settings, sources: &[Source], mode: export::CompressionMode) -> Result<ComposeJob, String> {
    if s.format == Format::Gif {
        return Err("a gif takes one video: remove the others to make one".into());
    }
    let first = sources.first().ok_or("no videos")?;
    let first_crop = project.clips().map(|(_, c)| c).find(|c| c.source == 0).and_then(|c| c.edit.crop);
    let crop = first_crop.filter(|c| !c.is_full(first.info.size)).map(|c| c.even(first.info.size));
    let base = base_size(first.info.size, crop);
    let size = scaled(base, s.height.filter(|&h| h < base.1));
    let fps_cap = s.fps.filter(|&f| (f as f64) < first.info.fps - 0.01);
    let fps = fps_cap.map_or(first.info.fps, f64::from).clamp(1.0, 240.0);
    let codec = s.codec.resolve(first.info.codec);
    let target = s.target_mb.map(|mb| mb as u64 * MB);

    // parts in a steady order: top track first, then by time
    let mut parts: Vec<Part> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut channel = |name: &str| {
        if let Some(i) = names.iter().position(|n| n == name) {
            return i;
        }
        names.push(name.to_owned());

        names.len() - 1
    };
    for (id, clip) in project.clips() {
        if clip.is_empty() {
            continue;
        }
        let src = sources.get(clip.source).ok_or("a clip's video is missing")?;
        let mut job = part_job(&clip.edit, s, src);
        let picture = match job.video {
            Video::Encode { size, .. } => size,
            Video::Copy => src.info.size,
        };
        let sounds = job.tracks.iter().map(|t| channel(&t.name)).collect();
        let (fade_in, fade_out) = project.fades(id);
        let len = clip.len();
        let lane_fades = job.tracks.iter_mut().map(|sound| {
            let manual = clip.edit.lanes.iter().find(|l| l.source == sound.source)
                .map_or((0, 0), |lane| lane.fades);
            sound.fades = Default::default();

            SoundFades::new(manual, (fade_in, fade_out), len)
        }).collect();

        let place = fit(picture, size);
        parts.push(Part {
            id,
            source: clip.source,
            at: clip.at,
            len,
            job,
            place,
            sounds,
            lane_fades,
            fade_in,
            fade_out,
        });
    }
    if parts.is_empty() {
        return Err("the selection has no frames".into());
    }

    let len = project.duration();
    let mut sounds = Vec::new();
    for clip in &project.sounds {
        let [lane] = clip.edit.lanes.as_slice() else {
            return Err("a sound needs one track".into());
        };

        if lane.muted || clip.is_empty() {
            continue;
        }

        let src = sources.get(clip.source).ok_or("a sound file is missing")?;
        if !src.info.is_audio_only() || lane.source != Some(0) {
            return Err("a sound track is missing".into());
        }

        let pieces = clip.edit.timed();
        let [piece] = pieces.as_slice() else {
            return Err("split the sound into separate clips".into());
        };

        if piece.speed != Speed::NORMAL {
            return Err("can't change a sound's speed".into());
        }

        let fades = clip.sound_fades_among(&project.sounds, len, |i| {
            sources.get(i).map_or(&[][..], |s| s.info.tracks.as_slice())
        });
        sounds.push(SoundPart {
            source: clip.source,
            output: channel(lane.name(&src.info.tracks)),
            at: clip.at,
            range: piece.range,
            lane: lane.clone(),
            fade_in: fades.fade_in,
            fade_out: fades.fade_out,
        });
    }

    let channels = parts.iter_mut()
        .flat_map(|part| &mut part.sounds)
        .chain(sounds.iter_mut().map(|sound| &mut sound.output));
    order_sounds(project, &mut names, channels);

    if s.combine && names.len() > 1 {
        names = vec![names.join(" + ")];
        for sound in &mut sounds {
            sound.output = 0;
        }
        for p in &mut parts {
            p.sounds.iter_mut().for_each(|o| *o = 0);
        }
    }
    let part_of = |id: ClipId| parts.iter().position(|p| p.id == id);
    let cuts = project
        .shots()
        .into_iter()
        .map(|shot| Cut {
            range: shot.range,
            part: shot.clip.and_then(part_of),
            fade: shot.fade.and_then(|f| Some((part_of(f.into)?, f.range))),
        })
        .collect();

    let kbps = s.kbps.filter(|k| export::KBPS.contains(k));
    let compress = s.compress.filter(|_| kbps.is_none() && target.is_none());
    let fps_u = fps_cap;
    let default = export::default_bitrate(first, size, fps_u, codec);
    let (bitrate, qp) = match (kbps, target, compress) {
        (Some(k), ..) => (k * 1000, None),
        (None, Some(t), _) => {
            let audio = AAC_BYTES_PER_SECOND * names.len() as u64 * (len.max(0) as u64) / SECOND as u64;
            (default.min(export::bitrate_for(t, len, audio)), None)
        }
        (None, None, Some(c)) => {
            let carried = export::carried_bitrate(first.video_bps(), first.info, size, fps_u, codec);
            c.encode(carried, mode)
        }
        (None, None, None) => (default, (mode == export::CompressionMode::Quality).then_some(KEEP_QP)),
    };

    Ok(ComposeJob { parts, sounds, cuts, size, fps, codec, bitrate, qp, target, tracks: names, len })
}

#[cfg(test)]
mod tests {
    use super::super::edit::Edit;
    use super::super::export::tests::{index, info, src};
    use super::super::info::Track;
    use super::*;

    const S: i64 = SECOND;

    #[test]
    fn fitting_keeps_the_shape_and_centres_it() {
        assert_eq!(fit((1920, 1080), (1920, 1080)), Place { x: 0, y: 0, w: 1920, h: 1080 });
        assert_eq!(fit((1280, 720), (1920, 1080)), Place { x: 0, y: 0, w: 1920, h: 1080 });
        // a 4:3 clip on 16:9: bars at the sides
        assert_eq!(fit((1440, 1080), (1920, 1080)), Place { x: 240, y: 0, w: 1440, h: 1080 });
        // ultrawide on 16:9: bars above and below
        assert_eq!(fit((3440, 1440), (1920, 1080)), Place { x: 0, y: 138, w: 1920, h: 804 });
    }

    #[test]
    fn two_videos_make_parts_cuts_and_tracks_by_name() {
        let (a, ai) = (info(2), index(2));
        let mut b = info(2);
        b.tracks = vec![Track { stream: 1, name: "t1".into() }, Track { stream: 2, name: "mic".into() }];
        b.size = (1280, 720);
        let bi = index(2);
        let sources = [src(&a, Some(&ai)), src(&b, Some(&bi))];
        let mut p = Project::single(Edit::new(20 * S, 2));
        p.add_track(1, Edit::new(20 * S, 2));
        let job = plan(&p, &Settings::default(), &sources).unwrap();
        assert_eq!(job.size, (1920, 1080));
        assert_eq!(job.len, 40 * S);
        assert_eq!(job.parts.len(), 2);
        assert_eq!(job.parts[1].at, 20 * S);
        assert_eq!(job.parts[1].place, Place { x: 0, y: 0, w: 1920, h: 1080 });
        // "t1" lines up across both videos; "mic" gets its own track
        assert_eq!(job.tracks, ["t0", "t1", "mic"]);
        assert_eq!(job.parts[0].sounds, [0, 1]);
        assert_eq!(job.parts[1].sounds, [1, 2]);
        assert_eq!(
            job.cuts,
            [
                Cut { range: Range { start: 0, end: 20 * S }, part: Some(0), fade: None },
                Cut { range: Range { start: 20 * S, end: 40 * S }, part: Some(1), fade: None }
            ]
        );
        assert!(job.parts.iter().all(|p| (p.fade_in, p.fade_out) == (0, 0)));

        let combined = plan(&p, &Settings { combine: true, ..Settings::default() }, &sources).unwrap();
        assert_eq!(combined.tracks, ["t0 + t1 + mic"]);
        assert!(combined.parts.iter().all(|p| p.sounds.iter().all(|&o| o == 0)));
    }

    #[test]
    fn project_order_remaps_each_sources_tracks_and_skips_muted_rows() {
        let a = info(3);
        let mut b = info(2);
        b.tracks[0].name = "mic".into();
        let sources = [src(&a, None), src(&b, None)];
        let mut p = Project::single(Edit::new(20 * S, 3));
        p.tracks[0].clips[0].edit.lanes[2].muted = true;
        p.add_track(1, Edit::new(20 * S, 2));
        p.sound_order = ["mic", "t2", "t1", "t0"].map(String::from).into();

        let job = plan(&p, &Settings::default(), &sources).unwrap();
        assert_eq!(job.tracks, ["mic", "t1", "t0"]);
        assert_eq!(job.parts[0].sounds, [2, 1]);
        assert_eq!(job.parts[1].sounds, [0, 1]);

        let settings = Settings { combine: true, ..Settings::default() };
        let mixed = plan(&p, &settings, &sources).unwrap();
        assert_eq!(mixed.tracks, ["mic + t1 + t0"]);
        assert!(mixed.parts.iter().all(|part| part.sounds == [0, 0]));
    }

    #[test]
    fn parts_never_start_early_and_encode_near_lossless() {
        let (a, ai) = (info(1), index(1));
        let sources = [src(&a, Some(&ai)), src(&a, Some(&ai))];
        let mut e = Edit::new(20 * S, 1);
        // the test source snaps copies to keyframes (every 2 s): 3 s would start at 2 s
        e.range = Range { start: 3 * S, end: 15 * S };
        let mut p = Project::single(e);
        p.add_track(1, Edit::new(20 * S, 1));
        let job = plan(&p, &Settings::default(), &sources).unwrap();
        assert!(matches!(job.parts[0].job.video, Video::Encode { qp: Some(PART_QP), .. }));
        assert!(job.parts[0].job.pieces.iter().all(|pc| pc.lead == pc.start));
        // untouched, the second is copied as it is
        assert_eq!(job.parts[1].job.video, Video::Copy);
        assert_eq!(job.parts[1].at, 12 * S);
    }

    #[test]
    fn clips_overlapping_on_a_track_crossfade_picture_and_sound() {
        let (a, ai) = (info(2), index(2));
        let sources = [src(&a, Some(&ai)), src(&a, Some(&ai))];
        let mut p = Project::single(Edit::new(20 * S, 2));
        let b = p.add_track(1, Edit::new(20 * S, 2));
        // the second clip 3 s over the first's end, on its track
        let b = p.move_clip(b, 0, 17 * S).unwrap();
        let job = plan(&p, &Settings::default(), &sources).unwrap();
        assert_eq!(job.len, 37 * S);
        assert_eq!((job.parts[0].fade_in, job.parts[0].fade_out), (0, 3 * S));
        assert_eq!((job.parts[1].id, job.parts[1].fade_in, job.parts[1].fade_out), (b, 3 * S, 0));
        let r = |start: i64, end: i64| Range { start: start * S, end: end * S };
        assert_eq!(
            job.cuts,
            [
                Cut { range: r(0, 17), part: Some(0), fade: None },
                Cut { range: r(17, 20), part: Some(0), fade: Some((1, r(17, 20))) },
                Cut { range: r(20, 37), part: Some(1), fade: None },
            ]
        );
    }

    #[test]
    fn gifs_take_one_video() {
        let (a, ai) = (info(1), index(1));
        let sources = [src(&a, Some(&ai))];
        let p = Project::single(Edit::new(20 * S, 1));
        assert!(plan(&p, &Settings { format: Format::Gif, ..Settings::default() }, &sources).is_err());
    }
}

#[cfg(test)]
#[path = "sound_tests.rs"]
mod sound_tests;
