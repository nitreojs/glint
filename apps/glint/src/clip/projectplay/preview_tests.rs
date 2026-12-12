use glint_core::clip::edit::Edit;

use super::*;

fn voice(colour: Color32) -> Voice {
    Voice {
        player: None,
        error: None,
        epoch: 0,
        queue: VecDeque::new(),
        frame: Some(Shown {
            epoch: 0,
            ts: 0,
            dur: SECOND,
            image: Arc::new(ColorImage::filled([4, 4], colour)),
        }),
        place: fit((4, 4), (4, 4)),
        last: 0,
        audio: None,
        audio_epoch: 0,
        audio_on: false,
        level: 1.0,
    }
}

#[test]
fn a_decoder_wait_keeps_the_last_frame_but_a_real_gap_is_black() {
    let mut engine = Engine::start(0, (4, 4), 0.0);
    let mut project = Project::single(Edit::new(SECOND, 0));
    project.add_track(1, Edit::new(SECOND, 0));
    engine.draw(&project, 0);
    assert!(!engine.drawn());

    engine.voices.insert(1, voice(Color32::RED));
    engine.draw(&project, 0);
    let first = engine.image().clone();
    engine.draw(&project, SECOND);

    assert!(engine.drawn());
    assert_eq!(first.pixels[0], Color32::RED);
    assert!(Arc::ptr_eq(&first, engine.image()));

    engine.voices.insert(2, voice(Color32::BLUE));
    engine.draw(&project, SECOND);
    assert_eq!(engine.image().pixels[0], Color32::BLUE);

    project.tracks[1].clips[0].at += SECOND;
    engine.draw(&project, SECOND);
    assert_eq!(engine.image().pixels[0], Color32::BLACK);
}

#[test]
fn equal_timestamps_on_overlapping_clips_still_change_the_picture() {
    let mut engine = Engine::start(0, (4, 4), 0.0);
    let mut project = Project::single(Edit::new(SECOND, 0));
    let second = project.add_track(1, Edit::new(SECOND, 0));
    project.move_clip(second, 1, 0).unwrap();
    engine.voices.insert(1, voice(Color32::RED));
    engine.voices.insert(2, voice(Color32::BLUE));
    let mut colour = |project: &Project| {
        engine.draw(project, 0);

        engine.image().pixels[0]
    };

    assert_eq!(colour(&project), Color32::RED);
    project.move_track(1, 0);
    assert_eq!(colour(&project), Color32::BLUE);
    project.set_hidden(0, true);
    assert_eq!(colour(&project), Color32::RED);
    project.set_hidden(1, true);
    assert_eq!(colour(&project), Color32::BLACK);
    project.set_hidden(0, false);
    assert_eq!(colour(&project), Color32::BLUE);
}

#[test]
fn paused_decoders_follow_only_visible_frames_and_their_neighbours() {
    let mut project = Project::single(Edit::new(2 * SECOND, 0));
    project
        .place(0, Clip::new(1, SECOND, Edit::new(2 * SECOND, 0)))
        .unwrap();
    project
        .place(0, Clip::new(2, 3 * SECOND, Edit::new(SECOND, 0)))
        .unwrap();
    for i in 1..128 {
        let id = project.add_track(0, Edit::new(4 * SECOND, 0));
        project.move_clip(id, i, 0).unwrap();
        project.set_hidden(i, i % 2 == 0);
    }
    let warm = |project: &Project, t| {
        let mut keys: Vec<_> = still_clips(project, t, frame_len(30.0))
            .iter()
            .map(|(_, clip)| clip.key)
            .collect();
        keys.sort_unstable();

        keys
    };

    assert_eq!(warm(&project, 0), [1]);
    assert_eq!(warm(&project, SECOND * 3 / 2), [1, 2]);
    assert_eq!(warm(&project, 3 * SECOND), [2, 3]);

    project.set_hidden(0, true);
    assert_eq!(warm(&project, SECOND), [4]);
    project.move_track(3, 0);
    assert_eq!(warm(&project, SECOND), [6]);
}
