use super::*;

fn between(y: f32, from: f32, to: f32) {
    if widgets::motion() {
        assert!(
            from.min(to) < y && y < from.max(to),
            "{y} between {from} and {to}"
        );
    } else {
        assert_eq!(y, to);
    }
}

#[test]
fn sound_rows_move_with_their_hit_targets_and_their_undo() {
    for strip in [false, true] {
        let mut h = Harness::new(2);
        h.app.strip_single = strip;
        h.settle();
        let top = h.at("desktop");
        let bottom = h.at("spotifast.exe");
        h.drag(top, bottom);
        assert!(h.at("desktop").y > h.at("spotifast.exe").y);

        h.chord(Key::Z, Modifiers::COMMAND, true);
        h.frame(Vec::new());
        let shown = h.at("desktop");
        let control = if strip {
            "clip-sound-mute"
        } else {
            "clip-lane"
        };

        between(shown.y, bottom.y, top.y);
        assert!(h.widget((control, 0_usize)).contains(shown));
        h.settle();
        assert_eq!(h.at("desktop"), top);
        h.click(top);
        assert_eq!(h.muted(), [true, false]);
    }
}

#[test]
fn adding_and_removing_empty_rows_moves_the_preview_and_keeps_the_add_button_in_place() {
    for strip in [false, true] {
        let mut h = Harness::new(1);
        h.app.strip_single = strip;
        h.settle();
        let button = h.at(tracks::ADD_EMPTY);
        let before = h.app.line_rect.top();
        let preview = |h: &Harness| {
            h.rects
                .iter()
                .find(|(_, fill)| *fill == LETTERBOX)
                .unwrap()
                .0
                .bottom()
        };
        let bottom = preview(&h);
        h.click(button);
        let after = h.app.line_rect.top();

        assert!(after < before);
        assert_eq!(h.at(tracks::ADD_EMPTY), button);
        h.chord(Key::Z, Modifiers::COMMAND, true);
        h.frame(Vec::new());
        let moving = h.app.line_rect.top();

        between(moving, after, before);
        assert!((preview(&h) - bottom - (moving - before)).abs() < 0.1);
        assert_eq!(h.at(tracks::ADD_EMPTY), button);
        assert_eq!(h.has("empty"), widgets::motion());
        h.settle();
        assert_eq!(h.app.line_rect.top(), before);
        assert!(!h.has("empty"));

        h.chord(Key::Y, Modifiers::COMMAND, true);
        h.frame(Vec::new());
        between(h.app.line_rect.top(), before, after);
        h.settle();
        assert_eq!(h.app.line_rect.top(), after);
        assert!(h.has("empty"));
    }
}

#[test]
fn video_tracks_move_with_their_clips_and_close_up_after_delete() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let from = h.block(FIRST).y;
    let ruler = h.app.line_rect.top();
    h.drag(h.at("video 1"), h.at("video 2"));
    let to = h.block(FIRST).y;
    let offset = h.at("video 1").y - to;

    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.frame(Vec::new());
    let shown = h.block(FIRST).y;

    between(shown, to, from);
    assert!((h.at("video 1").y - shown - offset).abs() < 1.0);
    h.settle();
    h.click(h.block("second.mp4"));
    h.key(Key::Delete, true);
    h.key(Key::Delete, false);
    let moving = h.app.line_rect.top();

    assert!(!h.app.multi());
    h.settle();
    between(moving, ruler, h.app.line_rect.top());
    h.undo();
    assert_eq!(h.app.line_rect.top(), ruler);
}

#[test]
fn a_deleted_top_video_never_covers_the_ruler_or_preview() {
    let mut h = Harness::new(3);
    h.add_video("second.mp4", 10, 0);
    h.click(h.block(FIRST));
    let frame = ColorImage::new([16, 9], vec![Color32::RED; 16 * 9]);
    h.app
        .project
        .as_mut()
        .unwrap()
        .add_still_for_tests(&h.ctx, 0, 0, frame);
    h.frame(Vec::new());
    let tiles = h.images.len();
    let before = h.app.line_rect.top();

    h.key(Key::Delete, true);
    assert!(!h.app.multi());
    assert_eq!(h.has("video 1"), widgets::motion());
    assert!(tiles > 0);
    assert_eq!(h.images.len(), if widgets::motion() { tiles } else { 0 });
    for _ in 0..12 {
        let out = h.render(Vec::new());
        let top = h.app.line_rect.top() + timeline::TOP;

        for shape in &out.shapes {
            if let egui::Shape::Text(label) = &shape.shape
                && label.galley.text() == "video 1"
            {
                assert!(shape.clip_rect.top() >= top);
            }
        }
    }

    assert!(h.app.line_rect.top() > before + 52.0);
    assert!(h.app.sound_names().is_empty());
}
