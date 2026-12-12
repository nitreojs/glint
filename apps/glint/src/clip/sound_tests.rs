use super::*;

fn added(h: &mut Harness, name: &str, at: i64) {
    let mut sound = info(1, None, None);
    sound.size = (0, 0);
    sound.fps = 0.0;
    sound.duration = 30 * SECOND;
    sound.tracks[0] = Track {
        stream: 0,
        name: name.into(),
    };
    let opened = Opened {
        path: PathBuf::from(format!("C:/nowhere/{name}.wav")),
        info: Ok(sound),
        index: None,
    };
    let thread = std::thread::spawn(move || opened);
    while !thread.is_finished() {
        std::thread::yield_now();
    }
    h.app.adding = Some(tracks::Adding {
        thread,
        sound_at: Some(at),
    });
    h.settle();
}

#[test]
fn sound_files_drop_into_an_open_video_without_replacing_it() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let video = h.app.path.clone();

    assert!(h.has("+ add sound"));
    for file in ["missing.WAV", "missing.mP3"] {
        h.hovered = vec![PathBuf::from(format!("C:/nowhere/{file}"))];
        h.settle();
        assert!(h.has("drop to add sound at the playhead"));

        h.dropped = std::mem::take(&mut h.hovered);
        h.settle();
        assert!(h.app.adding.is_some() || h.starts("can't add ").is_some());
        assert!(h.app.opening.is_none());
        assert_eq!(h.app.path, video);
        assert!(!h.app.multi());
    }
}

#[test]
fn imported_sound_gets_its_own_controls_and_undo_without_changing_the_video() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let at = 16 * SECOND;
    h.app.pos = at;
    let video = h.app.path.clone();
    let edit = h.app.edit.clone();
    added(&mut h, "bell", at);

    let state = h.app.project.as_ref().unwrap();
    let project = state.project_for_tests();
    assert_eq!(project.tracks.len(), 1);
    assert_eq!(project.sounds.len(), 1);
    assert_eq!(project.sounds[0].at, at);
    assert_eq!(project.sounds[0].end(), 46 * SECOND);
    assert_eq!(h.app.transport_times(), (at, 46 * SECOND));
    assert_eq!(h.app.path, video);
    assert_eq!(h.app.edit, edit);
    assert_eq!(h.app.pos, at);
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);
    assert!(h.app.composed());
    assert!(!h.has("video 2"));
    assert_eq!(state.stills_for_tests()[1], (false, 0));

    let block = h.widget(("clip-sound-block", project.sounds[0].key, 0_usize));
    h.click(block.center());
    assert_eq!(h.app.path, video);
    assert!((h.app.pos - 31 * SECOND).abs() < SECOND);
    h.click(h.widget(("clip-sound-mute", 1)).center());
    let sound_muted = |h: &Harness| {
        h.app.project.as_ref().unwrap().project_for_tests().sounds[0]
            .edit
            .lanes[0]
            .muted
    };

    assert!(sound_muted(&h));
    assert!(!h.app.edit.lanes[0].muted);
    h.undo();
    assert!(!sound_muted(&h));

    h.right_click(h.at("bell"));
    h.click(h.at("delete track"));
    assert!(!h.app.multi());
    h.undo();
    assert!(h.has("bell"));
    h.undo();
    assert!(!h.app.multi());
    assert_eq!(h.app.sound_names(), ["desktop"]);
    h.redo();
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);
    added(&mut h, "bell", 3 * SECOND);
    assert_eq!(h.app.sound_names(), ["desktop", "bell", "bell 2"]);
    assert_eq!(h.app.path, video);
}

#[test]
fn imported_sound_enables_the_volume_control_on_a_silent_video() {
    let mut h = Harness::new(0);
    h.app.strip_single = true;
    h.settle();
    let slider = egui::Id::unique("clip-volume");
    assert!(h.ctx.read_response(slider).is_none());
    added(&mut h, "bell", 0);

    assert!(h.ctx.read_response(slider).is_some());
    assert_eq!(h.app.sound_names(), ["bell"]);
    assert_eq!(h.app.transport_times().1, 42 * SECOND);

    h.app.saved.export.format = Format::Gif;
    assert!(!h.app.composed());
    assert!(matches!(h.app.job(), Some(Job::Gif(_))));
}

#[test]
fn undoing_and_redoing_an_import_retires_the_previous_player() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 0);
    h.app.engine = Some(Box::new(projectplay::Engine::start(4 * SECOND, (2, 2), 0.0)));

    h.undo();
    assert!(!h.app.multi());
    assert!(h.app.engine.is_none());
    assert!(h.app.play == Play::Paused);
    assert!(h.app.pos >= 4 * SECOND);

    h.app.toggle_play();
    assert!(h.app.playback.is_some());
    h.redo();
    assert!(h.app.multi());
    assert!(h.app.playback.is_none());
    assert!(h.app.play == Play::Paused);

    h.app.toggle_play();
    assert!(h.app.engine_start);
    assert!(h.app.playback.is_none());
}

#[test]
fn imported_rows_keep_their_order_across_rename_delete_and_undo() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 0);

    h.right_click(h.at("bell"));
    h.click(h.at("move up"));
    assert_eq!(h.app.sound_names(), ["bell", "desktop"]);
    assert!(h.at("bell").y < h.at("desktop").y);

    h.right_click(h.at("bell"));
    h.click(h.at("rename"));
    h.chord(Key::A, Modifiers::COMMAND, true);
    h.frame(vec![Event::Text("echo".into())]);
    h.key(Key::Enter, true);
    h.settle();
    assert_eq!(h.app.sound_names(), ["echo", "desktop"]);

    h.right_click(h.at("echo"));
    h.click(h.at("delete track"));
    assert_eq!(h.app.sound_names(), ["desktop"]);
    assert!(!h.app.multi());
    h.undo();
    assert_eq!(h.app.sound_names(), ["echo", "desktop"]);
    h.undo();
    assert_eq!(h.app.sound_names(), ["bell", "desktop"]);
    h.undo();
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);
}

