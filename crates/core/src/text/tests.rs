use super::script::{DOUBTFUL, doubt, doubtful, pick, tidy};
use super::*;

fn word(text: &str, x: i32, y: i32, w: i32, h: i32) -> Word {
    Word { text: text.into(), rect: Rect { x, y, w, h } }
}

/// A line of `words` at height `y`, each 10 px a letter with a 6 px space.
fn line(y: i32, words: &[&str]) -> Line {
    let mut x = 10;
    let words = words
        .iter()
        .map(|t| {
            let w = 10 * t.chars().count() as i32;
            let out = word(t, x, y, w, 14);
            x += w + 6;
            out
        })
        .collect();
    Line { words }
}

#[test]
fn lines_join_words_with_spaces_tabs_or_nothing() {
    let spaced = line(0, &["send", "the", "invoice"]);
    let table = Line { words: vec![word("name", 0, 0, 40, 14), word("size", 120, 0, 40, 14)] };
    let japanese = Line { words: vec![word("設定", 0, 0, 28, 14), word("を", 30, 0, 14, 14), word("保存", 46, 0, 28, 14)] };
    let mixed = Line { words: vec![word("glint", 0, 0, 50, 14), word("を", 56, 0, 14, 14)] };

    assert_eq!(spaced.text(), "send the invoice");
    assert_eq!(table.text(), "name\tsize");
    assert_eq!(japanese.text(), "設定を保存");
    assert_eq!(mixed.text(), "glint を");
}

#[test]
fn pages_break_paragraphs_and_columns() {
    let page = Page {
        lines: vec![
            line(0, &["first", "line"]),
            line(18, &["second", "line"]),
            line(60, &["new", "paragraph"]),
            Line { words: vec![word("next", 400, 0, 40, 14), word("column", 446, 0, 60, 14)] },
        ],
    };

    let text = page.text();

    assert_eq!(text, "first line\nsecond line\n\nnew paragraph\n\nnext column");
    assert!(!page.is_empty());
    assert!(Page { lines: vec![Line { words: vec![word(" ", 0, 0, 4, 4)] }] }.is_empty());
}

#[test]
fn cells_of_one_row_read_left_to_right() {
    let page = Page {
        lines: vec![
            line(0, &["inbox"]),
            Line { words: vec![word("invoice", 60, 30, 70, 14), word("from", 136, 30, 40, 14)] },
            Line { words: vec![word("001", 10, 32, 30, 12)] },
            Line { words: vec![word("invoice", 60, 53, 70, 14), word("again", 136, 53, 50, 14)] },
            Line { words: vec![word("002", 10, 55, 30, 12)] },
        ],
    };

    let text = page.text();

    assert_eq!(text, "inbox\n\n001 invoice from\n002 invoice again");
    assert_eq!(page.rows().len(), 3);
}

#[test]
fn halves_of_repeated_lines_read_down_one_side_then_the_other_join_up() {
    let page = Page {
        lines: vec![
            Line { words: vec![word("same", 10, 0, 40, 14), word("row,", 56, 0, 40, 14)] },
            Line { words: vec![word("same", 10, 20, 40, 14), word("row,", 56, 20, 40, 14)] },
            Line { words: vec![word("again", 102, 0, 50, 14)] },
            Line { words: vec![word("again", 102, 20, 50, 14)] },
        ],
    };

    let text = page.text();

    assert_eq!(text, "same row, again\nsame row, again");
}

#[test]
fn columns_side_by_side_stay_apart() {
    let page = Page {
        lines: vec![
            line(0, &["left", "one"]),
            line(18, &["left", "two"]),
            Line { words: vec![word("right", 400, 0, 50, 14), word("one", 456, 0, 30, 14)] },
            Line { words: vec![word("right", 400, 18, 50, 14), word("two", 456, 18, 30, 14)] },
        ],
    };

    let text = page.text();

    assert_eq!(text, "left one\nleft two\n\nright one\nright two");
}

