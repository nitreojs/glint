use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use glint_core::config::{Config, ShotFormat};
use glint_core::history::Kind;
use glint_core::naming::Subject;
use image::ImageEncoder;

use crate::output::{self as delivery, ScreenshotImage, ShotActions};
use crate::platform::Clipboard;
use crate::shot::editor::linux::{Action, Mode};

pub(crate) fn output_dir(cfg: &Config) -> PathBuf {
    cfg.output_dir_or(glint_core::paths::pictures_dir)
}

pub(crate) struct Recording {
    capture: delivery::staged::StagedCapture,
    path: PathBuf,
}

impl Recording {
    pub(crate) fn new(
        config: &glint_core::config::Config,
        monitor: bool,
        region: bool,
    ) -> Result<Self, String> {
        let subject = if monitor && !region {
            Subject::Screen
        } else {
            // Window metadata is not trusted by this file boundary yet.
            Subject::Region
        };
        let destination = output_dir(config).join(delivery::staged::capture_name(
            &config.file_name,
            Kind::Recording,
            subject,
            "mp4",
        ));
        let capture = delivery::staged::StagedCapture::new(destination, Kind::Recording)?;
        let path = capture.staged();
        delivery::staged::create_staged_file(path.clone())
            .map_err(|error| format!("couldn't stage recording: {error}"))?;
        Ok(Self { capture, path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn publish(self, duration_ms: u64) -> Result<PathBuf, String> {
        let duration = u32::try_from(duration_ms)
            .map_err(|_| "recording duration is too long".to_owned())?;
        if duration == 0 {
            return Err("recording duration must be positive".into());
        }
        self.capture
            .publish(None, Some(duration))
            .map(|(path, _)| path)
    }
}

pub(super) fn deliver(cfg: &Config, action: Action) -> Result<(), String> {
    let subject = Subject::Region;
    let save = |bytes: &[u8], ext: &str| {
        delivery::staged::save_shot(bytes, cfg, output_dir(cfg), subject, ext)
    };
    deliver_with(cfg, action, &LinuxClipboard, save)
}

fn deliver_with(
    cfg: &Config,
    action: Action,
    clipboard: &impl Clipboard<LinuxImage>,
    save: impl FnOnce(&[u8], &str) -> Result<(PathBuf, u64), String>,
) -> Result<(), String> {
    let Action::Finish { w, h, px, mode } = action else {
        return Ok(());
    };
    let image = LinuxImage::new(w, h, px)?;
    let actions = match mode {
        Mode::Default => ShotActions::from_settings(cfg, false),
        Mode::Copy => ShotActions {
            copy: true,
            save: false,
        },
        Mode::Save => ShotActions {
            copy: false,
            save: true,
        },
    };
    delivery::deliver(&image, clipboard, cfg, save, Subject::Region, actions, None).map(|_| ())
}

struct LinuxImage {
    w: u32,
    h: u32,
    px: Vec<u32>,
}

impl LinuxImage {
    fn new(w: u32, h: u32, px: Vec<u32>) -> Result<Self, String> {
        let expected = usize::try_from(w)
            .ok()
            .and_then(|w| usize::try_from(h).ok().and_then(|h| w.checked_mul(h)));
        if expected != Some(px.len()) || w == 0 || h == 0 {
            return Err("invalid screenshot dimensions".into());
        }
        Ok(Self { w, h, px })
    }

    fn rgba(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.px.len() * 4);
        for &pixel in &self.px {
            bytes.extend_from_slice(&[
                (pixel >> 16) as u8,
                (pixel >> 8) as u8,
                pixel as u8,
                (pixel >> 24) as u8,
            ]);
        }
        bytes
    }
}

impl ScreenshotImage for LinuxImage {
    fn encode(&self, format: ShotFormat, quality: u32) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        match format {
            ShotFormat::Png => image::codecs::png::PngEncoder::new(&mut bytes).write_image(
                &self.rgba(),
                self.w,
                self.h,
                image::ExtendedColorType::Rgba8,
            ),
            ShotFormat::Jpg => {
                let rgba = self.rgba();
                let rgb: Vec<u8> = rgba
                    .chunks_exact(4)
                    .flat_map(|px| [px[0], px[1], px[2]])
                    .collect();
                image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut bytes,
                    quality.clamp(1, 100) as u8,
                )
                .write_image(&rgb, self.w, self.h, image::ExtendedColorType::Rgb8)
            }
        }
        .map_err(|error| format!("couldn't encode screenshot: {error}"))?;
        Ok(bytes)
    }
}

struct LinuxClipboard;

