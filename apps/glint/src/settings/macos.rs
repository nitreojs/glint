use eframe::egui::{ComboBox, Ui};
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
    let sources = ui.ctx().data_mut(|data| {
        let id = eframe::egui::Id::unique("macos-audio-sources");
        data.get_temp_mut_or_insert_with(id, glint_shell::macos::audio_sources).clone()
    });
    if let Some(mic) = cfg.audio_sources.iter_mut().find(|source| source.kind == SourceKind::Mic && source.enabled) {
        row(ui, look, "input device", 7.0, |ui| {
            let name = sources.iter().find(|source| source.mic && source.id == mic.device)
                .map_or(if mic.device.is_empty() { "system default" } else { "disconnected" }, |source| source.name.as_str());
            ComboBox::from_id_salt("microphone-source").selected_text(name).show_ui(ui, |ui| {
                ui.selectable_value(&mut mic.device, String::new(), "system default");
                for source in sources.iter().filter(|source| source.mic) {
                    ui.selectable_value(&mut mic.device, source.id.clone(), &source.name);
                }
            });
        });
    }

    let mut remove = None;
    for (index, app) in cfg.audio_sources.iter_mut().enumerate().filter(|(_, s)| s.kind == SourceKind::App) {
        row(ui, look, "app audio", 7.0, |ui| {
            ui.horizontal(|ui| {
                ComboBox::from_id_salt(("app-audio-source", index)).selected_text(if app.name.is_empty() { &app.app } else { &app.name })
                    .show_ui(ui, |ui| {
                        for source in sources.iter().filter(|source| !source.mic) {
                            if ui.selectable_label(app.app == source.id, &source.name).clicked() {
                                app.app.clone_from(&source.id);
                                app.name.clone_from(&source.name);
                            }
                        }
                    });
                if widgets::button(ui, look, "remove", widgets::Kind::Secondary, 25.0, true).clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        cfg.audio_sources.remove(index);
    }
    row(ui, look, "add app audio", 7.0, |ui| {
        ComboBox::from_id_salt("add-app-audio-source").selected_text("choose a running app").show_ui(ui, |ui| {
            for source in sources.iter().filter(|source| !source.mic) {
                let added = cfg.audio_sources.iter().any(|app| app.kind == SourceKind::App && app.app == source.id);
                if ui.add_enabled(!added, eframe::egui::Button::new(&source.name)).clicked() {
                    let mut app = AudioSource::new(SourceKind::App, cfg.audio_sources.len());
                    app.app.clone_from(&source.id);
                    app.name.clone_from(&source.name);
                    cfg.audio_sources.push(app);
                    ui.close();
                }
            }
        });
    });
}