#[test]
fn columns_with_a_narrow_gutter_stay_apart() {
    let page = Page {
        lines: vec![
            Line { words: vec![word("left", 10, 0, 40, 14), word("one", 56, 0, 30, 14)] },
            Line { words: vec![word("left", 10, 18, 40, 14), word("two", 56, 18, 30, 14)] },
            Line { words: vec![word("right", 104, 0, 50, 14), word("one", 160, 0, 30, 14)] },
            Line { words: vec![word("right", 104, 18, 50, 14), word("two", 160, 18, 30, 14)] },
        ],
    };

    let text = page.text();

    assert_eq!(text, "left one\nleft two\n\nright one\nright two");
}

fn mono(x: i32, y: i32, h: i32, text: &str) -> Line {
    let words = text
        .split(' ')
        .scan(x, |at, t| {
            let w = word(t, *at, y, 10 * t.chars().count() as i32 - 2, h);
            *at += 10 * (t.chars().count() as i32 + 1);
            Some(w)
        })
        .collect();

    Line { words }
}

#[test]
fn tails_of_long_monospace_rows_rejoin_their_rows() {
    let head = mono(12, 90, 18, "copy text, drag over some text. no editor opens, you just get a notification,");
    let wrapped = mono(30, 110, 18, "your clipboard ready to paste");
    let second = mono(12, 130, 17, "then press ctrl+shift+c");
    let tail = mono(head.rect().right() + 12, 90, 13, "and the text is on");
    let more = mono(second.rect().right() + 12, 130, 14, "(or the new button next to copy)");
    let page = Page { lines: vec![head, wrapped, second, tail, more] };

    let text = page.text();

    assert_eq!(
        text,
        "copy text, drag over some text. no editor opens, you just get a notification, and the text is on\nyour clipboard ready to paste\nthen press ctrl+shift+c (or the new button next to copy)"
    );
}

#[test]
fn monospace_columns_a_few_cells_apart_stay_apart() {
    let (left_one, left_two) = (mono(12, 0, 16, "left column one"), mono(12, 20, 16, "left column two"));
    let gutter = left_one.rect().right() + 50;
    let page = Page { lines: vec![left_one, left_two, mono(gutter, 0, 16, "right column one"), mono(gutter, 20, 16, "right column two")] };

    let text = page.text();

    assert_eq!(text, "left column one\nleft column two\n\nright column one\nright column two");
}

#[test]
fn monospace_panes_two_or_three_cells_apart_stay_apart() {
    for cells in [2, 3] {
        let (left_one, left_two) = (mono(12, 0, 16, "left column one"), mono(12, 20, 16, "left column two"));
        let gutter = left_one.rect().right() + 10 * cells;
        let page = Page { lines: vec![left_one, left_two, mono(gutter, 0, 16, "right column one"), mono(gutter, 20, 16, "right column two")] };

        let text = page.text();

        assert_eq!(text, "left column one\nleft column two\n\nright column one\nright column two", "{cells} cells");
    }
}

#[test]
fn a_wide_table_gap_is_not_a_rows_space() {
    let page = Page {
        lines: vec![
            Line { words: vec![word("name", 0, 0, 40, 16), word("size", 120, 0, 40, 16)] },
            Line { words: vec![word("alpha", 0, 20, 50, 16), word("beta", 120, 20, 40, 16)] },
            mono(360, 0, 16, "right pane one"),
            mono(360, 20, 16, "right pane two"),
        ],
    };

    let text = page.text();

    assert_eq!(text, "name\tsize\nalpha\tbeta\n\nright pane one\nright pane two");
}

#[test]
fn keys_and_multi_word_values_stay_in_their_columns() {
    let keys = ["name", "version", "license"];
    let values = ["glint core", "1.2.3 beta", "MIT OR Apache"];
    let mut lines: Vec<Line> = keys.iter().enumerate().map(|(i, k)| mono(0, 20 * i as i32, 16, k)).collect();
    lines.extend(values.iter().enumerate().map(|(i, v)| mono(100, 20 * i as i32, 16, v)));

    let text = Page { lines }.text();

    assert_eq!(text, "name\nversion\nlicense\n\nglint core\n1.2.3 beta\nMIT OR Apache");
}