#[test]
fn sounds_can_start_at_and_beyond_the_project_end() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "late", 42 * SECOND);
    assert_eq!(h.app.transport_times().1, 72 * SECOND);
    added(&mut h, "later", 73 * SECOND);
    assert_eq!(h.app.sound_names(), ["desktop", "late", "later"]);

    let project = h.app.project.as_ref().unwrap().project_for_tests();
    assert_eq!(project.duration(), 103 * SECOND);
    assert_eq!(project.sounds[1].at, 73 * SECOND);
    assert_eq!(project.shots().len(), 2);
    assert!(h.has("1:43 · mp4") && h.starts("1 video · ").is_some());
    assert!(h.has("full re-encode") && h.has("re-encode · 3 tracks"));

    h.undo();
    assert_eq!(h.app.transport_times().1, 72 * SECOND);
    h.undo();
    assert_eq!(h.app.transport_times().1, 42 * SECOND);
    h.redo();
    assert_eq!(h.app.transport_times().1, 72 * SECOND);
}

fn sounds(h: &Harness) -> &[glint_core::clip::project::Clip] {
    &h.app.project.as_ref().unwrap().project_for_tests().sounds
}

fn block(h: &Harness, i: usize) -> Rect {
    h.widget(("clip-sound-block", sounds(h)[i].key, 0_usize))
}

#[test]
fn dragging_a_sound_past_the_picture_refits_the_timeline_and_can_be_undone() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let video = h.project_clip(0);
    added(&mut h, "bell", 5 * SECOND);
    let before = sounds(&h)[0].clone();
    let rect = block(&h, 0);
    let grab = rect.center() + vec2(0.0, 5.0);
    h.shift_drag(grab, grab + vec2(rect.width() * 0.8, 0.0));
    let moved = sounds(&h)[0].clone();

    assert!((moved.at - 29 * SECOND).abs() < SECOND / 5);
    assert_eq!(moved.edit, before.edit);
    assert_eq!(h.app.transport_times().1, moved.end());
    assert!(block(&h, 0).right() > h.widget(("clip-block", video.key)).right());
    assert_eq!(h.project_clip(0), video);

    let rect = block(&h, 0);
    let edge = rect.right_center() - vec2(2.0, 0.0);
    h.drag(edge, edge - vec2(rect.width() * 0.6, 0.0));
    assert_eq!(h.app.transport_times().1, video.end());
    let rect = block(&h, 0);
    let edge = rect.right_center() - vec2(2.0, 0.0);
    h.drag(edge, edge + vec2(rect.width() * 0.5, 0.0));
    let extended = sounds(&h)[0].clone();

    assert!(extended.end() > video.end());
    assert!(extended.end() < moved.end());
    assert_eq!(h.app.transport_times().1, extended.end());
    h.undo();
    assert_eq!(h.app.transport_times().1, video.end());
    h.undo();
    assert_eq!(sounds(&h), [moved]);
    h.undo();
    assert_eq!(sounds(&h), [before]);
    assert_eq!(h.project_clip(0), video);
}

#[test]
fn the_playhead_can_seek_and_split_a_sound_after_the_video() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let video = h.project_clip(0);
    added(&mut h, "bell", video.end());
    h.click(block(&h, 0).center());
    let (at, len) = h.app.transport_times();

    assert!((at - 57 * SECOND).abs() < SECOND / 5);
    assert_eq!(len, 72 * SECOND);
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();
    assert_eq!(sounds(&h).len(), 2);
    assert_eq!(sounds(&h)[1].at, at);
    assert_eq!(sounds(&h)[1].end(), len);

    h.undo();
    h.undo();
    assert_eq!(h.app.transport_times().1, video.end());
    assert!(h.app.transport_times().0 <= video.end());
    assert_eq!(h.project_clip(0), video);
}

#[test]
fn double_clicking_a_volume_line_resets_only_the_stretch_between_a_cut_and_a_gain_edge() {
    let mut h = Harness::new(2);
    h.app.strip_single = true;
    h.settle();
    let range = math::Range {
        start: 8 * SECOND,
        end: 32 * SECOND,
    };

    h.app.change(|edit| {
        edit.set_volume(1, 73);
        edit.split_audio(1, 20 * SECOND, 42 * SECOND);
        edit.set_range_mix(1, range, 35, true)
    });
    h.settle();
    let before = h.app.edit.clone();
    let key = h.project_clip(0).key;
    let id = ("clip-sound-line", key, 1_usize, 20 * SECOND, 0_i64);
    h.double_click(h.widget(id).center());
    let after = h.app.edit.clone();
    let lane = &after.lanes[1];

    assert_eq!(lane.piece_mix(15 * SECOND), (35, true));
    assert_eq!(lane.piece_mix(21 * SECOND), (100, false));
    assert_eq!(lane.volume, 73);
    assert_eq!(lane.cuts, before.lanes[1].cuts);
    assert_eq!(after.lanes[0], before.lanes[0]);
    assert_eq!(h.project_clip(0).edit, after);

    h.double_click(h.widget(id).center());
    h.undo();
    assert_eq!(h.app.edit, before);
    h.redo();
    assert_eq!(h.app.edit, after);
}

