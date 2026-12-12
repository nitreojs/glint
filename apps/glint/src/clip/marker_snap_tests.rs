use glint_core::clip::edit::Segment;

use super::*;

fn move_near(h: &mut Harness, edge: f32, marker: f32, ctrl: bool) -> bool {
    let block = h.widget(("clip-block", h.project_clip(1).key));
    let from = block.center();
    let to = from + vec2(marker - edge + 5.0, 0.0);
    let modifiers = Modifiers {
        ctrl,
        shift: true,
        ..Modifiers::NONE
    };

    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    };

    h.frame(vec![
        Event::ModifiersChanged(modifiers),
        Event::PointerMoved(from),
        button(from, true),
    ]);
    h.frame(vec![Event::PointerMoved(from + vec2(10.0, 0.0))]);
    h.frame(vec![Event::PointerMoved(to)]);
    let guide = h.lines.iter().any(|[a, b]| {
        (a.x - marker).abs() < 0.5 && a.x == b.x && (a.y - b.y).abs() > block.height()
    });

    h.frame(vec![button(to, false)]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h.settle();

    guide
}

#[test]
fn either_video_edge_locks_to_a_marker_unless_ctrl_is_held() {
    let mut h = Harness::new(1);
    h.app.edit.add_marker(25 * SECOND, 1);
    h.add_video("second.mp4", 10, 1);
    let key = h.project_clip(0).key;
    let marker = h.widget(("clip-strip-marker", key, 25 * SECOND)).center().x;
    let block = h.widget(("clip-block", h.project_clip(1).key));

    for start in [true, false] {
        let edge = if start { block.left() } else { block.right() };
        let guide = move_near(&mut h, edge, marker, false);
        let moved = h.project_clip(1);

        assert!(guide);
        assert_eq!(if start { moved.at } else { moved.end() }, 25 * SECOND);
        h.undo();
        assert_eq!(h.project_clip(1).at, 42 * SECOND);
    }

    let guide = move_near(&mut h, block.left(), marker, true);
    let moved = h.project_clip(1);

    assert!(!guide);
    assert!((moved.at - 25 * SECOND).abs() > SECOND / 10);
    assert!((moved.at - 25 * SECOND).abs() < SECOND);
}

#[test]
fn trimming_uses_the_clips_own_marker_but_moving_carries_it_along() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.app.edit.add_marker(4 * SECOND, 1);
    h.settle();
    let key = h.project_clip(1).key;
    let marker = h.widget(("clip-strip-marker", key, 4 * SECOND)).center().x;
    let block = h.widget(("clip-block", key));
    let to = pos2(marker + 6.0, block.center().y);

    h.drag(block.right_center() - vec2(2.0, 0.0), to);
    let trimmed = h.project_clip(1);

    assert_eq!(trimmed.end(), 46 * SECOND);
    h.undo();
    h.drag(block.left_center() + vec2(2.0, 0.0), to);
    let trimmed = h.project_clip(1);

    assert_eq!(trimmed.at, 46 * SECOND);
    h.undo();
    h.app.pos = 0;
    h.settle();
    let guide = move_near(&mut h, block.right(), marker, false);
    let moved = h.project_clip(1);

    assert!(!guide);
    assert!((moved.end() - 46 * SECOND).abs() > SECOND / 10);
    assert!((moved.end() - 46 * SECOND).abs() < SECOND);
}

#[test]
fn snapping_follows_the_ruler_through_an_offset_a_cut_and_a_rate_change() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let project = h.app.project.as_mut().unwrap().project_mut_for_tests();
    let clip = &mut project.tracks[0].clips[0];
    clip.at = 3 * SECOND;
    let segment = |start: i64, end: i64, removed, speed| Segment {
        start: start * SECOND,
        end: end * SECOND,
        removed,
        speed,
    };

    clip.edit.segments = vec![
        segment(0, 10, false, Speed::NORMAL),
        segment(10, 14, true, Speed::NORMAL),
        segment(14, 42, false, Speed::from_milli(2000)),
    ];
    clip.edit.range.start = 2 * SECOND;
    clip.edit.markers = vec![SECOND, 12 * SECOND, 24 * SECOND];
    let key = clip.key;
    h.settle();
    let marker = h.widget(("clip-strip-marker", key, 24 * SECOND)).center().x;
    let block = h.widget(("clip-block", h.project_clip(1).key));
    let guide = move_near(&mut h, block.left(), marker, false);
    let moved = h.project_clip(1);

    assert!(guide);
    assert_eq!(moved.at, 16 * SECOND);
    for hidden in [SECOND, 12 * SECOND] {
        let id = Id::unique(("clip-strip-marker", key, hidden));

        assert!(h.ctx.read_response(id).is_none());
    }
}