#[test]
fn small_proportional_columns_stay_apart() {
    let small = |y: i32, words: &[&str]| {
        let mut x = 10;
        let words = words
            .iter()
            .map(|t| {
                let w = 6 * t.chars().count() as i32;
                x += w + 6;
                word(t, x - w - 6, y, w, 10)
            })
            .collect();
        Line { words }
    };
    let left = small(0, &["left", "one", "two"]);
    let gutter = left.rect().right() + 12;
    let page = Page { lines: vec![left, small(14, &["left", "two", "one"]), Line { words: vec![word("right", gutter, 0, 30, 10), word("one", gutter + 36, 0, 18, 10)] }, Line { words: vec![word("right", gutter, 14, 30, 10), word("two", gutter + 36, 14, 18, 10)] }] };

    let text = page.text();

    assert_eq!(text, "left one two\nleft two one\n\nright one\nright two");
}

#[test]
fn ragged_monospace_panes_stay_apart() {
    for offsets in [&[0, 4][..], &[0, 3, 6][..]] {
        let left: Vec<Line> = (0..2).map(|i| mono(12, 20 * i, 16, if i == 0 { "left column one" } else { "left column two" })).collect();
        let gutter = left[0].rect().right() + 30;
        let mut lines = left;
        for (i, name) in ["right column one", "right column two"].iter().enumerate() {
            lines.push(mono(gutter + offsets[i % offsets.len()], 20 * i as i32, 16, name));
        }

        let text = Page { lines }.text();

        assert_eq!(text, "left column one\nleft column two\n\nright column one\nright column two", "{offsets:?}");
    }
}

#[test]
fn a_single_line_pane_beside_a_row_of_fewer_than_four_words_stays_apart() {
    let left = mono(12, 0, 16, "left column one");
    let gutter = left.rect().right() + 30;
    let page = Page { lines: vec![left, mono(gutter, 0, 16, "right pane")] };

    let text = page.text();

    assert_eq!(text, "left column one\n\nright pane");
}

#[test]
fn wide_spaced_rows_keep_a_two_cell_gutter() {
    let row = |y: i32, x: i32, words: &[&str]| Line {
        words: words.iter().enumerate().map(|(i, t)| word(t, x + 56 * i as i32, y, 40, 16)).collect(),
    };
    let (first, second) = (row(0, 0, &["aaaa", "bbbb", "cccc"]), row(20, 0, &["dddd", "eeee", "ffff"]));
    let gutter = first.rect().right() + 20;
    let page = Page { lines: vec![first, second, row(0, gutter, &["xxxx", "yyyy"]), row(20, gutter, &["zzzz", "wwww"])] };

    let text = page.text();

    assert_eq!(text, "aaaa bbbb cccc\ndddd eeee ffff\n\nxxxx yyyy\nzzzz wwww");
}

#[test]
fn a_dropped_symbol_leaves_a_long_rows_tail_on_its_row() {
    let head = mono(12, 11, 16, "first, once: open settings");
    let tail = mono(head.rect().right() + 28, 11, 13, "toolbar and add redact");
    let below = mono(12, 52, 15, "then try these, roughly in order:");
    let page = Page { lines: vec![head, below, tail] };

    let text = page.text();

    assert_eq!(text, "first, once: open settings toolbar and add redact\n\nthen try these, roughly in order:");
}

#[test]
fn panes_of_four_word_rows_stay_apart() {
    for (cells, offsets) in [(2, [0, 0]), (3, [0, 4]), (3, [0, 6])] {
        let left = [mono(12, 0, 16, "aaaa bbbb cccc dddd"), mono(12, 20, 16, "eeee ffff gggg hhhh")];
        let gutter = left[0].rect().right() + 10 * cells;
        let right = [mono(gutter + offsets[0], 0, 16, "wwww xxxx yyyy zzzz"), mono(gutter + offsets[1], 20, 16, "iiii jjjj kkkk llll")];
        let page = Page { lines: left.into_iter().chain(right).collect() };

        let text = page.text();

        assert_eq!(text, "aaaa bbbb cccc dddd\neeee ffff gggg hhhh\n\nwwww xxxx yyyy zzzz\niiii jjjj kkkk llll", "{cells} cells, {offsets:?}");
    }
}

