//! The gallery's side of the text index ([`glint_core::gallery::text`]): loading it off the UI
//! thread, and, in glint's gallery, tidying it as the list changes.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use glint_core::gallery::text::{self, Reads, Store};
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
        let mode = if cfg!(target_os = "linux") { Finding::Off } else { self };
        shared.store(mode as u8, Ordering::Relaxed);
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_never_enables_the_text_index() {
    let shared = AtomicU8::new(0);
    for mode in [Finding::Read, Finding::Fill] {
        mode.store(&shared);
        assert_eq!(Finding::load(&shared), Finding::Off);
    }
}

/// The index as the list thread read it.
pub(super) struct Found {
    pub reads: Arc<Reads>,
    /// What the gallery does with it now: [`Finding::Off`] whenever the setting is off.
    pub finding: Finding,
    /// The file is there.
    pub present: bool,
}

struct Loaded {
    finding: Finding,
    len: u64,
    own: u64,
}

/// The index as the list thread watches it.
pub(super) struct Texts {
    store: Store,
    finding: Arc<AtomicU8>,
    /// Bytes this window's own reading appended, which it already has.
    own: Arc<AtomicU64>,
    live: HashSet<(u64, u64)>,
    tidy: bool,
    loaded: Option<Loaded>,
}

impl Texts {
    pub fn new(finding: Arc<AtomicU8>, own: Arc<AtomicU64>) -> Texts {
        Texts { store: Store::glint(), finding, own, live: HashSet::new(), tidy: true, loaded: None }
    }

    /// The list was read again: what was deleted since is dropped from the index.
    pub fn listed(&mut self, items: &[Item]) {
        if cfg!(target_os = "linux") {
            return;
        }
        let live: HashSet<(u64, u64)> = items.iter().filter(|i| i.kind == Kind::Shot).map(|i| (i.id, i.key())).collect();
        if live != self.live {
            self.live = live;
            self.tidy = true;
        }
    }

    /// What the index holds now, if it changed since the last call other than by this window's own
    /// reading. Any gallery that finds the setting off deletes the index.
    pub fn poll(&mut self) -> Option<Found> {
        // An unsupported index must not even be cleared when the setting is off.
        if cfg!(target_os = "linux") {
            return None;
        }
        let wanted = text::enabled();
        if !wanted && self.store.stamp().is_some() {
            self.store.clear();
        }
        let finding = if wanted { Finding::load(&self.finding) } else { Finding::Off };
        let own = self.own.load(Ordering::Relaxed);
        let len = if finding == Finding::Off { 0 } else { self.store.stamp().map_or(0, |(_, len)| len) };
        let tidy = finding == Finding::Fill && self.tidy;
        let unchanged = self.loaded.as_ref().is_some_and(|l| l.finding == finding && len == l.len + (own - l.own));
        if unchanged && !tidy {
            return None;
        }
        if tidy {
            self.tidy = false;
            if let Err(e) = self.store.compact() {
                log(&format!("gallery: can't tidy the text index: {e}"));
            }
        }
        let own = self.own.load(Ordering::Relaxed);
        let reads = if finding == Finding::Off { Reads::default() } else { self.store.load() };
        self.loaded = Some(Loaded { finding, len: reads.bytes(), own });
        let present = finding != Finding::Off && self.store.stamp().is_some();
        Some(Found { reads: Arc::new(reads), finding, present })
    }
}
