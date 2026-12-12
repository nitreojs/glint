use super::*;
use crate::clip::clicks::Clicks;
use crate::clip::crop::Crop;
use crate::clip::info::Track;
use crate::clip::keys::Keys;
use crate::clip::project::ClipId;
use crate::record::keys::Named;

fn media() -> Info {
    Info {
        duration: 10 * SECOND,
        size: (1920, 1080),
        fps: 60.0,
        codec: None,
        tracks: vec![Track {
            stream: 1,
            name: "mic".into(),
        }],
        clicks: None,
        keys: None,
        snap: None,
    }
}

fn example() -> Document {
    let mut edit = Edit::new(10 * SECOND, 1);
    edit.range.start = SECOND;
    edit.crop = Some(Crop {
        x: 52,
        y: 120,
        w: 600,
        h: 400,
    });
    edit.split(5 * SECOND, 1);
    edit.set_speed(0, Speed::from_milli(2000));
    edit.add_marker(6 * SECOND, 1);
    edit.split_audio(0, 5 * SECOND, 10 * SECOND);
    edit.set_volume(0, 125);
    edit.set_range_mix(
        0,
        Range {
            start: 0,
            end: 5 * SECOND,
        },
        85,
        true,
    );
    let mut keys = Keys {
        scale: 1.0,
        list: vec![],
        shown: true,
    };
    keys.add(2 * SECOND, KeyLabel::Named(Named::Tab));
    edit.keys = Some(keys);
    let mut clicks = Clicks {
        scale: 1.25,
        list: vec![],
        shown: false,
    };
    clicks.add(2 * SECOND, 300.0, 200.0);
    edit.clicks = Some(clicks);

    let mut project = Project::single(edit.clone());
    project.add_track(1, edit);
    project.set_hidden(1, true);
    project.move_track(1, 0);
    let sources = ["first.mp4", "second.mp4"].map(|name| Source {
        path: name.into(),
        bytes: 42,
    });
    let settings = Settings {
        combine: true,
        height: Some(540),
        ..Settings::default()
    };

    Document::new(project, sources.into(), 2, 4 * SECOND, settings)
}

#[test]
fn restores_tracks_overlays_and_mix_and_allows_new_edits() {
    let file = example();
    let info = media();
    let bytes = file.encode(&[&info, &info]).unwrap();
    let mut opened = Document::decode(&bytes).unwrap();
    opened.validate(&[&info, &info]).unwrap();

    assert_eq!(opened.project, file.project);
    assert_eq!(opened.sources[1].path, file.sources[1].path);
    assert_eq!(opened.current, 2);
    assert_eq!(opened.pos, 4 * SECOND);
    assert_eq!(opened.export, file.export);

    let first = ClipId { track: 1, clip: 0 };
    let next = opened.project.split_clip(first, SECOND, 1).unwrap();

    assert_eq!(opened.project.find(3), Some(next));
}

#[test]
fn a_playhead_in_a_gap_round_trips_independently_of_the_open_clip() {
    let mut file = example();
    let info = media();
    let media = [&info, &info];
    let old = file.encode(&media).unwrap();
    let original = Document::decode(&old).unwrap();

    assert_eq!(original.project_pos, None);
    assert!(!String::from_utf8(old).unwrap().contains("project_pos"));

    let end = file.project.duration();
    let gap = end - SECOND;
    assert!(file.project.view_at(gap).is_none());
    file.project_pos = Some(gap);
    let bytes = file.encode(&media).unwrap();
    let opened = Document::decode(&bytes).unwrap();
    opened.validate(&media).unwrap();

    assert_eq!(opened.project_pos, Some(gap));
    assert_eq!(opened.current, file.current);
    assert_eq!(opened.pos, file.pos);

    for t in [-1, end, i64::MAX] {
        file.project_pos = Some(t);
        let invalid = file.encode(&media);

        assert!(invalid.is_err());
    }
}

#[test]
fn older_projects_take_their_video_numbers_from_the_saved_row_order() {
    let mut json = serde_json::to_value(example()).unwrap();
    for track in json["project"]["tracks"].as_array_mut().unwrap() {
        track.as_object_mut().unwrap().remove("number");
    }

    let bytes = serde_json::to_vec(&json).unwrap();
    let mut file = Document::decode(&bytes).unwrap();
    let tracks = &file.project.tracks;

    assert_eq!((tracks[0].number, tracks[1].number), (1, 2));
    assert!(tracks[0].hidden);

    file.project.move_track(0, 1);
    let info = media();
    let saved = file.encode(&[&info, &info]).unwrap();
    let reopened = Document::decode(&saved).unwrap();
    let tracks = &reopened.project.tracks;

    assert_eq!((tracks[0].number, tracks[1].number), (2, 1));
    assert!(tracks[1].hidden);
}

