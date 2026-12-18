use std::time::Instant;

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use super::*;
use crate::gfx::{Dib, Painter};

const INK: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.08, g: 0.08, b: 0.09, a: 1.0 };
const PAPER: u32 = 0xFFFF_FFFF;
const NIGHT: u32 = 0xFF1E_1E22;
const MOON: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.86, g: 0.86, b: 0.86, a: 1.0 };

/// `lines` drawn in Segoe UI at `size` px, one under the other from `top`, on `back`.
fn page(w: i32, h: i32, back: u32, ink: D2D1_COLOR_F, size: f32, top: f32, lines: &[&str]) -> Dib {
    let painter = Painter::new().unwrap();
    let font = painter.font(size).unwrap();
    let mut dib = Dib::new(w, h).unwrap();
    dib.pixels_mut().fill(back);
    painter
        .draw(&dib, |c| {
            for (i, line) in lines.iter().enumerate() {
                c.text(line, &font, [12.0, top + i as f32 * size * 1.6, w as f32 - 24.0, size * 1.5], ink);
            }
        })
        .unwrap();
    dib
}

fn read_dib(dib: &Dib) -> Page {
    read(dib.pixels(), dib.w as u32, dib.h as u32).unwrap()
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint-shell -- --ignored ocr"]
fn reads_small_ui_text_with_its_place() {
    let lines = ["Settings saved to C:\\Users\\alex\\Documents", "Send the invoice to billing@example.com by Friday"];
    let dib = page(640, 90, PAPER, INK, 13.0, 10.0, &lines);

    let read = read_dib(&dib);

    assert_eq!(read.text(), lines.join("\n"));
    let first = read.lines[0].rect();
    assert!(first.x >= 8 && first.x <= 20 && first.y >= 8 && first.y <= 16, "{first:?}");
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint-shell -- --ignored ocr"]
fn reads_light_text_on_dark() {
    let lines = ["Open Settings and press Save", "glint 0.6.0 for Windows"];
    let dib = page(520, 80, NIGHT, MOON, 13.0, 10.0, &lines);

    let read = read_dib(&dib);

    assert_eq!(read.text(), lines.join("\n"));
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint-shell -- --ignored ocr"]
fn long_terminal_rows_read_whole() {
    let (w, h, px) = glint_media::image::decode(include_bytes!("fixtures/terminal-dark.png")).unwrap();

    let read = read(&px, w, h).unwrap();

    let text = read.text();
    assert!(text.contains("you just get a notification, and the text is on\nyour clipboard ready to paste\n"), "{text}");
    assert!(text.contains("then press ctrl+shift+c (or the new button next to copy)\n"), "{text}");
    assert!(text.ends_with("say \"QR code copied\""), "{text}");
    assert_eq!(text.lines().filter(|l| !l.is_empty()).count(), 6, "{text}");
}

#[test]
#[ignore = "needs Windows text recognition for Russian: cargo test -p glint-shell -- --ignored ocr"]
fn reads_another_script_with_its_own_engine() {
    let lines = ["Настройки сохранены в папку документов", "Откройте Settings и нажмите Save"];
    let dib = page(620, 80, PAPER, INK, 15.0, 10.0, &lines);

    let read = read_dib(&dib);

    assert_eq!(read.text(), lines.join("\n"));
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint-shell -- --ignored ocr"]
fn a_blank_picture_reads_nothing() {
    let dib = page(300, 200, PAPER, INK, 13.0, 0.0, &[]);

    let read = read_dib(&dib);

    assert!(read.is_empty());
}

#[test]
#[ignore = "needs a Windows text recognition language: cargo test -p glint-shell -- --ignored ocr"]
fn a_long_picture_reads_every_line_once() {
    let lines: Vec<String> = (0..160).map(|i| format!("entry number {i} of the long list")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let dib = page(420, 160 * 26 + 40, PAPER, INK, 15.0, 10.0, &refs);

    let started = Instant::now();
    let read = read_dib(&dib);
    let took = started.elapsed();

    let got: Vec<String> = read.lines.iter().map(Line::text).collect();
    assert_eq!(got, lines, "read in {took:?}");
    println!("{} lines over {} px in {took:?}", got.len(), dib.h);
}

#[test]
#[ignore = "measures: cargo test --release -p glint-shell -- --ignored --nocapture ocr_speed"]
fn ocr_speed() {
    let lines: Vec<String> =
        (0..40).map(|i| format!("{i:02} the quick brown fox jumps over the lazy dog while glint reads it")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    for (w, h) in [(800, 600), (1920, 1080), (2560, 1440)] {
        let dib = page(w, h, PAPER, INK, 14.0, 10.0, &refs[..(h as usize / 24).min(refs.len())]);
        let _ = read_dib(&dib);
        let started = Instant::now();
        let read = read_dib(&dib);
        println!("{w}x{h}: {} lines in {:?}", read.lines.len(), started.elapsed());
    }
}

#[test]
#[ignore = "measures: cargo test --release -p glint-shell -- --ignored --nocapture ocr_parts"]
fn ocr_parts() {
    let lines: Vec<String> =
        (0..40).map(|i| format!("{i:02} the quick brown fox jumps over the lazy dog while glint reads it")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let dib = page(1920, 1080, PAPER, INK, 14.0, 10.0, &refs);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let started = Instant::now();
    let engines = engines().unwrap();
    println!("engines: {} in {:?}", engines.len(), started.elapsed());
    for scale in [1, 2] {
        let pass = Pass { crop: Rect { x: 0, y: 0, w: 1920, h: 1080 }, scale };
        let started = Instant::now();
        let big = text::enlarge(dib.pixels(), 1920, 1080, scale as usize);
        println!("enlarge x{scale}: {:?} ({} px)", started.elapsed(), big.len());
        let started = Instant::now();
        let page = run(&engines[0], dib.pixels(), 1920, pass).unwrap();
        println!("run x{scale}: {} lines in {:?}", page.lines.len(), started.elapsed());
        println!("doubtful: {}", script::doubtful(&text::merge(vec![(pass, page)])));
    }
}

#[test]
fn text_can_be_read_again_after_every_reader_thread_ended() {
    for _ in 0..4 {
        std::thread::spawn(available).join().unwrap();
    }
}