#[test]
fn resetting_another_clips_line_leaves_the_open_clip_and_playhead_in_place() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let key = h.project_clip(0).key;
    let id = ("clip-sound-line", key, 1_usize, 0_i64, 0_i64);
    let x = h.widget(id).center().x;
    h.drag_sound_line("spotifast.exe", x);
    let before = h.app.project.as_ref().unwrap().project_for_tests().clone();
    let path = h.app.path.clone();
    let position = h.app.pos;
    let at = h.widget(id).center() + vec2(0.0, 2.0);
    h.click(at);
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);

    h.double_click(at);
    let first = h.project_clip(0);

    assert!(first.edit.lanes[1].gains.is_empty());
    assert_eq!(h.app.path, path);
    assert_eq!(h.app.pos, position);
    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);
    h.redo();
    assert_eq!(h.project_clip(0), first);
}

#[test]
fn an_imported_sound_line_accepts_a_short_drag_and_double_click_reset() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 5 * SECOND);
    let original = sounds(&h)[0].clone();
    let row = block(&h, 0);
    let point = |volume| pos2(row.center().x, timeline::volume_y(row, volume));
    h.drag(point(100), point(180));
    let louder = sounds(&h)[0].clone();

    assert!(louder.edit.lanes[0].piece_mix(SECOND).0 > 100);
    h.double_click(point(180));
    assert_eq!(sounds(&h)[0], original);
    h.undo();
    assert_eq!(sounds(&h)[0], louder);
    h.undo();
    assert_eq!(sounds(&h)[0], original);
}

#[test]
fn double_clicking_a_line_on_the_single_clip_timeline_restores_full_volume() {
    let mut h = Harness::new(1);
    h.app.change(|edit| edit.set_range_mix(0, edit.range, 65, false));
    h.settle();
    let before = h.app.edit.clone();
    h.double_click(h.widget(("clip-volume-line", 0_usize, 0_i64)).center());

    assert!(h.app.edit.lanes[0].gains.is_empty());
    h.undo();
    assert_eq!(h.app.edit, before);
}

#[test]
fn imported_sound_drag_and_trim_use_the_sound_clock_and_leave_video_intact() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let video = h.project_clip(0);
    added(&mut h, "bell", 5 * SECOND);
    let start = sounds(&h)[0].clone();
    let rect = block(&h, 0);
    let at = rect.center() + vec2(0.0, 5.0);
    let shift = vec2(rect.width() / 6.0, 0.0);
    h.drag(at, at + shift);
    assert!((h.app.pos - 25 * SECOND).abs() < SECOND);
    assert_eq!(sounds(&h), std::slice::from_ref(&start));

    h.shift_drag(at, at + shift);
    let moved = sounds(&h)[0].clone();
    assert!((moved.at - 10 * SECOND).abs() < SECOND / 5);
    assert_eq!(moved.edit, start.edit);
    assert_eq!(h.project_clip(0), video);
    let l = block(&h, 0).left_center() + vec2(2.0, 0.0);
    h.drag(l, l + shift);
    let trim = sounds(&h)[0].clone();
    assert!((trim.edit.range.start - 5 * SECOND).abs() < SECOND / 2);
    assert_eq!(trim.end(), moved.end());

    let r = block(&h, 0).right_center() - vec2(2.0, 0.0);
    h.drag(r, r - shift);
    assert_eq!(sounds(&h)[0].at, trim.at);
    assert!((sounds(&h)[0].edit.range.end - 25 * SECOND).abs() < SECOND / 2);
    assert_eq!(h.project_clip(0), video);
    h.undo();
    assert_eq!(sounds(&h), [trim]);
    h.undo();
    assert_eq!(sounds(&h), [moved]);
    h.undo();
    assert_eq!(sounds(&h), [start]);
}

#[test]
fn imported_sound_split_duplicate_delete_and_escape_target_the_selected_clip() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let video = h.project_clip(0);
    added(&mut h, "bell", 5 * SECOND);
    let bell = block(&h, 0);
    h.click(bell.center());
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();
    let split = sounds(&h).to_vec();
    assert_eq!(split.len(), 2);
    assert_eq!(split[0].end(), split[1].at);
    assert_eq!(split[0].edit.range.end, split[1].edit.range.start);

    h.chord(Key::D, Modifiers::COMMAND, true);
    h.chord(Key::D, Modifiers::COMMAND, false);
    h.settle();
    assert_eq!(sounds(&h).len(), 3);
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);
    assert_eq!(sounds(&h)[2].at, split[1].end());
    assert_eq!(h.app.transport_times().1, sounds(&h)[2].end());
    assert!(h.app.transport_times().1 > video.end());
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();
    assert_eq!(sounds(&h), split);
    h.undo();
    assert_eq!(sounds(&h).len(), 3);
    h.redo();
    assert_eq!(sounds(&h), split);

    h.click(block(&h, 0).center());
    h.key(Key::Escape, true);
    h.key(Key::Escape, false);
    assert!(!h.app.closing);
    assert_eq!(h.project_clip(0), video);
    h.click(h.widget(("clip-block", video.key)).center());
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();
    assert_eq!(sounds(&h), split);
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests().clips().count(), 2);
}

#[test]
fn imported_sound_moves_to_a_different_sound_row_without_covering_a_clip() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 0);
    added(&mut h, "music", 10 * SECOND);
    let before = sounds(&h).to_vec();
    let from = block(&h, 1).center() + vec2(0.0, 5.0);
    let to = block(&h, 0).center();
    h.shift_drag(from, to);
    assert_eq!(sounds(&h), before);
    h.shift_drag(from, pos2(from.x, to.y));
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);
    assert_eq!(sounds(&h)[1].edit.lanes[0].name.as_deref(), Some("bell"));
    assert_eq!(sounds(&h)[1].at, 10 * SECOND);
    h.undo();
    assert_eq!(sounds(&h), before);
}

