//! The session's pill: an accent dot, what's going on, and buttons for scrolling by itself, done
//! and cancel. A DWM glass popup drawn with Direct2D, like the recording indicator's.

use std::cell::RefCell;
use std::f32::consts::TAU;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use glint_core::geom::rect::Rect;
use glint_shell::gfx::{Painter, make_glass, rgba};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::layout::{Tone, say};
use super::worker::{Control, Shared};
use crate::indicator::{exclude_from_capture, popup, register};

const TIMER_ID: usize = 1;
const ANIM_TIMER_ID: usize = 2;
const HOVER_MS: f32 = 140.0;
const PULSE_S: f32 = 1.6;

/// WPARAMs the buttons post to the owner.
pub(crate) const AUTO: usize = 0;
pub(crate) const DONE: usize = 1;
pub(crate) const CANCEL: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Auto,
    Done,
    Cancel,
}

const BUTTONS: [Button; 3] = [Button::Auto, Button::Done, Button::Cancel];

impl Button {
    fn wparam(self) -> usize {
        match self {
            Button::Auto => AUTO,
            Button::Done => DONE,
            Button::Cancel => CANCEL,
        }
    }
}

/// Pill geometry in pixels: [pad | dot | gap | text | gap | auto | done | cancel | pad].
#[derive(Clone, Copy)]
struct Layout {
    w: f32,
    h: f32,
    dot: f32,
    text_x: f32,
    text_w: f32,
    button: f32,
    top: f32,
    xs: [f32; 3],
}

