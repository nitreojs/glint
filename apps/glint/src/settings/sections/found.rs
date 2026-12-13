use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::Ui;
use glint_core::gallery::text::Store;
use glint_ui::widgets::{self, Kind, Look, hint, row};

use crate::settings::SettingsApp;

const EVERY: Duration = Duration::from_secs(1);

/// What the "find text" row says of the index: how many screenshots were read, and whether Windows
/// can read text at all. The index is only counted and deleted on threads of their own.
pub(in crate::settings) struct Found {
    store: Store,
    read: Arc<AtomicUsize>,
    working: Arc<AtomicBool>,
    stamp: Option<(std::time::SystemTime, u64)>,
    checked: Option<Instant>,
    language: Arc<OnceLock<bool>>,
}

impl Found {
    pub fn new() -> Found {
        let language = Arc::new(OnceLock::new());
        let asked = language.clone();
        let _ = std::thread::Builder::new().name("text-language".into()).spawn(move || {
            let _ = asked.set(glint_shell::ocr::available());
        });
        Found {
            store: Store::glint(),
            read: Arc::new(AtomicUsize::new(0)),
            working: Arc::new(AtomicBool::new(false)),
            stamp: None,
            checked: None,
            language,
        }
    }

    fn refresh(&mut self) {
        if self.checked.is_some_and(|at| at.elapsed() < EVERY) || self.working.load(Ordering::Relaxed) {
            return;
        }
        self.checked = Some(Instant::now());
        let stamp = self.store.stamp();
        if stamp != self.stamp {
            self.stamp = stamp;
            self.work(false);
        }
    }

    /// Counts the pictures read, after deleting the index when `clear`.
    fn work(&self, clear: bool) {
        self.working.store(true, Ordering::Relaxed);
        let (store, read, working) = (self.store.clone(), self.read.clone(), self.working.clone());
        let spawned = std::thread::Builder::new().name("text-index".into()).spawn(move || {
            if clear {
                store.clear();
            }
            read.store(store.pictures(), Ordering::Relaxed);
            working.store(false, Ordering::Relaxed);
            crate::settings::repaint();
        });
        if spawned.is_err() {
            self.working.store(false, Ordering::Relaxed);
        }
    }

    fn clear(&mut self) {
        self.stamp = None;
        self.work(true);
    }

    /// Deletes the index: finding text was turned off.
    pub fn forget(&mut self) {
        self.clear();
    }
}

impl SettingsApp {
    pub(in crate::settings) fn find_text(&mut self, ui: &mut Ui, look: &Look) {
        let p = look.p;
        self.found.refresh();
        ui.ctx().request_repaint_after(EVERY);
        let mut clear = false;
        row(ui, look, "find text", 1.0, |ui| {
            let line = if self.cfg.find_text { "read in the background, on this pc" } else { "off" };
            widgets::toggle(ui, look, &mut self.cfg.find_text, line);
            if !self.cfg.find_text {
                hint(ui, "search matches names, folders and apps only", p.t3);
                return;
            }
            let read = self.found.read.load(Ordering::Relaxed);
            let what = if read == 1 { "screenshot" } else { "screenshots" };
            hint(ui, format!("gallery search finds a screenshot by the words in it · {read} {what} read so far"), p.t3);
            if self.found.language.get() == Some(&false) {
                hint(ui, "windows can't read text in any of your languages yet: add one under settings → time & language", p.warn);
            }
            ui.add_space(4.0);
            if widgets::button(ui, look, "clear what's been read", Kind::Secondary, 28.0, read > 0).clicked() {
                clear = true;
            }
        });
        if clear {
            self.found.clear();
        }
    }
}
