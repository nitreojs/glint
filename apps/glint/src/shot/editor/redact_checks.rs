//! The redact tool: headless, driving the editor like the picker does. The ignored test reads
//! real text with Windows' engine.

use glint_core::text::sensitive::{Kind, Match};
use glint_shell::gfx::Painter;

use super::*;

const MASK_RGB: u32 = 0x000E_0E12;

fn editor() -> Editor {
    Editor::new(Rect { x: 0, y: 0, w: 400, h: 300 }, None, vec![Rect { x: 0, y: 0, w: 1920, h: 1080 }], 1.0)
}

fn white() -> Dib {
    let mut bright = Dib::new(1920, 1080).unwrap();
    bright.pixels_mut().fill(0xFFFF_FFFF);
    bright
}

fn found(kind: Kind, x: i32, y: i32) -> Match {
    Match { kind, text: String::new(), rect: Rect { x, y, w: 120, h: 18 } }
}

fn masks(ed: &Editor) -> Vec<(Rect, Option<Kind>, bool)> {
    ed.marks
        .iter()
        .filter_map(|m| match m {
            Mark::Mask { rect, kind, off } => Some((*rect, *kind, *off)),
            _ => None,
        })
        .collect()
}

fn choose(ed: &mut Editor, bright: &Dib, painter: &Painter) -> super::redact::Reading {
    ed.key(0x4B, false, false);
    ed.take_redact_request(bright, painter).expect("choosing the tool asks for a reading")
}

fn drag(ed: &mut Editor, from: (i32, i32), to: (i32, i32)) {
    ed.mouse_down(from, 0);
    ed.mouse_move(to);
    ed.mouse_up(to);
    ed.last_click = None;
}

fn click(ed: &mut Editor, p: (i32, i32)) {
    ed.mouse_down(p, 0);
    ed.mouse_up(p);
    ed.last_click = None;
}

fn mask_at(ed: &mut Editor, bright: &Dib, painter: &Painter, (x, y): (i32, i32)) -> bool {
    let (px, rect, _) = ed.pixels(bright, painter).unwrap();

    px[((y - rect.y) * rect.w + x - rect.x) as usize] & 0x00FF_FFFF == MASK_RGB
}

#[test]
fn choosing_the_tool_reads_the_shot_once_and_masks_what_is_found() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    ed.sel = Rect { x: 20, y: 30, w: 360, h: 240 };

    let reading = choose(&mut ed, &bright, &painter);

    assert_eq!(reading.rect, ed.sel);
    assert_eq!(reading.pixels.len(), 360 * 240);
    assert_eq!(ed.redact_pill().as_deref(), Some("reading text…"));
    assert!(ed.take_redact_request(&bright, &painter).is_none(), "once");

    let found = vec![found(Kind::Email, 40, 50), found(Kind::Email, 40, 90), found(Kind::Token, 40, 130)];
    let event = ed.set_redaction(reading.id, Ok(found));

    assert!(matches!(event, Event::Repaint));
    assert_eq!(
        masks(&ed),
        [
            (Rect { x: 60, y: 80, w: 120, h: 18 }, Some(Kind::Email), false),
            (Rect { x: 60, y: 120, w: 120, h: 18 }, Some(Kind::Email), false),
            (Rect { x: 60, y: 160, w: 120, h: 18 }, Some(Kind::Token), false),
        ],
        "in the shot's own pixels, offset to the screen"
    );
    assert_eq!(ed.redact_pill().as_deref(), Some("hid 2 emails and a token · click one to keep it"));
    ed.undo();
    assert!(ed.marks.is_empty(), "one undo step");
    ed.redo();
    assert_eq!(masks(&ed).len(), 3);
}

#[test]
fn suggestions_outside_the_selection_are_clipped_to_it() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);

    ed.set_redaction(reading.id, Ok(vec![found(Kind::Ip, 330, 50), found(Kind::Ip, 900, 50)]));

    assert_eq!(masks(&ed), [(Rect { x: 330, y: 50, w: 70, h: 18 }, Some(Kind::Ip), false)]);
}

#[test]
fn a_click_turns_a_suggestion_off_and_on_and_the_picture_follows() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Phone, 100, 100)]));
    assert!(mask_at(&mut ed, &bright, &painter, (150, 110)), "opaque in the picture");

    click(&mut ed, (150, 110));

    assert_eq!(masks(&ed), [(Rect { x: 100, y: 100, w: 120, h: 18 }, Some(Kind::Phone), true)]);
    assert!(!mask_at(&mut ed, &bright, &painter, (150, 110)), "left out of the picture");
    click(&mut ed, (150, 110));
    assert!(!masks(&ed)[0].2);
    assert!(mask_at(&mut ed, &bright, &painter, (150, 110)));
    ed.undo();
    assert!(masks(&ed)[0].2, "each click is an undo step");
}

