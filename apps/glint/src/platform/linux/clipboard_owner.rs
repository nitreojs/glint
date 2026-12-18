use std::io::{Read, Write};
use std::process::{Command, Stdio};

use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};
use wl_clipboard_rs::paste::Seat;
use wl_clipboard_rs::watch::{ClipboardEvent, ClipboardType, Watcher};

pub(crate) const ARG: &str = "--clipboard-owner";

pub(crate) fn run() {
    if let Err(error) = copy() {
        fail(error);
    }
}

fn fail(error: String) -> ! {
    let _ = writeln!(std::io::stdout().lock(), "error: {error}");
    std::process::exit(1);
}

fn copy() -> Result<(), String> {
    let mut png = Vec::new();
    std::io::stdin()
        .read_to_end(&mut png)
        .map_err(|error| format!("couldn't read screenshot: {error}"))?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("expected a PNG screenshot".into());
    }

    let nonce =
        std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), std::process::id());
    let marker = format!("application/x-glint-{nonce:016x}");
    let mut options = Options::new();
    options.foreground(true);
    match options.prepare_copy_multi(vec![
        MimeSource {
            source: Source::Bytes(png.clone().into_boxed_slice()),
            mime_type: MimeType::Specific("image/png".into()),
        },
        MimeSource {
            source: Source::Bytes(Box::default()),
            mime_type: MimeType::Specific(marker.clone()),
        },
    ]) {
        Ok(copy) => {
            // Only serve flushes the selection. The parent's socket timeout bounds
            // this independent observer, which sees both current and future offers.
            std::thread::spawn(move || {
                if let Err(error) = confirm_selection(&marker) {
                    fail(error);
                }
            });
            copy.serve()
                .map_err(|error| format!("wayland clipboard: {error}"))
        }
        Err(wayland_error) if std::env::var_os("DISPLAY").is_some() => {
            x11_copy(&png).map_err(|error| {
                format!("wayland clipboard: {wayland_error}; x11 clipboard: {error}")
            })?;
            ready()
        }
        Err(error) => Err(format!("wayland clipboard: {error}")),
    }
}

fn confirm_selection(marker: &str) -> Result<(), String> {
    let mut watcher = Watcher::new(ClipboardType::Regular, Seat::Unspecified)
        .map_err(|error| format!("wayland clipboard: {error}"))?;
    while let Some(event) = watcher
        .next_event()
        .map_err(|error| format!("wayland clipboard: {error}"))?
    {
        if let ClipboardEvent::Changed { mime_types, .. } = event
            && mime_types.iter().any(|mime| mime == marker)
            && mime_types.iter().any(|mime| mime == "image/png")
        {
            return ready();
        }
    }
    Err("wayland clipboard confirmation cancelled".into())
}

fn ready() -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "ready")
        .and_then(|_| stdout.flush())
        .map_err(|error| error.to_string())
}

fn x11_copy(png: &[u8]) -> Result<(), String> {
    let mut child = Command::new("xclip")
        .args(["-selection", "clipboard", "-t", "image/png", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("couldn't start xclip: {error}"))?;
    let write = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("xclip stdin was unavailable"))
        .and_then(|mut stdin| stdin.write_all(png));
    // Default xclip forks the selection owner. Wait for the launcher, not a
    // single try_wait snapshot that can miss display or input errors.
    let status = child
        .wait()
        .map_err(|error| format!("couldn't check xclip: {error}"))?;
    if !status.success() {
        return Err(format!("xclip exited with {status}"));
    }
    write.map_err(|error| format!("couldn't send screenshot to xclip: {error}"))
}
