use super::super::{
    edit::Edit,
    export::tests::{info, src},
    project::{Clip, ClipId, Shot},
};
use super::*;

const S: i64 = SECOND;

#[test]
fn a_long_sound_extends_the_project_with_black_after_the_last_video_frame() {
    let mut project = Project::single(Edit::new(4 * S, 1));
    let before = project.shots();
    let key = project.add_sound(1, S, Edit::new(90 * S, 1)).unwrap();
    let tail = Shot {
        range: Range {
            start: 4 * S,
            end: 91 * S,
        },
        clip: None,
        fade: None,
    };

    assert_ne!(key, project.tracks[0].clips[0].key);
    assert_eq!(project.duration(), 91 * S);
    assert_eq!(project.shots(), [before[0], tail]);
    assert!(project.view_at(4 * S - 1).is_some());
    assert_eq!(project.view_at(4 * S), None);
    assert_eq!(project.sounds[0].source_at(90 * S), Some(89 * S));
    assert_eq!(project.sounds[0].at, S);
    assert_eq!(project.sounds[0].len(), 90 * S);
    assert_eq!(project.sounds[0].edit.segments[0].end, 90 * S);
    assert!(project.is_multi());
    assert!(project.uses(1));
    assert!(project.as_one_edit().is_none());
    assert!(project.remove_clip(ClipId { track: 0, clip: 0 }).is_none());
    assert!(project.add_sound(1, i64::MAX, Edit::new(S, 1)).is_none());
    assert!(project.add_sound(1, 0, Edit::new(0, 1)).is_none());
    assert!(project.add_sound(1, 0, Edit::new(S, 0)).is_none());
    assert_eq!(project.sounds.len(), 1);
}

#[test]
fn standalone_sound_respects_the_mix_trim_volume_and_output_mode() {
    let video = info(1);
    let mut audio = info(1);
    audio.size = (0, 0);
    audio.tracks[0].name = "bell".into();
    let sources = [src(&video, None), src(&audio, None)];
    let mut project = Project::single(Edit::new(7 * S, 1));
    let mut edit = Edit::new(4 * S, 1);
    edit.range.start = S;
    edit.set_volume(0, 40);
    edit.set_range_mix(
        0,
        Range {
            start: S,
            end: 2 * S,
        },
        50,
        false,
    );
    project.add_sound(1, 2 * S, edit).unwrap();
    let job = plan(&project, &Settings::default(), &sources).unwrap();

    assert_eq!(job.parts.len(), 1);
    assert_eq!(job.sounds.len(), 1);
    assert_eq!(job.tracks, ["t0", "bell"]);
    let sound = &job.sounds[0];
    assert_eq!(sound.output, 1);
    assert_eq!(sound.at, 2 * S);
    assert_eq!(
        sound.range,
        Range {
            start: S,
            end: 4 * S
        }
    );
    assert_eq!(sound.lane.volume, 40);
    assert_eq!(sound.lane.piece_mix(S), (50, false));

    let settings = Settings {
        combine: true,
        ..Settings::default()
    };
    let mixed = plan(&project, &settings, &sources).unwrap();

    assert_eq!(mixed.tracks, ["t0 + bell"]);
    assert_eq!(mixed.sounds[0].output, 0);
    assert_eq!(mixed.parts[0].sounds, [0]);

    project.tracks[0].clips[0].edit.range.end = 4 * S;
    let shorter = plan(&project, &settings, &sources).unwrap();

    assert_eq!(shorter.len, 5 * S);
    assert_eq!(shorter.sounds, mixed.sounds);
    assert_eq!(shorter.cuts.len(), 2);
    assert_eq!(shorter.cuts[1].part, None);
    assert_eq!(shorter.cuts[1].range.start, 4 * S);
    assert_eq!(shorter.cuts[1].range.end, shorter.len);

    project.sounds[0].edit.set_muted(0, true);
    let muted = plan(&project, &settings, &sources).unwrap();

    assert!(muted.sounds.is_empty());
    assert_eq!(muted.tracks, ["t0"]);
    assert_eq!(muted.len, shorter.len);
}