#[test]
fn masks_sit_above_blur_and_pixelate_and_every_other_shape() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 100, 100)]));
    let area = Rect { x: 90, y: 90, w: 150, h: 40 };
    ed.marks.push(Mark::Pixelate { rect: area, block: 12.0 });
    ed.marks.push(Mark::Blur { rect: area, radius: 8.0 });
    ed.marks.push(Mark::Rectangle { rect: area, color: PALETTE[0], width: 40.0 });
    ed.touch();

    assert!(mask_at(&mut ed, &bright, &painter, (150, 110)));
    assert!(mask_at(&mut ed, &bright, &painter, (104, 104)));
}

#[test]
fn a_mask_hides_what_a_grab_copied_from_under_it() {
    let (mut bright, painter) = (white(), Painter::new().unwrap());
    bright.pixels_mut()[110 * 1920 + 150] = 0xFF11_2233;
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 100, 100)]));
    ed.marks.insert(0, Mark::Grab { src: Rect { x: 100, y: 100, w: 120, h: 18 }, rect: Rect { x: 200, y: 200, w: 120, h: 18 } });
    ed.touch();

    let (px, rect, _) = ed.pixels(&bright, &painter).unwrap();

    assert_eq!(px[((110 - rect.y) * rect.w + 150) as usize] & 0x00FF_FFFF, MASK_RGB);
    assert_ne!(px[((210 - rect.y) * rect.w + 250) as usize] & 0x00FF_FFFF, 0x00FF_FFFF, "the grab itself is still there");
}

#[test]
fn rereading_suggests_only_what_is_not_covered_yet() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 100, 100)]));
    click(&mut ed, (150, 110));

    ed.key(0x4B, false, false);
    ed.key(0x4B, false, false);
    let reading = ed.take_redact_request(&bright, &painter).expect("chosen again, read again");
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 102, 101), found(Kind::Token, 100, 200)]));

    let kinds: Vec<_> = masks(&ed).iter().map(|m| (m.1, m.2)).collect();
    assert_eq!(kinds, [(Some(Kind::Email), true), (Some(Kind::Token), false)], "the one turned off stays as it was");
    assert_eq!(ed.redact_pill().as_deref(), Some("hid a token · click one to keep it"));

    let reading = {
        ed.key(0x4B, false, false);
        ed.key(0x4B, false, false);
        ed.take_redact_request(&bright, &painter).unwrap()
    };
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Token, 100, 200)]));
    assert_eq!(masks(&ed).len(), 2);
    assert_eq!(ed.redact_pill().as_deref(), Some("nothing new to hide · drag to hide something"));
}

#[test]
fn nothing_found_and_no_engine_are_said_and_the_tool_still_masks_by_hand() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);

    ed.set_redaction(reading.id, Ok(Vec::new()));

    assert_eq!(ed.redact_pill().as_deref(), Some("nothing sensitive found · drag to hide something"));
    assert!(ed.marks.is_empty() && ed.history.is_empty(), "no empty undo step");
    ed.key(0x4B, false, false);
    ed.key(0x4B, false, false);
    let reading = ed.take_redact_request(&bright, &painter).unwrap();
    ed.set_redaction(reading.id, Err("add a text recognition language in windows settings".into()));
    assert_eq!(
        ed.redact_pill().as_deref(),
        Some("add a text recognition language in windows settings · drag to hide something")
    );

    drag(&mut ed, (50, 50), (150, 80));

    assert_eq!(masks(&ed), [(Rect { x: 50, y: 50, w: 100, h: 30 }, None, false)]);
}

#[test]
fn an_answer_for_an_older_reading_is_ignored() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let first = choose(&mut ed, &bright, &painter);
    ed.sel = Rect { x: 0, y: 0, w: 300, h: 200 };
    ed.key(0x4B, false, false);
    ed.key(0x4B, false, false);
    let second = ed.take_redact_request(&bright, &painter).unwrap();

    let stale = ed.set_redaction(first.id, Ok(vec![found(Kind::Email, 10, 10)]));

    assert!(matches!(stale, Event::None) && ed.marks.is_empty());
    ed.set_redaction(second.id, Ok(vec![found(Kind::Email, 10, 10)]));
    assert_eq!(masks(&ed).len(), 1);
}

