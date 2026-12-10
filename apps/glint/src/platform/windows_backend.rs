use std::path::PathBuf;

use glint_core::config::{ClickMode, Config, Keystrokes, ShotFormat, ShotStyle};
use glint_core::record::pipeline::{Outcome, Recorder, Starting};
use glint_media::image::{self, ImageFormat};
use glint_media::record::{self, ClickHighlights, KeyOverlay, Params, Source};
use glint_shell::{clipboard, monitors};
use windows::Win32::Foundation::HWND;

use crate::output::ScreenshotImage;
use crate::picker::{self, Purpose, Selection};
use crate::shot::{Shot, editor::Output};

use super::{Clipboard, RecorderBackend, RecordingSession, ScreenCapture, ScreenshotTarget, capture, cursor};

pub(crate) struct WindowsCapture {
    pub owner: HWND,
    pub selection_message: u32,
}

pub(crate) enum CaptureStarted {
    Ready(Shot),
    Selecting(HWND),
}

pub(crate) enum CaptureError {
    NoMonitors,
    ListMonitors(String),
    Selection(String),
    Screenshot(String),
}

impl WindowsCapture {
    pub fn select(&self, purpose: Purpose, cfg: &Config) -> Result<CaptureStarted, CaptureError> {
        let outputs = monitors::enumerate().map_err(|error| CaptureError::ListMonitors(error.message()))?;
        if outputs.is_empty() {
            return Err(CaptureError::NoMonitors);
        }
        let options = picker::Options {
            freeze: cfg.freeze_screen,
            elements: cfg.ui_elements,
            with_cursor: cfg.screenshot_cursor,
            aids: picker::Aids {
                crosshair: cfg.crosshair,
                magnifier: cfg.magnifier,
            },
        };
        picker::open(self.owner, self.selection_message, outputs, purpose, options)
            .map(CaptureStarted::Selecting)
            .map_err(CaptureError::Selection)
    }
}

impl ScreenCapture for WindowsCapture {
    type Started = CaptureStarted;
    type Error = CaptureError;

    fn capture(&self, target: ScreenshotTarget, cfg: &Config) -> Result<CaptureStarted, CaptureError> {
        if target == ScreenshotTarget::Region {
            return self.select(
                Purpose::Shot {
                    draw_first: cfg.screenshot_style == ShotStyle::Sharex,
                },
                cfg,
            );
        }
        let pointer = if cfg.screenshot_cursor { cursor::current() } else { None };
        let (mut pixels, at) = if target == ScreenshotTarget::Monitor {
            capture::monitor_under_mouse()
        } else {
            capture::virtual_screen()
        }
        .map_err(CaptureError::Screenshot)?;
        if let Some((image, point)) = pointer {
            cursor::stamp(&mut pixels, at.w, &image, (point.0 - at.x, point.1 - at.y));
        }
        Ok(CaptureStarted::Ready(Shot {
            pixels,
            w: at.w as u32,
            h: at.h as u32,
            alpha: false,
            at,
            output: Output::Default,
            source: None,
        }))
    }
}

pub(crate) struct WindowsClipboard(pub HWND);

impl Clipboard<Shot> for WindowsClipboard {
    fn copy_image(&self, shot: &Shot) -> Result<(), String> {
        clipboard::copy_image(Some(self.0), &shot.pixels, shot.w, shot.h, shot.alpha)
    }
}

impl ScreenshotImage for Shot {
    fn encode(&self, format: ShotFormat, quality: u32) -> Result<Vec<u8>, String> {
        let format = match format {
            ShotFormat::Png => ImageFormat::Png,
            ShotFormat::Jpg => ImageFormat::Jpg,
        };
        image::encode(&self.pixels, self.w, self.h, self.alpha, format, quality as u8)
    }
}

pub(crate) fn recording_params(selection: &Selection, cfg: &Config, fps: f64, path: PathBuf) -> Params {
    Params {
        sources: selection
            .outputs
            .iter()
            .map(|output| Source {
                adapter_idx: output.adapter_idx,
                output_idx: output.output_idx,
                desktop: output.rect,
            })
            .collect(),
        region: selection.rect,
        fps,
        codec: cfg.codec.codec(),
        qp: cfg.quality,
        effort: cfg.effort,
        keyframe_secs: 2.0,
        bitrate: None,
        draw_cursor: cfg.draw_cursor,
        clicks: cfg.click_highlights.then(|| ClickHighlights {
            burn_in: cfg.clicks == ClickMode::BurnIn,
            accent: cfg.accent_rgb(),
        }),
        keys: (cfg.keystrokes != Keystrokes::Off).then(|| KeyOverlay {
            level: cfg.keystrokes,
            burn_in: cfg.keystrokes_mode == ClickMode::BurnIn,
            pos: cfg.keystroke_position,
            accent: cfg.accent_rgb(),
        }),
        audio: cfg.audio_sources.clone(),
        track_names: cfg.audio_track_names.clone(),
        path,
    }
}

pub(crate) struct WindowsRecorder<F>(pub F);

impl<F> RecorderBackend for WindowsRecorder<F>
where
    F: FnOnce(Result<Outcome, String>) + Send + 'static,
{
    type Request = Params;
    type Started = Starting;

    fn start(self, request: Params) -> Result<Starting, String> {
        record::start(request, self.0)
    }
}

impl RecordingSession for Recorder {
    fn stop(&self) {
        Recorder::stop(self);
    }
}