fn move_sound_to(h: &mut Harness, index: usize, row: &str) {
    let from = block(h, index).right_center() - vec2(30.0, -5.0);
    h.shift_drag(from, pos2(from.x, h.at(row).y));
}

#[test]
fn selecting_a_dashed_stretch_deletes_only_its_empty_track_across_clips() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at(tracks::ADD_EMPTY));
    h.click(h.at(tracks::ADD_EMPTY));
    let before = h.app.project.as_ref().unwrap().project_for_tests().clone();

    assert_eq!(h.app.sound_names(), ["desktop", "empty", "empty 2"]);
    assert_eq!(h.named_lanes("empty 2").len(), 2);

    let first = h.project_clip(0).key;
    h.click(h.widget(("clip-sound-block", first, 0_usize)).center());
    h.click(h.widget(("clip-sound-block", first, 2_usize)).center());
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();
    let after = h.app.project.as_ref().unwrap().project_for_tests().clone();

    assert_eq!(h.app.sound_names(), ["desktop", "empty"]);
    assert_eq!(h.named_lanes("empty").len(), 2);
    assert_eq!(after.clips().count(), 2);
    for (id, clip) in after.clips() {
        let mut expected = before.clip(id).unwrap().clone();
        expected.edit.delete_lane(2);
        assert_eq!(clip, &expected);
    }

    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);
    h.redo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &after);

    h.click(h.widget(("clip-sound-block", h.project_clip(1).key, 1_usize)).center());
    h.key(Key::Backspace, true);
    h.key(Key::Backspace, false);
    h.settle();
    assert_eq!(h.app.sound_names(), ["desktop"]);
    assert!(h.app.multi());
}

#[test]
fn leaving_an_empty_selection_never_redirects_delete_to_the_video() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at(tracks::ADD_EMPTY));
    let first = h.project_clip(0).key;
    let empty = |h: &Harness| h.widget(("clip-sound-block", first, 1_usize)).center();

    h.click(empty(&h));
    h.key(Key::Escape, true);
    h.key(Key::Escape, false);
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    assert_eq!(h.named_lanes("empty").len(), 2);

    h.click(empty(&h));
    h.drag(h.at("empty"), h.at("desktop"));
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    assert_eq!(h.app.sound_names(), ["empty", "desktop"]);
    assert!(h.app.multi());

    h.click(h.widget(("clip-sound-block", first, 0_usize)).center());
    h.undo();
    h.undo();
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    assert_eq!(h.app.sound_names(), ["desktop"]);
    assert!(h.app.multi());

    h.click(h.widget(("clip-block", first)).center());
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    assert!(!h.app.multi());
}

#[test]
fn an_empty_stretch_sharing_a_name_with_audio_deletes_only_the_silence() {
    let mut h = Harness::new(0);
    h.app.strip_single = true;
    h.settle();
    h.click(h.at(tracks::ADD_EMPTY));
    h.add_video("second.mp4", 10, 1);
    h.right_click(h.at("empty"));
    h.click(h.at("rename"));
    h.chord(Key::A, Modifiers::COMMAND, true);
    h.frame(vec![Event::Text("desktop".into())]);
    h.key(Key::Enter, true);
    h.settle();
    let second = h.project_clip(1);

    h.click(h.widget(("clip-sound-block", h.project_clip(0).key, 0_usize)).center());
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();

    assert!(h.project_clip(0).edit.lanes.is_empty());
    assert_eq!(h.project_clip(1), second);
    assert_eq!(h.app.sound_names(), ["desktop"]);
}

#[test]
fn a_numbered_empty_track_takes_the_dropped_sounds_name() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 0);
    h.click(h.at(tracks::ADD_EMPTY));
    h.click(h.at(tracks::ADD_EMPTY));
    move_sound_to(&mut h, 0, "empty 2");

    assert_eq!(h.app.sound_names(), ["desktop", "empty", "bell"]);
    assert_eq!(h.lanes(), ["desktop", "empty"]);
}

#[test]
fn moving_a_merged_sound_to_an_empty_row_replaces_every_placeholder_in_one_step() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    added(&mut h, "bell", 0);
    added(&mut h, "music", 10 * SECOND);
    let music = sounds(&h)[1].clone();

    move_sound_to(&mut h, 1, "bell");
    h.click(h.at("+ add empty track"));
    h.drag(h.at("empty"), h.at("desktop"));
    let before = h.app.project.as_ref().unwrap().project_for_tests().clone();

    assert_eq!(h.app.sound_names(), ["empty", "desktop", "bell"]);
    assert_eq!(h.named_lanes("empty").len(), 2);

    move_sound_to(&mut h, 1, "empty");
    let filled = h.app.project.as_ref().unwrap().project_for_tests().clone();

    assert_eq!(h.app.sound_names(), ["music", "desktop", "bell"]);
    assert_eq!(filled.sounds[1], music);
    assert_eq!(filled.sounds[0], before.sounds[0]);
    assert!(
        filled
            .all_clips()
            .all(|c| c.edit.lanes.iter().all(|lane| lane.source.is_some()))
    );
    assert_eq!(h.lanes(), ["desktop"]);
    assert!(h.has("0:52 · mp4") && h.starts("2 videos · ").is_some());
    assert!(h.has("full re-encode") && h.has("re-encode · 3 tracks"));

    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);
    assert_eq!(h.named_lanes("empty").len(), 2);
    h.redo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &filled);
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();
    let remaining = h.app.project.as_ref().unwrap().project_for_tests();

    assert_eq!(remaining.sounds, [filled.sounds[0].clone()]);
    assert_eq!(remaining.tracks, filled.tracks);
}

