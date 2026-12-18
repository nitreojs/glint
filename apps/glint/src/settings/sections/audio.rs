#[cfg(windows)]
use eframe::egui::Ui;
#[cfg(windows)]
use glint_ui::widgets::Look;

#[cfg(windows)]
use crate::settings::SettingsApp;

#[cfg(windows)]
impl SettingsApp {
    pub(in crate::settings) fn audio(&mut self, ui: &mut Ui, look: &Look) {
        self.audio.show(ui, look, &mut self.cfg.audio_sources, &mut self.cfg.audio_track_names);
    }
}

#[cfg(target_os = "linux")]
use eframe::egui::{ComboBox, Ui};
#[cfg(target_os = "linux")]
use glint_core::config::Config;
#[cfg(target_os = "linux")]
use glint_core::config::audio::{AudioSource, SourceKind};
#[cfg(target_os = "linux")]
use glint_ui::widgets::{self, Look};

#[cfg(target_os = "linux")]
use crate::settings::SettingsApp;

#[cfg(target_os = "linux")]
pub(super) fn changes(before: &Config, after: &Config) -> usize {
    let mut changes = 0;
    for kind in [SourceKind::Desktop, SourceKind::Mic] {
        let before: Vec<_> = before.audio_sources.iter().filter(|source| source.kind == kind).collect();
        let after: Vec<_> = after.audio_sources.iter().filter(|source| source.kind == kind).collect();
        changes += before
            .iter()
            .zip(&after)
            .map(|(a, b)| usize::from(a.enabled != b.enabled) + usize::from(kind == SourceKind::Mic && a.device != b.device))
            .sum::<usize>()
            + before.len().abs_diff(after.len());
    }
    changes
}

#[cfg(target_os = "linux")]
pub(super) fn reset(cfg: &mut Config) {
    for source in cfg.audio_sources.iter_mut().filter(|source| matches!(source.kind, SourceKind::Desktop | SourceKind::Mic)) {
        source.enabled = false;
    }
}

#[cfg(target_os = "linux")]
fn enabled(cfg: &Config, kind: SourceKind) -> bool {
    cfg.audio_sources.iter().any(|source| source.kind == kind && source.enabled)
}

#[cfg(target_os = "linux")]
fn set_enabled(cfg: &mut Config, kind: SourceKind, enabled: bool) {
    if enabled {
        if let Some(source) = cfg.audio_sources.iter_mut().find(|source| source.kind == kind) {
            source.enabled = true;
        } else {
            let nth = cfg.audio_sources.len();
            cfg.audio_sources.push(AudioSource::new(kind, nth));
        }
    } else {
        for source in cfg.audio_sources.iter_mut().filter(|source| source.kind == kind) {
            source.enabled = false;
        }
    }
}

#[cfg(target_os = "linux")]
type Scan = Result<Vec<(String, String)>, String>;

#[cfg(target_os = "linux")]
pub(in crate::settings) struct Devices {
    enumerate: std::sync::Arc<dyn Fn() -> Scan + Send + Sync>,
    pending: Option<std::sync::mpsc::Receiver<Scan>>,
    stale: bool,
    result: Option<Scan>,
    next: f64,
}

#[cfg(target_os = "linux")]
impl Devices {
    pub(in crate::settings) fn new(enumerate: impl Fn() -> Scan + Send + Sync + 'static) -> Self {
        Self { enumerate: std::sync::Arc::new(enumerate), pending: None, stale: false, result: None, next: 0.0 }
    }

    pub(in crate::settings) fn leave(&mut self) {
        // Let an outstanding scan finish before starting another, but ignore its old snapshot.
        self.stale = self.pending.is_some();
        self.result = None;
        self.next = 0.0;
    }

    fn poll(&mut self, ui: &Ui) {
        use std::sync::mpsc::{self, TryRecvError};
        use std::time::Duration;
        let now = ui.input(|i| i.time);
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err("microphone scan stopped".into()),
                Err(TryRecvError::Empty) => return,
            };
            self.pending = None;
            if !self.stale {
                self.result = Some(result);
                self.next = now + 2.0;
            }
            self.stale = false;
        }
        if now >= self.next {
            let (tx, rx) = mpsc::channel();
            let enumerate = self.enumerate.clone();
            let ctx = ui.ctx().clone();
            match std::thread::Builder::new().spawn(move || {
                let _ = tx.send(enumerate());
                ctx.request_repaint();
            }) {
                Ok(_) => self.pending = Some(rx),
                Err(e) => self.result = Some(Err(e.to_string())),
            }
            self.next = now + 2.0;
        }
        ui.ctx().request_repaint_after(Duration::from_secs_f64(self.next - now));
    }
}

#[cfg(target_os = "linux")]
fn rows(cfg: &mut Config, ui: &mut Ui, look: &Look, devices: Option<&Scan>) {
    for (kind, label) in [(SourceKind::Desktop, "system sound"), (SourceKind::Mic, "microphone")] {
        let mut on = enabled(cfg, kind);
        if widgets::toggle_row(ui, look, label, &mut on, "include in recordings").changed() {
            set_enabled(cfg, kind, on);
        }
    }

    let choices = devices.and_then(|scan| scan.as_deref().ok()).unwrap_or_default();
    if let Some(mic) = cfg.audio_sources.iter_mut().find(|source| source.kind == SourceKind::Mic && source.enabled) {
        let selected = match devices {
            _ if mic.device.is_empty() => "system default",
            None => "checking...",
            Some(Err(_)) => "unavailable",
            Some(Ok(list)) => list.iter().find(|(id, _)| id == &mic.device).map_or("disconnected", |(_, label)| label.as_str()),
        };
        widgets::row(ui, look, "input device", 7.0, |ui| {
            ComboBox::from_id_salt("linux-microphone-source").selected_text(selected).show_ui(ui, |ui| {
                ui.selectable_value(&mut mic.device, String::new(), "system default");
                for (id, label) in choices {
                    ui.selectable_value(&mut mic.device, id.clone(), label);
                }
            });
        });
    }
    if let Some(Err(error)) = devices {
        widgets::note_row(ui, look, &format!("couldn't list microphones: {error}"));
    }
    widgets::note_row(ui, look, "system sound and microphone use separate tracks");
}

#[cfg(target_os = "linux")]
impl SettingsApp {
    pub(in crate::settings) fn audio(&mut self, ui: &mut Ui, look: &Look) {
        self.audio_devices.poll(ui);
        rows(&mut self.cfg, ui, look, self.audio_devices.result.as_ref());
    }
}