#[test]
fn rows_of_short_words_still_take_a_space_wide_neighbour() {
    let right = Line { words: vec![word("same", 112, 155, 35, 9), word("as", 156, 155, 17, 9), word("above,", 183, 152, 52, 15)] };
    let left = Line { words: vec![word("qr", 30, 155, 18, 12), word("code:", 57, 152, 42, 12)] };

    let text = Page { lines: vec![right, left] }.text();

    assert_eq!(text, "qr code: same as above,");
}

#[test]
fn multi_word_table_cells_read_as_one_row_with_a_tab() {
    let cells = |y: i32, words: Vec<Word>, price: &str| [Line { words }, Line { words: vec![word(price, 300, y, 30, 16)] }];
    let first = cells(0, vec![word("Quarterly", 0, 0, 90, 16), word("sales", 100, 0, 50, 16), word("report", 160, 0, 60, 16)], "$40");
    let second = cells(20, vec![word("Annual", 0, 20, 60, 16), word("tax", 70, 20, 30, 16), word("filing", 110, 20, 60, 16)], "$90");

    let text = Page { lines: first.into_iter().chain(second).collect() }.text();

    assert_eq!(text, "Quarterly sales report\t$40\nAnnual tax filing\t$90");
}

#[test]
fn a_title_bar_and_its_clock_read_as_one_row_with_a_tab() {
    let title = mono(0, 0, 16, "My Terminal Window Title Here");
    let clock = Line { words: vec![word("12:45", 400, 0, 50, 16)] };

    let text = Page { lines: vec![title, clock] }.text();

    assert_eq!(text, "My Terminal Window Title Here\t12:45");
}

#[test]
fn small_pictures_are_read_enlarged_in_one_pass() {
    let plan = passes(1200, 800, 10_000);

    assert_eq!(plan, [Pass { crop: Rect { x: 0, y: 0, w: 1200, h: 800 }, scale: 2 }]);
    assert_eq!(passes(3840, 2160, 10_000)[0].scale, 1, "a 4k screen is big enough as it is");
    assert!(passes(0, 10, 10_000).is_empty());
}

#[test]
fn tall_pictures_are_read_in_overlapping_bands() {
    let enlarged = passes(1000, 6000, 10_000);
    let long = passes(1200, 30_000, 10_000);

    for (plan, h, scale) in [(&enlarged, 6000, 2_u32), (&long, 30_000, 1)] {
        assert!(plan.len() > 1);
        assert!(plan.iter().all(|p| p.scale == scale && p.crop.x == 0));
        assert!(plan.iter().all(|p| (p.crop.w * scale as i32) as i64 * (p.crop.h * scale as i32) as i64 <= PASS_PIXELS));
        assert!(plan.iter().all(|p| p.crop.h * scale as i32 <= 10_000));
        assert_eq!(plan[0].crop.y, 0);
        assert_eq!(plan.last().unwrap().crop.bottom(), h);
        for pair in plan.windows(2) {
            assert_eq!(pair[0].crop.bottom() - pair[1].crop.y, OVERLAP, "neighbours overlap");
        }
    }
}

#[test]
fn merged_passes_keep_each_line_once_in_picture_pixels() {
    let top = Pass { crop: Rect { x: 0, y: 0, w: 400, h: 1000 }, scale: 2 };
    let bottom = Pass { crop: Rect { x: 0, y: 1000 - OVERLAP, w: 400, h: 1000 }, scale: 2 };
    let page = |lines: Vec<Line>| Page { lines };
    let at = |y: i32, t: &str| Line { words: vec![word(t, 20, y, 100, 28)] };
    let read = vec![
        (top, page(vec![at(100, "early"), at(2 * (1000 - OVERLAP + 10), "shared"), at(1960, "cut")])),
        (bottom, page(vec![at(20, "shared"), at(2 * (OVERLAP - 20), "cut"), at(1000, "late")])),
    ];

    let merged = merge(read);

    let texts: Vec<String> = merged.lines.iter().map(Line::text).collect();
    assert_eq!(texts, ["early", "shared", "cut", "late"]);
    assert_eq!(merged.lines[0].rect(), Rect { x: 10, y: 50, w: 50, h: 14 });
    assert_eq!(merged.lines[3].rect().y, 1000 - OVERLAP + 500);
}

