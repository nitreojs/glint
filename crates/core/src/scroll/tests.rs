use std::time::Instant;

use super::*;

const W: usize = 96;
const H: usize = 120;
const WHITE: u32 = 0xFFFF_FFFF;

fn mix(a: u32, b: u32, c: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA6B) ^ c.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 13)
}

/// Text-like rows: lines of 16 rows with a blank margin, every row different.
fn text(rows: usize, seed: u32) -> Vec<u32> {
    let mut doc = vec![WHITE; rows * W];
    for y in 0..rows {
        let (line, k) = (y as u32 / 16, y as u32 % 16);
        if !(3..13).contains(&k) {
            continue;
        }
        for x in 0..W {
            if mix(line + seed * 7919, x as u32 / 3, k).is_multiple_of(3) {
                doc[y * W + x] = 0xFF20_2020 | (mix(line, k, 1) & 0x3F00);
            }
        }
    }
    doc
}

/// Rows that depend on `y % period` only.
fn table(rows: usize, period: usize) -> Vec<u32> {
    let one = text(period, 3);
    (0..rows).flat_map(|y| one[(y % period) * W..(y % period + 1) * W].to_vec()).collect()
}

fn chrome(rows: usize, tag: u32) -> Vec<u32> {
    (0..rows * W).map(|i| 0xFF00_0000 | mix((i / W) as u32, (i % W) as u32 / 4, tag) | 0x0040_4040).collect()
}

struct Screen {
    doc: Vec<u32>,
    header: Vec<u32>,
    footer: Vec<u32>,
    bar: usize,
    side: usize,
}

impl Screen {
    fn plain(doc: Vec<u32>) -> Screen {
        Screen { doc, header: Vec::new(), footer: Vec::new(), bar: 0, side: 0 }
    }

    fn chromed(doc: Vec<u32>, header: usize, footer: usize) -> Screen {
        Screen { doc, header: chrome(header, 0xA), footer: chrome(footer, 0xB), bar: 0, side: 0 }
    }

    fn with_bar(self, bar: usize) -> Screen {
        Screen { bar, ..self }
    }

    fn with_side(self, side: usize) -> Screen {
        Screen { side, ..self }
    }

    fn band(&self) -> usize {
        H - (self.header.len() + self.footer.len()) / W
    }

    fn frame(&self, top: usize) -> Vec<u32> {
        let band = self.band();
        let mut frame = self.header.clone();
        frame.extend_from_slice(&self.doc[top * W..(top + band) * W]);
        frame.extend_from_slice(&self.footer);
        let first = self.header.len() / W;
        for r in 0..band {
            for x in 0..self.bar {
                frame[(first + r) * W + W - self.bar + x] = scrollbar(r, x, band, top, self.doc.len() / W);
            }
            for x in 0..self.side {
                frame[(first + r) * W + x] = 0xFF00_0000 | mix(r as u32, x as u32, 77) & 0x00FF_FFFF | 0x0010_1010;
            }
        }
        frame
    }

    /// What stitching frames from `first` to `last` (tops) gives.
    fn expected(&self, first: usize, last: usize) -> Vec<u32> {
        let band = self.band();
        let mut image = self.header.clone();
        image.extend_from_slice(&self.doc[first * W..(last + band) * W]);
        image.extend_from_slice(&self.footer);
        image
    }
}

fn assert_image(got: &[u32], want: &[u32], what: &str) {
    let diff = got.iter().zip(want).position(|(a, b)| a != b);
    assert!(got.len() == want.len() && diff.is_none(), "{what}: {} rows against {} wanted, first difference at row {:?}", got.len() / W, want.len() / W, diff.map(|i| i / W));
}

fn scrollbar(r: usize, x: usize, band: usize, top: usize, doc_rows: usize) -> u32 {
    const ARROW: usize = 10;
    const THUMB: usize = 24;
    if r < ARROW || r >= band - ARROW {
        return if x.is_multiple_of(3) { 0xFF40_4050 } else { 0xFF80_8090 };
    }
    let room = band - 2 * ARROW - THUMB;
    let at = ARROW + top * room / (doc_rows - band);
    if (at..at + THUMB).contains(&r) { 0xFFA0_A0B0 } else { 0xFFE0_E0E0 }
}

