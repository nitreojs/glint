use super::*;

fn placed(shift: i32) -> Outcome {
    Outcome::Placed { shift, added: shift.max(0) as usize, uncertain: false }
}

#[test]
fn the_first_notch_sizes_the_next_steps_to_a_healthy_overlap() {
    let mut auto = Auto::new(1000);

    let first = auto.first();
    let next = auto.settled(placed(96));

    assert_eq!(first, Step::Wheel(1));
    assert_eq!(next, Step::Wheel(7), "650 of 1000 rows over 96 per notch");
    assert_eq!(auto.expected(), Some(672));
}

#[test]
fn an_uncertain_placement_shortens_the_next_step() {
    let mut auto = Auto::new(1000);
    auto.first();
    auto.settled(placed(100));

    let next = auto.settled(Outcome::Placed { shift: 650, added: 650, uncertain: true });

    assert_eq!(next, Step::Wheel(5));
}

#[test]
fn a_short_step_near_the_end_does_not_shrink_the_notch() {
    let mut auto = Auto::new(1000);
    auto.first();
    auto.settled(placed(100));

    auto.settled(placed(120));

    assert_eq!(auto.pixels_per_notch(), Some(100.0));
}

#[test]
fn two_steps_that_change_nothing_are_the_end() {
    let mut auto = Auto::new(800);
    auto.first();
    auto.settled(placed(100));

    let retry = auto.settled(Outcome::Unchanged);
    let end = auto.settled(Outcome::Unchanged);

    assert_eq!((retry, end), (Step::Wheel(5), Step::End));
}

#[test]
fn a_target_that_ignores_the_first_notches_is_unsupported() {
    let mut auto = Auto::new(800);
    auto.first();

    let retry = auto.settled(Outcome::Unchanged);
    let gave_up = auto.settled(Outcome::Unchanged);

    assert_eq!((retry, gave_up), (Step::Wheel(1), Step::Unsupported));
}

#[test]
fn losing_the_place_or_the_limit_stop_it() {
    let mut auto = Auto::new(800);
    auto.first();

    assert_eq!(auto.settled(Outcome::Lost), Step::Lost);
    assert_eq!(auto.settled(placed(-40)), Step::Lost, "scrolled the wrong way");
    assert_eq!(auto.settled(Outcome::Full), Step::Limit);
}

#[test]
fn steps_are_capped() {
    let mut auto = Auto::new(30_000);
    auto.first();

    let next = auto.settled(placed(1));

    assert_eq!(next, Step::Wheel(40));
}