#[test]
fn reordered_imports_retain_their_channels_across_mute_and_mix_down() {
    let video = info(2);
    let mut audio = info(1);
    audio.size = (0, 0);
    audio.tracks[0].name = "bell".into();
    let sources = [src(&video, None), src(&audio, None)];
    let mut project = Project::single(Edit::new(8 * S, 2));
    project.add_sound(1, S, Edit::new(3 * S, 1)).unwrap();
    let mut second = Edit::new(3 * S, 1);
    second.rename(0, "echo", &audio.tracks);
    project.add_sound(1, 4 * S, second).unwrap();
    project.sound_order = ["echo", "t1", "bell", "t0"].map(String::from).into();

    let separate = plan(&project, &Settings::default(), &sources).unwrap();
    assert_eq!(separate.tracks, ["echo", "t1", "bell", "t0"]);
    assert_eq!(separate.sounds[0].output, 2);
    assert_eq!(separate.sounds[1].output, 0);
    assert_eq!(separate.parts[0].sounds, [3, 1]);

    project.sounds[1].edit.set_muted(0, true);
    let muted = plan(&project, &Settings::default(), &sources).unwrap();
    assert_eq!(muted.tracks, ["t1", "bell", "t0"]);
    assert_eq!(muted.sounds.len(), 1);
    assert_eq!(muted.sounds[0].output, 1);
    assert_eq!(muted.parts[0].sounds, [2, 0]);

    project.sounds[1].edit.set_muted(0, false);
    let settings = Settings {
        combine: true,
        ..Settings::default()
    };
    let mixed = plan(&project, &settings, &sources).unwrap();
    assert_eq!(mixed.tracks, ["echo + t1 + bell + t0"]);
    assert_eq!(mixed.parts[0].sounds, [0, 0]);
    assert!(mixed.sounds.iter().all(|sound| sound.output == 0));
}

#[test]
fn sound_trim_split_and_duplicate_keep_the_source_mix_and_video_intact() {
    let tracks = [info(1), info(1)];
    let source = |i: usize| tracks[i].tracks.as_slice();
    let mut project = Project::single(Edit::new(6 * S, 1));
    let video = project.tracks.clone();
    let mut edit = Edit::new(8 * S, 1);
    edit.rename(0, "music", source(1));
    edit.set_volume(0, 57);
    edit.set_range_mix(0, Range { start: 3 * S, end: 4 * S }, 65, false);
    let key = project.add_sound(1, S, edit).unwrap();
    let sound = &mut project.sounds[0];
    sound.trim_sound(true, 3 * S, 1);
    sound.trim_sound(false, 5 * S, 1);
    sound.trim_sound(false, 100 * S, 1);
    assert_eq!(sound.end(), 9 * S);
    sound.trim_sound(false, 8 * S, 1);
    assert_eq!(sound.at, 3 * S);
    assert_eq!(sound.edit.range, Range { start: 2 * S, end: 7 * S });

    let right = project.split_sound(key, 6 * S, 1, source).unwrap();
    let left = project.sound(key).unwrap();
    assert_eq!(left.end(), 6 * S);
    assert_eq!(left.edit.range.end, 5 * S);
    assert_eq!(left.edit.lanes[0].piece_mix(3 * S), (65, false));
    assert_eq!(project.sound(right).unwrap().source_at(6 * S), Some(5 * S));

    let next = project.duplicate_sound(right, source).unwrap();
    let copy = project.sound(next).unwrap();
    assert_eq!(copy.at, 8 * S);
    assert_eq!(project.duration(), 10 * S);
    assert_eq!(copy.sound_name(source), Some("music"));
    assert_eq!(copy.edit, project.sound(right).unwrap().edit);
    assert_ne!(right, next);

    let separate = project.duplicate_sound(key, source).unwrap();
    let other = project.sound(separate).unwrap();
    assert_eq!(other.at, 3 * S);
    assert_eq!(other.sound_name(source), Some("music 2"));
    assert_eq!(other.edit.lanes[0].volume, 57);
    assert_eq!(project.tracks, video);
}

#[test]
fn sound_clips_accept_only_partial_overlaps_and_split_clear_of_the_crossing() {
    let tracks = info(1);
    let source = |_: usize| tracks.tracks.as_slice();
    let mut project = Project::single(Edit::new(22 * S, 0));
    let a = project.add_sound(1, 0, Edit::new(8 * S, 1)).unwrap();
    let b = project.add_sound(1, 6 * S, Edit::new(8 * S, 1)).unwrap();
    let mut third = Clip::new(1, 7 * S, Edit::new(9 * S, 1));
    assert!(!project.sound_fits(&third, source));
    third.at = 12 * S;
    assert!(project.sound_fits(&third, source));
    third.at = 0;
    assert!(!project.sound_fits(&third, source));
    third.edit.rename(0, "other", source(1));
    assert!(project.sound_fits(&third, source));
    third.at = 19 * S;
    assert!(project.sound_fits(&third, source));
    third.at = i64::MAX;
    assert!(!project.sound_fits(&third, source));

    let original = project.clone();
    assert_eq!(project.split_sound(a, 7 * S, 1, source), None);
    assert_eq!(project.split_sound(b, 7 * S, 1, source), None);
    assert_eq!(project, original);
    assert!(project.split_sound(a, 5 * S, 1, source).is_some());
}

