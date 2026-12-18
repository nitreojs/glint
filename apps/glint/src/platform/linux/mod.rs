use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use glint_core::config::Config;
use glint_core::paths::app_dir;

use crate::shot::editor::linux::Action;

pub(crate) mod clipboard_owner;
pub(crate) mod output;
pub(crate) mod portal;
pub(crate) mod record;
pub(crate) mod tray;
pub(crate) mod wayland;

pub(crate) use output::output_dir;

pub(crate) fn screenshot() -> Result<(), String> {
    let lock = app_dir().join("screenshot.lock");
    let _lock = try_lock_at(&lock).map_err(|error| {
        if error.kind() == io::ErrorKind::WouldBlock {
            "a capture is already in progress".to_owned()
        } else {
            format!("couldn't acquire screenshot lock: {error}")
        }
    })?;
    let cfg = Config::load().map_err(|error| format!("couldn't load settings: {error}"))?;
    let action: Action = match wayland::pick(&cfg)? {
        Some(action) => action,
        None => portal::pick(&cfg)?,
    };
    output::deliver(&cfg, action)
}

fn try_lock_at(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    // SAFETY: the descriptor belongs to `file` and remains open for the duration of this call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Ok(file)
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_lock_excludes_another_picker_until_released() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("screenshot.lock");

        let first = try_lock_at(&path).unwrap();
        let second = try_lock_at(&path).unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
        drop(first);
        assert!(try_lock_at(&path).is_ok());
    }
}
