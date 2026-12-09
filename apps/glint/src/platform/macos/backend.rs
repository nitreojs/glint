use std::convert::Infallible;
use std::path::PathBuf;

use glint_core::config::audio::SourceKind;
use glint_core::config::{CodecName, Config, ShotFormat, ShotStyle};
use glint_shell::macos::{self as shell, Action, Image, RecordingEvent, RecordingOptions, ShotOptions};

use crate::output::ScreenshotImage;
use crate::platform::{Clipboard, RecorderBackend, RecordingSession, ScreenCapture, ScreenshotTarget};

pub(super) struct MacCapture(pub fn(Result<Option<Image<'_>>, String>));

impl ScreenCapture for MacCapture {
    type Started = ();
    type Error = Infallible;

    fn capture(&self, target: ScreenshotTarget, cfg: &Config) -> Result<(), Infallible> {
        let action = match target {
            ScreenshotTarget::Region => Action::Screenshot,
            ScreenshotTarget::Monitor => Action::Monitor,
            ScreenshotTarget::AllScreens => Action::AllScreens,
        };
        let options = ShotOptions {
            cursor: cfg.screenshot_cursor,
            draw_first: cfg.screenshot_style == ShotStyle::Sharex,
            crosshair: cfg.crosshair,
            magnifier: cfg.magnifier,
        };
        shell::shot(action, options, self.0);
        Ok(())
    }
}

pub(super) struct MacClipboard;

impl Clipboard<Image<'_>> for MacClipboard {
    fn copy_image(&self, image: &Image<'_>) -> Result<(), String> {
        image
            .copy()
            .then_some(())
            .ok_or_else(|| "the pasteboard rejected the image".into())
    }
}

impl ScreenshotImage for Image<'_> {
    fn encode(&self, format: ShotFormat, quality: u32) -> Result<Vec<u8>, String> {
        Image::encode(self, format == ShotFormat::Jpg, quality).ok_or_else(|| "imageio returned no data".into())
    }
}

pub(super) struct MacRecorder<'a> {
    pub config: &'a Config,
    pub on_event: fn(RecordingEvent),
}

pub(super) struct MacRecordingRequest {
    pub window: bool,
    pub path: PathBuf,
}

pub(super) struct MacRecording;

impl RecorderBackend for MacRecorder<'_> {
    type Request = MacRecordingRequest;
    type Started = MacRecording;

    fn start(self, request: MacRecordingRequest) -> Result<MacRecording, String> {
        let cfg = self.config;
        let enabled = |kind| {
            cfg.audio_sources
                .iter()
                .any(|source| source.kind == kind && source.enabled && source.records())
        };
        let options = RecordingOptions {
            fps: cfg.fps,
            countdown: cfg.countdown,
            quality: cfg.quality,
            cursor: cfg.draw_cursor,
            audio: enabled(SourceKind::Desktop),
            mic: enabled(SourceKind::Mic),
            hevc: cfg.codec == CodecName::Hevc,
        };
        shell::record(request.window, &request.path, options, self.on_event)?;
        Ok(MacRecording)
    }
}

impl RecordingSession for MacRecording {
    fn stop(&self) {
        shell::stop_recording();
    }
}
