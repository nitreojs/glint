use super::*;

#[test]
fn arrows_cross_a_cut_in_both_directions_without_dropping_the_last_texture() {
    let mut h = Harness::new(0);
    h.add_video("second.mp4", 10, 0);
    let frame = Arc::new(ColorImage::filled([8, 8], Color32::BLUE));
    h.app.show_image(&h.ctx, frame.clone());
    let texture = h.app.tex.as_ref().unwrap().id();

    h.key(Key::ArrowLeft, true);

    assert_eq!(h.app.name, FIRST);
    assert_eq!(h.app.pos, 42 * SECOND - h.app.frame_len());
    assert_eq!(h.app.tex.as_ref().unwrap().id(), texture);
    assert!(Arc::ptr_eq(h.app.image.as_ref().unwrap(), &frame));

    h.key(Key::ArrowRight, true);

    assert_eq!(h.app.name, "second.mp4");
    assert_eq!(h.app.pos, 0);
    assert_eq!(h.app.tex.as_ref().unwrap().id(), texture);

    h.key(Key::ArrowRight, true);

    assert_eq!(h.app.pos, h.app.frame_len());
}

#[test]
fn a_paused_overlap_follows_visibility_order_and_history_without_changing_edit_focus() {
    let mut h = Harness::new(0);
    h.add_video("second.mp4", 10, 0);
    let project = h.app.project.as_mut().unwrap().project_mut_for_tests();
    project.tracks[1].clips[0].at = 4 * SECOND;
    h.app.pos = SECOND;
    h.settle();
    let check = |h: &Harness, source_time: Option<i64>| {
        let shown = h.app.overlay_source().map(|(_, t, ..)| t);

        assert_eq!(shown, source_time);
        assert_eq!(h.app.name, "second.mp4");
        assert_eq!(h.app.pos, SECOND);
        assert_eq!(h.app.transport_times().0, 5 * SECOND);
        assert_eq!(h.app.previewing_current(), source_time == Some(SECOND));
    };
    check(&h, Some(5 * SECOND));

    h.click(h.at("video 1"));
    check(&h, Some(SECOND));
    h.click(h.at("video 2"));
    check(&h, None);
    h.undo();
    check(&h, Some(SECOND));
    h.undo();
    check(&h, Some(5 * SECOND));

    h.drag(h.at("video 2"), h.at("video 1"));
    check(&h, Some(SECOND));
    h.undo();
    check(&h, Some(5 * SECOND));
    h.redo();
    check(&h, Some(SECOND));
    h.click(h.widget(("clip-track-up", 1)).center());
    check(&h, Some(5 * SECOND));
}

#[test]
fn a_pause_in_a_gap_stays_there_until_the_next_frame_or_seek() {
    let mut h = Harness::new(0);
    h.add_video("second.mp4", 10, 0);
    let project = h.app.project.as_mut().unwrap().project_mut_for_tests();
    project.tracks[1].clips[0].at = 43 * SECOND;
    let gap = 43 * SECOND - h.app.frame_len();
    h.app.after_engine = Some(gap);
    h.settle();

    assert_eq!(h.app.transport_times().0, gap);
    assert!(h.app.overlay_source().is_none());

    h.key(Key::ArrowRight, true);
    assert_eq!(h.app.transport_times().0, 43 * SECOND);
    assert_eq!(h.app.overlay_source().unwrap().1, 0);

    h.key(Key::ArrowLeft, true);
    assert_eq!(h.app.transport_times().0, gap);
    assert!(h.app.overlay_source().is_none());

    h.click(h.block(FIRST));
    assert!(h.app.transport_times().0 < 42 * SECOND);
    assert!(h.app.overlay_source().is_some());
}

#[test]
fn a_hidden_track_left_on_its_own_can_still_be_shown() {
    let mut h = Harness::new(0);
    h.add_video("second.mp4", 10, 0);
    h.click(h.at("video 1"));
    h.right_click(h.block("second.mp4"));

    assert!(h.app.overlay_source().is_none());
    h.click(h.at("video 1"));

    assert_eq!(h.app.name, FIRST);
    assert!(h.app.overlay_source().is_some());
    assert!(!h.app.multi());
}
