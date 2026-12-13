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
use glint_ui::gallery::{self, Finding, Handle, Host, Setup};
use glint_ui::gallery::{Extra, Note, Work};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;

use crate::launch::SETTINGS_TITLE;

pub(crate) const APP: &str = "glint";
const UPLOAD: u32 = 1;
const PLAYER: u32 = 2;
#[cfg(target_os = "macos")]
const CANCEL_UPLOAD: u32 = 3;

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
    fn open_label(&self, item: &Item) -> &'static str {
        if item.kind == Kind::Recording { "trim…" } else { "open" }
    }

    fn open(&mut self, item: &Item, background: bool) -> Result<(), String> {
        if item.kind == Kind::Recording {
            let exe = std::env::current_exe();
            return exe.and_then(|exe| gallery::open_editor(&exe, &item.path, background))
                .map_err(|e| format!("can't open the trimmer: {e}"));
        }
        gallery::open_file(&item.path);
        Ok(())
    }

    fn extras(&self, item: &Item, busy: bool) -> Vec<Extra> {
        let mut out = Vec::new();
        if item.kind == Kind::Recording {
            out.push(Extra { key: PLAYER, name: "open in player", top: true });
        }
        #[cfg(target_os = "macos")]
        if busy {
            out.push(Extra { key: CANCEL_UPLOAD, name: "cancel upload", top: false });
        }
        if self.uploadable && !busy {
            out.push(Extra { key: UPLOAD, name: "upload", top: false });
        }
        out
    }

    #[cfg(target_os = "macos")]
    fn can_pick_busy(&self, key: u32) -> bool {
        key == CANCEL_UPLOAD
    }

    fn pick(&mut self, key: u32, item: &Item, owner: Handle) -> Result<Option<Work>, String> {
        match key {
            #[cfg(target_os = "macos")]
            CANCEL_UPLOAD => {
                crate::upload::cancel(Some(&item.path));
                Ok(None)
            }
            UPLOAD => upload(item, owner).map(Some).map_err(|e| format!("couldn't upload: {e}")),
            PLAYER => {
                gallery::open_file(&item.path);
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn finding(&self) -> Finding {
        match (Config::load().unwrap_or_default().find_text, cfg!(windows)) {
            (false, _) => Finding::Off,
            (true, true) => Finding::Fill,
            (true, false) => Finding::Read,
        }
    }

    fn refocus(&mut self) {
        self.uploadable = uploadable();
    }

    fn reads_text(&self, item: &Item) -> bool {
        cfg!(windows) && item.kind == Kind::Shot
    }

    #[cfg(windows)]
    fn read_text(&mut self, item: &Item, owner: Handle) -> Result<Work, String> {
        let (path, owner) = (item.path.clone(), owner.hwnd().0 as isize);
        Ok(std::thread::spawn(move || read_text(&path, HWND(owner as _))))
    }
}

/// Copies the text the screenshot at `path` shows, or its QR codes' contents; the toast says what
/// and offers what else it found.
#[cfg(windows)]
fn read_text(path: &Path, owner: HWND) -> Result<Note, String> {
    use crate::shot::read::{self, Copied};

    let found = read::read_file(path)?;
    let note = |text: String| Note { text, link: None, copy: None };
    Ok(match read::copy(found, Some(owner))? {
        Copied::Text { lines, codes, .. } => {
            let copy = (!codes.is_empty()).then(|| ("copy qr code", codes.join("\n")));
            Note { copy, ..note(format!("copied {} of text", read::lines(lines))) }
        }
        Copied::Codes(codes) => {
            let link = codes.first().filter(|c| codes.len() == 1 && (c.starts_with("https://") || c.starts_with("http://"))).cloned();
            let text = if codes.len() == 1 { "copied the qr code".into() } else { format!("copied {} qr codes", codes.len()) };
            Note { link, ..note(text) }
        }
        Copied::Nothing => note("no text found · the clipboard wasn't changed".into()),
    })
}

/// Uploads `item`, then remembers its link and copies it (as the settings say).
fn upload(item: &Item, owner: Handle) -> Result<Work, String> {
    let cfg = Config::load().unwrap_or_default();
    let dest = Destination::from_config(&cfg)?;
    let payload = Payload::file(&item.path)?;
    dest.check_size(&payload)?;
    let (path, size, copy_link) = (item.path.clone(), payload.size, cfg.upload_copy_link);
    let kind = if item.kind == Kind::Shot { HistoryKind::Shot } else { HistoryKind::Recording };
    #[cfg(windows)]
    let owner = owner.hwnd().0 as isize;
    #[cfg(target_os = "macos")]
    let _ = owner;
    Ok(std::thread::spawn(move || {
        let url = match crate::upload::upload(&dest, payload,
            #[cfg(target_os = "macos")]
            &path,
        ) {
            Ok(uploaded) => uploaded.url,
            #[cfg(target_os = "macos")]
            Err(error) if error == crate::upload::CANCELLED => return Ok(Note { text: error, link: None, copy: None }),
            Err(error) => {
                log(&format!("gallery: upload to {} failed: {error}", dest.name));
                return Err(format!("couldn't upload to {}: {error}", dest.name));
            }
        };
        history::add(Entry::new(kind, Some(&path), size).with_url(&url));
        let copied = copy_link && {
            #[cfg(windows)]
            let result = glint_shell::clipboard::copy_text(Some(HWND(owner as _)), &url);
            #[cfg(target_os = "macos")]
            let result = glint_shell::macos::media::copy_link(&url);
            result.is_ok()
        };
        let text = if copied { "uploaded, link copied" } else { "uploaded" };
        Ok(Note { text: text.into(), link: Some(url), copy: None })
    }))
}