#[test]
fn new_tracks_get_distinct_numbers_after_an_earlier_track_disappears() {
    let mut file = example();
    let first = ClipId { track: 1, clip: 0 };
    file.project.remove_clip(first).unwrap();
    let info = media();
    let bytes = file.encode(&[&info, &info]).unwrap();
    let mut project = Document::decode(&bytes).unwrap().project;
    let added = project.add_track(0, Edit::new(info.duration, 1));
    let split = project
        .split_clip(added, project.duration() - SECOND, 1)
        .unwrap();

    let moved = project.move_to_new_track(split, 0, true).unwrap();
    let numbers: Vec<_> = project.tracks.iter().map(|t| t.number).collect();

    assert_eq!(moved.track, 0);
    assert_eq!(numbers, [4, 2, 3]);
}

#[test]
fn rejects_broken_layouts_and_invalid_edits_before_using_them() {
    let info = media();
    let file = example();
    let mut json = serde_json::to_value(&file).unwrap();
    let mut invalid = |field: &str, value: serde_json::Value| {
        let slot = json.pointer_mut(field).unwrap();
        let was = std::mem::replace(slot, value);
        let bytes = serde_json::to_vec(&json).unwrap();
        let result = Document::decode(&bytes).and_then(|d| d.validate(&[&info, &info]));

        assert!(result.is_err(), "accepted invalid {field}");
        *json.pointer_mut(field).unwrap() = was;
    };

    invalid("/version", 200.into());
    invalid("/current", 0.into());
    invalid("/project/tracks/1/number", 0.into());
    invalid("/project/tracks/1/number", 2.into());
    invalid("/project/tracks/1/number", u32::MAX.into());
    invalid("/project/tracks/1/clips/0/key", 2.into());
    invalid("/project/tracks/1/clips/0/at", i64::MAX.into());
    invalid("/project/tracks/1/clips/0/source", 2.into());
    invalid(
        "/project/tracks/1/clips/0/edit/markers",
        serde_json::json!([100, 100]),
    );
    invalid(
        "/project/tracks/1/clips/0/edit/markers",
        serde_json::json!((0..5000).collect::<Vec<_>>()),
    );
    invalid(
        "/project/tracks/1/clips/0/edit/segments",
        serde_json::json!([]),
    );
    invalid("/project/tracks/1/clips/0/edit/segments/0/speed", 0.into());
    invalid("/project/tracks/1/clips/0/edit/crop/x", u32::MAX.into());
    invalid("/project/tracks/1/clips/0/edit/lanes/0/source", 1.into());
    invalid(
        "/project/tracks/1/clips/0/edit/keys/list/0/at",
        i64::MAX.into(),
    );
    invalid("/export/gif_fps", 0.into());

    assert!(file.validate(&[&info]).is_err());
    let other = Info {
        duration: SECOND,
        ..info.clone()
    };
    assert!(file.validate(&[&info, &other]).is_err());
}

#[test]
fn restored_small_aspect_crops_stay_draggable_at_all_edges() {
    let mut file = example();
    let info = media();
    for (x, y) in [(0, 0), (1919, 1079)] {
        let c = Crop { x, y, w: 1, h: 1 };
        file.project.tracks[0].clips[0].edit.crop = Some(c);
        let bytes = file.encode(&[&info, &info]).unwrap();
        let restored = Document::decode(&bytes).unwrap();
        let crop = restored.project.tracks[0].clips[0].edit.crop.unwrap();

        for grip in crate::clip::crop::Grip::all() {
            let dragged = crop.dragged(grip, (3.0, 3.0), None, info.size);
            assert!(dragged.x + dragged.w <= info.size.0);
            assert!(dragged.y + dragged.h <= info.size.1);
        }
    }
}