impl Layout {
    fn new(p: &Painter, text_w: f32) -> Layout {
        let (h, button, dot) = (p.px(28.0), p.px(22.0), p.px(8.0));
        let top = ((h - button) / 2.0).floor();
        let text_x = p.px(12.0) + dot + p.px(8.0);
        let auto_x = text_x + text_w + p.px(8.0);
        let done_x = auto_x + button + p.px(1.0);
        let cancel_x = done_x + button + p.px(1.0);
        Layout { w: cancel_x + button + top, h, dot, text_x, text_w, button, top, xs: [auto_x, done_x, cancel_x] }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Button> {
        if y < self.top || y >= self.top + self.button {
            return None;
        }
        BUTTONS.into_iter().zip(self.xs).find(|&(_, bx)| x >= bx && x < bx + self.button).map(|(b, _)| b)
    }

    fn size(&self) -> (i32, i32) {
        (self.w.ceil() as i32, self.h as i32)
    }
}

struct PillState {
    owner: HWND,
    msg: u32,
    painter: Painter,
    font: IDWriteTextFormat,
    rt: ID2D1HwndRenderTarget,
    layout: Layout,
    text: String,
    tone: Tone,
    auto_on: bool,
    accent: [u8; 3],
    started: Instant,
    hover: Option<Button>,
    hover_t: [f32; 3],
    last_frame: Instant,
    animating: bool,
    fade: f32,
    shared: Arc<Mutex<Shared>>,
    control: Arc<Control>,
}

thread_local! {
    static PILL: RefCell<Option<PillState>> = const { RefCell::new(None) };
}

pub(super) struct Pill {
    hwnd: HWND,
}

/// The pill's size with `text` on it.
pub(super) fn size_for(painter: &Painter, font: &IDWriteTextFormat, text: &str) -> (i32, i32) {
    Layout::new(painter, painter.measure(text, font).0.ceil()).size()
}

impl Pill {
    /// Opens the pill at `pos` (its size is fitted to `text`), faded out.
    pub fn open(pos: Rect, exclude: bool, owner: HWND, msg: u32, accent: [u8; 3], shared: Arc<Mutex<Shared>>, control: Arc<Control>) -> Result<Pill, String> {
        let text = say(super::layout::Status::Waiting, 0).0;
        let text = text.as_str();
        let painter = Painter::new()?;
        let font = painter.font(13.0)?;
        register(w!("glint_scroll_pill"), Some(pill_proc), IDC_ARROW);
        let layout = Layout::new(&painter, painter.measure(text, &font).0.ceil());
        let (w, h) = layout.size();
        let hwnd = popup(w!("glint_scroll_pill"), WINDOW_EX_STYLE(0), Rect { w, h, ..pos }).ok_or("can't create the scrolling capture's pill")?;
        make_glass(hwnd);
        if exclude {
            exclude_from_capture(hwnd);
        }
        let rt = painter.window_target(hwnd, w, h).inspect_err(|_| unsafe {
            let _ = DestroyWindow(hwnd);
        })?;
        PILL.with(|p| {
            *p.borrow_mut() = Some(PillState {
                owner,
                msg,
                painter,
                font,
                rt,
                layout,
                text: text.to_string(),
                tone: Tone::Calm,
                auto_on: false,
                accent,
                started: Instant::now(),
                hover: None,
                hover_t: [0.0; 3],
                last_frame: Instant::now(),
                animating: false,
                fade: 0.0,
                shared,
                control,
            })
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            render();
            SetTimer(Some(hwnd), TIMER_ID, 33, None);
        }
        Ok(Pill { hwnd })
    }

    pub fn fade(&self, t: f32) {
        set_fade(t);
    }
}

/// Takes the session's state: the text, its tone and whether it scrolls by itself; the pill grows
/// or shrinks to fit, keeping its left edge.
fn sync(hwnd: HWND) {
    let resized = PILL.with(|p| {
        let Ok(mut g) = p.try_borrow_mut() else { return None };
        let st = g.as_mut()?;
        let (status, rows) = {
            let shared = st.shared.lock().ok()?;
            (shared.status, shared.rows)
        };
        let (text, tone) = say(status, rows);
        let auto_on = st.control.auto.load(Ordering::Relaxed);
        if st.text == text && st.tone == tone && st.auto_on == auto_on {
            return None;
        }
        st.text = text;
        st.tone = tone;
        st.auto_on = auto_on;
        let layout = Layout::new(&st.painter, st.painter.measure(&st.text, &st.font).0.ceil());
        let changed = layout.size() != st.layout.size();
        st.layout = layout;
        changed.then(|| layout.size())
    });
    if let Some((w, h)) = resized {
        unsafe {
            let mut at = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(hwnd, &mut at);
            let _ = SetWindowPos(hwnd, None, at.left, at.top, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
        }
        PILL.with(|p| {
            if let Ok(g) = p.try_borrow()
                && let Some(st) = g.as_ref()
            {
                let _ = unsafe { st.rt.Resize(&D2D_SIZE_U { width: w as u32, height: h as u32 }) };
            }
        });
    }
}

impl Drop for Pill {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ID);
        }
        if let Some(st) = PILL.with(|p| p.borrow_mut().take())
            && st.animating
        {
            unsafe {
                timeEndPeriod(1);
            }
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn set_fade(fade: f32) {
    PILL.with(|p| {
        if let Ok(mut g) = p.try_borrow_mut()
            && let Some(st) = g.as_mut()
        {
            st.fade = fade;
        }
    });
    render();
}

fn advance_hover(st: &mut PillState) -> bool {
    let now = Instant::now();
    let step = (now - st.last_frame).as_secs_f32() * 1000.0 / HOVER_MS;
    st.last_frame = now;
    let mut moving = false;
    for (t, button) in st.hover_t.iter_mut().zip(BUTTONS) {
        let target = if st.hover == Some(button) { 1.0 } else { 0.0 };
        *t = if *t < target { (*t + step).min(target) } else { (*t - step).max(target) };
        moving |= *t != target;
    }
    moving
}

/// Redraws the pill; returns whether a hover transition is still running.
fn render() -> bool {
    PILL.with(|p| {
        let Ok(mut g) = p.try_borrow_mut() else { return false };
        let Some(st) = g.as_mut() else { return false };
        let moving = advance_hover(st);
        let px = |v: f32| st.painter.px(v);
        let l = st.layout;
        let amber = st.tone == Tone::Amber;
        let wave = (st.started.elapsed().as_secs_f32() * TAU / PULSE_S).cos();
        let white = |a: f32| rgba(255, 255, 255, a);
        let [ar, ag, ab] = st.accent;
        let _ = st.painter.render(&st.rt, st.fade, |c| {
            let bg = if amber { rgba(44, 30, 10, 0.9) } else { rgba(16, 16, 20, 0.88) };
            c.round_rect(0.0, 0.0, l.w, l.h, l.h / 2.0, bg);
            if amber {
                c.round_rect_outline([0.5, 0.5, l.w - 1.0, l.h - 1.0], l.h / 2.0, 1.0, rgba(255, 159, 10, 0.35));
            }
            let (dot, ink) = if amber {
                (rgba(255, 159, 10, 0.75 + 0.2 * wave), rgba(255, 214, 140, 0.96))
            } else {
                (rgba(ar, ag, ab, 0.8 + 0.2 * wave), white(0.96))
            };
            c.round_rect(px(12.0), (l.h - l.dot) / 2.0, l.dot, l.dot, l.dot / 2.0, dot);
            c.text(&st.text, &st.font, [l.text_x, 0.0, l.text_w + 2.0, l.h], ink);
            for ((button, x), &h) in BUTTONS.into_iter().zip(l.xs).zip(&st.hover_t) {
                let e = h * h * (3.0 - 2.0 * h);
                let (cx, cy) = (x + l.button / 2.0, l.top + l.button / 2.0);
                if e > 0.0 {
                    let ring = if button == Button::Cancel { rgba(255, 69, 58, 0.9 * e) } else { white(0.16 * e) };
                    let r = l.button / 2.0 * (0.6 + 0.4 * e);
                    c.round_rect(cx - r, cy - r, r * 2.0, r * 2.0, r, ring);
                }
                let a = 0.8 + 0.2 * e;
                match button {
                    Button::Auto if st.auto_on => {
                        let (w, h, gap) = (px(3.0), px(10.0), px(2.0));
                        c.round_rect(cx - gap / 2.0 - w, cy - h / 2.0, w, h, px(1.0), white(a));
                        c.round_rect(cx + gap / 2.0, cy - h / 2.0, w, h, px(1.0), white(a));
                    }
                    Button::Auto => {
                        let (w, h) = (px(4.5), px(5.5));
                        c.polygon(&[(cx - w * 0.7, cy - h), (cx - w * 0.7, cy + h), (cx + w * 1.3, cy)], white(a));
                    }
                    Button::Done => {
                        let s = px(1.0);
                        c.polyline(&[(cx - 4.5 * s, cy + 0.3 * s), (cx - 1.2 * s, cy + 3.6 * s), (cx + 4.8 * s, cy - 3.4 * s)], px(1.8), white(a));
                    }
                    Button::Cancel => {
                        let (r, w) = (px(4.5), px(1.8));
                        c.line((cx - r, cy - r), (cx + r, cy + r), w, white(a));
                        c.line((cx - r, cy + r), (cx + r, cy - r), w, white(a));
                    }
                }
            }
        });
        moving
    })
}

fn set_animating(hwnd: HWND, on: bool) {
    PILL.with(|p| {
        let Ok(mut g) = p.try_borrow_mut() else { return };
        let Some(st) = g.as_mut() else { return };
        if st.animating == on {
            return;
        }
        st.animating = on;
        unsafe {
            if on {
                st.last_frame = Instant::now();
                timeBeginPeriod(1);
                SetTimer(Some(hwnd), ANIM_TIMER_ID, 8, None);
            } else {
                let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
                timeEndPeriod(1);
            }
        }
    });
}

fn point(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

fn set_hover(hover: Option<Button>) -> bool {
    PILL.with(|p| {
        let Ok(mut g) = p.try_borrow_mut() else { return false };
        let Some(st) = g.as_mut() else { return false };
        let changed = st.hover != hover;
        st.hover = hover;
        changed
    })
}

unsafe extern "system" fn pill_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp.0 == TIMER_ID => {
            sync(hwnd);
            render();
        }
        WM_TIMER if wp.0 == ANIM_TIMER_ID => {
            if !render() {
                set_animating(hwnd, false);
            }
        }
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            render();
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            let hit = PILL.with(|p| p.try_borrow().ok().and_then(|g| g.as_ref().and_then(|s| s.layout.hit(x, y))));
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            if set_hover(hit) {
                set_animating(hwnd, true);
            }
        }
        WM_MOUSELEAVE => {
            if set_hover(None) {
                set_animating(hwnd, true);
            }
        }
        WM_SETCURSOR => unsafe {
            let over = PILL.with(|p| p.try_borrow().ok().is_some_and(|g| g.as_ref().is_some_and(|s| s.hover.is_some())));
            let _ = SetCursor(LoadCursorW(None, if over { IDC_HAND } else { IDC_ARROW }).ok());
            return LRESULT(1);
        },
        WM_LBUTTONUP => {
            let (x, y) = point(lp);
            let target = PILL.with(|p| p.try_borrow().ok().and_then(|g| g.as_ref().and_then(|s| s.layout.hit(x, y).map(|b| (s.owner, s.msg, b)))));
            if let Some((owner, msg, button)) = target {
                unsafe {
                    let _ = PostMessageW(Some(owner), msg, WPARAM(button.wparam()), LPARAM(0));
                }
            }
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// The room the pill needs for its longest ordinary texts, so that a spot found for it holds
/// whatever it says.
pub(super) fn reserved(painter: &Painter) -> Result<(i32, i32), String> {
    let font = painter.font(13.0)?;
    let texts = [
        say(super::layout::Status::Manual, 88_888).0,
        say(super::layout::Status::Lost, 0).0,
        say(super::layout::Status::Gone, 88_888).0,
        say(super::layout::Status::Unsupported, 88_888).0,
        say(super::layout::Status::Broken, 88_888).0,
    ];
    let (w, h) = texts.iter().map(|t| size_for(painter, &font, t)).fold((0, 0), |(w, h), s| (w.max(s.0), h.max(s.1)));
    Ok((w, h))
}

#[cfg(test)]
#[path = "pill_tests.rs"]
mod tests;