#[test]
fn hand_made_masks_click_cover_move_resize_and_delete_like_other_areas() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let client = Rect { x: 58, y: 80, w: 184, h: 112 };
    ed.set_windows(vec![(Rect { x: 50, y: 50, w: 200, h: 150 }, Some(client))]);
    choose(&mut ed, &bright, &painter);
    ed.mouse_move((100, 100));
    assert_eq!(ed.pick, Some(client), "the tool highlights what a click would cover");

    click(&mut ed, (100, 100));
    assert_eq!(masks(&ed), [(client, None, false)]);
    assert!(mask_at(&mut ed, &bright, &painter, (100, 100)));

    ed.mouse_down((100, 100), 0);
    ed.mouse_move((130, 110));
    ed.mouse_up((130, 110));
    assert_eq!(masks(&ed)[0].0, Rect { x: 88, y: 90, w: 184, h: 112 }, "a drag on it moves it");
    assert!(!masks(&ed)[0].2, "and doesn't switch it off");

    let corner = (88 + 184, 90 + 112);
    ed.mouse_down(corner, 0);
    ed.mouse_move((corner.0 + 20, corner.1 + 10));
    ed.mouse_up((corner.0 + 20, corner.1 + 10));
    assert_eq!(masks(&ed)[0].0, Rect { x: 88, y: 90, w: 204, h: 122 }, "a corner resizes it");

    ed.right_click((150, 150));
    assert!(ed.marks.is_empty(), "right-click deletes it");
}

#[test]
fn the_tool_has_its_key_and_hides_nothing_when_left() {
    let ed = editor();

    assert_eq!(ed.tool_for_key(0x4B), Some(Tool::Redact));
    assert_eq!(ed.tip(Item::Tool(Tool::Redact)).unwrap(), "hide sensitive text  ·  K  ·  click a mask to keep it");
}

#[test]
fn old_configs_without_the_tool_keep_working() {
    let slots: Vec<Slot> = glint_core::config::toolbar::tidy((0..12).map(Slot::Tool));
    let mut ed = editor();
    ed.slots = slots;

    assert_eq!(ed.tool_for_key(0x4B), None, "a toolbar saved before the tool doesn't grow it");
}

fn tick_pill(ed: &mut Editor) -> Option<String> {
    ed.tick();

    ed.redact_pill()
}

#[test]
fn a_wanted_read_waits_for_the_host_and_is_never_left_hanging() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();

    ed.key(0x4B, false, false);

    assert!(ed.wants_redact_read(), "asked for, not taken yet");
    assert_eq!(ed.redact_pill().as_deref(), Some("reading text…"));
    ed.decline_redaction("couldn't capture the screen");
    assert!(!ed.wants_redact_read());
    assert_eq!(ed.redact_pill().as_deref(), Some("couldn't capture the screen · drag to hide something"));
    ed.key(0x4B, false, false);
    ed.key(0x4B, false, false);
    assert!(ed.take_redact_request(&bright, &painter).is_some());
    assert!(!ed.wants_redact_read());
}

#[test]
fn choosing_the_tool_again_reuses_a_read_of_the_same_part() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let first = choose(&mut ed, &bright, &painter);

    ed.key(0x4B, false, false);
    ed.key(0x4B, false, false);

    assert!(ed.take_redact_request(&bright, &painter).is_none(), "the running read answers for it");
    assert_eq!(ed.redact_pill().as_deref(), Some("reading text…"));
    ed.set_redaction(first.id, Ok(vec![found(Kind::Email, 10, 10)]));
    assert_eq!(masks(&ed).len(), 1);

    ed.key(0x4B, false, false);
    let again = choose(&mut ed, &bright, &painter);
    ed.sel = Rect { x: 10, y: 10, w: 200, h: 100 };
    ed.key(0x4B, false, false);
    ed.key(0x4B, false, false);
    let other = ed.take_redact_request(&bright, &painter).expect("another part is another read");
    assert_ne!(again.id, other.id);
}

#[test]
fn a_read_that_never_answers_is_given_up_and_stops_outranking_the_hints() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    assert!(ed.redact_due().is_some(), "the editor asks for a tick to give up on it");

    ed.give_up_waiting();

    assert_eq!(tick_pill(&mut ed).as_deref(), Some("couldn't read the text · drag to hide something"));
    assert!(matches!(ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 10, 10)])), Event::None), "a late answer is dropped");
    assert!(ed.marks.is_empty());
    assert!(ed.redact_due().is_some_and(|d| d <= Duration::from_millis(4500)), "and its notice goes by itself");
}

