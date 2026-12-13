//! A session on the real desktop, against a window of our own: a long synthetic document with a
//! sticky header and footer and a table of repeating rows, scrolled smoothly by posted wheel
//! messages. No input is sent, nothing takes focus, and the window is shown for a few seconds.
//!
//! `cargo test -p glint --lib --release -- --ignored --nocapture scroll::e2e`; PNGs of the
//! result and of the session's windows go to `%TEMP%\glint-scroll-e2e`.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use glint_core::config::IndicatorInside;
use glint_core::geom::rect::Rect;
use glint_media::image::{ImageFormat, encode};
use glint_shell::gfx::Dib;
use glint_shell::monitors;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::layout::Status;
use super::{Finished, Session};

const W: i32 = 380;
const H: i32 = 440;
const HEADER: i32 = 40;
const FOOTER: i32 = 28;
const DOC_H: i32 = 4200;
const LINE: i32 = 24;
const NOTCH: i32 = 100;
const BAR: i32 = 17;
const ARROW: i32 = 17;
const THUMB: i32 = 40;
const WM_BUTTON: u32 = WM_APP + 70;

struct Doc {
    cur: i32,
    goal: i32,
    pixels: Vec<u32>,
    header: Vec<u32>,
    footer: Vec<u32>,
    back: Dib,
    deaf: bool,
}

thread_local! {
    static DOC: RefCell<Option<Doc>> = const { RefCell::new(None) };
}

fn mix(a: u32, b: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

fn paint_document() -> Result<Vec<u32>, String> {
    let dib = Dib::new(W, DOC_H)?;
    unsafe {
        let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00FA_F8F5));
        FillRect(dib.dc, &RECT { left: 0, top: 0, right: W, bottom: DOC_H }, brush);
        let _ = DeleteObject(brush.into());
        let font = CreateFontW(17, 0, 0, 0, 400, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let old = SelectObject(dib.dc, font.into());
        SetBkMode(dib.dc, TRANSPARENT);
        const WORDS: [&str; 8] = ["scroll", "capture", "stitch", "frame", "overlap", "header", "region", "settle"];
        for line in 0..DOC_H / LINE {
            let table = (60..80).contains(&line);
            let seed = if table { 7 } else { line as u32 };
            let y = line * LINE;
            let bar = windows::Win32::Foundation::COLORREF(mix(seed, 1) & 0x00B0_B0B0 | 0x0040_4040);
            let swatch = CreateSolidBrush(bar);
            let width = 20 + (mix(seed, 2) % 300) as i32;
            FillRect(dib.dc, &RECT { left: 8, top: y + 19, right: 8 + width, bottom: y + 22 }, swatch);
            let _ = DeleteObject(swatch.into());
            SetTextColor(dib.dc, windows::Win32::Foundation::COLORREF(mix(seed, 3) & 0x0070_7070));
            let text: Vec<u16> = format!("{:04}  {} {} {}", if table { 0 } else { line }, WORDS[(mix(seed, 4) % 8) as usize], WORDS[(mix(seed, 5) % 8) as usize], WORDS[(mix(seed, 6) % 8) as usize]).encode_utf16().collect();
            let _ = TextOutW(dib.dc, 8, y + 1, &text);
        }
        SelectObject(dib.dc, old);
        let _ = DeleteObject(font.into());
        let _ = GdiFlush();
    }
    Ok(dib.pixels().iter().map(|p| p | 0xFF00_0000).collect())
}

fn chrome(rows: i32, tag: u32) -> Vec<u32> {
    (0..rows * W).map(|i| 0xFF00_0000 | (mix((i / W) as u32 / 3 + tag, (i % W) as u32 / 9) & 0x003F_3F3F) | 0x0030_3040).collect()
}

fn band() -> i32 {
    H - HEADER - FOOTER
}

fn bar_pixel(row: i32, x: i32, cur: i32) -> u32 {
    if row < ARROW || row >= band() - ARROW {
        return if (x + row) % 5 == 0 { 0xFF40_4050 } else { 0xFFC8_C8D0 };
    }
    let room = band() - 2 * ARROW - THUMB;
    let at = ARROW + cur * room / (DOC_H - band());
    if (at..at + THUMB).contains(&row) { 0xFF90_90A0 } else { 0xFFF0_F0F0 }
}

fn cropped(image: Vec<u32>) -> Vec<u32> {
    let keep = (W - BAR) as usize;
    image.chunks_exact(W as usize).flat_map(|row| row[..keep].to_vec()).collect()
}