#[test]
fn enlarging_keeps_flat_colour_and_edges() {
    let px = vec![0xFF20_4060; 6];
    let edge = [0xFF00_0000, 0xFF00_0000, 0xFFFF_FFFF, 0xFFFF_FFFF];

    let flat = enlarge(&px, 3, 2, 2);
    let step = enlarge(&edge, 4, 1, 2);

    assert_eq!(flat.len(), 24);
    assert!(flat.iter().all(|v| *v == grey(0xFF20_4060)));
    assert_eq!(enlarge(&px, 3, 2, 1), vec![grey(0xFF20_4060); 6]);
    assert_eq!((step[0], step[7]), (0, 0xFF));
    assert!(step[..8].windows(2).all(|p| p[0] <= p[1]), "no ringing worth seeing");
}

#[test]
fn cut_out_parts_read_as_white() {
    assert_eq!(on_white(0x0012_3456), 0xFFFF_FFFF);
    assert_eq!(on_white(0xFF12_3456), 0xFF12_3456);
    assert_eq!(on_white(0x8000_0000), 0xFF7F_7F7F, "half-covered black is grey");
}

#[test]
fn tiny_engine_limits_still_plan() {
    let plan = passes(150, 200, 300);

    assert!(!plan.is_empty());
    assert!(plan.iter().all(|p| p.crop.h * p.scale as i32 <= 322));
}

#[test]
fn lookalikes_go_back_to_the_lines_script() {
    let mut latin = line(0, &["Send", "the", "invoice", "Ьу", "Friday", "tо"]);
    let mut russian = line(0, &["Настрoйки", "сохранены"]);
    let mut words = line(0, &["Открой", "Settings"]);

    tidy(&mut latin);
    tidy(&mut russian);
    tidy(&mut words);

    assert_eq!(latin.text(), "Send the invoice by Friday to");
    assert_eq!(russian.text(), "Настройки сохранены");
    assert_eq!(words.text(), "Открой Settings", "a mixed line keeps both");
    let mut compounds = line(0, &["Telegram-канал", "and", "iOS-версия", "is", "here", "с", "Ьу", "Friday"]);
    tidy(&mut compounds);
    assert_eq!(compounds.text(), "Telegram-канал and iOS-версия is here с by Friday", "each run of letters keeps its script");
}

#[test]
fn lookalike_soup_reads_doubtful() {
    let soup = line(0, &["HaapoiKH", "coxpaHeHbl", "B", "nanKY'", "AOKYMeHTOB"]);
    let sentence = line(0, &["Settings", "saved", "to", "C:\\Users\\alex\\Documents"]);
    let version = line(0, &["glint", "0.6.0", "for", "Windows"]);

    assert!(doubt(&soup) >= DOUBTFUL, "{}", doubt(&soup));
    assert!(doubt(&sentence) < 0.1, "{}", doubt(&sentence));
    assert_eq!(doubt(&version), 0.0);
    assert_eq!(doubt(&line(0, &["it's", "don't"])), 0.0);
    assert!(doubtful(&Page { lines: vec![sentence.clone(), soup.clone()] }));
    assert!(!doubtful(&Page { lines: vec![sentence] }));
}

#[test]
fn picking_keeps_each_lines_likelier_reading() {
    let english = Page { lines: vec![line(0, &["Send", "the", "invoice"]), line(18, &["HaapoiKH", "coxpaHeHbl"])] };
    let russian = Page {
        lines: vec![line(0, &["Send", "the", "invоice"]), line(18, &["Настройки", "сохранены"]), line(36, &["новая", "строка"])],
    };

    let picked = pick(vec![english, russian]);

    assert_eq!(picked.text(), "Send the invoice\nНастройки сохранены\nновая строка");
}
