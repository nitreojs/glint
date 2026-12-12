use eframe::egui::epaint::Shape;

use super::*;

fn click(h: &mut Harness, at: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };

    h.frame(vec![Event::PointerMoved(at), button(true)]);
    h.frame(vec![button(false)]);
}

fn opacity(h: &mut Harness, y: f32, video: bool) -> [u8; 2] {
    let shapes = h.render(Vec::new()).shapes;
    let (index, content) = shapes
        .iter()
        .enumerate()
        .find_map(|(i, s)| {
            let Shape::Mesh(mesh) = &s.shape else {
                return None;
            };
            let textured = mesh.texture_id != egui::TextureId::default();

            (textured == video && s.clip_rect.y_range().contains(y) && !mesh.is_empty())
                .then(|| (i, mesh.vertices[0].color.a()))
        })
        .unwrap();

    let card = shapes[..index]
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.rect.y_range().contains(y) && r.rect.width() > 100.0 => {
                Some(r.fill.a())
            }
            _ => None,
        })
        .unwrap();

    [card, content]
}

fn check_transition(start: [u8; 2], middle: [u8; 2], end: [u8; 2]) {
    for ((a, b), c) in start.into_iter().zip(middle).zip(end) {
        assert_ne!(a, c);
        if widgets::motion() {
            assert!(a.min(c) < b && b < a.max(c), "{a} -> {b} -> {c}");
        } else {
            assert_eq!(b, c);
        }
    }
}

#[test]
fn already_muted_sound_starts_dimmed() {
    let mut h = Harness::new(1);
    h.app.edit.set_muted(0, true);
    h.app.peaks = vec![vec![180; (42 * SECOND / wave::BUCKET) as usize]];
    h.app.strip_single = true;
    h.app.ensure_project();
    h.frame(Vec::new());
    let y = h.at("desktop").y;
    let first = opacity(&mut h, y, false);
    h.settle();
    let settled = opacity(&mut h, y, false);

    assert_eq!(first, settled);
    assert!(first.into_iter().all(|alpha| alpha < 255));
}

#[test]
fn sound_cards_and_waveforms_fade_together_on_mute_all_and_unmute() {
    for strip in [false, true] {
        let mut h = Harness::new(2);
        h.app.strip_single = strip;
        h.app.peaks = vec![vec![180; (42 * SECOND / wave::BUCKET) as usize]; 2];
        h.settle();
        let name = h.at("desktop");
        let all = h.at("mute all");
        let before = opacity(&mut h, name.y, false);

        click(&mut h, all);
        assert_eq!(h.muted(), [true, true]);
        h.frame(Vec::new());
        let muting = opacity(&mut h, name.y, false);
        h.settle();
        let muted = opacity(&mut h, name.y, false);

        assert_eq!(before, [255, 255]);
        check_transition(before, muting, muted);

        click(&mut h, name);
        assert_eq!(h.muted(), [false, true]);
        h.frame(Vec::new());
        let returning = opacity(&mut h, name.y, false);
        h.settle();
        let restored = opacity(&mut h, name.y, false);

        check_transition(muted, returning, restored);
        assert_eq!(restored, before);
        h.undo();
        assert_eq!(h.muted(), [true, true]);
    }
}

#[test]
fn video_cards_and_frames_fade_together_when_hidden_and_shown() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let frame = ColorImage::new([16, 9], vec![Color32::RED; 16 * 9]);
    h.app
        .project
        .as_mut()
        .unwrap()
        .add_still_for_tests(&h.ctx, 1, 0, frame);
    h.settle();
    let eye = h.at("video 2");
    let y = h.widget(("clip-block", h.project_clip(1).key)).center().y;
    let before = opacity(&mut h, y, true);

    click(&mut h, eye);
    assert!(h.app.project.as_ref().unwrap().project_for_tests().tracks[1].hidden);
    h.frame(Vec::new());
    let hiding = opacity(&mut h, y, true);
    h.settle();
    let hidden = opacity(&mut h, y, true);

    assert_eq!(before, [255, 255]);
    check_transition(before, hiding, hidden);

    click(&mut h, eye);
    assert!(!h.app.project.as_ref().unwrap().project_for_tests().tracks[1].hidden);
    h.frame(Vec::new());
    let showing = opacity(&mut h, y, true);
    h.settle();
    let restored = opacity(&mut h, y, true);

    check_transition(hidden, showing, restored);
    assert_eq!(restored, before);
}

#[test]
fn reusing_a_hidden_tracks_number_starts_the_new_video_at_full_opacity() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at("video 2"));
    assert!(h.app.project.as_ref().unwrap().project_for_tests().tracks[1].hidden);
    h.right_click(h.block("second.mp4"));
    assert!(!h.app.multi());

    h.queue_video("replacement.mp4", 10, 1);
    h.app.poll_adding(&h.ctx);
    for _ in 0..5 {
        h.frame(Vec::new());
    }

    let label = h.block("replacement.mp4");
    let header = h.at("video 2");
    let alpha = h.rects.iter().find_map(|(rect, fill)| {
        (rect.contains(label) && rect.left() > header.x && rect.width() > 50.0).then_some(fill.a())
    });

    assert_eq!(alpha, Some(255));
}