#[test]
fn dropping_below_the_sound_rows_separates_only_one_clip_without_snapping_it_in_time() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let at = 12 * SECOND - SECOND / 10;
    added(&mut h, "bell", 0);
    added(&mut h, "bell", at);

    move_sound_to(&mut h, 1, "bell");
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);
    assert_eq!(sounds(&h)[1].at, at);

    added(&mut h, "bell", 0);
    let before = h.app.project.as_ref().unwrap().project_for_tests().clone();
    let from = block(&h, 1).right_center() - vec2(30.0, -5.0);
    h.shift_drag(from, pos2(from.x, h.at("+ add sound").y + 50.0));
    move_sound_to(&mut h, 1, "desktop");
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);

    move_sound_to(&mut h, 1, "+ add sound");
    let split = h.app.project.as_ref().unwrap().project_for_tests().clone();

    assert_eq!(h.app.sound_names(), ["desktop", "bell", "bell 2", "bell 3"]);
    assert_eq!(split.sounds[1].at, at);
    assert_eq!(
        split.sounds[1].edit.lanes[0].name.as_deref(),
        Some("bell 3")
    );
    assert_eq!(split.sounds[0], before.sounds[0]);
    assert_eq!(split.sounds[2], before.sounds[2]);
    assert_eq!(split.tracks, before.tracks);

    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);
    h.redo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &split);
}

#[test]
fn separating_a_shared_video_lane_keeps_its_video_link_and_horizontal_drag() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let before = h.app.project.as_ref().unwrap().project_for_tests().clone();
    let second = h.project_clip(1);
    let start =
        |h: &Harness| h.widget(("clip-sound-block", second.key, 0_usize)).center() + vec2(0.0, 5.0);

    let from = start(&h);
    h.shift_drag(from, pos2(from.x, h.at("+ add sound").y));
    let split = h.app.project.as_ref().unwrap().project_for_tests().clone();

    assert_eq!(h.app.sound_names(), ["desktop", "desktop 2"]);
    assert_eq!(h.lanes(), ["desktop 2"]);
    assert_eq!(h.project_clip(1).at, second.at);
    assert_eq!(h.project_clip(1).edit.lanes[0].source, Some(0));
    assert!(split.sounds.is_empty());

    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &split);

    let from = start(&h);
    h.shift_drag(from, from - vec2(40.0, 0.0));
    assert!(h.project_clip(1).at < second.at);
    assert_eq!(h.lanes(), ["desktop 2"]);
    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &split);
    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);
}

#[test]
fn merging_sound_rows_refuses_hidden_clips_and_triples_but_accepts_a_partial_overlap() {
    fn rename(h: &mut Harness, name: &str) {
        h.right_click(h.at(name));
        h.click(h.at("rename"));
        h.chord(Key::A, Modifiers::COMMAND, true);
        h.frame(vec![Event::Text("bell".into())]);
        h.key(Key::Enter, true);
        h.settle();
    }

    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 0);
    added(&mut h, "music", 0);
    let initial = sounds(&h).to_vec();

    rename(&mut h, "music");
    assert_eq!(sounds(&h), initial);
    h.undo();
    assert_eq!(sounds(&h).len(), 1);
    added(&mut h, "music", 6 * SECOND);
    rename(&mut h, "music");
    assert_eq!(h.app.sound_names(), ["desktop", "bell"]);

    added(&mut h, "voice", 10 * SECOND);
    let before = sounds(&h).to_vec();
    rename(&mut h, "voice");
    assert_eq!(sounds(&h), before);
    assert_eq!(h.app.sound_names(), ["desktop", "bell", "voice"]);
}

#[test]
fn losing_a_sound_selection_never_arms_delete_for_the_video() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    h.add_video("second.mp4", 10, 1);
    added(&mut h, "bell", 5 * SECOND);
    let original = h.app.project.as_ref().unwrap().project_for_tests().clone();

    for (key, modifiers) in [
        (Key::S, Modifiers::NONE),
        (Key::D, Modifiers::COMMAND),
        (Key::Escape, Modifiers::NONE),
    ] {
        h.click(block(&h, 0).center());
        h.chord(key, modifiers, true);
        h.chord(key, modifiers, false);
        if key != Key::Escape {
            assert_eq!(sounds(&h).len(), 2);
            h.undo();
        }
        h.key(Key::Delete, true);
        h.key(Key::Delete, false);
        h.settle();
        assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &original);
    }

    h.click(h.widget(("clip-block", original.tracks[0].clips[0].key)).center());
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests().clips().count(), 1);
}

#[test]
fn dragging_the_top_sound_handles_sets_each_fade_as_one_undo_step() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 10 * SECOND);
    let sound = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().sounds[0].clone();
    let before = sound(&h);
    let position = h.app.pos;
    let handle = |h: &Harness, incoming| {
        h.widget(("clip-sound-fade-knob", before.key, incoming))
            .center()
    };
    let block = h.widget(("clip-sound-block", before.key, 0_usize));
    let left = handle(&h, true);
    h.drag(left, pos2(block.left() + block.width() / 3.0, left.y));
    let first = sound(&h);

    assert!((first.sound_fades.0 - 10 * SECOND).abs() < SECOND / 5);
    assert_eq!(first.sound_fades.1, 0);
    assert_eq!(first.at, before.at);
    assert_eq!(first.edit, before.edit);
    assert_eq!(h.app.pos, position);

    let right = handle(&h, false);
    h.drag(right, pos2(block.right() - block.width() / 4.0, right.y));
    let both = sound(&h);
    assert!((both.sound_fades.1 - 15 * SECOND / 2).abs() < SECOND / 5);
    assert_eq!(both.sound_fades.0, first.sound_fades.0);
    h.undo();
    assert_eq!(sound(&h), first);
    h.undo();
    assert_eq!(sound(&h), before);
    h.redo();
    assert_eq!(sound(&h), first);
    h.double_click(handle(&h, true));
    assert_eq!(sound(&h), before);
}

