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