#[test]
fn same_row_crossfades_are_equal_power_and_leave_manual_outer_fades_alone() {
    use crate::clip::project::fade_level;

    let video = info(0);
    let mut music = info(1);
    music.size = (0, 0);
    let sources = [src(&video, None), src(&music, None)];
    let mut project = Project::single(Edit::new(8 * S, 0));
    let mut first = Edit::new(6 * S, 1);
    first.range.start = 2 * S;
    project.add_sound(1, S, first).unwrap();
    project.add_sound(1, 3 * S, Edit::new(5 * S, 1)).unwrap();
    project.sounds[0].sound_fades = (S, S / 2);
    project.sounds[1].sound_fades = (S / 2, S);

    let job = plan(&project, &Settings::default(), &sources).unwrap();
    let (a, b) = (&job.sounds[0], &job.sounds[1]);
    assert_eq!((a.fade_in, a.fade_out), (S, 2 * S));
    assert_eq!((b.fade_in, b.fade_out), (2 * S, S));
    let level = |part: &SoundPart, t| {
        let span = Range {
            start: part.at,
            end: part.at + part.range.len(),
        };

        fade_level(span, t, part.fade_in, part.fade_out)
    };
    assert_eq!(level(a, S), 0.0);
    assert_eq!(level(b, 8 * S), 0.0);
    for step in 0..=20 {
        let t = 3 * S + step * S / 10;
        let power = level(a, t).powi(2) + level(b, t).powi(2);

        assert!((power - 1.0).abs() < 0.0001);
    }

    project.sounds[1].edit.rename(0, "other", &music.tracks);
    let settings = Settings {
        combine: true,
        ..Settings::default()
    };
    let mixed = plan(&project, &settings, &sources).unwrap();
    assert_eq!(mixed.sounds[0].fade_out, S / 2);
    assert_eq!(mixed.sounds[1].fade_in, S / 2);
}

#[test]
fn crossfades_continue_past_the_video_end_and_ignore_muted_neighbors() {
    let video = info(0);
    let mut music = info(1);
    music.size = (0, 0);
    let sources = [src(&video, None), src(&music, None)];
    let mut project = Project::single(Edit::new(10 * S, 0));
    project.add_sound(1, 0, Edit::new(5 * S, 1)).unwrap();
    project.add_sound(1, 3 * S, Edit::new(6 * S, 1)).unwrap();
    project.tracks[0].clips[0].edit.range.end = 4 * S;
    project.sounds[1].sound_fades = (0, S);

    let shortened = plan(&project, &Settings::default(), &sources).unwrap();
    assert_eq!(shortened.len, 9 * S);
    assert_eq!(shortened.sounds[0].fade_out, 2 * S);
    assert_eq!(shortened.sounds[1].fade_in, 2 * S);
    assert_eq!(shortened.sounds[1].fade_out, S);

    project.sounds[1].edit.set_muted(0, true);
    let muted = plan(&project, &Settings::default(), &sources).unwrap();
    assert_eq!(muted.sounds.len(), 1);
    assert_eq!(muted.sounds[0].fade_out, 0);
}

#[test]
fn sound_edits_preserve_outer_fades_and_clamp_them_to_the_kept_audio() {
    let tracks = info(1);
    let source = |_: usize| tracks.tracks.as_slice();
    let mut project = Project::single(Edit::new(22 * S, 0));
    let key = project.add_sound(1, S, Edit::new(10 * S, 1)).unwrap();
    project.sounds[0].sound_fades = (3 * S, 4 * S);

    let copy = project.duplicate_sound(key, source).unwrap();
    assert_eq!(project.sound(copy).unwrap().sound_fades, (3 * S, 4 * S));

    let mut trimmed = project.sound(copy).unwrap().clone();
    trimmed.trim_sound(true, 16 * S, 1);
    assert_eq!(trimmed.sound_fades, (S, 4 * S));
    trimmed.trim_sound(false, 18 * S, 1);
    assert_eq!(trimmed.sound_fades, (S, S));

    let right = project.split_sound(key, 3 * S, 1, source).unwrap();
    assert_eq!(project.sound(key).unwrap().sound_fades, (2 * S, 0));
    assert_eq!(project.sound(right).unwrap().sound_fades, (0, 4 * S));
}