#[test]
fn fading_a_sound_keeps_split_and_delete_off_both_videos() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    h.add_video("second.mp4", 10, 1);
    added(&mut h, "bell", 12 * SECOND);
    let videos = h.app.project.as_ref().unwrap().project_for_tests().tracks.clone();
    let key = sounds(&h)[0].key;
    let handle = |h: &Harness| h.widget(("clip-sound-fade-knob", key, true)).center();
    let rect = block(&h, 0);
    h.click(rect.center());
    let left = handle(&h);
    h.drag(left, left + vec2(rect.width() / 4.0, 0.0));
    let fade = sounds(&h)[0].sound_fades.0;
    assert!(fade > 0);

    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();
    assert_eq!(sounds(&h).len(), 2);
    assert_eq!(sounds(&h)[0].sound_fades, (fade, 0));
    assert_eq!(sounds(&h)[1].sound_fades, (0, 0));
    h.double_click(handle(&h));
    assert_eq!(sounds(&h)[0].sound_fades, (0, 0));

    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    h.settle();
    assert_eq!(sounds(&h).len(), 1);
    assert_ne!(sounds(&h)[0].key, key);
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests().tracks, videos);
}

#[test]
fn fading_a_video_lane_at_zero_clears_the_trim_handles_and_the_track_header() {
    let mut h = Harness::new(2);
    h.app.strip_single = true;
    h.settle();
    let before = h.app.edit.clone();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let handle = |h: &Harness, incoming| {
        h.widget(("clip-lane-fade-knob", key, 1_usize, incoming)).center()
    };
    let block = h.widget(("clip-sound-block", key, 1_usize));
    let left = handle(&h, true);

    h.drag(left, pos2(block.left() + block.width() / 4.0, left.y));
    let mut expected = before.clone();
    let duration = h.app.edit.lanes[1].fades.0;
    expected.lanes[1].fades.0 = duration;

    assert!((duration - 21 * SECOND / 2).abs() < SECOND / 5);
    assert_eq!(h.app.edit, expected);

    let right = handle(&h, false);
    h.drag(right, pos2(block.right() - block.width() / 2.0, right.y));
    let end = h.app.edit.lanes[1].fades.1;

    assert!((end - 21 * SECOND).abs() < SECOND / 5);
    h.undo();
    assert_eq!(h.app.edit, expected);
    h.undo();
    assert_eq!(h.app.edit, before);
    h.redo();
    assert_eq!(h.app.edit, expected);
    h.double_click(handle(&h, true));
    assert_eq!(h.app.edit, before);
}

#[test]
fn fading_another_videos_lane_preserves_the_open_clip_and_its_playhead() {
    let mut h = Harness::new(2);
    h.app.strip_single = true;
    h.settle();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    h.add_video("second.mp4", 10, 2);
    let current = h.app.project.as_ref().unwrap().current_for_tests();
    h.click(h.widget(("clip-sound-block", current, 0_usize)).center() + vec2(0.0, 5.0));
    assert!(matches!(h.app.selected, Some(Selected::Audio { .. })));

    let before = h.app.edit.clone();
    let pos = h.app.pos;
    let original = h.app.project.as_ref().unwrap().project_for_tests().clone();
    let start = h.widget(("clip-lane-fade-knob", key, 0_usize, false)).center();
    let block = h.widget(("clip-sound-block", key, 0_usize));
    h.drag(start, pos2(block.right() - block.width() / 3.0, start.y));

    let state = h.app.project.as_ref().unwrap();
    let project = state.project_for_tests();
    let fade = project.tracks[0].clips[0].edit.lanes[0].fades.1;
    let mut expected = original.clone();
    expected.tracks[0].clips[0].edit.lanes[0].fades.1 = fade;

    assert_ne!(key, current);
    assert_eq!(state.current_for_tests(), current);
    assert_eq!(h.app.pos, pos);
    assert_eq!(h.app.edit, before);
    assert!((fade - 14 * SECOND).abs() < SECOND / 5);
    assert_eq!(project, &expected);
    assert!(h.app.selected.is_none());

    for shortcut in [Key::Delete, Key::S, Key::Backspace] {
        h.key(shortcut, true);
        h.key(shortcut, false);
        h.settle();

        assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &expected);
        assert_eq!(h.app.edit, before);
    }

    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &original);
}

#[test]
fn an_imported_sound_can_fade_from_under_the_row_label() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "bell", 0);
    let original = sounds(&h)[0].clone();
    let start = h.widget(("clip-sound-fade-knob", original.key, true)).center();
    let rect = block(&h, 0);
    h.drag(start, pos2(rect.left() + rect.width() / 5.0, start.y));

    let sound = &sounds(&h)[0];

    assert!((sound.sound_fades.0 - 6 * SECOND).abs() < SECOND / 5);
    assert_eq!(sound.edit, original.edit);
    assert_eq!(sound.at, 0);
}