fn crop(image: &[u32], keep: usize) -> Vec<u32> {
    image.chunks_exact(W).flat_map(|row| row[..keep].to_vec()).collect()
}

fn opaque(px: &[u32]) -> Vec<u32> {
    px.iter().map(|p| p | 0xFF00_0000).collect()
}

fn stitcher() -> Stitcher {
    Stitcher::new(W, H, 30_000)
}

fn walk(screen: &Screen, tops: &[usize]) -> (Stitcher, Vec<Outcome>) {
    let mut st = stitcher();
    let outcomes = tops.iter().map(|&t| st.push(&screen.frame(t), None)).collect();
    (st, outcomes)
}

#[test]
fn the_first_frame_seeds_and_the_same_frame_changes_nothing() {
    let screen = Screen::plain(text(600, 1));
    let mut st = stitcher();

    let first = st.push(&screen.frame(0), None);
    let again = st.push(&screen.frame(0), None);

    assert_eq!((first, again), (Outcome::Seeded, Outcome::Unchanged));
    assert_eq!(st.height(), H);
    assert_image(&st.image(), &opaque(&screen.frame(0)), "seed");
}

#[test]
fn steps_of_any_size_add_exactly_the_new_rows() {
    for step in [1, 2, 7, 33, 60, 80] {
        let screen = Screen::plain(text(900, 1));
        let tops: Vec<usize> = (0..).map(|i| i * step).take_while(|t| t + H <= 900).collect();

        let (st, outcomes) = walk(&screen, &tops);

        let last = *tops.last().unwrap();
        assert_image(&st.image(), &opaque(&screen.expected(0, last)), &format!("step {step}"));
        assert!(outcomes[1..].iter().all(|o| matches!(o, Outcome::Placed { shift, uncertain: false, .. } if *shift == step as i32)), "step {step}: {outcomes:?}");
    }
}

#[test]
fn sticky_header_and_footer_are_kept_once() {
    let screen = Screen::chromed(text(1200, 2), 20, 14);
    let tops = [0, 40, 80, 140, 200, 260, 330, 390];

    let (st, _) = walk(&screen, &tops);

    assert_eq!(st.sticky(), (20, 14));
    assert_image(&st.image(), &opaque(&screen.expected(0, 390)), "image");
}

#[test]
fn a_footer_found_after_the_first_step_is_cut_from_the_middle() {
    let screen = Screen::chromed(text(800, 2), 0, 10);

    let (st, _) = walk(&screen, &[0, 30, 60]);

    assert_image(&st.image(), &opaque(&screen.expected(0, 60)), "image");
}

#[test]
fn scrolling_back_up_does_not_duplicate() {
    let screen = Screen::chromed(text(1500, 4), 16, 0);

    let (st, outcomes) = walk(&screen, &[0, 60, 120, 180, 120, 60, 100, 180, 240]);

    assert_image(&st.image(), &opaque(&screen.expected(0, 240)), "image");
    assert!(matches!(outcomes[4], Outcome::Placed { shift: -60, added: 0, .. }));
    assert!(matches!(outcomes[7], Outcome::Placed { added: 0, .. }));
}

#[test]
fn scrolling_above_the_start_prepends() {
    let screen = Screen::chromed(text(1500, 5), 16, 12);

    let (st, outcomes) = walk(&screen, &[300, 350, 290, 230, 170, 230, 280, 330]);

    assert_image(&st.image(), &opaque(&screen.expected(170, 350)), &format!("{outcomes:?}"));
    assert!(matches!(outcomes[2], Outcome::Placed { shift: -60, added: 10, .. }), "{outcomes:?}");
}

#[test]
fn a_jump_past_the_overlap_is_lost_and_the_image_stays_good() {
    let screen = Screen::plain(text(1500, 6));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    st.push(&screen.frame(50), None);
    let before = st.image();

    let jumped = st.push(&screen.frame(600), None);
    let still = st.push(&screen.frame(610), None);

    assert_eq!((jumped, still), (Outcome::Lost, Outcome::Lost));
    assert_image(&st.image(), &before, "kept");
    let back = st.push(&screen.frame(100), None);
    assert!(matches!(back, Outcome::Placed { shift: 50, added: 50, .. }), "{back:?}");
    assert_image(&st.image(), &opaque(&screen.expected(0, 100)), "image");
}