#[test]
fn finishing_waits_for_the_read_and_ships_the_masks() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    for key in [(0x0D, false), (0x43, true), (0x53, true), (0x55, true)] {
        let mut ed = editor();
        let reading = choose(&mut ed, &bright, &painter);

        let waiting = ed.key(key.0, key.1, false);

        assert!(matches!(waiting, Event::Repaint), "{key:?} waits");
        assert_eq!(ed.redact_pill().as_deref(), Some("reading text…"));
        let done = ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 100, 100)]));
        assert!(matches!(done, Event::Finish(_)), "{key:?} goes on once the read is in");
        assert!(mask_at(&mut ed, &bright, &painter, (150, 110)), "with the masks in the picture");
    }
}

#[test]
fn finishing_waits_for_every_output_button() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    for item in [Item::Copy, Item::Save, Item::Upload, Item::Pin, Item::Done] {
        let mut ed = editor();
        let reading = choose(&mut ed, &bright, &painter);

        assert!(matches!(ed.activate(item), Event::Repaint), "{item:?} waits");

        assert!(matches!(ed.set_redaction(reading.id, Ok(Vec::new())), Event::Finish(_)), "{item:?} goes on");
    }
}

#[test]
fn a_failed_read_does_not_finish_the_shot_and_enter_works_again_after() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    ed.key(0x0D, false, false);

    let failed = ed.set_redaction(reading.id, Err("couldn't read the text".into()));

    assert!(matches!(failed, Event::Repaint), "no unmasked shot goes out");
    assert_eq!(ed.redact_pill().as_deref(), Some("couldn't read the text · not finished, drag to hide something"));
    assert!(matches!(ed.key(0x0D, false, false), Event::Finish(Output::Default)), "Enter again finishes");

    let reading = {
        ed.key(0x4B, false, false);
        ed.key(0x4B, false, false);
        ed.take_redact_request(&bright, &painter).unwrap()
    };
    ed.key(0x0D, false, false);
    ed.give_up_waiting();
    assert!(matches!(ed.tick(), Event::Repaint));
    assert_eq!(ed.redact_pill().as_deref(), Some("couldn't read the text · not finished, drag to hide something"));
    assert!(matches!(ed.set_redaction(reading.id, Ok(Vec::new())), Event::None));
}

#[test]
fn escape_still_cancels_while_reading() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    choose(&mut ed, &bright, &painter);
    ed.key(0x0D, false, false);

    assert!(matches!(ed.key(0x1B, false, false), Event::Cancel));
}

#[test]
fn masks_take_the_click_over_the_marks_drawn_under_them() {
    let mut ed = editor();
    ed.marks.push(Mark::Rectangle { rect: Rect { x: 90, y: 90, w: 100, h: 60 }, color: PALETTE[0], width: 40.0 });
    ed.marks.push(Mark::Mask { rect: Rect { x: 100, y: 100, w: 50, h: 20 }, kind: None, off: false });
    ed.marks.push(Mark::Rectangle { rect: Rect { x: 95, y: 95, w: 100, h: 60 }, color: PALETTE[0], width: 40.0 });

    assert_eq!(ed.mark_at((120.0, 110.0), true), Some(1));
    assert_eq!(ed.mark_at((120.0, 110.0), false), Some(1));
    assert_eq!(ed.mark_at((180.0, 140.0), true), Some(2), "off the mask the shapes are theirs");
}

#[test]
fn a_mask_is_opaque_to_its_corner_pixels() {
    let (bright, painter) = (white(), Painter::new().unwrap());
    let mut ed = editor();
    let reading = choose(&mut ed, &bright, &painter);
    ed.set_redaction(reading.id, Ok(vec![found(Kind::Email, 100, 100)]));
    let (px, rect, _) = ed.pixels(&bright, &painter).unwrap();

    for (x, y) in [(100, 100), (219, 100), (100, 117), (219, 117)] {
        let p = px[((y - rect.y) * rect.w + x - rect.x) as usize];
        let grey = ((p >> 16 & 0xFF) + (p >> 8 & 0xFF) + (p & 0xFF)) / 3;
        assert!(grey < 60, "({x}, {y}) shows {p:#x}");
    }
}

