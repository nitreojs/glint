use std::ffi::OsString;
use std::path::PathBuf;

use glint_ui::launch::{DIAGNOSTICS_ARG, GALLERY_ARG};

pub const SETTINGS_ARG: &str = "--settings";
pub const SETTINGS_TITLE: &str = "glint settings";
pub const CLIP_ARG: &str = "--clip";

pub enum Launch {
    Tray,
    Settings,
    Diagnostics,
    Gallery(Option<PathBuf>),
    Clip(Option<PathBuf>),
    #[cfg(windows)]
    CaptureKeys,
}

impl Launch {
    pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Self {
        let args: Vec<_> = args.into_iter().collect();
        let following = |arg: &str| args.iter().position(|v| v == arg).map(|i| args.get(i + 1).map(PathBuf::from));
        #[cfg(windows)]
        if args.iter().any(|arg| arg == crate::settings::CAPTURE_ARG) {
            return Self::CaptureKeys;
        }
        if args.iter().any(|arg| arg == SETTINGS_ARG) {
            return Self::Settings;
        }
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
