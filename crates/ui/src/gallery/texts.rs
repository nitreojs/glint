//! The gallery's side of the text index ([`glint_core::gallery::text`]): loading it off the UI
//! thread, and, in glint's gallery, tidying it as the list changes.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::SystemTime;

use glint_core::gallery::text::{Reads, Store};
use glint_core::gallery::{Item, Kind};
use glint_core::log::log;

/// What a gallery does with the text read in screenshots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Finding {
    /// Search ignores it, and nothing is kept.
    Off,
    /// Search uses what's been read (by glint).
    #[default]
    Read,
    /// Search uses it, and the gallery reads the screenshots that weren't and tidies the index.
    Fill,
}

impl Finding {
    pub(super) fn load(shared: &AtomicU8) -> Finding {
        match shared.load(Ordering::Relaxed) {
            0 => Finding::Off,
            2 => Finding::Fill,
            _ => Finding::Read,
        }
    }

    pub(super) fn store(self, shared: &AtomicU8) {
        shared.store(self as u8, Ordering::Relaxed);
    }
}

/// The index as the list thread watches it.
pub(super) struct Texts {
    store: Store,
    finding: Arc<AtomicU8>,
    /// Each screenshot's id and the key of its file, as listed last.
    live: HashMap<u64, u64>,
    listed: bool,
    sent: Option<(Finding, Option<(SystemTime, u64)>)>,
}

impl Texts {
    pub fn new(finding: Arc<AtomicU8>) -> Texts {
        Texts { store: Store::glint(), finding, live: HashMap::new(), listed: false, sent: None }
    }

    /// The list was read again.
    pub fn listed(&mut self, items: &[Item]) {
        let live: HashMap<u64, u64> = items.iter().filter(|i| i.kind == Kind::Shot).map(|i| (i.id, i.key())).collect();
        if live != self.live || !self.listed {
            self.live = live;
            self.listed = true;
            self.sent = None;
        }
    }

    /// What the index holds now, if that changed since the last call. glint's gallery drops what
    /// changed or went from the file first, but never because the list is empty: a folder that's
    /// away isn't a folder that's empty.
    pub fn poll(&mut self) -> Option<Arc<Reads>> {
        let finding = Finding::load(&self.finding);
        let stamp = if finding == Finding::Off { None } else { self.store.stamp() };
        if self.sent == Some((finding, stamp)) {
            return None;
        }
        let mut reads = if finding == Finding::Off { Reads::default() } else { self.store.load() };
        if finding == Finding::Fill && self.listed && !self.live.is_empty() {
            match self.store.compact(&reads, &self.live) {
                Ok(true) => reads = self.store.load(),
                Ok(false) => {}
                Err(e) => log(&format!("gallery: can't tidy the text index: {e}")),
            }
        }
        let stamp = if finding == Finding::Off { None } else { self.store.stamp() };
        self.sent = Some((finding, stamp));
        Some(Arc::new(reads))
    }
}