fn pixels_of(ed: &mut Editor, bright: &Dib, painter: &Painter) -> (Vec<u32>, Rect) {
    let (px, rect, _) = ed.pixels(bright, painter).unwrap();

    (px, rect)
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test --release -p glint -- --ignored redact_real"]
fn redact_real_text_read_by_windows_is_masked_and_stays_unreadable() {
    let painter = Painter::new().unwrap();
    let font = painter.font(15.0).unwrap();
    let lines = [
        "Send the invoice to billing@example.com by Friday",
        "Settings saved to C:\\Users\\alex\\Documents\\report.docx",
        "Connected to 192.168.1.20:8080 as admin",
        "key ghp_0123456789abcdefghijABCDEFGHIJ0123456789 expires soon",
        "This ordinary sentence stays completely visible",
    ];
    let (w, h) = (760, 190);
    let mut bright = Dib::new(w, h).unwrap();
    bright.pixels_mut().fill(0xFFFF_FFFF);
    painter
        .draw(&bright, |c| {
            for (i, line) in lines.iter().enumerate() {
                let ink = glint_shell::gfx::rgba(20, 20, 24, 1.0);
                c.text(line, &font, [12.0, 10.0 + i as f32 * 34.0, w as f32 - 24.0, 28.0], ink);
            }
        })
        .unwrap();
    let screen = Rect { x: 0, y: 0, w, h };
    let mut ed = Editor::new(screen, None, vec![screen], 1.0);
    let reading = choose(&mut ed, &bright, &painter);

    let page = glint_shell::ocr::read(&reading.pixels, reading.rect.w as u32, reading.rect.h as u32).unwrap();
    let matches = glint_core::text::sensitive::find(&page);
    let kinds: Vec<Kind> = matches.iter().map(|m| m.kind).collect();
    ed.set_redaction(reading.id, Ok(matches));

    for kind in [Kind::Email, Kind::Path, Kind::Ip, Kind::Token] {
        assert!(kinds.contains(&kind), "{kind:?} missing from {kinds:?} in {:?}", page.text());
    }
    let (px, rect) = pixels_of(&mut ed, &bright, &painter);
    let after = glint_shell::ocr::read(&px, rect.w as u32, rect.h as u32).unwrap().text();
    for secret in ["example.com", "alex", "192.168", "ghp_", "0123456789"] {
        assert!(!after.contains(secret), "{secret} still reads in {after:?}");
    }
    assert!(after.contains("ordinary sentence stays completely visible"), "{after:?}");
    let last = page.lines.last().unwrap().rect();
    for m in masks(&ed) {
        assert!(m.0.intersect(&last).is_none(), "{m:?} spills onto the ordinary line {last:?}");
    }
}

/// Renders the tool's states to look at: `%TEMP%\glint-review\redact\*.png`.
#[test]
#[ignore = "writes review PNGs: cargo test --release -p glint --lib -- --ignored review_redact_shots"]
fn review_redact_shots() {
    use windows::Win32::Graphics::Gdi::{BitBlt, GdiFlush, SRCCOPY};

    let dir = std::env::temp_dir().join("glint-review").join("redact");
    std::fs::create_dir_all(&dir).unwrap();
    let painter = Painter::new().unwrap();
    let font = painter.font(13.0).unwrap();
    let page_font = painter.font(15.0).unwrap();
    let screen = Rect { x: 0, y: 0, w: 1000, h: 560 };
    let mut bright = Dib::new(screen.w, screen.h).unwrap();
    bright.pixels_mut().fill(0xFFF4_F5F7);
    let lines = [
        "Inbox  -  3 new messages",
        "From billing@example.com  -  Invoice 2481 is ready, call +1 (555) 123-4567 with questions",
        "Settings saved to C:\\Users\\alex\\Documents\\report.docx",
        "Run ssh deploy@10.0.0.5 -p 2222 on the server at 192.168.1.20:8080",
        "key ghp_0123456789abcdefghijABCDEFGHIJ0123456789 expires soon",
        "Thanks @maria_dev, the build number 2481 passed in 3 minutes 12 seconds",
        "This ordinary sentence stays completely visible",
    ];
    painter
        .draw(&bright, |c| {
            for (i, line) in lines.iter().enumerate() {
                c.text(line, &page_font, [24.0, 30.0 + i as f32 * 44.0, 940.0, 28.0], glint_shell::gfx::rgba(24, 24, 28, 1.0));
            }
        })
        .unwrap();
    let mut dim = Dib::new(screen.w, screen.h).unwrap();
    for (d, b) in dim.pixels_mut().iter_mut().zip(bright.pixels()) {
        *d = super::render::dim(*b) | 0xFF00_0000;
    }
    let shoot = |ed: &mut Editor, name: &str| {
        let window = Dib::new(screen.w, screen.h).unwrap();
        unsafe {
            let _ = BitBlt(window.dc, 0, 0, screen.w, screen.h, Some(dim.dc), 0, 0, SRCCOPY);
        }
        ed.render(&bright, &painter, &font).unwrap();
        ed.paint(window.dc, screen, &dim, &painter, &font).unwrap();
        unsafe {
            let _ = GdiFlush();
        }
        let png = glint_media::image::encode(window.pixels(), screen.w as u32, screen.h as u32, false, glint_media::image::ImageFormat::Png, 100).unwrap();
        std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
    };
    let sel = Rect { x: 0, y: 0, w: 1000, h: 470 };
    let mut ed = Editor::new(sel, None, vec![screen], 1.0);
    ed.clip = Box::new(std::rc::Rc::new(super::paste::tests::Fake::default()));
    let reading = choose(&mut ed, &bright, &painter);
    ed.render(&bright, &painter, &font).unwrap();
    ed.render_chrome(&painter, &font);
    shoot(&mut ed, "reading");

    let page = glint_shell::ocr::read(&reading.pixels, reading.rect.w as u32, reading.rect.h as u32).unwrap();
    ed.set_redaction(reading.id, Ok(glint_core::text::sensitive::find(&page)));
    ed.mouse_move((900, 520));
    ed.render(&bright, &painter, &font).unwrap();
    ed.render_chrome(&painter, &font);
    shoot(&mut ed, "suggested");

    let mask = masks(&ed).iter().find(|m| m.1 == Some(Kind::Token)).map(|m| m.0).unwrap();
    click(&mut ed, (mask.x + mask.w / 2, mask.y + mask.h / 2));
    let phone = masks(&ed).iter().find(|m| m.1 == Some(Kind::Phone)).map(|m| m.0).unwrap();
    ed.mouse_move((phone.x + 5, phone.y + 5));
    ed.render(&bright, &painter, &font).unwrap();
    ed.render_chrome(&painter, &font);
    shoot(&mut ed, "token-kept");
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test --release -p glint --lib -- --ignored --nocapture redact_fixture"]
fn redact_fixture_leaves_no_part_of_the_token_or_the_path_readable() {
    let image = glint_shell::paste::Image::decode(include_bytes!("fixtures/redact-source.png")).expect("a png");
    let (w, h) = (image.w as i32, image.h as i32);
    let mut bright = Dib::new(w, h).unwrap();
    bright.pixels_mut().copy_from_slice(&image.px);
    let painter = Painter::new().unwrap();
    let screen = Rect { x: 0, y: 0, w, h };
    let mut ed = Editor::new(screen, None, vec![screen], 1.0);
    let reading = choose(&mut ed, &bright, &painter);

    let page = glint_shell::ocr::read(&reading.pixels, w as u32, h as u32).unwrap();
    for line in &page.lines {
        println!("{:?}", line.words.iter().map(|x| (&x.text[..], x.rect)).collect::<Vec<_>>());
    }
    let matches = glint_core::text::sensitive::find(&page);
    for m in &matches {
        println!("{:?} {:?} {:?}", m.kind, m.text, m.rect);
    }
    ed.set_redaction(reading.id, Ok(matches));
    let (px, rect) = pixels_of(&mut ed, &bright, &painter);

    let after = glint_shell::ocr::read(&px, rect.w as u32, rect.h as u32).unwrap().text();
    println!("{after}");
    for secret in ["ghp", "8fK2", "mQ9x", "Lr4T", "zW7v", "N1bY", "bY6c", "H3sJ", "dP5a", "P5aE", "Users", "anna", "taxes", "2026", "pdf", "petrova", "example.com", "7946", "0958", "10.24", "8.17"] {
        assert!(!after.contains(secret), "{secret} still reads in {after:?}");
    }
    assert!(after.contains("build finished in 42 seconds"), "{after:?}");
}

struct Stage {
    painter: Painter,
    font: windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,
    screen: Rect,
    bright: Dib,
    dim: Dib,
}

impl Stage {
    fn new(screen: Rect) -> Stage {
        let painter = Painter::new().unwrap();
        let font = painter.font(13.0).unwrap();
        let mut bright = Dib::new(screen.w, screen.h).unwrap();
        for (i, p) in bright.pixels_mut().iter_mut().enumerate() {
            *p = 0xFF00_0000 | (i as u32).wrapping_mul(2_654_435_761) >> 8;
        }
        let mut dim = Dib::new(screen.w, screen.h).unwrap();
        for (d, b) in dim.pixels_mut().iter_mut().zip(bright.pixels()) {
            *d = super::render::dim(*b) | 0xFF00_0000;
        }

        Stage { painter, font, screen, bright, dim }
    }

    fn window(&self) -> Dib {
        use windows::Win32::Graphics::Gdi::{BitBlt, GdiFlush, SRCCOPY};

        let window = Dib::new(self.screen.w, self.screen.h).unwrap();
        unsafe {
            let _ = BitBlt(window.dc, 0, 0, self.screen.w, self.screen.h, Some(self.dim.dc), 0, 0, SRCCOPY);
            let _ = GdiFlush();
        }

        window
    }

    fn flush() {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
        }
    }

    fn show(&self, ed: &mut Editor, window: &Dib, f: impl FnOnce(&mut Editor)) {
        let before = ed.frame();
        f(ed);
        let damage = ed.damage(&before);
        ed.render(&self.bright, &self.painter, &self.font).unwrap();
        if let Some(rp) = damage.iter().copied().reduce(hull).and_then(|rp| rp.intersect(&self.screen)) {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::BitBlt(
                    window.dc, rp.x, rp.y, rp.w, rp.h, Some(self.dim.dc), rp.x, rp.y, windows::Win32::Graphics::Gdi::SRCCOPY,
                );
            }
            ed.paint(window.dc, rp, &self.dim, &self.painter, &self.font).unwrap();
        }
        Stage::flush();
    }

    fn paint_all(&self, ed: &mut Editor, window: &Dib) {
        ed.render(&self.bright, &self.painter, &self.font).unwrap();
        ed.paint(window.dc, self.screen, &self.dim, &self.painter, &self.font).unwrap();
        Stage::flush();
    }

    fn fresh(&self, like: &Editor) -> Dib {
        let mut ed = Editor::new(like.sel, None, like.monitors.clone(), 1.0);
        ed.marks = like.marks.clone();
        ed.picked = like.picked;
        ed.tool = like.tool;
        ed.pick = like.pick;
        let window = self.window();
        ed.render(&self.bright, &self.painter, &self.font).unwrap();
        ed.paint(window.dc, self.screen, &self.dim, &self.painter, &self.font).unwrap();
        Stage::flush();

        window
    }

    fn differs(&self, ed: &Editor, shown: &Dib) -> Option<String> {
        let want = self.fresh(ed);
        let chrome = ed.chrome();
        let wrong: Vec<(i32, i32)> = (0..self.screen.h)
            .flat_map(|y| (0..self.screen.w).map(move |x| (x, y)))
            .filter(|&(x, y)| !chrome.iter().any(|r| r.contains(x, y)))
            .filter(|&(x, y)| {
                let i = (y * self.screen.w + x) as usize;
                let (a, b) = (shown.pixels()[i], want.pixels()[i]);
                (0..3).any(|c| ((a >> (8 * c)) & 0xFF).abs_diff((b >> (8 * c)) & 0xFF) > 2)
            })
            .collect();
        let first = *wrong.first()?;
        let (x0, y0) = wrong.iter().fold((i32::MAX, i32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1)));
        let (x1, y1) = wrong.iter().fold((0, 0), |a, p| (a.0.max(p.0), a.1.max(p.1)));

        Some(format!("{} pixels from {first:?}, in ({x0}, {y0}) to ({x1}, {y1})", wrong.len()))
    }
}

