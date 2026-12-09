use eframe::egui::Ui;
use glint_core::config::Config;
use glint_core::config::audio::{AudioSource, SourceKind};
use glint_ui::widgets::{self, Look, hint, row, toggle_row};

use crate::macos::hotkeys;

const AUDIO: [(SourceKind, &str); 2] = [(SourceKind::Desktop, "system sound"), (SourceKind::Mic, "microphone")];

fn audio_enabled(cfg: &Config, kind: SourceKind) -> bool {
    cfg.audio_sources.iter().any(|source| source.kind == kind && source.enabled && source.records())
}

fn set_audio(cfg: &mut Config, kind: SourceKind, enabled: bool) {
    if enabled {
        if let Some(source) = cfg.audio_sources.iter_mut().find(|source| source.kind == kind && source.records()) {
            source.enabled = true;
        } else {
            cfg.audio_sources.push(AudioSource::new(kind, 0));
        }
    } else {
        for source in cfg.audio_sources.iter_mut().filter(|source| source.kind == kind) {
            source.enabled = false;
        }
    }
}

pub(super) fn hotkey_problem(cfg: &Config) -> Option<String> {
    if let Err(error) = cfg.check_hotkeys() {
        return Some(error);
    }
    let mut keys = Vec::new();
    for key in hotkeys::values(cfg) {
        let Some((code, modifiers, label)) = hotkeys::parse(key) else {
            return Some(format!("use a modifier and a letter, number or function key: {key}"));
        };
        if keys.contains(&(code, modifiers)) {
            return Some(format!("{label} is assigned twice"));
        }
        keys.push((code, modifiers));
    }
    None
}

pub(super) fn hotkey_rows(cfg: &mut Config, ui: &mut Ui, look: &Look) {
    for field in hotkeys::FIELDS {
        let value = field.edit(cfg);
        let mut shown = field.display(value).to_owned();
        row(ui, look, field.label, 7.0, |ui| {
            if widgets::text_field(ui, look, &mut shown, field.native_default, false).changed() {
                *value = shown;
            }
        });
    }
    if let Some(problem) = hotkey_problem(cfg) {
        hint(ui, problem, look.p.warn);
    }
}

pub(super) fn audio_rows(cfg: &mut Config, ui: &mut Ui, look: &Look) {
        for (kind, label) in AUDIO {
            let mut enabled = audio_enabled(cfg, kind);
            if toggle_row(ui, look, label, &mut enabled, "include in recordings").changed() {
                set_audio(cfg, kind, enabled);
            }
        }
}