#[test]
fn video_splits_keep_outer_fades_and_copy_the_picture_even_with_new_inner_fades() {
    let source = info(2);
    let index = export::tests::index(2);
    let mut edit = Edit::new(20 * S, 2);
    edit.lanes[1].fades = (2 * S, 3 * S);
    let mut project = Project::single(edit);
    let left = ClipId { track: 0, clip: 0 };
    let right = project.split_clip(left, 10 * S, 1).unwrap();

    assert_eq!(project.clip(left).unwrap().edit.lanes[1].fades, (2 * S, 0));
    assert_eq!(project.clip(right).unwrap().edit.lanes[1].fades, (0, 3 * S));

    project.clip_mut(left).unwrap().edit.lanes[1].fades.1 = S;
    project.clip_mut(right).unwrap().edit.lanes[1].fades.0 = S;
    let joined = project.as_one_edit().unwrap();
    let job = export::plan(&joined, &Settings::default(), &src(&source, Some(&index)));
    let export::Job::Video(video) = job else { panic!("expected video") };
    let track = &video.tracks[1];

    assert_eq!(video.video, Video::Copy);
    assert!(video.copies(&video.tracks[0]));
    assert!(!video.copies(track));
    assert!(!video.whole(&source));
    assert_eq!(track.fades.len(), 2);
    assert_eq!(track.fades[0].level(10 * S), 0.0);
    assert_eq!(track.fades[1].level(10 * S), 0.0);
    assert_eq!(track.fades[1].level(13 * S), 1.0);

    let changed = project.trim_clip(right, true, 18 * S, 1);

    assert!(changed);
    assert_eq!(project.clip(right).unwrap().edit.lanes[1].fades, (0, 2 * S));
}

#[test]
fn a_linked_fade_starts_at_the_trim_even_between_reordered_keyframes() {
    use crate::clip::info::Snap;

    let mut source = info(1);
    source.snap = Some(Snap::Reordered);
    let index = export::tests::index(1);
    let src = src(&source, Some(&index));
    let mut edit = Edit::new(source.duration, 1);
    edit.range.start = 5 * S / 2;
    edit.lanes[0].fades = (S, 0);

    let (job, why) = export::plan_why(&edit, &Settings::default(), &src);
    let export::Job::Video(video) = job else { panic!("expected video") };
    let fade = video.tracks[0].fades[0];
    let lead = video.pieces[0].lead;

    assert_eq!(why, [export::Reencode::Fade]);
    assert!(matches!(video.video, Video::Encode { .. }));
    assert_eq!(lead, edit.range.start);
    assert_eq!(fade.piece.range.start, lead);
    assert_eq!(fade.level(lead), 0.0);
    assert_eq!(fade.level(lead + S), 1.0);

    edit.range.start = 2 * S;
    let job = export::plan(&edit, &Settings::default(), &src);
    let export::Job::Video(video) = job else { panic!("expected video") };

    assert_eq!(video.video, Video::Copy);
    assert_eq!(video.tracks[0].fades[0].level(video.pieces[0].lead), 0.0);
}

#[test]
fn linked_crossfades_override_only_the_overlapping_edge_and_mix_each_lane_once() {
    let source = info(2);
    let index = export::tests::index(2);
    let sources = [src(&source, Some(&index)), src(&source, Some(&index))];
    let mut project = Project::single(Edit::new(20 * S, 2));
    let mut edit = Edit::new(20 * S, 2);
    edit.lanes[1].fades = (5 * S, 4 * S);
    let next = project.add_track(1, edit);
    let next = project.move_clip(next, 0, 18 * S).unwrap();

    let job = plan(&project, &Settings::default(), &sources).unwrap();
    let part = &job.parts[1];
    let [desktop, mic] = part.lane_fades.as_slice() else { panic!("expected both tracks") };
    let clip = project.clip(next).unwrap();
    let preview = clip.edit.fade_pieces(&clip.edit.lanes[1], project.fades(next));

    assert_eq!((desktop.fade_in, desktop.fade_out), (2 * S, 0));
    assert_eq!((mic.fade_in, mic.fade_out), (2 * S, 4 * S));
    assert!(mic.cross_in && !mic.cross_out);
    assert_eq!(preview[0].level(0), 1.0);
    assert_eq!(preview[0].level(18 * S), mic.level(clip.span(), 36 * S));
    assert!(part.job.tracks.iter().all(|track| part.job.copies(track)));
}