#[test]
fn a_frame_inside_known_content_far_from_the_last_one_is_placed() {
    let screen = Screen::plain(text(1500, 6));
    let tops: Vec<usize> = (0..12).map(|i| i * 60).collect();
    let (mut st, _) = walk(&screen, &tops);

    let back = st.push(&screen.frame(30), None);

    assert!(matches!(back, Outcome::Placed { shift: -630, added: 0, .. }), "{back:?}");
    assert_image(&st.image(), &opaque(&screen.expected(0, 660)), "image");
}

#[test]
fn blank_rows_match_anywhere_so_they_prove_nothing() {
    let mut doc = text(900, 7);
    doc[300 * W..700 * W].fill(WHITE);
    let screen = Screen::plain(doc);
    let mut st = stitcher();
    st.push(&screen.frame(380), None);

    let blank = st.push(&screen.frame(420), None);

    assert_eq!(blank, Outcome::Unchanged, "two blank frames are the same frame");
    let blank_apart = st.push(&screen.frame(440), None);
    assert_eq!(blank_apart, Outcome::Unchanged);
}

#[test]
fn rows_that_match_nothing_do_not_sink_a_good_match() {
    let screen = Screen::plain(text(900, 8));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    let mut next = screen.frame(40);
    for y in 10..40 {
        for x in 0..W {
            next[y * W + x] = 0xFF00_0000 | mix(y as u32, x as u32, 99);
        }
    }

    let placed = st.push(&next, None);

    assert!(matches!(placed, Outcome::Placed { shift: 40, uncertain: false, .. }), "{placed:?}");
}

#[test]
fn identical_rows_are_a_guess_without_a_previous_step_and_right_with_one() {
    let screen = Screen::plain(table(1200, 24));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);

    let guess = st.push(&screen.frame(40), None);

    assert!(matches!(guess, Outcome::Placed { uncertain: true, .. }), "{guess:?}");
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    let known = st.push(&screen.frame(40), Some(40));
    assert!(matches!(known, Outcome::Placed { shift: 40, uncertain: false, .. }), "{known:?}");
    let next = st.push(&screen.frame(80), None);
    assert!(matches!(next, Outcome::Placed { shift: 40, uncertain: false, .. }), "the last step is the expectation: {next:?}");
}

#[test]
fn a_small_constantly_changing_patch_is_taken_over_in_place() {
    let screen = Screen::plain(text(600, 9));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    let mut blink = screen.frame(0);
    blink[50 * W + 10..50 * W + 20].fill(0xFFFF_0000);

    let outcome = st.push(&blink, None);

    assert_eq!(outcome, Outcome::Unchanged);
    assert_eq!(st.image()[50 * W + 10], 0xFFFF_0000, "what changed in place is kept");
    let moved = st.push(&screen.frame(40), None);
    assert!(matches!(moved, Outcome::Placed { shift: 40, uncertain: false, .. }), "{moved:?}");
}

#[test]
fn rows_rendered_a_little_differently_still_match() {
    let screen = Screen::plain(text(900, 10));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    let mut next = screen.frame(45);
    for (i, p) in next.iter_mut().enumerate() {
        let wobble = (mix(i as u32, 5, 5) % 9) as i32 - 4;
        let c = |shift: u32| ((((*p >> shift) & 255) as i32 + wobble).clamp(0, 255)) as u32;
        *p = 0xFF00_0000 | c(16) << 16 | c(8) << 8 | c(0);
    }

    let placed = st.push(&next, None);

    assert!(matches!(placed, Outcome::Placed { shift: 45, added: 45, .. }), "{placed:?}");
}

#[test]
fn the_height_limit_stops_growth() {
    let screen = Screen::plain(text(900, 11));
    let mut st = Stitcher::new(W, H, 200);
    st.push(&screen.frame(0), None);
    st.push(&screen.frame(60), None);

    let full = st.push(&screen.frame(120), None);

    assert_eq!(full, Outcome::Full);
    assert_eq!(st.height(), 200);
    assert_image(&st.image(), &opaque(&screen.expected(0, 120)[..200 * W]), "capped");
}