#[test]
fn restored_sound_clips_keep_their_keys_and_cannot_replace_the_active_video() {
    let mut file = example();
    let video = media();
    let sound = Info {
        size: (0, 0),
        fps: 0.0,
        ..media()
    };
    let sources = [&video, &video, &sound];
    file.sources.push(Source {
        path: "sound.wav".into(),
        bytes: 42,
    });
    let mut edit = Edit::new(sound.duration, 1);
    edit.range.start = SECOND;
    edit.rename(0, "music", &sound.tracks);
    edit.set_volume(0, 65);
    let key = file.project.add_sound(2, 2 * SECOND, edit.clone()).unwrap();
    file.project.sound_order = vec!["music".into(), "mic".into()];
    let bytes = file.encode(&sources).unwrap();
    let mut opened = Document::decode(&bytes).unwrap();
    opened.validate(&sources).unwrap();

    assert_eq!(opened.project, file.project);
    assert_eq!(opened.project.add_sound(2, 0, edit), Some(key + 1));

    let mut json = serde_json::to_value(&file).unwrap();
    let mut invalid = |field: &str, value: serde_json::Value| {
        let slot = json.pointer_mut(field).unwrap();
        let was = std::mem::replace(slot, value);
        let bytes = serde_json::to_vec(&json).unwrap();
        let result = Document::decode(&bytes).and_then(|d| d.validate(&sources));

        assert!(result.is_err(), "accepted invalid {field}");
        *json.pointer_mut(field).unwrap() = was;
    };

    invalid("/current", key.into());
    invalid("/project/sounds/0/key", 1.into());
    invalid("/project/sounds/0/source", 100.into());
    invalid("/project/sounds/0/at", i64::MAX.into());
    invalid("/project/sounds/0/edit/segments/0/speed", 500.into());
    invalid("/project/sounds/0/edit/lanes", serde_json::json!([]));
    invalid(
        "/project/sounds/0/edit/lanes/0/source",
        serde_json::Value::Null,
    );
    invalid("/project/sound_order", serde_json::json!(["mic", "mic"]));
    assert!(file.validate(&[&video, &video, &video]).is_err());
    assert!(file.validate(&[&video, &sound, &sound]).is_err());
}

#[test]
fn restores_sound_fades_and_valid_overlaps_even_after_trimming_the_video() {
    let video = media();
    let sound = Info {
        size: (0, 0),
        fps: 0.0,
        ..media()
    };
    let media = [&video, &sound];
    let mut project = Project::single(Edit::new(video.duration, 1));
    let mut edit = Edit::new(sound.duration, 1);
    edit.range.end = 4 * SECOND;
    for start in [0, 3, 6] {
        project.add_sound(1, start * SECOND, edit.clone()).unwrap();
    }
    project.sounds[0].sound_fades = (2 * SECOND, 3 * SECOND);
    project.sounds[2].sound_fades = (SECOND, SECOND);
    project.tracks[0].clips[0].edit.range.end = 8 * SECOND;
    let sources = ["video.mp4", "sound.wav"].map(|name| Source {
        path: name.into(),
        bytes: 42,
    });
    let file = Document::new(project, sources.into(), 1, SECOND, Settings::default());
    let bytes = file.encode(&media).unwrap();
    let opened = Document::decode(&bytes).unwrap();
    opened.validate(&media).unwrap();

    let project = &opened.project;
    let first =
        project.sounds[0].sound_fades_among(&project.sounds, project.duration(), |source| {
            &media[source].tracks
        });

    assert_eq!(*project, file.project);
    assert_eq!(project.duration(), 10 * SECOND);
    assert_eq!(project.shown_at(9 * SECOND), None);
    assert_eq!(project.sounds[2].source_at(9 * SECOND), Some(3 * SECOND));
    assert_eq!(first.fade_in, 2 * SECOND);
    assert_eq!(first.fade_out, SECOND);
    assert!(first.cross_out);

    for (field, value) in [
        ("/project/tracks/0/clips/0/sound_fades/0", SECOND),
        ("/project/sounds/0/sound_fades/0", -1),
        ("/project/sounds/1/sound_fades/1", 4 * SECOND + 1),
        ("/project/sounds/1/at", 0),
        ("/project/sounds/2/at", 7 * SECOND / 2),
    ] {
        let mut json = serde_json::to_value(&file).unwrap();
        *json.pointer_mut(field).unwrap() = value.into();
        let bytes = serde_json::to_vec(&json).unwrap();
        let result = Document::decode(&bytes).and_then(|d| d.validate(&media));

        assert!(result.is_err(), "accepted invalid {field}");
    }
}

#[test]
fn linked_fades_round_trip_and_old_lanes_open_at_full_level() {
    let info = media();
    let mut file = example();
    file.project.tracks[0].clips[0].edit.lanes[0].fades = (SECOND, 2 * SECOND);
    let bytes = file.encode(&[&info, &info]).unwrap();
    let restored = Document::decode(&bytes).unwrap();

    assert_eq!(restored.project, file.project);

    let mut old = serde_json::to_value(&file).unwrap();
    old.pointer_mut("/project/tracks/0/clips/0/edit/lanes/0")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("fades");
    let restored = Document::decode(&serde_json::to_vec(&old).unwrap()).unwrap();

    assert_eq!(restored.project.tracks[0].clips[0].edit.lanes[0].fades, (0, 0));

    file.project.tracks[0].clips[0].edit.lanes[0].fades = (-1, 0);
    let invalid = file.validate(&[&info, &info]);

    assert!(invalid.is_err());
}
