use glint_shell::gfx::{Dib, Painter};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use super::*;

#[test]
fn previews_cut_at_a_word() {
    assert_eq!(preview("Settings saved\n  to your documents", 80), "Settings saved to your documents");
    assert_eq!(preview("Send the invoice to billing by Friday", 20), "Send the invoice to…");
    assert_eq!(preview("one, two, three", 9), "one…");
    assert_eq!(lines(1), "1 line");
    assert_eq!(lines(12), "12 lines");
}

fn render(w: i32, h: i32, text: &str) -> Dib {
    let painter = Painter::new().unwrap();
    let font = painter.font(15.0).unwrap();
    let mut dib = Dib::new(w, h).unwrap();
    dib.pixels_mut().fill(0xFFFF_FFFF);
    let ink = D2D1_COLOR_F { r: 0.1, g: 0.1, b: 0.12, a: 1.0 };
    painter.draw(&dib, |c| c.text(text, &font, [12.0, 12.0, w as f32 - 24.0, h as f32 - 24.0], ink)).unwrap();
    dib
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint -- --ignored read_"]
fn read_finds_text() {
    let dib = render(480, 60, "Copy this sentence, please");

    let found = read(dib.pixels(), 480, 60, false).unwrap();

    assert_eq!(found, Found::Text { text: "Copy this sentence, please".into(), codes: Vec::new() });
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint -- --ignored read_"]
fn read_sees_transparent_cut_outs_as_white() {
    let dib = render(480, 60, "Copy this sentence, please");
    let cut: Vec<u32> = dib.pixels().iter().enumerate().map(|(i, p)| if i % 480 < 240 { *p } else { 0 }).collect();

    let found = read(&cut, 480, 60, true).unwrap();

    assert!(matches!(&found, Found::Text { text, .. } if text.starts_with("Copy this")), "{found:?}");
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint -- --ignored read_"]
fn read_finds_nothing_in_a_tiny_picture() {
    let dib = render(12, 8, "");

    let found = read(dib.pixels(), 12, 8, false).unwrap();

    assert_eq!(found, Found::Nothing);
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint -- --ignored read_"]
fn read_finds_nothing_on_a_blank_picture() {
    let dib = render(300, 200, "");

    let found = read(dib.pixels(), 300, 200, false).unwrap();

    assert_eq!(found, Found::Nothing);
}