#[test]
fn uncertain_placements_show_as_amber_seams() {
    let screen = Screen::plain(table(1200, 24));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    st.push(&screen.frame(40), None);

    let seams = st.seams().to_vec();

    assert!(matches!(seams.as_slice(), [Seam { uncertain: true, .. }]), "{seams:?}");
}

#[test]
fn the_thumbnail_follows_the_image() {
    let screen = Screen::chromed(text(900, 12), 12, 10);
    let mut st = stitcher();
    let mut thumb = thumb::Thumb::new(W, W / 2);
    for top in [0, 40, 80, 120] {
        st.push(&screen.frame(top), None);
        thumb.update(&mut st);
    }

    let mut fresh = thumb::Thumb::new(W, W / 2);
    fresh.update(&mut st);

    assert_eq!(thumb.pixels(), fresh.pixels());
    assert_eq!((thumb.width(), thumb.rows()), (W / 2, st.height().div_ceil(2)));
}

#[test]
#[ignore = "timing, run in release"]
fn timing_for_a_large_region() {
    const BIG_W: usize = 1500;
    const BIG_H: usize = 1200;
    let page: Vec<u32> = {
        let one = text(4000, 13);
        (0..4000 * BIG_W).map(|i| one[(i / BIG_W) * W + (i % BIG_W) % W]).collect()
    };
    let frame = |top: usize, noise: bool| -> Vec<u32> {
        let mut f = page[top * BIG_W..(top + BIG_H) * BIG_W].to_vec();
        if noise {
            for (i, p) in f.iter_mut().enumerate() {
                *p = (*p & 0xFFFF_FFFE) ^ (mix(i as u32, 1, 2) & 1) | 0xFF00_0000;
            }
        }
        f
    };
    for noise in [false, true] {
        let mut st = Stitcher::new(BIG_W, BIG_H, 30_000);
        st.push(&frame(0, noise), None);
        let started = Instant::now();
        let mut placed = 0;
        for top in (700..2800).step_by(700) {
            placed += matches!(st.push(&frame(top, noise), None), Outcome::Placed { .. }) as u32;
        }
        let per = started.elapsed() / 3;
        println!("1500x1200 noise={noise}: {per:?} per frame, {placed} placed");
    }
}

#[test]
fn a_big_change_in_place_does_not_lock_a_header() {
    let screen = Screen::plain(text(900, 14));
    let mut st = stitcher();
    st.push(&screen.frame(0), None);
    let mut changed = screen.frame(0);
    changed[30 * W..].fill(0xFF33_6699);
    for (i, p) in changed[30 * W..].iter_mut().enumerate() {
        *p ^= (i as u32).wrapping_mul(2_654_435_761) & 0x0F_0F0F;
    }

    st.push(&changed, None);

    assert_eq!(st.sticky(), (0, 0));
}

#[test]
fn a_header_that_stops_staying_put_is_given_up() {
    let doc = text(1500, 15);
    let chromed = Screen::chromed(doc.clone(), 20, 0);
    let plain = Screen::plain(doc);
    let mut st = stitcher();
    st.push(&chromed.frame(100), None);
    st.push(&chromed.frame(140), None);
    assert_eq!(st.sticky().0, 20);

    let first = st.push(&plain.frame(160), None);
    let second = st.push(&plain.frame(200), None);

    assert!(matches!(first, Outcome::Placed { shift: 40, .. }), "{first:?}");
    assert!(matches!(second, Outcome::Placed { shift: 40, .. }), "{second:?}");
    assert_eq!(st.sticky().0, 0);
}

#[test]
fn a_frame_far_above_the_start_cannot_reach_past_itself() {
    let screen = Screen::chromed(text(1500, 16), 30, 20);
    let mut st = stitcher();
    st.push(&screen.frame(400), None);
    st.push(&screen.frame(440), None);

    let up = st.push(&screen.frame(370), None);

    assert!(matches!(up, Outcome::Placed { shift: -70, added: 30, .. }), "{up:?}");
}

