//! Reading a saved screenshot into the text index ([`glint_core::gallery::text`]): the saved
//! file is what's read, so nothing the editor masked is ever seen. Blocking and slow for a big
//! picture: call it off the UI thread.

use std::path::Path;
use std::time::UNIX_EPOCH;

use glint_core::gallery::text::{self, Store};
use glint_core::gallery::{Kind, path_id, thumb};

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

/// Reads the text in the screenshot at `path` as it is now; a picture that can't be decoded reads
/// as having none.
pub fn read(path: &Path) -> Result<Read, Error> {
    let failed = |e: std::io::Error| Error::Failed(format!("{}: {e}", path.display()));
    let meta = std::fs::metadata(path).map_err(failed)?;
    let modified = meta.modified().map_err(failed)?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let key = thumb::key(path, meta.len(), modified);
    let id = path_id(path);
    if meta.len() > LARGEST {
        return Ok(Read { id, key, text: String::new() });
    }
    let bytes = std::fs::read(path).map_err(failed)?;
    let Ok((w, h, px)) = glint_media::image::decode(&bytes) else { return Ok(Read { id, key, text: String::new() }) };
    let page = ocr::read(&px, w, h)?;

    Ok(Read { id, key, text: text::clean(&page.text()) })
}

/// Reads the screenshot at `path` into `store`, unless `wanted` says no by then (finding text was
/// turned off while it was read).
pub fn index(store: &Store, path: &Path, wanted: impl FnOnce() -> bool) -> Result<(), Error> {
    let read = read(path)?;
    if !wanted() {
        return Ok(());
    }

    store.append(read.id, read.key, &read.text).map_err(Error::Failed)
}
