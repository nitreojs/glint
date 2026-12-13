use super::*;

fn placed(shift: i32) -> Outcome {
    Outcome::Placed { shift, added: shift.max(0) as usize, uncertain: false }
}

#[test]
fn the_first_notch_sizes_the_next_steps_to_a_healthy_overlap() {
    let mut auto = Auto::new();

    let first = auto.first();
    let next = auto.settled(placed(96), 1000);

    assert_eq!(first, Step::Wheel(1));
    assert_eq!(next, Step::Wheel(7), "650 of 1000 rows over 96 per notch");
    assert_eq!(auto.expected(), Some(672));
}

#[test]
fn an_uncertain_placement_shortens_the_next_step() {
    let mut auto = Auto::new();
    auto.first();
    auto.settled(placed(100), 1000);

    let next = auto.settled(Outcome::Placed { shift: 650, added: 650, uncertain: true }, 1000);

    assert_eq!(next, Step::Wheel(5));
}

#[test]
fn a_short_step_near_the_end_does_not_shrink_the_notch() {
    let mut auto = Auto::new();
    auto.first();
    auto.settled(placed(100), 1000);

    auto.settled(placed(120), 1000);

    assert_eq!(auto.pixels_per_notch(), Some(100.0));
}

#[test]
fn two_steps_that_change_nothing_are_the_end() {
    let mut auto = Auto::new();
    auto.first();
    auto.settled(placed(100), 800);

    let retry = auto.settled(Outcome::Unchanged, 800);
    let end = auto.settled(Outcome::Unchanged, 800);

    assert_eq!((retry, end), (Step::Wheel(5), Step::End));
}

#[test]
fn a_target_that_ignores_the_first_notches_is_unsupported() {
    let mut auto = Auto::new();
    auto.first();

    let retry = auto.settled(Outcome::Unchanged, 800);
    let gave_up = auto.settled(Outcome::Unchanged, 800);

    assert_eq!((retry, gave_up), (Step::Wheel(1), Step::Unsupported));
}

#[test]
fn losing_the_place_or_the_limit_stop_it() {
    let mut auto = Auto::new();
    auto.first();

    assert_eq!(auto.settled(Outcome::Lost, 800), Step::Lost);
    assert_eq!(auto.settled(placed(-40), 800), Step::Lost, "scrolled the wrong way");
    assert_eq!(auto.settled(Outcome::Full, 800), Step::Limit);
}

#[test]
fn steps_are_capped() {
    let mut auto = Auto::new();
    auto.first();

    let next = auto.settled(placed(1), 30_000);

    assert_eq!(next, Step::Wheel(40));
}

#[test]
fn the_step_follows_the_band_as_it_is_now() {
    let mut auto = Auto::new();
    auto.first();
    auto.settled(placed(100), 1000);

    let narrower = auto.settled(placed(650), 400);

    assert_eq!(narrower, Step::Wheel(3), "260 of 400 rows over 100 per notch");
}

#[test]
fn a_resent_step_that_both_land_teaches_the_notch_it_really_was() {
    let mut auto = Auto::new();
    auto.first();
    auto.settled(placed(100), 1000);
    let sent = auto.settled(Outcome::Unchanged, 1000);

    let learned = auto.settled(placed(1400), 1000);

    assert_eq!(sent, Step::Wheel(7));
    assert_eq!(learned, Step::Wheel(7));
    assert_eq!(auto.pixels_per_notch(), Some(100.0), "both posts landed: 14 notches, not 7");
}

#[test]
fn a_target_that_has_never_moved_gets_a_longer_grace() {
    let mut auto = Auto::new();
    auto.first();
    let first = auto.grace_ms();
    auto.settled(placed(100), 800);

    assert!(first > auto.grace_ms());
}