fn movable(kind: &str) -> Mark {
    let rect = Rect { x: 120, y: 100, w: 140, h: 40 };
    match kind {
        "suggested mask" => Mark::Mask { rect, kind: Some(Kind::Email), off: false },
        "hand mask" => Mark::Mask { rect, kind: None, off: false },
        "mask turned off" => Mark::Mask { rect, kind: Some(Kind::Token), off: true },
        "mask turned off at the top" => Mark::Mask { rect: Rect { y: 6, ..rect }, kind: Some(Kind::Phone), off: true },
        "rectangle" => Mark::Rectangle { rect, color: PALETTE[0], width: 4.0 },
        "blur" => Mark::Blur { rect, radius: 8.0 },
        "pixelate" => Mark::Pixelate { rect, block: 8.0 },
        _ => Mark::Grab { src: Rect { x: 300, y: 200, w: 80, h: 30 }, rect },
    }
}

#[test]
fn a_moved_mark_leaves_nothing_behind_on_screen_or_in_the_output() {
    let screen = Rect { x: 0, y: 0, w: 640, h: 420 };
    let stage = Stage::new(screen);
    for kind in ["suggested mask", "hand mask", "mask turned off", "mask turned off at the top", "rectangle", "blur", "pixelate", "grab"] {
        let mut ed = Editor::new(Rect { x: 40, y: 40, w: 520, h: 300 }, None, vec![screen], 1.0);
        ed.marks.push(movable(kind));
        ed.tool = match kind {
            "rectangle" => Some(Tool::Rectangle),
            "blur" => Some(Tool::Blur),
            "pixelate" => Some(Tool::Pixelate),
            "grab" => Some(Tool::Grab),
            _ => Some(Tool::Redact),
        };
        ed.touch();
        let window = stage.window();
        stage.paint_all(&mut ed, &window);
        stage.show(&mut ed, &window, |e| {
            e.mouse_down(match kind {
                "rectangle" => (150, 100),
                "mask turned off at the top" => (150, 20),
                _ => (150, 120),
            }, 0);
        });
        let steps = [(170, 140), (230, 180), (300, 230), (360, 250), (330, 200), (250, 130)];
        for (i, to) in steps.into_iter().enumerate() {
            stage.show(&mut ed, &window, |e| {
                e.mouse_move(to);
            });
            if let Some(at) = stage.differs(&ed, &window) {
                panic!("{kind}: wrong while dragging, step {i}: {at}");
            }
        }
        stage.show(&mut ed, &window, |e| {
            e.mouse_up((250, 130));
        });
        assert_ne!(ed.marks[0], movable(kind), "{kind} moved");
        if let Some(at) = stage.differs(&ed, &window) {
            panic!("{kind}: wrong after letting go: {at}");
        }
        let (moved, rect, _) = ed.pixels(&stage.bright, &stage.painter).unwrap();
        let mut again = Editor::new(ed.sel, None, vec![screen], 1.0);
        again.marks = ed.marks.clone();
        let (fresh, fresh_rect, _) = again.pixels(&stage.bright, &stage.painter).unwrap();
        assert!(rect == fresh_rect && moved == fresh, "{kind}: the output after the move is not what the marks draw");

        stage.show(&mut ed, &window, |e| {
            e.undo();
        });
        assert_eq!(ed.marks[0], movable(kind), "{kind} back");
        if let Some(at) = stage.differs(&ed, &window) {
            panic!("{kind}: wrong after undo: {at}");
        }
        stage.show(&mut ed, &window, |e| {
            e.redo();
        });
        if let Some(at) = stage.differs(&ed, &window) {
            panic!("{kind}: wrong after redo: {at}");
        }
    }
}

