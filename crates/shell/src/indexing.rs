//! Reading a saved screenshot into the text index ([`glint_core::gallery::text`]): the saved
//! file is what's read, so nothing the editor masked is ever seen. Blocking and slow for a big
//! picture: call it off the UI thread, or queue it for [`start`]'s thread.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::UNIX_EPOCH;

use glint_core::gallery::text::{self, Store};
use glint_core::gallery::{Kind, path_id};
use glint_core::log::log;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::ocr::{self, Error};

/// Past this size a file isn't read: it isn't a screenshot.
const LARGEST: u64 = 96 * 1024 * 1024;

/// What was read in a picture and which file it was.
pub struct Read {
    pub id: u64,
    pub key: u64,
    pub text: String,
}

/// Whether `path` is a picture the index holds.
pub fn indexable(path: &Path) -> bool {
    Kind::of(path) == Some(Kind::Shot)
}

/// Lets the calling thread give way to everything else.
pub fn background() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Reads the text in the screenshot at `path` as it is now; a picture that can't be decoded reads
/// as having none.
pub fn read(path: &Path) -> Result<Read, Error> {
    let failed = |e: std::io::Error| Error::Failed(format!("{}: {e}", path.display()));
    let meta = std::fs::metadata(path).map_err(failed)?;
    let modified = meta.modified().map_err(failed)?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let key = text::key(path, meta.len(), modified);
    let id = path_id(path);
    if meta.len() > LARGEST {
        return Ok(Read { id, key, text: String::new() });
    }
    let bytes = std::fs::read(path).map_err(failed)?;
    let Ok((w, h, px)) = glint_media::image::decode(&bytes) else { return Ok(Read { id, key, text: String::new() }) };
    let page = ocr::read(&px, w, h)?;

    Ok(Read { id, key, text: text::clean(&page.text()) })
}

/// Reads the screenshot at `path` into `store`, unless finding text is off by then.
pub fn index(store: &Store, path: &Path) -> Result<(), Error> {
    let read = read(path)?;

    store.append(read.id, read.key, path, &read.text, text::enabled).map(|_| ()).map_err(Error::Failed)
}

static QUEUE: OnceLock<Sender<PathBuf>> = OnceLock::new();

/// Starts the one thread that reads queued screenshots at low priority, after tidying the index
/// (or deleting it when finding text is off).
pub fn start() {
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let spawned = std::thread::Builder::new().name("find-text".into()).spawn(move || {
            background();
            let store = Store::glint();
            if text::enabled() {
                if let Err(e) = store.compact() {
                    log(&format!("find text: can't tidy the index: {e}"));
                }
            } else {
                store.clear();
            }
            let told = AtomicBool::new(false);
            while let Ok(path) = rx.recv() {
                match index(&store, &path) {
                    Ok(()) => {}
                    Err(Error::NoLanguage) => {
                        if !told.swap(true, Ordering::Relaxed) {
                            log(&format!("find text: {}", Error::NoLanguage.message()));
                        }
                    }
                    Err(error) => log(&format!("find text: {}: {}", path.display(), error.message())),
                }
            }
        });
        if let Err(e) = spawned {
            log(&format!("find text: {e}"));
        }
        tx
    });
}

/// Has the screenshot at `path` read in the background, once [`start`]ed.
pub fn queue(path: PathBuf) {
    if let Some(tx) = QUEUE.get() {
        let _ = tx.send(path);
    }
}
