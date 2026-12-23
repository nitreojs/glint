use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(not(target_os = "linux"))]
use glint_ui::launch::DIAGNOSTICS_ARG;
use glint_ui::launch::GALLERY_ARG;

pub const SETTINGS_ARG: &str = "--settings";
pub const SETTINGS_TITLE: &str = "glint settings";
pub const CLIP_ARG: &str = "--clip";
#[cfg(target_os = "linux")]
pub const SCREENSHOT_ARG: &str = "--screenshot";
#[cfg(target_os = "linux")]
pub const RECORD_ARG: &str = "--record";
#[cfg(target_os = "linux")]
pub const PAUSE_RECORDING_ARG: &str = "--pause-recording";
#[cfg(target_os = "linux")]
pub const STOP_RECORDING_ARG: &str = "--stop-recording";

pub enum Launch {
    Tray,
    Settings,
    Diagnostics,
    Gallery(Option<PathBuf>),
    Clip(Option<PathBuf>),
    #[cfg(windows)]
    CaptureKeys,
    #[cfg(target_os = "linux")]
    Screenshot,
    #[cfg(target_os = "linux")]
    Record,
    #[cfg(target_os = "linux")]
    PauseRecording,
    #[cfg(target_os = "linux")]
    StopRecording(Option<String>),
    #[cfg(target_os = "linux")]
    Invalid(String),
}

impl Launch {
    pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Self {
        let args: Vec<_> = args.into_iter().collect();
        if args.is_empty() {
            return Self::Tray;
        }
        #[cfg(windows)]
        if args.iter().any(|arg| arg == crate::settings::CAPTURE_ARG) {
            return Self::CaptureKeys;
        }
        if (!cfg!(target_os = "linux") || args.len() == 1) && args.iter().any(|arg| arg == SETTINGS_ARG) {
            return Self::Settings;
        }
        #[cfg(target_os = "linux")]
        match args.as_slice() {
            [arg] if arg == GALLERY_ARG => Self::Gallery(None),
            [flag, path] if flag == GALLERY_ARG && !path.as_encoded_bytes().starts_with(b"-") => {
                Self::Gallery(Some(PathBuf::from(path)))
            }
            [flag, _, extra, ..] | [flag, extra] if flag == GALLERY_ARG => {
                Self::Invalid(format!("unexpected argument: {}", extra.to_string_lossy()))
            }
            [arg] if arg == SCREENSHOT_ARG => Self::Screenshot,
            [arg] if arg == RECORD_ARG => Self::Record,
            [arg] if arg == PAUSE_RECORDING_ARG => Self::PauseRecording,
            [arg] if arg == STOP_RECORDING_ARG => Self::StopRecording(None),
            [flag, id] if flag == STOP_RECORDING_ARG => match id.to_str() {
                Some(id) if Self::valid_session_id(id) => Self::StopRecording(Some(id.into())),
                _ => Self::Invalid(format!(
                    "invalid recording session id: {}",
                    id.to_string_lossy()
                )),
            },
            [flag, extra, ..]
                if flag == SETTINGS_ARG || flag == SCREENSHOT_ARG || flag == RECORD_ARG =>
            {
                Self::Invalid(format!("unexpected argument: {}", extra.to_string_lossy()))
            }
            [flag, extra, ..] if flag == STOP_RECORDING_ARG || flag == PAUSE_RECORDING_ARG => {
                Self::Invalid(format!("unexpected argument: {}", extra.to_string_lossy()))
            }
            _ => Self::Invalid(format!("unsupported argument: {}", args[0].to_string_lossy())),
        }
        #[cfg(not(target_os = "linux"))]
        {
            let following = |arg: &str| args.iter().position(|v| v == arg).map(|i| args.get(i + 1).map(PathBuf::from));
            if args.iter().any(|arg| arg == DIAGNOSTICS_ARG) {
                return Self::Diagnostics;
            }
            if let Some(path) = following(CLIP_ARG) {
                return Self::Clip(path);
            }
            if let Some(path) = following(GALLERY_ARG) {
                return Self::Gallery(path);
            }
            Self::Tray
        }
    }

