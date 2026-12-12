use super::{Lane, RAMP, frames};
use crate::clip::edit::{Edit, GainRange};
use crate::clip::math::{Range, SECOND};

#[test]
fn audio_range_gain_keeps_time_and_fades_across_buffer_boundaries() {
    let rate = 48_000;
    let mut edit = Edit::new(3 * SECOND, 2);
    let muted = Range { start: SECOND / 2, end: 2 * SECOND };
    let overlap = Range { start: SECOND, end: 3 * SECOND / 2 };
    assert!(edit.set_range_mix(1, muted, 100, true));
    assert!(edit.set_range_mix(1, overlap, 50, false));
    let gains = &edit.lanes[1].gains;
    assert_eq!(gains.len(), 3);
    assert!(edit.lanes[0].gains.is_empty());
    assert_eq!(gains[1], GainRange { range: overlap, volume: 50, muted: false });

    let count = frames(3 * SECOND, rate) as usize;
    let mix = |batch: usize| {
        let mut lane = Lane::new(0);
        lane.push(0, &vec![0.8; count * 2]);
        let mut out = vec![0.0; count * 2];
        for chunk in out.chunks_mut(batch * 2) {
            lane.take_shaped(chunk, &mut 0.5, 0.5, 0.0, gains, rate);
        }

        out
    };
    let out = mix(233);
    assert_eq!(out, mix(count));
    let sample = |at| out[frames(at, rate) as usize * 2];
    let close = |a: f32, b: f32| (a - b).abs() < 1e-6;
    assert!(close(sample(SECOND / 4), 0.4));
    assert!(close(sample(3 * SECOND / 4), 0.0));
    assert!(close(sample(5 * SECOND / 4), 0.2));
    assert!(close(sample(9 * SECOND / 4), 0.4));
    assert!(close(sample(muted.start + RAMP / 2), 0.2) || (sample(muted.start + RAMP / 2) - 0.2).abs() < 0.002);
    assert!(edit.set_range_mix(1, muted, 100, false));
    assert!(edit.lanes[1].gains.is_empty());
}

#[test]
fn linked_fades_follow_output_time_across_cuts_speed_changes_and_seeks() {
    use crate::clip::edit::Speed;

    let mut edit = Edit::new(6 * SECOND, 2);
    edit.range.start = SECOND;
    edit.split(3 * SECOND, 1);
    edit.split(4 * SECOND, 1);
    edit.set_speed(0, Speed::from_milli(2_000));
    edit.toggle_removed(1);
    edit.lanes[1].fades = (2 * SECOND, SECOND);
    edit.set_range_mix(1, Range::full(6 * SECOND), 50, false);

    let lane = &edit.lanes[1];
    let fades = edit.fade_pieces(lane, (0, 0));
    let rate = 48_000;
    let render = |from, count: usize, batch| {
        let start = frames(from, rate);
        let mut pcm = Lane::new(start);
        pcm.push(start, &vec![1.0; count * 2]);
        let mut output = vec![0.25; count * 2];
        for chunk in output.chunks_mut(batch) {
            pcm.apply_fades(chunk.len(), &fades, rate);
            pcm.take_shaped(chunk, &mut 1.0, 1.0, 0.0, &lane.gains, rate);
        }

        output
    };
    let samples = render(4 * SECOND, 96_000, 574);
    let at = |t| render(t, 1, 2)[0];

    assert_eq!(samples, render(4 * SECOND, 96_000, 192_000));
    assert_eq!(at(SECOND), 0.25);
    assert!((at(2 * SECOND) - 0.25 - 0.5 * (std::f32::consts::FRAC_PI_4 / 2.0).sin()).abs() < 1e-6);
    assert!((samples[0] - 0.25 - 0.5 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    assert_eq!(samples[96_000], 0.75);
    assert_eq!(samples[144_000], at(11 * SECOND / 2));
    assert!((samples[144_000] - samples[0]).abs() < 1e-6);
    assert!(edit.fade_pieces(&edit.lanes[0], (0, 0)).is_empty());
}
