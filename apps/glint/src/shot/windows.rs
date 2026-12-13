use glint_core::config::Config;
use glint_core::geom::rect::Rect;
use glint_core::history::Kind;
use glint_core::naming::{Source, Subject};
use glint_core::upload::Payload;
use windows::Win32::Foundation::HWND;

use crate::output::{self, Delivered, ShotActions, UploadScreenshot};
use crate::platform::paths::output_dir;
use crate::platform::windows_backend::WindowsClipboard;
use crate::upload;

use super::editor::Output;

/// A finished screenshot as 0xAARRGGBB rows, and what to do with it.
pub(crate) struct Shot {
    pub pixels: Vec<u32>,
    pub w: u32,
    pub h: u32,
    /// The top byte is alpha (a multi-window shot); otherwise it's garbage and the shot is opaque.
    pub alpha: bool,
    /// Where the image was on the desktop.
    pub at: Rect,
    pub output: Output,
    /// The app window it shows, when it shows one app's window (or a part of it).
    pub source: Option<Source>,
}

pub(crate) fn deliver(shot: &Shot, cfg: &Config, owner: HWND, subject: Subject<'_>) -> Result<(Delivered, bool), String> {
    let subject = shot.source.as_ref().map_or(subject, Subject::Window);
    let uploading = match shot.output {
        Output::Default => cfg.screenshot_upload,
        Output::Upload => true,
        _ => false,
    };
    let actions = match shot.output {
        Output::Default => ShotActions::from_settings(cfg, uploading),
        Output::Copy => ShotActions { copy: true, save: false },
        Output::Save => ShotActions { copy: false, save: true },
        Output::Upload | Output::Pin | Output::Text | Output::Scroll => ShotActions { copy: false, save: false },
    };
    let save = |bytes: &[u8], ext: &str| output::save_shot(bytes, cfg, || output_dir(cfg), subject, ext);
    let upload = |path, name, bytes| upload::start(cfg, Kind::Shot, path, Payload::bytes(name, bytes), owner);
    output::deliver(shot, &WindowsClipboard(owner), cfg, save, subject, actions,
        uploading.then_some(&upload as UploadScreenshot<'_>),
    ).map(|delivered| (delivered, uploading))
}