fn paint(hwnd: HWND) {
    DOC.with(|d| {
        let mut g = d.borrow_mut();
        let Some(doc) = g.as_mut() else { return };
        let w = W as usize;
        let cur = doc.cur as usize;
        let back = doc.back.pixels_mut();
        back[..HEADER as usize * w].copy_from_slice(&doc.header);
        back[HEADER as usize * w..(H - FOOTER) as usize * w].copy_from_slice(&doc.pixels[cur * w..(cur + band() as usize) * w]);
        back[(H - FOOTER) as usize * w..].copy_from_slice(&doc.footer);
        for row in 0..band() {
            for x in 0..BAR {
                back[(HEADER + row) as usize * w + (W - BAR + x) as usize] = bar_pixel(row, x, doc.cur);
            }
        }
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let _ = BitBlt(hdc, 0, 0, W, H, Some(doc.back.dc), 0, 0, SRCCOPY);
            let _ = EndPaint(hwnd, &ps);
        }
    });
}

unsafe extern "system" fn doc_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEWHEEL => {
            let notches = -((wp.0 >> 16) as i16 as i32) / 120;
            DOC.with(|d| {
                if let Some(doc) = d.borrow_mut().as_mut().filter(|doc| !doc.deaf) {
                    doc.goal = (doc.goal + notches * NOTCH).clamp(0, DOC_H - band());
                    unsafe {
                        SetTimer(Some(hwnd), 1, 16, None);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            let moved = DOC.with(|d| {
                let mut g = d.borrow_mut();
                let doc = g.as_mut()?;
                let diff = doc.goal - doc.cur;
                doc.cur += diff.signum() * (diff.abs() * 35 / 100).max(6).min(diff.abs());
                Some(doc.cur != doc.goal)
            });
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
                let _ = UpdateWindow(hwnd);
                if moved != Some(true) {
                    let _ = KillTimer(Some(hwnd), 1);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn pump(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn pump_until(limit_ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_millis(limit_ms);
    while Instant::now() < until {
        pump(20);
        if done() {
            return true;
        }
    }
    false
}

fn wheel(hwnd: HWND, notches: i32) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_MOUSEWHEEL, WPARAM(((-120 * notches) as i16 as u16 as usize) << 16), LPARAM(0));
    }
}

fn screen_grab(r: Rect) -> Vec<u32> {
    let dib = Dib::new(r.w, r.h).unwrap();
    unsafe {
        let screen = GetDC(None);
        let _ = BitBlt(dib.dc, 0, 0, r.w, r.h, Some(screen), r.x, r.y, SRCCOPY);
        ReleaseDC(None, screen);
        let _ = GdiFlush();
    }
    dib.pixels().to_vec()
}

fn save(dir: &std::path::Path, name: &str, px: &[u32], w: i32, h: i32) {
    let png = encode(px, w as u32, h as u32, false, ImageFormat::Png, 100).unwrap();
    std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
}

fn find_windows() -> Vec<(String, Rect)> {
    thread_local! {
        static FOUND: RefCell<Vec<(String, Rect)>> = const { RefCell::new(Vec::new()) };
    }
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> windows::core::BOOL {
        let mut name = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, &mut name) };
        let class = String::from_utf16_lossy(&name[..n.max(0) as usize]);
        if class == "glint_scroll_pill" || class == "glint_scroll_view" {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(hwnd, &mut r);
            }
            FOUND.with(|f| f.borrow_mut().push((class, Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })));
        }
        true.into()
    }
    FOUND.with(|f| f.borrow_mut().clear());
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(0));
    }
    FOUND.with(|f| f.borrow().clone())
}

fn shoot(dir: &std::path::Path, name: &str) {
    for (class, r) in find_windows() {
        let part = class.trim_start_matches("glint_scroll_");
        save(dir, &format!("{name}-{part}"), &screen_grab(r), r.w, r.h);
    }
}

fn deaf(on: bool) {
    DOC.with(|d| d.borrow_mut().as_mut().unwrap().deaf = on);
}

fn expected(first: i32, last: i32) -> Vec<u32> {
    DOC.with(|d| {
        let g = d.borrow();
        let doc = g.as_ref().unwrap();
        let mut image = doc.header.clone();
        image.extend_from_slice(&doc.pixels[(first * W) as usize..((last + band()) * W) as usize]);
        image.extend_from_slice(&doc.footer);
        cropped(image)
    })
}

fn rows_differ(got: &[u32], want: &[u32]) -> Option<usize> {
    got.iter().zip(want).position(|(a, b)| (a ^ b) & 0x00FF_FFFF != 0).map(|i| i / (W - BAR) as usize)
}

fn finish_and_check(session: Session, first: i32, last: i32) -> Finished {
    let done = session.finish().expect("an image");
    let want = expected(first, last);
    println!("stitched {}x{} rows, expected {}", done.w, done.h, want.len() / (W - BAR) as usize);
    done
}

