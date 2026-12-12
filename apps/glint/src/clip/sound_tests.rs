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
    assert_eq!(project.sounds[0].end(), 42 * SECOND);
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
    assert!((h.app.pos - 29 * SECOND).abs() < SECOND);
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
fn rejected_sounds_at_or_beyond_the_end_do_not_register_sources() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    added(&mut h, "late", 42 * SECOND);
    added(&mut h, "later", 43 * SECOND);
    assert_eq!(h.app.sound_names(), ["desktop"]);

    added(&mut h, "bell", 0);
    let project = h.app.project.as_ref().unwrap().project_for_tests();
    assert_eq!(project.sounds.len(), 1);
    assert_eq!(project.sounds[0].source, 1);
}