#[test]
#[ignore = "writes a review PNG: cargo test --release -p glint --lib -- --ignored review_moved_off_mask"]
fn review_moved_off_mask() {
    let screen = Rect { x: 0, y: 0, w: 640, h: 420 };
    let stage = Stage::new(screen);
    let mut ed = Editor::new(Rect { x: 40, y: 40, w: 520, h: 300 }, None, vec![screen], 1.0);
    ed.marks.push(movable("mask turned off"));
    ed.marks.push(Mark::Mask { rect: Rect { x: 380, y: 260, w: 120, h: 30 }, kind: Some(Kind::Ip), off: false });
    ed.tool = Some(Tool::Redact);
    ed.touch();
    let window = stage.window();
    stage.paint_all(&mut ed, &window);
    stage.show(&mut ed, &window, |e| {
        e.mouse_down((150, 120), 0);
    });
    for to in [(190, 150), (240, 190), (300, 210), (330, 170)] {
        stage.show(&mut ed, &window, |e| {
            e.mouse_move(to);
        });
    }
    stage.show(&mut ed, &window, |e| {
        e.mouse_up((330, 170));
    });
    let dir = std::env::temp_dir().join("glint-review").join("redact");
    std::fs::create_dir_all(&dir).unwrap();
    let png = glint_media::image::encode(window.pixels(), screen.w as u32, screen.h as u32, false, glint_media::image::ImageFormat::Png, 100).unwrap();
    std::fs::write(dir.join("off-mask-moved.png"), png).unwrap();
    assert!(stage.differs(&ed, &window).is_none());
}
