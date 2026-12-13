use qrcode::{Color, QrCode};

use super::*;
use crate::text::{Line, Word};

const LIGHT: u32 = 0xFFF4_F4F4;
const DARK: u32 = 0xFF1A_1A1E;

struct Canvas {
    px: Vec<u32>,
    w: u32,
    h: u32,
}

impl Canvas {
    fn new(w: u32, h: u32, back: u32) -> Canvas {
        Canvas { px: vec![back; (w * h) as usize], w, h }
    }

    /// `data` as a code at (x, y), `module` pixels a module, inside its quiet zone; its rect.
    fn code(&mut self, data: &[u8], (x, y): (u32, u32), module: u32, ink: u32) -> Rect {
        let code = QrCode::new(data).unwrap();
        let side = code.width() as u32;
        for (i, c) in code.to_colors().into_iter().enumerate() {
            if c != Color::Dark {
                continue;
            }
            let (cx, cy) = (x + (i as u32 % side) * module, y + (i as u32 / side) * module);
            for dy in 0..module {
                let row = ((cy + dy) * self.w + cx) as usize;
                self.px[row..row + module as usize].fill(ink);
            }
        }
        Rect { x: x as i32, y: y as i32, w: (side * module) as i32, h: (side * module) as i32 }
    }

    fn find(&self) -> Vec<Code> {
        find(&self.px, self.w, self.h)
    }
}

/// Within a module and a pixel of each other: where a code's corners are is estimated.
fn near(a: Rect, b: Rect, module: i32) -> bool {
    let off = [a.x - b.x, a.y - b.y, a.right() - b.right(), a.bottom() - b.bottom()];
    off.iter().all(|d| d.abs() <= module + 1)
}

#[test]
fn reads_a_code_and_where_it_is() {
    let mut canvas = Canvas::new(400, 300, LIGHT);
    let at = canvas.code(b"https://example.com/glint?ref=qr", (60, 40), 5, DARK);

    let codes = canvas.find();

    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].text, "https://example.com/glint?ref=qr");
    assert!(near(codes[0].rect, at, 5), "{:?} vs {at:?}", codes[0].rect);
}

#[test]
fn reads_light_codes_on_dark() {
    let mut canvas = Canvas::new(300, 300, DARK);
    canvas.code(b"WIFI:T:WPA;S:glint;P:secret;;", (40, 40), 4, LIGHT);

    let codes = canvas.find();

    assert_eq!(codes.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["WIFI:T:WPA;S:glint;P:secret;;"]);
}

#[test]
fn reads_codes_drawn_a_pixel_or_two_a_module() {
    for module in [1, 2] {
        let mut canvas = Canvas::new(200, 160, LIGHT);
        canvas.code(b"small", (30, 30), module, DARK);

        let codes = canvas.find();

        assert_eq!(codes.len(), 1, "{module} px a module");
        assert_eq!(codes[0].text, "small");
    }
}

#[test]
fn reads_every_code_top_to_bottom() {
    let mut canvas = Canvas::new(500, 520, LIGHT);
    canvas.code(b"second", (260, 280), 4, DARK);
    canvas.code(b"first", (40, 30), 4, DARK);

    let codes = canvas.find();

    assert_eq!(codes.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["first", "second"]);
}

#[test]
fn bytes_that_are_not_utf8_read_as_latin1() {
    let mut canvas = Canvas::new(300, 300, LIGHT);
    canvas.code(&[0x63, 0x61, 0x66, 0xE9], (40, 40), 4, DARK);

    let codes = canvas.find();

    assert_eq!(codes[0].text, "café");
}

#[test]
fn a_picture_without_codes_has_none() {
    let mut canvas = Canvas::new(320, 200, LIGHT);
    for (i, p) in canvas.px.iter_mut().enumerate() {
        if (i % 320 / 7 + i / 320 / 5) % 3 == 0 {
            *p = DARK;
        }
    }

    assert!(canvas.find().is_empty());
    assert!(find(&[], 0, 0).is_empty());
}

fn words(at: &[(i32, i32)]) -> Page {
    let words = at.iter().map(|&(x, y)| Word { text: "word".into(), rect: Rect { x, y, w: 40, h: 14 } }).collect();
    Page { lines: vec![Line { words }] }
}

#[test]
fn a_picture_of_a_code_gives_its_contents_and_a_page_with_one_its_text() {
    let code = |x, y, side| Code { text: "https://example.com".into(), rect: Rect { x, y, w: side, h: side } };

    let alone = found(vec![code(10, 10, 180)], &Page::default(), (200, 200));
    let captioned = found(vec![code(10, 10, 120)], &words(&[(20, 170)]), (200, 200));
    let inside = found(vec![code(400, 300, 100)], &words(&[(420, 320)]), (1600, 900));
    let page = found(vec![code(1400, 700, 100)], &words(&[(20, 20), (80, 20)]), (1600, 900));
    let text = found(Vec::new(), &words(&[(20, 20)]), (200, 200));

    assert_eq!(alone, Found::Codes(vec!["https://example.com".into()]));
    assert_eq!(captioned, Found::Codes(vec!["https://example.com".into()]), "most of it is the code");
    assert_eq!(inside, Found::Codes(vec!["https://example.com".into()]), "the only words are the code's");
    assert_eq!(page, Found::Text { text: "word word".into(), codes: vec!["https://example.com".into()] });
    assert_eq!(text, Found::Text { text: "word".into(), codes: Vec::new() });
    assert_eq!(found(Vec::new(), &Page::default(), (200, 200)), Found::Nothing);
    assert!(mostly(&[code(10, 10, 100)], (200, 200)));
    assert!(!mostly(&[code(10, 10, 100)], (1600, 900)));
    assert!(!mostly(&[], (200, 200)));
}
