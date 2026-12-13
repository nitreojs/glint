use super::*;

const W: usize = 40;
const H: usize = 30;

fn frame(shade: u32) -> Vec<u32> {
    (0..W * H).map(|i| 0xFF00_0000 | ((i as u32 * 7 + shade * 31) % 0xFF_FFFF)).collect()
}

fn patch(base: &[u32], tick: u32) -> Vec<u32> {
    let mut f = base.to_vec();
    f[3 * W + 3..3 * W + 8].fill(0xFF00_0000 | tick);
    f
}

#[test]
fn two_equal_grabs_settle_once() {
    let mut settle = Settle::new(W);
    let (a, b) = (frame(1), frame(2));

    let verdicts = [(&a, 0), (&b, 30), (&b, 60), (&b, 90), (&b, 120)].map(|(f, t)| settle.feed(f, t));

    assert_eq!(verdicts, [Verdict::Moving, Verdict::Moving, Verdict::Settled, Verdict::Idle, Verdict::Idle]);
}

#[test]
fn motion_resets_the_wait() {
    let mut settle = Settle::new(W);

    let verdicts = [1, 2, 3, 3, 4, 4].iter().enumerate().map(|(i, &s)| settle.feed(&frame(s), i as u64 * 30)).collect::<Vec<_>>();

    assert_eq!(verdicts, [Verdict::Moving, Verdict::Moving, Verdict::Moving, Verdict::Settled, Verdict::Moving, Verdict::Settled]);
}

#[test]
fn a_small_blinking_patch_does_not_keep_it_moving() {
    let mut settle = Settle::new(W);
    let base = frame(5);

    let verdicts: Vec<Verdict> = (0..6).map(|i| settle.feed(&patch(&base, i), i as u64 * 40)).collect();

    assert_eq!(verdicts[1], Verdict::Settled);
    assert!(verdicts[2..].iter().all(|v| *v == Verdict::Idle), "the blinking alone is no news: {verdicts:?}");
}

#[test]
fn a_big_animation_gives_its_latest_frame_after_the_timeout() {
    let mut settle = Settle::new(W);

    let verdicts: Vec<Verdict> = (0..60).map(|i| settle.feed(&frame(i), i as u64 * 40)).collect();

    let settled = verdicts.iter().position(|v| *v == Verdict::Settled).unwrap();
    assert!((36..=38).contains(&settled), "after about 1.5 s: {settled}");
}

#[test]
fn rearming_hands_over_the_same_frame_again() {
    let mut settle = Settle::new(W);
    let a = frame(1);
    for t in 0..3 {
        settle.feed(&a, t * 30);
    }

    settle.rearm(100);
    let verdicts = [settle.feed(&a, 130), settle.feed(&a, 160)];

    assert_eq!(verdicts, [Verdict::Settled, Verdict::Idle]);
}

#[test]
fn asking_for_more_equal_grabs_waits_for_them() {
    let mut settle = Settle::new(W);
    settle.set_quiet(3);
    let (a, b) = (frame(1), frame(2));

    let verdicts = [(&a, 0), (&b, 30), (&b, 60), (&b, 90), (&b, 120), (&b, 150)].map(|(f, t)| settle.feed(f, t));

    assert_eq!(verdicts, [Verdict::Moving, Verdict::Moving, Verdict::Moving, Verdict::Moving, Verdict::Settled, Verdict::Idle]);
}