#[test]
#[ignore = "opens windows on the desktop for a few seconds: cargo test --release -- --ignored scroll::e2e"]
fn manual_and_automatic_scrolling_stitch_the_document() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let out = std::env::temp_dir().join("glint-scroll-e2e");
    std::fs::create_dir_all(&out).unwrap();
    let outputs = monitors::enumerate().unwrap();
    let monitor = outputs.iter().map(|o| o.rect).find(|r| r.contains(0, 0)).unwrap_or(outputs[0].rect);

    DOC.with(|d| {
        *d.borrow_mut() = Some(Doc {
            cur: 0,
            goal: 0,
            pixels: paint_document().unwrap(),
            header: chrome(HEADER, 1),
            footer: chrome(FOOTER, 2),
            back: Dib::new(W, H).unwrap(),
            deaf: false,
        })
    });
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let class = w!("glint_scroll_testdoc");
        RegisterClassExW(&WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(doc_proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() });
        let at = (monitor.x + 40, monitor.y + 120);
        let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class, w!("scroll test"), WS_POPUP, at.0, at.1, W, H, None, None, Some(hinst.into()), None).unwrap();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    };
    pump(400);
    let region = Rect { x: monitor.x + 40, y: monitor.y + 120, w: W, h: H };

    let session = Session::start(region, &[monitor], hwnd, WM_BUTTON, IndicatorInside::Show, [0xE5, 0x40, 0x2F]).unwrap();
    let rows = |s: &Session| s.snapshot();
    pump_until(3000, || rows(&session).1 > 0);
    assert_eq!(rows(&session), (Status::Waiting, H as usize), "the first frame seeds the image");

    for notches in [2, 1, -1, 2, 1] {
        wheel(hwnd, notches);
        pump(700);
    }
    let (status, height) = rows(&session);
    println!("manual: {status:?} {height}");
    assert_eq!((status, height as i32), (Status::Manual, HEADER + 500 + band() + FOOTER), "scrolling back up added nothing");
    shoot(&out, "manual");

    wheel(hwnd, 20);
    for _ in 0..6 {
        pump(300);
        println!("jump: {:?} at {}", rows(&session), DOC.with(|d| d.borrow().as_ref().unwrap().cur));
    }
    assert_eq!(rows(&session).0, Status::Lost, "scrolled far past the overlap");
    shoot(&out, "lost");
    wheel(hwnd, -20);
    pump(1500);
    let (status, height) = rows(&session);
    assert!(status == Status::Manual && height >= (HEADER + 500 + band() + FOOTER) as usize, "back on the same place: resumed, {status:?} {height}");

    session.toggle_auto();
    pump(2500);
    shoot(&out, "auto");
    let ended = pump_until(120_000, || rows(&session).0 != Status::Auto);
    let (status, height) = rows(&session);
    println!("auto: {status:?} {height}");
    assert!(ended && status == Status::End, "{status:?}");
    shoot(&out, "end");
    let done = finish_and_check(session, 0, DOC_H - band());
    let want = expected(0, DOC_H - band());
    save(&out, "result", &done.pixels, done.w as i32, done.h as i32);
    assert_eq!((done.w as i32, done.h as usize), (W - BAR, want.len() / (W - BAR) as usize), "the scrollbar is cropped");
    assert_eq!(rows_differ(&done.pixels, &want), None, "the stitched image is the document");

    DOC.with(|d| {
        let mut g = d.borrow_mut();
        let doc = g.as_mut().unwrap();
        (doc.cur, doc.goal) = (0, 0);
    });
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    pump(300);
    deaf(true);
    let session = Session::start(region, &[monitor], hwnd, WM_BUTTON, IndicatorInside::Show, [0xE5, 0x40, 0x2F]).unwrap();
    pump_until(3000, || rows(&session).1 > 0);
    session.toggle_auto();
    let said = pump_until(10_000, || rows(&session).0 == Status::Unsupported);
    assert!(said, "a window that ignores the wheel is reported: {:?}", rows(&session));
    pump(300);
    for (class, pill) in find_windows() {
        assert!(class != "glint_scroll_pill" || pill.intersect(&region).is_none(), "the widest message stays clear of the region: {pill:?}");
    }
    shoot(&out, "unsupported");
    drop(session);

    deaf(false);
    let session = Session::start(region, &[monitor], hwnd, WM_BUTTON, IndicatorInside::Show, [0xE5, 0x40, 0x2F]).unwrap();
    pump_until(3000, || rows(&session).1 > 0);
    session.toggle_auto();
    pump(1200);
    unsafe {
        let _ = SetWindowPos(hwnd, None, region.x + 9, region.y, W, H, SWP_NOACTIVATE | SWP_NOZORDER);
    }
    let said = pump_until(10_000, || rows(&session).0 == Status::Gone);
    assert!(said, "a window that moved is reported: {:?}", rows(&session));
    let kept = session.finish().expect("what was captured stays");
    assert!(kept.h as i32 > H);

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    println!("pictures in {}", out.display());
}
