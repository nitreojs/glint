//! Reading the screenshots the index lacks, one at a time on a thread of its own at low priority,
//! newest first: the text of each goes into the index file and back to the window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use glint_core::gallery::text::{self, Store};
use glint_core::log::log;
use glint_shell::indexing;
use glint_shell::ocr::Error;

/// A rest after each picture, so reading never keeps a core busy.
const REST: Duration = Duration::from_millis(120);

pub(super) enum Done {
    Read { id: u64, key: u64, text: String },
    /// Windows can't read text in any of the user's languages.
    NoLanguage,
}

struct Batch {
    generation: u64,
    paths: Vec<PathBuf>,
}

pub(super) struct Filler {
    tx: Sender<Batch>,
    rx: Receiver<Done>,
    generation: Arc<AtomicU64>,
    sent: u64,
}

impl Filler {
    pub fn start(ctx: &egui::Context, store: Store, appended: Arc<AtomicU64>) -> Filler {
        let (tx, jobs) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let (ctx, current) = (ctx.clone(), generation.clone());
        let spawned = std::thread::Builder::new().name("find-text".into()).spawn(move || work(&jobs, &results, &store, &current, &ctx, &appended));
        if let Err(e) = spawned {
            log(&format!("gallery: can't read text in screenshots: {e}"));
        }
        Filler { tx, rx, generation, sent: 0 }
    }

    /// Reads these, in order, after what was asked before.
    pub fn read(&mut self, paths: Vec<PathBuf>) {
        let _ = self.tx.send(Batch { generation: self.sent, paths });
    }

    /// Drops everything asked and not yet read.
    pub fn stop(&mut self) {
        self.sent = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
    }

    pub fn poll(&self) -> Option<Done> {
        self.rx.try_recv().ok()
    }
}

fn work(jobs: &Receiver<Batch>, results: &Sender<Done>, store: &Store, current: &AtomicU64, ctx: &egui::Context, appended: &AtomicU64) {
    indexing::background();
    while let Ok(batch) = jobs.recv() {
        for path in batch.paths {
            if current.load(Ordering::Relaxed) != batch.generation {
                break;
            }
            match indexing::read(&path) {
                Ok(read) => {
                    if current.load(Ordering::Relaxed) != batch.generation {
                        break;
                    }
                    match store.append(read.id, read.key, &path, &read.text, text::enabled) {
                        Ok(Some(bytes)) => {
                            appended.fetch_add(bytes, Ordering::Relaxed);
                        }
                        Ok(None) => break,
                        Err(e) => {
                            log(&format!("gallery: {e}"));
                            continue;
                        }
                    }
                    if results.send(Done::Read { id: read.id, key: read.key, text: read.text }).is_err() {
                        return;
                    }
                }
                Err(Error::NoLanguage) => {
                    let _ = results.send(Done::NoLanguage);
                    break;
                }
                Err(e) => log(&format!("gallery: no text read in {}: {}", path.display(), e.message())),
            }
            ctx.request_repaint();
            std::thread::sleep(REST);
        }
    }
}