#[test]
fn the_image_can_be_moved_out() {
    let screen = Screen::chromed(text(600, 17), 12, 10);
    let (st, _) = walk(&screen, &[0, 40, 80]);
    let copied = st.image();

    let moved = st.into_image();

    assert_image(&moved, &copied, "moved");
}

fn cropping() -> Stitcher {
    Stitcher::new(W, H, 30_000).crop_edges_up_to(16)
}

#[test]
fn a_scrollbar_is_left_out_of_the_image_and_the_content_stays_exact() {
    let screen = Screen::chromed(text(1200, 18), 16, 12).with_bar(12);
    let mut st = cropping();
    let tops = [0, 20, 40, 60, 80, 100, 120, 140, 160, 180, 200];

    let outcomes: Vec<Outcome> = tops.iter().map(|&t| st.push(&screen.frame(t), None)).collect();

    assert!(outcomes[1..].iter().all(|o| matches!(o, Outcome::Placed { shift: 20, uncertain: false, .. })), "{outcomes:?}");
    assert_eq!(st.cropped(), (0, 12));
    assert_eq!(st.output_width(), W - 12);
    let (rows, want) = (st.image(), crop(&screen.expected(0, 200), W - 12));
    assert_eq!(rows.len(), want.len());
    assert!(rows.iter().zip(&want).all(|(a, b)| (a ^ b) & 0xFF_FFFF == 0), "the content is pixel-identical");
}

#[test]
fn the_cropped_image_can_be_moved_out_too() {
    let screen = Screen::chromed(text(900, 19), 16, 12).with_bar(12);
    let mut st = cropping();
    for top in [0, 20, 40, 60, 80, 100] {
        st.push(&screen.frame(top), None);
    }
    let copied = st.image();

    let moved = st.into_image();

    assert_eq!(moved, copied);
}

#[test]
fn a_wide_static_band_does_not_disturb_matching_and_is_kept() {
    let screen = Screen::chromed(text(1200, 20), 16, 12).with_side(24);
    let mut st = cropping();
    let tops = [0, 20, 40, 60, 80, 100, 120];

    let outcomes: Vec<Outcome> = tops.iter().map(|&t| st.push(&screen.frame(t), None)).collect();

    assert!(outcomes[1..].iter().all(|o| matches!(o, Outcome::Placed { shift: 20, uncertain: false, .. })), "{outcomes:?}");
    assert_eq!(st.output_width(), W, "wider than a scrollbar: left in");
    let (rows, want) = (st.image(), screen.expected(0, 120));
    let content_differs = rows.chunks_exact(W).zip(want.chunks_exact(W)).any(|(a, b)| a[24..].iter().zip(&b[24..]).any(|(p, q)| (p ^ q) & 0xFF_FFFF != 0));
    assert!(!content_differs);
}

#[test]
fn blank_margins_are_not_mistaken_for_a_scrollbar() {
    let mut doc = text(1200, 21);
    for row in doc.chunks_exact_mut(W) {
        row[W - 10..].fill(WHITE);
    }
    let screen = Screen::chromed(doc, 16, 12);
    let mut st = cropping();

    for top in [0, 20, 40, 60, 80, 100, 120] {
        st.push(&screen.frame(top), None);
    }

    assert_eq!((st.cropped(), st.output_width()), ((0, 0), W));
}

#[test]
fn repeating_rows_beside_a_scrollbar_are_placed_by_the_expected_step() {
    let screen = Screen::chromed(table(2400, 24), 16, 12).with_bar(12);
    let mut st = cropping();
    let tops: Vec<usize> = (0..14).map(|i| i * 60).collect();

    let outcomes: Vec<Outcome> = tops.iter().enumerate().map(|(i, &t)| st.push(&screen.frame(t), (i > 0).then_some(60))).collect();

    assert!(outcomes[1..].iter().all(|o| matches!(o, Outcome::Placed { shift: 60, .. })), "{outcomes:?}");
    let (rows, want) = (st.image(), crop(&screen.expected(0, *tops.last().unwrap()), W - 12));
    assert_eq!(rows.len(), want.len());
    assert!(rows.iter().zip(&want).all(|(a, b)| (a ^ b) & 0xFF_FFFF == 0));
}