#[test]
fn imported_sound_moves_and_trims_to_video_markers() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.app.edit.markers = vec![8 * SECOND, 16 * SECOND, 28 * SECOND, 34 * SECOND];
    h.settle();
    added(&mut h, "bell", 5 * SECOND);
    let key = h.project_clip(0).key;
    let dot = |h: &Harness, t| h.widget(("clip-strip-marker", key, t)).center().x;
    let rect = block(&h, 0);
    let from = rect.center() + vec2(0.0, 5.0);

    for (edge, marker) in [(rect.left(), 8 * SECOND), (rect.right(), 34 * SECOND)] {
        let to = from + vec2(dot(&h, marker) + 6.0 - edge, 0.0);
        h.shift_drag(from, to);
        let moved = &sounds(&h)[0];

        assert_eq!(moved.at, if edge == rect.left() { 8 * SECOND } else { 4 * SECOND });
        h.undo();
    }

    let to = pos2(dot(&h, 16 * SECOND) + 6.0, rect.center().y);
    h.drag(rect.left_center() + vec2(2.0, 0.0), to);
    let trimmed = &sounds(&h)[0];

    assert_eq!(trimmed.at, 16 * SECOND);
    let to = pos2(dot(&h, 28 * SECOND) - 6.0, rect.center().y);
    h.drag(rect.right_center() - vec2(2.0, 0.0), to);
    let trimmed = &sounds(&h)[0];

    assert_eq!(trimmed.end(), 28 * SECOND);
}

#[test]
fn scrubbing_music_past_a_trimmed_video_shows_the_project_gap() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.app.edit.range.end = 20 * SECOND;
    h.settle();
    added(&mut h, "music", 5 * SECOND);
    let music = block(&h, 0);
    let at = |s: f32| pos2(music.left() + music.width() * (s - 5.0) / 30.0, music.center().y + 5.0);
    let check = |h: &Harness, seconds: i64| {
        let (t, end) = h.app.transport_times();

        assert_eq!(end, 35 * SECOND);
        assert!((t - seconds * SECOND).abs() < SECOND / 5);
        assert!(h.app.project_canvas().is_some());
        assert!(h.app.overlay_source().is_none());
    };

    h.click(at(15.0));
    let before = h.app.edit.clone();
    h.click(at(30.0));
    check(&h, 30);
    for key in [Key::M, Key::I, Key::O] {
        h.key(key, true);
        h.key(key, false);
        assert_eq!(h.app.edit, before);
    }

    h.drag(at(15.0), at(27.0));
    check(&h, 27);

    let video = h.widget(("clip-block", h.project_clip(0).key));
    h.click(pos2(at(30.0).x, video.center().y));
    assert!(h.app.project_canvas().is_none());
    assert!((h.app.pos - 30 * SECOND).abs() < SECOND / 5);
}

#[test]
fn returning_linked_sound_to_its_row_keeps_marker_and_project_undo_in_order() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at("video 1"));
    let second = h.project_clip(1);
    h.app.pos = 5 * SECOND;
    h.key(Key::M, true);
    h.key(Key::M, false);
    h.settle();
    assert_eq!(h.app.edit.markers, [5 * SECOND]);

    let cancel = |h: &mut Harness| {
        let start = h.widget(("clip-sound-block", second.key, 0_usize)).center() + vec2(0.0, 5.0);
        let other = pos2(start.x, h.at("spotifast.exe").y);
        let button = |pressed| Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::SHIFT,
        };

        h.frame(vec![
            Event::ModifiersChanged(Modifiers::SHIFT),
            Event::PointerMoved(start),
            button(true),
        ]);
        h.frame(vec![Event::PointerMoved(other)]);
        h.frame(vec![Event::PointerMoved(start)]);
        h.frame(vec![button(false)]);
        h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        h.settle();

        assert_eq!(h.project_clip(1).at, second.at);
        assert!(h.starts("it'd cover another clip").is_none());
    };

    cancel(&mut h);
    h.undo();
    assert!(h.app.edit.markers.is_empty());
    assert!(h.app.project.as_ref().unwrap().project_for_tests().tracks[0].hidden);

    h.undo();
    assert!(!h.app.project.as_ref().unwrap().project_for_tests().tracks[0].hidden);
    cancel(&mut h);
    h.redo();
    assert!(h.app.project.as_ref().unwrap().project_for_tests().tracks[0].hidden);
    h.redo();
    assert_eq!(h.app.edit.markers, [5 * SECOND]);
}

#[test]
fn the_ruler_over_an_audio_tail_keeps_s_from_cutting_a_previously_selected_video_lane() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "music", 42 * SECOND);
    let linked = h.widget(("clip-sound-block", h.project_clip(0).key, 0_usize));
    h.click(linked.center() + vec2(0.0, 5.0));
    let before = h.app.edit.clone();
    let tail = block(&h, 0).center();
    h.click(pos2(tail.x, h.widget("clip-strip-ruler").center().y));

    assert!(matches!(h.app.selected, Some(Selected::Audio { .. })));
    assert!(h.app.transport_times().0 > 42 * SECOND);
    assert!(h.app.overlay_source().is_none());

    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();

    assert_eq!(h.app.edit, before);
    assert_eq!(sounds(&h).len(), 1);
    h.click(tail);
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();

    assert_eq!(h.app.edit, before);
    assert_eq!(sounds(&h).len(), 2);
}

