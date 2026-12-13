//! The capture loop: grabs the region on a timer, waits for it to settle, stitches, and in
//! automatic mode scrolls the target and sizes the next step. Runs on a thread of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glint_core::geom::rect::Rect;
use glint_core::scroll::auto::{Auto, Step};
use glint_core::scroll::settle::{Settle, Verdict};
use glint_core::scroll::thumb::Thumb;
use glint_core::scroll::{Outcome, Seam, Stitcher};
use glint_shell::gfx::Dib;

use super::layout::Status;
use super::target::Target;
use crate::platform::capture;

const TICK: Duration = Duration::from_millis(33);
/// After a wheel message, a frame that hasn't changed yet is not an answer.
const MIN_WAIT_MS: u64 = 140;
pub(super) const MAX_ROWS: usize = 30_000;
const MAX_PIXELS: usize = 120_000_000;

#[derive(Default)]
pub(super) struct Control {
    pub stop: AtomicBool,
    pub auto: AtomicBool,
}

pub(super) struct Shared {
    pub status: Status,
    pub rows: usize,
    pub thumb: Thumb,
    pub seams: Vec<Seam>,
    /// Bumped by every change, so the window knows to redraw.
    pub rev: u64,
}

enum Phase {
    Manual,
    Auto { target: Target, steps: Auto, sent_at: u64 },
}

pub(super) fn limit(w: usize) -> usize {
    MAX_ROWS.min(MAX_PIXELS / w.max(1))
}

pub(super) fn spawn(
    region: Rect,
    monitors: Vec<Rect>,
    control: Arc<Control>,
    shared: Arc<Mutex<Shared>>,
) -> std::thread::JoinHandle<Stitcher> {
    std::thread::spawn(move || run(region, &monitors, &control, &shared))
}

fn run(region: Rect, monitors: &[Rect], control: &Control, shared: &Mutex<Shared>) -> Stitcher {
    let (w, h) = (region.w as usize, region.h as usize);
    let mut stitcher = Stitcher::new(w, h, limit(w));
    let Ok(mut dib) = Dib::new(region.w, region.h) else { return stitcher };
    let mut settle = Settle::new(w);
    let mut phase = Phase::Manual;
    let started = Instant::now();
    let centre = (region.x + region.w / 2, region.y + region.h / 2);
    while !control.stop.load(Ordering::Relaxed) {
        let tick = Instant::now();
        let now = started.elapsed().as_millis() as u64;
        if capture::grab(&mut dib, region, monitors).is_ok() {
            let wants_auto = control.auto.load(Ordering::Relaxed);
            let verdict = settle.feed(dib.pixels(), now);
            phase = match phase {
                Phase::Manual if wants_auto && !stitcher.is_empty() => begin_auto(centre, &stitcher, &mut settle, now, control, shared),
                Phase::Manual => {
                    if verdict == Verdict::Settled {
                        let outcome = stitcher.push(dib.pixels(), None);
                        publish(&stitcher, shared, manual_status(outcome, shared));
                    }
                    Phase::Manual
                }
                Phase::Auto { .. } if !wants_auto => {
                    settle.rearm(now);
                    set_status(shared, Status::Manual);
                    Phase::Manual
                }
                Phase::Auto { target, mut steps, mut sent_at } => {
                    if !target.holds() {
                        control.auto.store(false, Ordering::Relaxed);
                        set_status(shared, Status::Gone);
                        Phase::Manual
                    } else if verdict != Verdict::Settled {
                        Phase::Auto { target, steps, sent_at }
                    } else if now.saturating_sub(sent_at) < MIN_WAIT_MS {
                        settle.rearm(now);
                        Phase::Auto { target, steps, sent_at }
                    } else {
                        let outcome = stitcher.push(dib.pixels(), steps.expected());
                        match steps.settled(outcome) {
                            Step::Wheel(notches) => {
                                publish(&stitcher, shared, Status::Auto);
                                target.wheel(notches);
                                sent_at = now;
                                settle.rearm(now);
                                Phase::Auto { target, steps, sent_at }
                            }
                            done => {
                                control.auto.store(false, Ordering::Relaxed);
                                let status = match done {
                                    Step::End => Status::End,
                                    Step::Unsupported => Status::Unsupported,
                                    Step::Limit => Status::Limit,
                                    _ => Status::Lost,
                                };
                                publish(&stitcher, shared, status);
                                settle.rearm(now);
                                Phase::Manual
                            }
                        }
                    }
                }
            };
        }
        if let Some(rest) = TICK.checked_sub(tick.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    stitcher
}

fn begin_auto(centre: (i32, i32), stitcher: &Stitcher, settle: &mut Settle, now: u64, control: &Control, shared: &Mutex<Shared>) -> Phase {
    let Some(target) = Target::aim(centre) else {
        control.auto.store(false, Ordering::Relaxed);
        set_status(shared, Status::Gone);
        return Phase::Manual;
    };
    let mut steps = Auto::new(stitcher.band().len());
    if let Step::Wheel(notches) = steps.first() {
        target.wheel(notches);
    }
    settle.rearm(now);
    set_status(shared, Status::Auto);
    Phase::Auto { target, steps, sent_at: now }
}

fn manual_status(outcome: Outcome, shared: &Mutex<Shared>) -> Status {
    let before = shared.lock().map_or(Status::Waiting, |s| s.status);
    match outcome {
        Outcome::Placed { .. } => Status::Manual,
        Outcome::Lost => Status::Lost,
        Outcome::Full => Status::Limit,
        Outcome::Unchanged if before == Status::Lost => Status::Manual,
        Outcome::Seeded | Outcome::Unchanged => before,
    }
}

fn set_status(shared: &Mutex<Shared>, status: Status) {
    if let Ok(mut s) = shared.lock() {
        s.status = status;
        s.rev += 1;
    }
}

fn publish(stitcher: &Stitcher, shared: &Mutex<Shared>, status: Status) {
    if let Ok(mut s) = shared.lock() {
        s.thumb.update(stitcher);
        s.rows = stitcher.height();
        s.seams = stitcher.seams().to_vec();
        s.status = status;
        s.rev += 1;
    }
}
