use std::{
    sync::{Arc, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, ViewportCommand};
use glint_core::{config::Config, geom::rect::Rect};

use super::super::portal;
use super::{Crop, Frame, control::Handle};
use crate::platform::RecordingSession;
use crate::shot::editor::linux::Action;

// winit permits one event loop per process. eframe caches it on the calling thread.
fn dispatch(job: impl FnOnce() + Send + 'static) -> Result<(), String> {
    type Job = Box<dyn FnOnce() + Send>;
    static UI: OnceLock<Result<mpsc::Sender<Job>, String>> = OnceLock::new();
    let sender = UI.get_or_init(|| {
        let (send, jobs) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("record-ui".into())
            .spawn(move || {
                for job in jobs {
                    job();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(send)
    });
    sender
        .as_ref()
        .map_err(Clone::clone)?
        .send(Box::new(job))
        .map_err(|_| "recording ui exited".into())
}

pub(super) fn pick(
    frame: &Frame,
    cancelled: impl Fn() -> bool + Send + Sync + 'static,
    mut poll: impl FnMut() -> Result<Option<Frame>, String>,
) -> Result<Option<Crop>, String> {
    if cancelled() {
        return Ok(None);
    }
    let (w, h) = (frame.width, frame.height);
    let count = u64::from(w) * u64::from(h);
    if w < 2 || h < 2 || count > 40_000_000 || frame.bgra.len() as u64 != count * 4 {
        return Err("invalid monitor frame".into());
    }
    let pixels = frame
        .bgra
        .chunks_exact(4)
        .map(|p| u32::from_le_bytes([p[0], p[1], p[2], 255]))
        .collect();
    let (send, rx) = mpsc::channel();
    let lost = Arc::new(OnceLock::new());
    let dismiss = lost.clone();
    dispatch(move || {
        let cancelled = move || dismiss.get().is_some() || cancelled();
        let result = portal::frozen(w, h, pixels, &Config::default(), Some(Box::new(cancelled)));
        let _ = send.send(result);
    })?;
    // Keep servicing the source on its owner thread without updating the frozen preview.
    let action = loop {
        match rx.recv_timeout(super::POLL) {
            Ok(result) => break result?,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("monitor picker exited".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let error = match poll() {
            Ok(Some(next)) if (next.width, next.height) != (w, h) => {
                "monitor size changed during selection".into()
            }
            Ok(_) => continue,
            Err(error) => error,
        };
        let _ = lost.set(());
        let _ = rx.recv_timeout(Duration::from_secs(2));
        return Err(error);
    };
    match action {
        Action::Cancel => Ok(None),
        Action::Region(r) => crop(r).map(Some),
        _ => Err("unexpected monitor picker action".into()),
    }
}

fn crop(r: Rect) -> Result<Crop, String> {
    if r.w < 2 || r.h < 2 {
        return Err("empty recording region".into());
    }
    Ok(Crop {
        x: r.x as u32,
        y: r.y as u32,
        width: r.w as u32 & !1,
        height: r.h as u32 & !1,
    })
}

pub(super) struct Indicator {
    ctx: egui::Context,
    start: Arc<OnceLock<Instant>>,
    closed: mpsc::Receiver<()>,
}

impl Indicator {
    pub(super) fn show(handle: Handle) -> Result<Self, String> {
        let (ready, rx) = mpsc::channel();
        let (done, closed) = mpsc::channel();
        let start = Arc::new(OnceLock::new());
        let bar = Bar {
            handle,
            start: start.clone(),
            ready: Some(ready.clone()),
        };
        dispatch(move || {
            let options = eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_inner_size([292., 44.])
                    .with_resizable(false)
                    .with_always_on_top()
                    .with_decorations(false)
                    .with_position([12., 12.]),
                event_loop_builder: Some(Box::new(portal::any_thread)),
                ..Default::default()
            };
            if let Err(e) = eframe::run_native(
                "glint recording",
                options,
                Box::new(move |_| Ok(Box::new(bar))),
            ) {
                let _ = ready.send(Err(format!("cannot show recording controls: {e}")));
            }
            let _ = done.send(());
        })?;
        let ctx = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "recording controls not visible")??;
        Ok(Self { ctx, start, closed })
    }

    pub(super) fn started(&self, at: Instant) {
        let _ = self.start.set(at);
        self.ctx.request_repaint();
    }
}

impl Drop for Indicator {
    fn drop(&mut self) {
        self.ctx.send_viewport_cmd(ViewportCommand::Close);
        let _ = self.closed.recv_timeout(Duration::from_secs(2));
    }
}

struct Bar {
    handle: Handle,
    start: Arc<OnceLock<Instant>>,
    ready: Option<mpsc::Sender<Result<egui::Context, String>>>,
}

impl Drop for Bar {
    fn drop(&mut self) {
        if self.ready.is_none() && self.handle.request().is_none() {
            self.handle.stop();
        }
    }
}

impl eframe::App for Bar {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ui.input(|i| i.viewport().close_requested() || i.viewport().minimized == Some(true)) {
            self.handle.stop();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let timer = self
            .start
            .get()
            .map(|at| self.handle.indicator(*at, Instant::now()));
        let stopping = self.handle.request().is_some();
        ui.painter()
            .rect_filled(ui.max_rect(), 0., Color32::from_gray(28));
        ui.horizontal_centered(|ui| {
            ui.add_space(12.);
            let (dot, drag) = ui.allocate_exact_size(egui::vec2(16., 32.), egui::Sense::drag());
            let color = if timer.is_some_and(|(_, paused, _)| paused) {
                Color32::from_rgb(250, 190, 65)
            } else {
                Color32::from_rgb(248, 70, 78)
            };
            ui.painter().circle_filled(dot.center(), 5., color);
            if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            let time = timer.map_or_else(
                || "starting".into(),
                |(elapsed, _, _)| {
                    let s = elapsed.as_secs();
                    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
                },
            );
            ui.label(egui::RichText::new(time).monospace().color(Color32::WHITE));
            if let Some((_, paused, enabled)) = timer
                && ui
                    .add_enabled(
                        enabled && !stopping,
                        egui::Button::new(crate::menu::pause_label(paused))
                            .min_size(egui::vec2(70., 28.)),
                    )
                    .clicked()
            {
                self.handle.toggle(!paused);
            }
            let label = if stopping {
                "stopping"
            } else if timer.is_some() {
                "stop"
            } else {
                "cancel"
            };
            if ui
                .add_enabled(
                    !stopping,
                    egui::Button::new(label).min_size(egui::vec2(70., 28.)),
                )
                .clicked()
            {
                self.handle.stop();
            }
        });
        // eframe reveals the native window after the first frame, not the first UI pass.
        if ctx.cumulative_frame_nr() > 0
            && let Some(ready) = self.ready.take()
            && ready.send(Ok(ctx.clone())).is_err()
        {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated display"]
    fn picker_dismisses_on_source_loss() {
        let frame = Frame {
            width: 640,
            height: 480,
            bgra: vec![128; 640 * 480 * 4],
            fps: 30,
            at: Instant::now(),
        };
        for error in [
            "screencast session closed",
            "pipewire video stream disconnected",
            "monitor size changed during selection",
        ] {
            let start = Instant::now();
            let mut polls = 0;
            let result = pick(
                &frame,
                move || start.elapsed() > Duration::from_secs(3),
                || {
                    polls += 1;
                    if polls < 10 {
                        Ok(None)
                    } else if error == "monitor size changed during selection" {
                        Ok(Some(Frame {
                            width: 320,
                            bgra: vec![128; 320 * 480 * 4],
                            ..frame
                        }))
                    } else {
                        Err(error.into())
                    }
                },
            );
            assert_eq!(result, Err(error.into()));
            assert!(start.elapsed() < Duration::from_secs(3));
        }
    }

    #[test]
    fn odd_dimensions_trim_only_the_trailing_edges() {
        let r = Rect {
            x: 3,
            y: 7,
            w: 101,
            h: 99,
        };
        let c = crop(r).unwrap();
        assert_eq!((c.x, c.y, c.width, c.height), (3, 7, 100, 98));
        assert!(crop(Rect { w: 1, ..r }).is_err());
    }
}