    #[cfg(target_os = "linux")]
    fn valid_session_id(id: &str) -> bool {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn no_arguments_start_the_tray() {
        assert!(matches!(Launch::from_args([]), Launch::Tray));
    }

    #[test]
    fn settings_argument_starts_settings() {
        assert!(matches!(
            Launch::from_args([OsString::from("--settings")]),
            Launch::Settings
        ));
    }

    #[test]
    fn gallery_dispatch_preserves_the_optional_native_path() {
        use std::os::unix::ffi::OsStrExt;

        let native = std::ffi::OsStr::from_bytes(b"captures/\xff.png");
        for path in [None, Some(native), Some("my shot.png".as_ref())] {
            let args = [OsString::from("--gallery")]
                .into_iter()
                .chain(path.map(OsString::from));
            let Launch::Gallery(select) = Launch::from_args(args) else {
                panic!("expected gallery for {path:?}");
            };
            assert_eq!(select.as_deref(), path.map(std::path::Path::new));
        }
    }

    #[test]
    fn gallery_rejects_mixed_flags_and_extra_arguments() {
        for args in [
            &["--gallery", "--settings"][..],
            &["--record", "--gallery"],
            &["--gallery", "--diagnostics"],
            &["--gallery", "-x"],
            &["--gallery", "one.png", "two.png"],
            &["--gallery", "one.png", "--record"],
        ] {
            assert!(
                matches!(Launch::from_args(args.iter().map(OsString::from)), Launch::Invalid(_)),
                "{args:?}"
            );
        }
    }

    #[test]
    fn diagnostics_is_still_unsupported() {
        assert!(matches!(
            Launch::from_args([OsString::from("--diagnostics")]),
            Launch::Invalid(error) if error == "unsupported argument: --diagnostics"
        ));
    }

    #[test]
    fn screenshot_argument_does_not_start_the_tray() {
        assert!(matches!(
            Launch::from_args([OsString::from("--screenshot")]),
            Launch::Screenshot
        ));
    }

    #[test]
    fn record_argument_starts_recording() {
        assert!(matches!(
            Launch::from_args([OsString::from("--record")]),
            Launch::Record
        ));
    }

    #[test]
    fn stop_recording_without_id_targets_the_live_owner() {
        assert!(matches!(
            Launch::from_args([OsString::from("--stop-recording")]),
            Launch::StopRecording(None)
        ));
    }

    #[test]
    fn stop_recording_accepts_an_exact_lowercase_hex_id() {
        let id = "0123456789abcdef0123456789abcdef";
        assert!(matches!(
            Launch::from_args([OsString::from("--stop-recording"), OsString::from(id)]),
            Launch::StopRecording(Some(value)) if value == id
        ));
    }

    #[test]
    fn stop_recording_rejects_ids_that_are_not_exact_lowercase_hex() {
        for id in [
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef0123456789ABCDEf",
            "0123456789abcdef0123456789abcdeggh",
        ] {
            assert!(matches!(
                Launch::from_args([
                    OsString::from("--stop-recording"),
                    OsString::from(id)
                ]),
                Launch::Invalid(error) if error.contains(id)
            ));
        }
    }

    #[test]
    fn record_arguments_reject_extra_arguments() {
        for flag in ["--record", "--stop-recording", "--pause-recording"] {
            let Launch::Invalid(error) = Launch::from_args([
                OsString::from(flag),
                OsString::from("extra"),
                OsString::from("another"),
            ]) else {
                panic!("{flag} must reject extra arguments");
            };
            assert!(error.contains("extra"));
        }
    }

    #[test]
    fn unknown_arguments_do_not_start_the_tray() {
        let Launch::Invalid(error) = Launch::from_args([OsString::from("--unknown")]) else {
            panic!("unknown arguments must be rejected");
        };
        assert!(error.contains("--unknown"));
    }

    #[test]
    fn extra_arguments_are_rejected() {
        let Launch::Invalid(error) =
            Launch::from_args([OsString::from("--settings"), OsString::from("extra")])
        else {
            panic!("extra arguments must be rejected");
        };
        assert!(error.contains("extra"));
    }
}
