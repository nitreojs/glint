//! Scrolling captures: the region stays put while it is scrolled, by hand or by posted wheel
//! messages, and the settled frames are stitched into one tall image.
//!
//! The session's windows are the indicator's family: viewfinder brackets round the region, a
//! glass pill with the status and buttons, and a glass preview panel. Whatever overlaps the
//! region is excluded from capture, so none of it ends up in the result, and none takes focus.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use glint_core::config::IndicatorInside;
use glint_core::geom::rect::Rect;
use glint_core::scroll::Stitcher;
use glint_core::scroll::thumb::Thumb;
use glint_shell::gfx::{Painter, animate};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::DwmFlush;

use crate::indicator::{Indicator, Shown, pill_spot};
use layout::{Status, panel_spot};
use pill::Pill;
use view::View;
use worker::{Control, Shared};

mod layout;
mod pill;
mod target;
mod view;
mod worker;

#[cfg(test)]
mod e2e_tests;

pub(crate) use pill::{AUTO, CANCEL, DONE};

/// The smallest region that can be scrolled and stitched.
const MIN_SIDE: i32 = 32;
/// The widest band at an edge that is taken for a scrollbar, at 96 dpi.
const SCROLLBAR_MAX: f32 = 32.0;
const FADE_IN_MS: f32 = 160.0;
const FADE_OUT_MS: f32 = 120.0;

/// The stitched image of a finished session.
pub(crate) struct Finished {
    pub pixels: Vec<u32>,
    pub w: u32,
    pub h: u32,
}

pub(crate) struct Session {
    frame: Indicator,
    pill: Pill,
    view: View,
    control: Arc<Control>,
    #[cfg(test)]
    shared: Arc<Mutex<Shared>>,
    worker: Option<JoinHandle<Stitcher>>,
}

impl Session {
    /// Starts capturing `region` (desktop coordinates, on `monitors`). The pill's buttons post
    /// `msg` to `owner` with WPARAM [`AUTO`], [`DONE`] or [`CANCEL`]. `inside` decides what of the
    /// frame overlaps the region; the pill and the preview always show, excluded from capture
    /// where they do. Fades in before returning, with the first grab still to come.
    pub(crate) fn start(region: Rect, monitors: &[Rect], owner: HWND, msg: u32, inside: IndicatorInside, accent: [u8; 3]) -> Result<Session, String> {
        if region.w < MIN_SIDE || region.h < MIN_SIDE {
            return Err(format!("the region is too small to scroll · pick one at least {MIN_SIDE} px each way"));
        }
        let painter = Painter::new()?;
        let px = |v: f32| painter.px(v) as i32;
        let (mut frame, around) = Indicator::frame(region, monitors, owner, msg, inside)?;
        let (pill_at, shown) = pill_spot(region, around.outer, around.home, &around.screens, pill::reserved(&painter)?, around.gap, IndicatorInside::Show);

        let inner_w = px(200.0);
        let view_w = inner_w + 2 * view::padding(&painter) as i32;
        let view_h = region.h.max(px(220.0)).min(around.home.h - 2 * around.gap);
        let (view_at, view_inside) = panel_spot(region, around.outer, around.home, &around.screens, (view_w, view_h), around.gap, &[pill_at]);

        let thumb = Thumb::new(region.w as usize, inner_w as usize);
        let shared = Arc::new(Mutex::new(Shared { status: Status::Waiting, rows: 0, thumb, seams: Vec::new(), rev: 0 }));
        let control = Arc::new(Control::default());
        let pill = match Pill::open(pill_at, shown == Shown::Excluded, owner, msg, accent, shared.clone(), control.clone()) {
            Ok(pill) => pill,
            Err(e) => {
                frame.fade_frame(0.0);
                return Err(e);
            }
        };
        let view = match View::open(view_at, view_inside, shared.clone()) {
            Ok(view) => view,
            Err(e) => {
                frame.fade_frame(0.0);
                return Err(e);
            }
        };
        animate(FADE_IN_MS, |t| {
            frame.fade_frame(t);
            pill.fade(t);
            view.fade(t);
        });
        unsafe {
            let _ = DwmFlush();
        }
        let worker = worker::spawn(region, monitors.to_vec(), control.clone(), shared.clone(), px(SCROLLBAR_MAX) as usize);
        #[cfg(not(test))]
        drop(shared);
        Ok(Session {
            frame,
            pill,
            view,
            control,
            #[cfg(test)]
            shared,
            worker: Some(worker),
        })
    }

    /// Starts scrolling the target by itself, or stops doing so.
    pub(crate) fn toggle_auto(&self) {
        self.control.auto.fetch_xor(true, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn snapshot(&self) -> (Status, usize) {
        self.shared.lock().map(|s| (s.status, s.rows)).unwrap_or((Status::Waiting, 0))
    }

    /// Stops scrolling by itself; returns whether it was doing so.
    pub(crate) fn stop_auto(&self) -> bool {
        self.control.auto.swap(false, Ordering::Relaxed)
    }

    /// Stops capturing and returns what has been stitched, if anything could be.
    pub(crate) fn finish(mut self) -> Option<Finished> {
        self.control.stop.store(true, Ordering::Relaxed);
        let stitcher = self.worker.take()?.join().ok()?;
        if stitcher.is_empty() {
            return None;
        }
        let (w, h) = (stitcher.output_width() as u32, stitcher.height() as u32);
        let pixels = catch_unwind(AssertUnwindSafe(|| stitcher.into_image())).ok()?;
        Some(Finished { pixels, w, h })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        animate(FADE_OUT_MS, |t| {
            self.frame.fade_frame(1.0 - t);
            self.pill.fade(1.0 - t);
            self.view.fade(1.0 - t);
        });
    }
}
