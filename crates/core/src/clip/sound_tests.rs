use super::super::{
    edit::Edit,
    export::tests::{info, src},
    project::ClipId,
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