impl Clipboard<LinuxImage> for LinuxClipboard {
    fn copy_image(&self, image: &LinuxImage) -> Result<(), String> {
        let png = image.encode(ShotFormat::Png, 100)?;
        start_clipboard_owner(&png).map_err(|error| format!("clipboard owner: {error}"))
    }
}

fn start_clipboard_owner(png: &[u8]) -> std::io::Result<()> {
    let (parent, owner) = UnixStream::pair()?;
    let timeout = Some(Duration::from_secs(3));
    parent.set_write_timeout(timeout)?;
    parent.set_read_timeout(timeout)?;
    let mut child = Command::new("/proc/self/exe")
        .arg(super::clipboard_owner::ARG)
        .process_group(0)
        .stdin(OwnedFd::from(owner.try_clone()?))
        .stdout(OwnedFd::from(owner))
        .stderr(Stdio::null())
        .spawn()?;

    if let Err(error) = send_png(parent, png) {
        // SAFETY: the unreaped child leads a private group, including any stuck xclip.
        unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        let _ = child.wait();
        return Err(error);
    }
    std::thread::Builder::new().spawn(move || {
        let _ = child.wait();
    })?;
    Ok(())
}

fn send_png(mut socket: UnixStream, png: &[u8]) -> std::io::Result<()> {
    socket.write_all(png)?;
    socket.shutdown(Shutdown::Write)?;
    let mut response = String::new();
    BufReader::new(socket.take(4096)).read_line(&mut response)?;
    if response == "ready\n" {
        return Ok(());
    }
    Err(std::io::Error::other(
        response
            .strip_prefix("error: ")
            .unwrap_or("clipboard owner did not become ready")
            .trim()
            .to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use glint_core::history::{self, Kind};
    use image::GenericImageView;

    use super::*;

    struct TestClipboard(Cell<usize>);

    impl Clipboard<LinuxImage> for TestClipboard {
        fn copy_image(&self, _: &LinuxImage) -> Result<(), String> {
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }

    fn image() -> LinuxImage {
        LinuxImage::new(2, 1, vec![0xffff0000, 0xff00ff00]).unwrap()
    }

    #[test]
    fn clipboard_handshake_requires_a_complete_ready_line() {
        for response in ["ready\n", "ready", "", "error: no display\n"] {
            let (parent, mut owner) = UnixStream::pair().unwrap();
            let worker = std::thread::spawn(move || {
                let mut bytes = Vec::new();
                owner.read_to_end(&mut bytes).unwrap();
                owner.write_all(response.as_bytes()).unwrap();
                bytes
            });
            let png = image().encode(ShotFormat::Png, 100).unwrap();
            let result = send_png(parent, &png);
            assert_eq!(worker.join().unwrap(), png);
            assert_eq!(result.is_ok(), response == "ready\n");
            if response.starts_with("error:") {
                assert_eq!(result.unwrap_err().to_string(), "no display");
            }
        }
    }

    fn finished(mode: Mode) -> Action {
        Action::Finish {
            w: 2,
            h: 1,
            px: vec![0xffff0000, 0xff00ff00],
            mode,
        }
    }

    #[test]
    fn png_and_jpeg_encode_argb_crops() {
        let image = image();
        let png = image.encode(ShotFormat::Png, 90).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 255, 0, 255]);

        let jpeg = image.encode(ShotFormat::Jpg, 90).unwrap();
        assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
        assert_eq!(image::load_from_memory(&jpeg).unwrap().dimensions(), (2, 1));
    }

    #[test]
    fn image_rejects_empty_or_mismatched_pixel_buffers() {
        assert!(LinuxImage::new(0, 1, vec![]).is_err());
        assert!(LinuxImage::new(2, 1, vec![0xffff0000]).is_err());
    }

    #[test]
    fn output_dir_uses_the_configured_folder() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            output_dir: dir.path().display().to_string(),
            ..Config::default()
        };
        assert_eq!(output_dir(&cfg), dir.path());
    }

    #[test]
    fn default_falls_back_to_copy_without_uploading() {
        let cfg = Config {
            screenshot_copy: false,
            screenshot_save: false,
            screenshot_upload: true,
            ..Config::default()
        };
        let clipboard = TestClipboard(Cell::new(0));

        deliver_with(&cfg, finished(Mode::Default), &clipboard, |_, _| {
            panic!("default must not save when saving is disabled")
        })
        .unwrap();

        assert_eq!(clipboard.0.get(), 1);
    }

    #[test]
    fn default_saves_as_configured_without_starting_an_upload() {
        let cfg = Config {
            screenshot_copy: false,
            screenshot_save: true,
            screenshot_upload: true,
            ..Config::default()
        };
        let clipboard = TestClipboard(Cell::new(0));
        let dir = tempfile::tempdir().unwrap();

        deliver_with(&cfg, finished(Mode::Default), &clipboard, |bytes, ext| {
            let path = dir.path().join(format!("shot.{ext}"));
            std::fs::write(&path, bytes).map_err(|error| error.to_string())?;
            Ok((path, bytes.len() as u64))
        })
        .unwrap();

        assert_eq!(clipboard.0.get(), 0);
        assert!(dir.path().join("shot.png").is_file());
    }

    #[test]
    fn copy_mode_copies_without_saving() {
        let cfg = Config::default();
        let clipboard = TestClipboard(Cell::new(0));
        deliver_with(&cfg, finished(Mode::Copy), &clipboard, |_, _| {
            panic!("copy mode must not save")
        })
        .unwrap();
        assert_eq!(clipboard.0.get(), 1);
    }

    #[test]
    fn save_mode_saves_without_copying() {
        let cfg = Config::default();
        let clipboard = TestClipboard(Cell::new(0));
        let dir = tempfile::tempdir().unwrap();
        let mut extension = String::new();

        deliver_with(&cfg, finished(Mode::Save), &clipboard, |bytes, ext| {
            extension = ext.into();
            let path = dir.path().join(format!("shot.{ext}"));
            std::fs::write(&path, bytes).map_err(|error| error.to_string())?;
            Ok((path, bytes.len() as u64))
        })
        .unwrap();

        assert_eq!(clipboard.0.get(), 0);
        assert_eq!(extension, "png");
        let saved = std::fs::read(dir.path().join("shot.png")).unwrap();
        assert_eq!(
            image::load_from_memory(&saved).unwrap().dimensions(),
            (2, 1)
        );
    }

    #[test]
    fn cancel_and_redraw_have_no_output_side_effects() {
        let cfg = Config::default();
        let clipboard = TestClipboard(Cell::new(0));
        for action in [Action::Cancel, Action::Redraw, Action::None] {
            deliver_with(&cfg, action, &clipboard, |_, _| {
                panic!("unfinished selections must not save")
            })
            .unwrap();
        }
        assert_eq!(clipboard.0.get(), 0);
    }

    #[test]
    fn recording_publishes_a_private_collision_safe_file_and_history() {
        const CHILD: &str = "GLINT_RECORDING_OUTPUT_TEST_CHILD";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = root.into_string().unwrap();
            let output = std::path::Path::new(&root).join("output");
            let cfg = Config {
                output_dir: output.display().to_string(),
                file_name: "capture".into(),
                ..Config::default()
            };
            fs::create_dir_all(&output).unwrap();
            fs::write(output.join("capture.mp4"), b"original").unwrap();
            fs::write(output.join("capture_2.mp4"), b"another original").unwrap();

            let recording = Recording::new(&cfg, true, false).unwrap();
            assert_eq!(
                fs::metadata(recording.path()).unwrap().permissions().mode() & 0o777,
                0o600
            );
            fs::write(recording.path(), b"finished video").unwrap();
            let published = recording.publish(4_250).unwrap();

            assert_eq!(published, output.join("capture_3.mp4"));
            assert_eq!(fs::read(&published).unwrap(), b"finished video");
            assert_eq!(
                fs::metadata(&published).unwrap().permissions().mode() & 0o777,
                fs::metadata(output.join("capture.mp4")).unwrap().permissions().mode() & 0o777
            );
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let config_home = root.path().join("config");
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::linux::output::tests::recording_publishes_a_private_collision_safe_file_and_history",
                "--nocapture",
            ])
            .env(CHILD, root.path())
            .env("HOME", root.path().join("home"))
            .env("XDG_CONFIG_HOME", &config_home)
            .status()
            .unwrap();
        assert!(status.success());

        let entries = history::all_in(&config_home.join("glint/history.jsonl"));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, Kind::Recording);
        assert_eq!(entries[0].path, Some(root.path().join("output/capture_3.mp4")));
        assert_eq!(entries[0].duration_ms, Some(4_250));
    }

    #[test]
    fn recording_rejects_a_zero_duration() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            output_dir: dir.path().display().to_string(),
            file_name: "capture".into(),
            ..Config::default()
        };
        let recording = Recording::new(&cfg, false, true).unwrap();
        fs::write(recording.path(), b"finished video").unwrap();

        assert!(recording.publish(0).is_err());
    }
}
