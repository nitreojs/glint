use super::*;

const MAIN: Rect = Rect { x: 0, y: 0, w: 1920, h: 1080 };
const LEFT: Rect = Rect { x: -1280, y: 0, w: 1280, h: 1024 };

#[test]
fn thousands_are_spaced() {
    assert_eq!(grouped(0), "0");
    assert_eq!(grouped(950), "950");
    assert_eq!(grouped(2340), "2 340");
    assert_eq!(grouped(30_000), "30 000");
    assert_eq!(grouped(1_234_567), "1 234 567");
}

#[test]
fn the_pill_speaks_in_lowercase_and_flags_trouble() {
    assert_eq!(say(Status::Waiting, 0), ("scroll to add more".to_string(), Tone::Calm));
    assert_eq!(say(Status::Manual, 2340).0, "2 340 px · keep scrolling");
    assert_eq!(say(Status::Auto, 4830).0, "scrolling… 4 830 px");
    assert_eq!(say(Status::End, 9120).0, "reached the end · 9 120 px");
    assert_eq!(say(Status::Gone, 4830), ("the window went away · 4 830 px kept".to_string(), Tone::Amber));
    assert_eq!(say(Status::Limit, 30_000).0, "that's the limit · 30 000 px");
    assert_eq!(say(Status::Lost, 1).1, Tone::Amber);
    assert_eq!(say(Status::Unsupported, 1).1, Tone::Amber);
    for status in [Status::Waiting, Status::Manual, Status::Auto, Status::End, Status::Lost, Status::Gone, Status::Unsupported, Status::Limit, Status::Broken] {
        let text = say(status, 7).0;
        assert_eq!(text, text.to_lowercase());
    }
}

#[test]
fn the_preview_sits_beside_the_frame() {
    let capture = Rect { x: 300, y: 200, w: 600, h: 500 };

    let (spot, inside) = panel_spot(capture, capture.inflate(7), MAIN, &[MAIN], (220, 500), 6, &[]);

    assert_eq!((spot, inside), (Rect { x: 914, y: 193, w: 220, h: 500 }, false));
}

#[test]
fn the_preview_goes_left_when_the_right_has_no_room() {
    let capture = Rect { x: 1300, y: 200, w: 600, h: 500 };

    let (spot, inside) = panel_spot(capture, capture.inflate(7), MAIN, &[MAIN], (220, 500), 6, &[]);

    assert_eq!((spot, inside), (Rect { x: 1066, y: 193, w: 220, h: 500 }, false));
}

#[test]
fn the_preview_tries_other_monitors_before_the_region() {
    let (spot, inside) = panel_spot(MAIN, MAIN.inflate(7), MAIN, &[MAIN, LEFT], (220, 500), 6, &[]);

    assert_eq!((spot, inside), (Rect { x: -234, y: 1, w: 220, h: 500 }, false));
}

#[test]
fn a_whole_monitor_gets_the_preview_inside_along_the_right_edge() {
    let (spot, inside) = panel_spot(MAIN, MAIN.inflate(7), MAIN, &[MAIN], (220, 2000), 6, &[]);

    assert_eq!((spot, inside), (Rect { x: 1694, y: 6, w: 220, h: 1068 }, true));
}

#[test]
fn the_preview_keeps_clear_of_the_pill() {
    let capture = Rect { x: 300, y: 200, w: 600, h: 500 };
    let pill = Rect { x: 914, y: 193, w: 150, h: 32 };

    let (spot, _) = panel_spot(capture, capture.inflate(7), MAIN, &[MAIN], (220, 500), 6, &[pill]);

    assert!(spot.x < capture.x, "the right is taken: {spot:?}");
}
