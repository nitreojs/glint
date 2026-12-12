use super::super::{
    edit::Edit,
    export::tests::{info, src},
    project::{Clip, ClipId},
};
use super::*;

const S: i64 = SECOND;

#[test]
fn adding_a_sound_keeps_the_picture_and_limits_the_sound_to_the_video() {
    let mut project = Project::single(Edit::new(4 * S, 1));
    let before = project.shots();
    let key = project.add_sound(1, S, Edit::new(90 * S, 1)).unwrap();

    assert_ne!(key, project.tracks[0].clips[0].key);
    assert_eq!(project.duration(), 4 * S);
    assert_eq!(project.shots(), before);
    assert_eq!(project.sounds[0].at, S);
    assert_eq!(project.sounds[0].len(), 3 * S);
    assert_eq!(project.sounds[0].edit.segments[0].end, 90 * S);
    assert!(project.is_multi());
    assert!(project.uses(1));
    assert!(project.as_one_edit().is_none());
    assert!(project.remove_clip(ClipId { track: 0, clip: 0 }).is_none());
    assert!(project.add_sound(1, 4 * S, Edit::new(S, 1)).is_none());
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

    assert_eq!(shorter.len, 4 * S);
    assert_eq!(shorter.sounds[0].range.end, 3 * S);

    project.sounds[0].edit.set_muted(0, true);
    let muted = plan(&project, &settings, &sources).unwrap();

    assert!(muted.sounds.is_empty());
    assert_eq!(muted.tracks, ["t0"]);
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
    let mut project = Project::single(Edit::new(12 * S, 1));
    let video = project.tracks.clone();
    let mut edit = Edit::new(8 * S, 1);
    edit.rename(0, "music", source(1));
    edit.set_volume(0, 57);
    edit.set_range_mix(0, Range { start: 3 * S, end: 4 * S }, 65, false);
    let key = project.add_sound(1, S, edit).unwrap();
    let sound = &mut project.sounds[0];
    sound.trim_sound(true, 3 * S, 12 * S, 1);
    sound.trim_sound(false, 8 * S, 12 * S, 1);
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
    assert!(!project.sound_fits(&third, source));

    let original = project.clone();
    assert_eq!(project.split_sound(a, 7 * S, 1, source), None);
    assert_eq!(project.split_sound(b, 7 * S, 1, source), None);
    assert_eq!(project, original);
    assert!(project.split_sound(a, 5 * S, 1, source).is_some());
}
