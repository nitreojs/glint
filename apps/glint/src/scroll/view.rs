//! The live preview: the stitched image scaled to the panel's width, newest part at the bottom,
//! uncertain seams in amber. The wheel over it scrolls back through earlier parts.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use glint_core::geom::rect::Rect;
use glint_shell::gfx::{Painter, make_glass, rgba};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::worker::Shared;
use crate::indicator::{exclude_from_capture, popup, register};

const TIMER_ID: usize = 1;
/// Rows of the thumbnail one wheel notch moves.
const NOTCH_ROWS: f32 = 48.0;

struct ViewState {
    painter: Painter,
    rt: ID2D1HwndRenderTarget,
    size: (f32, f32),
    shared: Arc<Mutex<Shared>>,
    /// Rows scrolled up from the bottom; none while following the newest part.
    back: f32,
    drawn: (u64, f32, f32),
    fade: f32,
}

thread_local! {
    static VIEW: RefCell<Option<ViewState>> = const { RefCell::new(None) };
}

pub(super) struct View {
    hwnd: HWND,
}

/// The padding between the panel's edge and the image, in pixels.
pub(super) fn padding(painter: &Painter) -> f32 {
    painter.px(8.0)
}

impl View {
    pub fn open(pos: Rect, exclude: bool, shared: Arc<Mutex<Shared>>) -> Result<View, String> {
        let painter = Painter::new()?;
        register(w!("glint_scroll_view"), Some(view_proc), IDC_ARROW);
        let hwnd = popup(w!("glint_scroll_view"), WINDOW_EX_STYLE(0), pos).ok_or("can't create the scrolling capture's preview")?;
        make_glass(hwnd);
        if exclude {
            exclude_from_capture(hwnd);
        }
        let rt = painter.window_target(hwnd, pos.w, pos.h).inspect_err(|_| unsafe {
            let _ = DestroyWindow(hwnd);
        })?;
        VIEW.with(|v| {
            *v.borrow_mut() = Some(ViewState { painter, rt, size: (pos.w as f32, pos.h as f32), shared, back: 0.0, drawn: (u64::MAX, 0.0, 0.0), fade: 0.0 })
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            render();
            SetTimer(Some(hwnd), TIMER_ID, 33, None);
        }
        Ok(View { hwnd })
    }

    pub fn fade(&self, t: f32) {
        set_fade(t);
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ID);
        }
        VIEW.with(|v| v.borrow_mut().take());
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn set_fade(fade: f32) {
    VIEW.with(|v| {
        if let Ok(mut g) = v.try_borrow_mut()
            && let Some(st) = g.as_mut()
        {
            st.fade = fade;
            st.drawn.0 = u64::MAX;
        }
    });
    render();
}

fn render() {
    VIEW.with(|v| {
        let Ok(mut g) = v.try_borrow_mut() else { return };
        let Some(st) = g.as_mut() else { return };
        let Ok(shared) = st.shared.lock() else { return };
        let pad = padding(&st.painter);
        let (w, h) = st.size;
        let (inner_w, inner_h) = (w - 2.0 * pad, h - 2.0 * pad);
        let rows = shared.thumb.rows();
        let visible = (inner_h as usize).min(rows);
        let most = rows.saturating_sub(inner_h as usize) as f32;
        st.back = st.back.clamp(0.0, most);
        let top = (most - st.back).round() as usize;
        if st.drawn == (shared.rev, st.back, st.fade) {
            return;
        }
        st.drawn = (shared.rev, st.back, st.fade);
        let width = shared.thumb.width();
        let pixels = &shared.thumb.pixels()[top * width..(top + visible) * width];
        let seams: Vec<(f32, bool)> = shared
            .seams
            .iter()
            .map(|s| (shared.thumb.row_of(s.row) as f32 - top as f32, s.uncertain))
            .filter(|(y, _)| *y >= 0.0 && *y < visible as f32)
            .collect();
        let _ = st.painter.render(&st.rt, st.fade, |c| {
            c.round_rect(0.0, 0.0, w, h, st.painter.px(14.0), rgba(16, 16, 20, 0.88));
            if visible == 0 {
                return;
            }
            let x = pad + ((inner_w - width as f32) / 2.0).max(0.0);
            c.image(pixels, width, (width as u32, visible as u32), [x, pad, width as f32, visible as f32]);
            for (y, _) in seams.iter().filter(|s| s.1) {
                c.fill(x, pad + y - 1.0, width as f32, 2.0, rgba(255, 159, 10, 0.95));
            }
            if most > 0.0 {
                let bar = (visible as f32 / rows as f32 * inner_h).max(st.painter.px(18.0));
                let at = pad + (inner_h - bar) * (top as f32 / most);
                c.round_rect(w - st.painter.px(5.0), at, st.painter.px(3.0), bar, st.painter.px(1.5), rgba(255, 255, 255, 0.35));
            }
        });
    });
}

unsafe extern "system" fn view_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp.0 == TIMER_ID => render(),
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            VIEW.with(|v| {
                if let Ok(mut g) = v.try_borrow_mut()
                    && let Some(st) = g.as_mut()
                {
                    st.drawn.0 = u64::MAX;
                }
            });
            render();
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEWHEEL => {
            let notches = ((wp.0 >> 16) as i16 as f32) / 120.0;
            VIEW.with(|v| {
                if let Ok(mut g) = v.try_borrow_mut()
                    && let Some(st) = g.as_mut()
                {
                    st.back += notches * NOTCH_ROWS;
                }
            });
            render();
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
