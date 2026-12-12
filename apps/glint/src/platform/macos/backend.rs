use std::convert::Infallible;
use std::path::PathBuf;

use glint_core::config::audio::{AudioSource, SourceKind};
use glint_core::config::{CodecName, Config, IndicatorInside, Keystrokes, ShotFormat, ShotStyle, UiElements};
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
            live: !cfg.freeze_screen && cfg.screenshot_style != ShotStyle::Sharex,
            elements: match cfg.ui_elements {
                UiElements::Off => 0,
                UiElements::Shift => 1,
                UiElements::Always => 2,
            },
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

fn check_audio(sources: &[AudioSource]) -> Result<(), String> {
    for source in sources.iter().filter(|source| source.enabled && source.records()) {
        if source.kind == SourceKind::Desktop && !source.exclude.trim().is_empty() {
            return Err("macos can't exclude an app from system audio. turn off system audio or clear the exclusion to record.".into());
        }
        if source.volume != 100 {
            return Err(format!("macos can't record {} at {}% volume. reset it to 100% or disable the source.",
                source.label(None), source.volume));
        }
    }
    Ok(())
}

impl RecorderBackend for MacRecorder<'_> {
    type Request = MacRecordingRequest;
    type Started = MacRecording;

    fn start(self, request: MacRecordingRequest) -> Result<MacRecording, String> {
        let cfg = self.config;
        check_audio(&cfg.audio_sources)?;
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
            frame: cfg.indicator_inside == IndicatorInside::Show,
            clicks: cfg.click_highlights,
            keys: match cfg.keystrokes { Keystrokes::Off => 0, Keystrokes::Shortcuts => 1, Keystrokes::All => 2 },
            key_position: match cfg.keystroke_position {
                glint_core::record::keys::Position::Left => 0,
                glint_core::record::keys::Position::Centre => 1,
                glint_core::record::keys::Position::Right => 2,
            },
        };
        let mic = cfg.audio_sources.iter()
            .find(|source| source.kind == SourceKind::Mic && source.enabled && source.records())
            .map_or("", |source| source.device.as_str());
        let apps: Vec<_> = cfg.audio_sources.iter()
            .filter(|source| source.kind == SourceKind::App && source.enabled && source.records())
            .map(|source| (source.app.trim().to_owned(), source.app_label())).collect();
        shell::record(request.window, &request.path, options, mic, &apps, self.on_event)?;
        Ok(MacRecording)
    }
}

impl RecordingSession for MacRecording {
    fn stop(&self) {
        shell::stop_recording();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_to_record_with_an_unsupported_gain_or_exclusion() {
        let mut mic = AudioSource::new(SourceKind::Mic, 0);
        mic.volume = 0;
        assert!(check_audio(&[mic.clone()]).unwrap_err().contains("0%"));
        mic.enabled = false;
        assert!(check_audio(&[mic]).is_ok());

        let mut desktop = AudioSource::new(SourceKind::Desktop, 0);
        desktop.exclude = "org.example.call".into();
        assert!(check_audio(&[desktop.clone()]).unwrap_err().contains("exclude"));
        desktop.tracks.clear();
        assert!(check_audio(&[desktop]).is_ok());
    }
}