fn reset_and_step(h: &mut Harness, at: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };

    h.frame(vec![Event::PointerMoved(at), button(true)]);
    h.frame(vec![button(false)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.frame(Vec::new());
    h.frame(Vec::new());
}

fn painted_line_and_wave(h: &mut Harness, start: Pos2) -> (Pos2, f32) {
    let output = h.render(Vec::new());
    let mut line = None;
    let mut height = None;
    for shape in output.shapes {
        match shape.shape {
            egui::epaint::Shape::Path(path) if path.points.len() == 6 => {
                let a = path.points[2];
                let b = path.points[3];
                if a.x < start.x && b.x > start.x && (a.y - start.y).abs() < 30.0 {
                    line = Some(pos2(start.x, a.y));
                }
            }
            egui::epaint::Shape::Mesh(mesh)
                if shape.clip_rect.contains(start) && mesh.vertices.len() > 100 =>
            {
                height = Some(mesh.calc_bounds().height());
            }
            _ => {}
        }
    }

    (line.unwrap(), height.unwrap())
}

#[test]
fn a_resetting_line_shows_its_level_and_can_be_grabbed_on_either_timeline() {
    for strip in [false, true] {
        let mut h = Harness::new(1);
        h.app.strip_single = strip;
        h.app.peaks = vec![vec![200; (42 * SECOND / wave::BUCKET) as usize]];
        h.app
            .change(|edit| edit.set_range_mix(0, edit.range, 25, false));
        h.settle();
        let before = h.app.edit.clone();
        let id = if strip {
            Id::unique((
                "clip-sound-line",
                h.project_clip(0).key,
                0_usize,
                0_i64,
                0_i64,
            ))
        } else {
            Id::unique(("clip-volume-line", 0_usize, 0_i64))
        };

        let start = h.ctx.read_response(id).unwrap().rect.center();
        let (_, initial) = painted_line_and_wave(&mut h, start);
        reset_and_step(&mut h, start);

        assert!(h.app.edit.lanes[0].gains.is_empty());
        if widgets::motion() {
            let (moving, height) = painted_line_and_wave(&mut h, start);

            assert!(moving.y < start.y);
            assert!(initial < height && height < 2.0 * initial);
            assert!(h.texts.iter().any(|(s, _)| {
                s.strip_suffix('%')
                    .and_then(|v| v.parse::<u16>().ok())
                    .is_some_and(|v| (26..100).contains(&v))
            }));

            h.drag(moving, start);
            assert!(!h.app.edit.lanes[0].gains.is_empty());
            h.undo();
            assert!(h.app.edit.lanes[0].gains.is_empty());
        }

        h.settle();
        if strip {
            assert!(h.ctx.read_response(id).unwrap().rect.center().y < start.y);
        } else {
            assert!(h.ctx.read_response(id).is_none());
        }

        h.undo();
        assert_eq!(h.app.edit, before);
    }
}

#[test]
fn a_fade_reset_moves_the_dot_and_curve_together_after_clearing_the_fade() {
    for imported in [false, true] {
        let mut h = Harness::new(1);
        h.app.strip_single = true;
        h.settle();
        let id = if imported {
            added(&mut h, "bell", 5 * SECOND);
            Id::unique(("clip-sound-fade-knob", sounds(&h)[0].key, false))
        } else {
            Id::unique(("clip-lane-fade-knob", h.project_clip(0).key, 0_usize, false))
        };

        let fade = |h: &Harness| {
            if imported {
                sounds(h)[0].sound_fades.1
            } else {
                h.app.edit.lanes[0].fades.1
            }
        };

        let dot = |h: &Harness| h.ctx.read_response(id).unwrap().rect.center();
        let end = dot(&h);
        h.drag(end, end - vec2(140.0, 0.0));
        let start = dot(&h);
        let before = fade(&h);
        reset_and_step(&mut h, start);
        assert!(before > 0);
        assert_eq!(fade(&h), 0);
        if widgets::motion() {
            let moving = h
                .circles
                .iter()
                .map(|(center, ..)| center)
                .find(|p| p.y == start.y && start.x < p.x && p.x < end.x)
                .unwrap();

            assert!(
                h.lines
                    .iter()
                    .any(|[a, b]| (a.x - moving.x).abs() < 0.5 && b.x > end.x && b.y > a.y)
            );
        } else {
            assert_eq!(dot(&h), end);
        }

        h.settle();
        assert_eq!(dot(&h), end);
        h.undo();
        assert_eq!(fade(&h), before);
    }
}

#[test]
fn grabbing_a_different_piece_during_reset_uses_the_range_on_screen() {
    if !widgets::motion() {
        return;
    }

    let range = math::Range {
        start: 8 * SECOND,
        end: 32 * SECOND,
    };
    let left = math::Range {
        start: 0,
        end: range.start,
    };
    let right = math::Range {
        start: range.end,
        end: 42 * SECOND,
    };

    for expected in [range, left, right] {
        let mut h = Harness::new(1);
        h.app.strip_single = true;
        h.app.change(|edit| {
            edit.split(20 * SECOND, 1);
            edit.set_speed(1, Speed::from_milli(1500));
            edit.set_range_mix(0, range, 25, false)
        });
        h.settle();
        let key = h.project_clip(0).key;
        let row = h.widget(("clip-sound-block", key, 0_usize));
        let id = |a, b| ("clip-sound-line", key, 0_usize, a, b);
        let reset = h.widget(id(range.start, 0_i64)).center();
        let target = if expected == range {
            h.widget(id(20 * SECOND, 20 * SECOND)).center()
        } else if expected == left {
            h.widget(id(0_i64, 0_i64)).center()
        } else {
            h.widget(id(range.end, 20 * SECOND)).center()
        };

        reset_and_step(&mut h, reset);
        let volume = h
            .texts
            .iter()
            .filter_map(|(s, _)| s.strip_suffix('%')?.parse::<u16>().ok())
            .find(|v| (26..100).contains(v))
            .unwrap();
        let from = if expected == range {
            pos2(target.x, timeline::volume_y(row, volume))
        } else {
            target
        };
        let to = pos2(from.x, timeline::volume_y(row, 10));
        h.drag(from, to);
        let gains = &h.app.edit.lanes[0].gains;

        assert_eq!(gains.len(), 1);
        assert_eq!(gains[0].range, expected);
        h.undo();
        assert!(h.app.edit.lanes[0].gains.is_empty());
    }
}
