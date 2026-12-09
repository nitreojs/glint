//! glint's side of the gallery, which lists afterglow's clips too when afterglow is there (see
//! [`glint_ui::gallery`]): recordings open in the trimmer whichever app made them, and an upload
//! line shows once an uploader is set up.

#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;

use glint_core::config::Config;
use glint_core::gallery::{Item, Kind};
use glint_core::history::{self, Entry, Kind as HistoryKind};
use glint_core::log::log;
use glint_core::upload::{Destination, Payload};
use glint_ui::gallery::{self, Host, Setup};
use glint_ui::gallery::{Extra, Note, Work};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;

use crate::launch::SETTINGS_TITLE;

pub(crate) const APP: &str = "glint";
const UPLOAD: u32 = 1;
#[cfg(windows)]
const PLAYER: u32 = 2;

pub fn run(select: Option<PathBuf>) {
    let accent = Config::load().unwrap_or_default().accent_rgb();
    let setup = Setup { app: APP, accent, settings: SETTINGS_TITLE, empty: "nothing captured yet" };
    gallery::run(setup, Glint { uploadable: uploadable() }, select);
}

/// Brings the gallery forward, or starts it (on `select`, when given).
#[cfg(windows)]
pub(crate) fn open(select: Option<&Path>) {
    gallery::open(APP, select);
}

struct Glint {
    /// An uploader is set up in the settings.
    uploadable: bool,
}

fn uploadable() -> bool {
    Destination::from_config(&Config::load().unwrap_or_default()).is_ok()
}

impl Host for Glint {
    #[cfg(windows)]
    fn open_label(&self, item: &Item) -> &'static str {
        if item.kind == Kind::Recording { "trim…" } else { "open" }
    }

    fn open(&mut self, item: &Item, _background: bool) -> Result<(), String> {
        #[cfg(windows)]
        if item.kind == Kind::Recording {
            let exe = std::env::current_exe();
            return exe.and_then(|exe| gallery::open_editor(&exe, &item.path, _background))
                .map_err(|e| format!("can't open the trimmer: {e}"));
        }
        gallery::open_file(&item.path);
        Ok(())
    }

    fn extras(&self, _item: &Item, busy: bool) -> Vec<Extra> {
        let mut out = Vec::new();
        #[cfg(windows)]
        if _item.kind == Kind::Recording {
            out.push(Extra { key: PLAYER, name: "open in player", top: true });
        }
        if self.uploadable && !busy {
            out.push(Extra { key: UPLOAD, name: "upload", top: false });
        }
        out
    }

    fn pick(&mut self, key: u32, item: &Item, #[cfg(windows)] owner: HWND) -> Result<Option<Work>, String> {
        match key {
            UPLOAD => upload(
                item,
                #[cfg(windows)]
                owner,
            ).map(Some).map_err(|e| format!("couldn't upload: {e}")),
            #[cfg(windows)]
            PLAYER => {
                gallery::open_file(&item.path);
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn refocus(&mut self) {
        self.uploadable = uploadable();
    }
}

/// Uploads `item`, then remembers its link and copies it (as the settings say).
fn upload(item: &Item, #[cfg(windows)] owner: HWND) -> Result<Work, String> {
    let cfg = Config::load().unwrap_or_default();
    let dest = Destination::from_config(&cfg)?;
    let payload = Payload::file(&item.path)?;
    dest.check_size(&payload)?;
    let (path, size, copy_link) = (item.path.clone(), payload.size, cfg.upload_copy_link);
    let kind = if item.kind == Kind::Shot { HistoryKind::Shot } else { HistoryKind::Recording };
    #[cfg(windows)]
    let owner = owner.0 as isize;
    Ok(std::thread::spawn(move || {
        let url = crate::upload::upload(&dest, payload).map(|u| u.url).map_err(|e| {
            log(&format!("gallery: upload to {} failed: {e}", dest.name));
            format!("couldn't upload to {}: {e}", dest.name)
        })?;
        history::add(Entry::new(kind, Some(&path), size).with_url(&url));
        let copied = copy_link && {
            #[cfg(windows)]
            let result = glint_shell::clipboard::copy_text(Some(HWND(owner as _)), &url);
            #[cfg(target_os = "macos")]
            let result = glint_shell::macos::media::copy_link(&url);
            result.is_ok()
        };
        let text = if copied { "uploaded, link copied" } else { "uploaded" };
        Ok(Note { text: text.into(), link: Some(url) })
    }))
}
