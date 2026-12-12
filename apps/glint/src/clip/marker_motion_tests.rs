use super::*;

fn dot(h: &Harness, at: Pos2) -> Option<(f32, Color32)> {
    h.circles.iter().find_map(|&(center, radius, fill)| {
        (center.distance(at) < 0.1 && fill != Color32::TRANSPARENT).then_some((radius, fill))
    })
}

fn ring(h: &Harness, at: Pos2) -> Option<f32> {
    h.circles.iter().find_map(|&(center, radius, fill)| {
        (center.distance(at) < 0.1 && radius > 7.5 && fill == Color32::TRANSPARENT)
            .then_some(radius)
    })
}

#[test]
fn markers_pop_in_and_fade_out_without_keeping_a_hit_target() {
    for strip in [true, false] {
        let mut h = Harness::new(1);
        h.app.strip_single = strip;
        h.settle();
        h.app.pos = 11 * SECOND;
        h.key(Key::M, true);
        h.key(Key::M, false);
        let id = if strip {
            Id::unique(("clip-strip-marker", h.project_clip(0).key, 11 * SECOND))
        } else {
            Id::unique(("clip-marker", 0_usize))
        };

        let at = h.ctx.read_response(id).unwrap().rect.center();
        let entering = dot(&h, at).unwrap();
        let first_ring = ring(&h, at);
        h.frame(Vec::new());
        h.frame(Vec::new());
        let peak = dot(&h, at).unwrap();
        let second_ring = ring(&h, at);
        let frame = h.render(Vec::new());
        h.settle();
        let steady = dot(&h, at).unwrap();

        assert_eq!(steady, (5.0, timeline::MARKER));
        assert_eq!(ring(&h, at), None);
        if widgets::motion() {
            assert!(entering.0 < steady.0 && entering.1.a() < steady.1.a());
            assert!(peak.0 > 6.0);
            assert!(second_ring.unwrap() > first_ring.unwrap());
            let (clip, bounds) = frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Circle(c) if c.center.distance(at) < 0.1 && c.radius > 7.5 => {
                        Some((s.clip_rect, c.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .unwrap();

            assert!(clip.contains_rect(bounds), "{clip:?} clips {bounds:?}");
        } else {
            assert_eq!(entering, steady);
            assert_eq!(peak, steady);
            assert_eq!((first_ring, second_ring), (None, None));
        }

        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };

        h.frame(vec![Event::PointerMoved(at), button(true)]);
        h.frame(vec![button(false)]);
        h.frame(Vec::new());
        h.frame(Vec::new());
        let leaving = dot(&h, at);

        assert!(h.app.edit.markers.is_empty());
        assert_eq!(ring(&h, at), None);
        assert!(h.ctx.read_response(id).is_none());
        if widgets::motion() {
            let (radius, fill) = leaving.unwrap();

            assert!(radius < steady.0 && fill.a() < steady.1.a());
        } else {
            assert!(leaving.is_none());
        }

        h.settle();
        assert_eq!(dot(&h, at), None);
    }
}

#[test]
fn a_strip_marker_at_time_zero_fades_out_without_clipping_its_left_edge() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.app.edit.add_marker(0, 1);
    h.settle();
    let at = h
        .widget(("clip-strip-marker", h.project_clip(0).key, 0_i64))
        .center();

    h.app.edit.markers.clear();
    h.frame(Vec::new());
    let frame = h.render(Vec::new());
    let dot = frame.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Circle(c) if c.center.distance(at) < 0.1 && c.fill != Color32::TRANSPARENT => {
            Some((s.clip_rect, c.visual_bounding_rect()))
        }
        _ => None,
    });

    if widgets::motion() {
        let (clip, bounds) = dot.unwrap();

        assert!(clip.contains_rect(bounds), "{clip:?} clips {bounds:?}");
    } else {
        assert!(dot.is_none());
    }
}

#[test]
fn zooming_a_marker_back_into_view_does_not_replay_its_entrance() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.app.edit.add_marker(35 * SECOND, 1);
    h.settle();
    let id = Id::unique(("clip-strip-marker", h.project_clip(0).key, 35 * SECOND));
    let ruler = h.widget("clip-strip-ruler");
    h.wheel(ruler.left_center() + vec2(30.0, 0.0), 10.0);

    assert!(h.ctx.read_response(id).is_none());

    let fit = h.at(tracks::FIT);
    let button = |pressed| Event::PointerButton {
        pos: fit,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };

    h.frame(vec![Event::PointerMoved(fit), button(true)]);
    h.frame(vec![button(false)]);
    let returning = (0..20).find_map(|_| {
        h.frame(Vec::new());
        let at = h.ctx.read_response(id)?.rect.center();

        Some(dot(&h, at))
    });

    assert_eq!(returning, Some(Some((5.0, timeline::MARKER))));
}

#[test]
fn reduced_motion_clears_an_in_progress_fade_and_never_queues_one() {
    let mut motion = marker_motion::MarkerMotion::default();
    let mut update =
        |now, animate, sources: &[i64]| motion.update(now, animate, std::iter::once((1, sources)));

    let loaded = update(0.0, true, &[SECOND]);
    let removing = update(0.01, true, &[]);
    let stopped = update(0.02, false, &[]);
    let adding = update(0.03, false, &[SECOND]);

    assert!(!loaded && removing && !stopped && !adding);
    assert_eq!(motion.removed().next(), None);
}
