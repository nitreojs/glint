use std::os::unix::fs::symlink;

use glint_core::clip::compose;
use glint_core::clip::edit::Edit;
use glint_core::clip::export::{Settings, Source};
use glint_core::clip::project::{ClipId, Project};

use super::*;

#[test]
fn projects_only_use_local_paths_without_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let media = root.join("video.mp4");
    std::fs::write(&media, []).unwrap();
    symlink(&media, root.join("linked.mp4")).unwrap();
    symlink(&root, root.join("linked")).unwrap();

    assert!(local_file(&media));
    assert!(local_file(&root.join("new.glint")));
    assert!(!local_file(&root.join("linked.mp4")));
    assert!(!local_file(&root.join("linked/video.mp4")));
    assert!(!local_file(&root.join("missing/../video.mp4")));
    assert!(!local_file(&root.join("missing/bad\0name.mp4")));
    assert!(!local_file(Path::new("relative.mp4")));
}

#[test]
fn joined_fades_survive_a_seek_into_the_first_clip() {
    let mut project = Project::single(Edit::new(4 * SECOND, 1));
    let left = ClipId { track: 0, clip: 0 };
    let right = project.split_clip(left, 2 * SECOND, 1).unwrap();
    project.clip_mut(left).unwrap().edit.lanes[0].fades.1 = SECOND;
    project.clip_mut(right).unwrap().edit.lanes[0].fades.0 = SECOND;
    let edit = project.as_one_edit().unwrap();
    let mut ranges = edit.timed();
    assert_eq!(ranges.len(), 1);
    ranges[0].range.start = 3 * SECOND / 2;
    let envelope = edit.fade_pieces(&edit.lanes[0], (0, 0));

    let gains = mix_gains(&ranges, &[], 1.0, 0, (0, 0), &envelope);

    assert!((gains[0].from - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.0001);
    assert_eq!(gains.iter().find(|g| g.end == SECOND / 2).unwrap().to, 0.0);
    assert_eq!(
        gains.iter().find(|g| g.start == SECOND / 2).unwrap().from,
        0.0
    );
    assert_eq!(gains.last().unwrap().to, 1.0);
}

#[test]
fn project_inputs_keep_per_lane_fades_and_trimmed_imports() {
    let video = Info {
        duration: 5 * SECOND,
        size: (1280, 720),
        fps: 30.0,
        codec: Some(Codec::H264),
        tracks: vec![Track {
            stream: 1,
            name: "mic".into(),
        }],
        clicks: None,
        keys: None,
        snap: None,
    };
    let music = Info {
        size: (0, 0),
        fps: 0.0,
        codec: None,
        tracks: vec![Track {
            stream: 2,
            name: "music".into(),
        }],
        ..video.clone()
    };
    let sources = [&video, &music].map(|info| Source {
        info,
        index: None,
        bytes: 1_000_000,
        accent: [0; 3],
    });
    let mut edit = Edit::new(video.duration, 1);
    edit.lanes[0].fades = (SECOND, 0);
    let mut project = Project::single(edit);
    let mut sound = Edit::new(music.duration, 1);
    sound.range.start = 2 * SECOND;
    sound.lanes[0].volume = 50;
    project.add_sound(1, SECOND, sound).unwrap();
    project.sounds[0].sound_fades = (0, SECOND);
    let settings = Settings {
        combine: false,
        ..Default::default()
    };
    let job = compose::plan(&project, &settings, &sources).unwrap();

    let parts = inputs(&job).unwrap();

    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].tracks[0].2[0].from, 0.0);
    let imported = &parts[1];
    assert_eq!((imported.source, imported.at), (1, SECOND));
    assert_eq!(imported.spans[0].start, 2 * SECOND);
    let (source, output, gains) = &imported.tracks[0];
    assert_eq!((*source, *output), (0, 1));
    assert_eq!((gains[0].start, gains[0].from), (SECOND, 0.5));
    let last = gains.last().unwrap();
    assert_eq!((last.end, last.to), (4 * SECOND, 0.0));
}

#[test]
fn equal_power_export_ramps_keep_two_tones_at_the_same_level() {
    let piece = TimedRange {
        range: Range {
            start: 0,
            end: 2 * SECOND,
        },
        speed: Speed::NORMAL,
    };
    let outgoing = mix_gains(&[piece], &[], 1.0, 0, (0, SECOND), &[]);
    let incoming = mix_gains(&[piece], &[], 1.0, SECOND, (SECOND, 0), &[]);
    let at = |ramps: &[NativeGain], t: i64| {
        let ramp = ramps
            .iter()
            .find(|ramp| ramp.start <= t && t < ramp.end)
            .unwrap();
        let fraction = (t - ramp.start) as f32 / (ramp.end - ramp.start) as f32;
        ramp.from + (ramp.to - ramp.from) * fraction
    };
    let power = (21_600..26_400)
        .map(|sample| {
            let seconds = f64::from(sample) / 48_000.0;
            let time = SECOND + (seconds * SECOND as f64) as i64;
            let sine = |frequency: f64| (seconds * frequency * std::f64::consts::TAU).sin();
            let signal = sine(440.0) * f64::from(at(&outgoing, time))
                + sine(880.0) * f64::from(at(&incoming, time));
            signal * signal
        })
        .sum::<f64>()
        / 4_800.0;
    assert!((power - 0.5).abs() < 0.01, "crossfade power was {power}");
}
