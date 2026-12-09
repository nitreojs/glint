use std::fs;

use eframe::egui::Ui;
use glint_core::config::audio::{AudioSource, SourceKind};
use glint_core::config::{CodecName, Config};
use glint_core::icon::icon_rgba;
use glint_core::naming::{GLINT, pattern_problem};
use glint_core::paths::app_dir;
use glint_ui::settings::{self as frame, Pages};
use glint_ui::widgets::{self, Look, hint, row, toggle_row};

use super::{hotkeys, output_dir};

#[derive(Clone, Copy, PartialEq)]
enum Page { General, Screenshots, Recording, Output }

const PAGES: [Page; 4] = [Page::General, Page::Recording, Page::Screenshots, Page::Output];
const AUDIO: [(SourceKind, &str); 2] = [(SourceKind::Desktop, "system sound"), (SourceKind::Mic, "microphone")];

struct Settings {
    saved: Config,
    cfg: Config,
    error: Option<String>,
}

pub(super) fn run() {
    let (cfg, error) = match Config::load() {
        Ok(cfg) => (cfg, None),
        Err(error) => (Config::default(), Some(error)),
    };
    let icon = icon_rgba(64, cfg.accent_rgb());
    let settings = Settings { saved: cfg.clone(), cfg, error };
    frame::run("glint settings", app_dir().join("settings-window.json"), icon, settings);
}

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

fn hotkey_problem(cfg: &Config) -> Option<String> {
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

impl Settings {
    fn general(&mut self, ui: &mut Ui, look: &Look) {
        let fields = [
            ("screenshot", &mut self.cfg.screenshot_hotkey, "Ctrl+PrintScreen", "Ctrl+Shift+4"),
            ("record region", &mut self.cfg.hotkey, "Ctrl+Alt+PrintScreen", "Ctrl+Alt+Shift+4"),
            ("this monitor", &mut self.cfg.monitor_hotkey, "Alt+PrintScreen", "Ctrl+Shift+3"),
            ("all screens", &mut self.cfg.fullscreen_hotkey, "PrintScreen", "Ctrl+Alt+Shift+3"),
        ];
        for (label, value, stored, default) in fields {
            let mut shown = if value == stored { default.to_string() } else { value.clone() };
            row(ui, look, label, 7.0, |ui| {
                if widgets::text_field(ui, look, &mut shown, default, false).changed() {
                    value.clone_from(&shown);
                }
            });
        }
        if let Some(problem) = hotkey_problem(&self.cfg) {
            hint(ui, problem, look.p.warn);
        }
        toggle_row(ui, look, "capture status", &mut self.cfg.notify_success, "show the result in the menu bar tooltip");
    }

    fn screenshots(&mut self, ui: &mut Ui, look: &Look) {
        glint_ui::screenshot::format_rows(ui, look, &mut self.cfg);
        toggle_row(ui, look, "mouse cursor", &mut self.cfg.screenshot_cursor, "include on region and monitor screenshots");
        row(ui, look, "after capture", 1.0, |ui| {
            widgets::checkbox(ui, look, &mut self.cfg.screenshot_copy, "copy to clipboard");
            widgets::checkbox(ui, look, &mut self.cfg.screenshot_save, "save to the output folder");
            if !self.cfg.screenshot_copy && !self.cfg.screenshot_save {
                hint(ui, "with both off, glint still copies", look.p.warn);
            }
        });
    }

    fn recording(&mut self, ui: &mut Ui, look: &Look) {
        row(ui, look, "frame rate", 7.0, |ui| {
            let custom = self.cfg.fps.to_string();
            let mut choices = vec![(0, "system"), (30, "30"), (60, "60")];
            if ![0, 30, 60].contains(&self.cfg.fps) {
                choices.push((self.cfg.fps, custom.as_str()));
            }
            widgets::segmented(ui, look, &mut self.cfg.fps, &choices, Some(230.0));
        });
        row(ui, look, "codec", 7.0, |ui| {
            let choices = [(CodecName::H264, "h.264"), (CodecName::Hevc, "hevc")];
            widgets::segmented(ui, look, &mut self.cfg.codec, &choices, Some(168.0));
        });
        toggle_row(ui, look, "mouse cursor", &mut self.cfg.draw_cursor, "show in recordings");
        for (kind, label) in AUDIO {
            let mut enabled = audio_enabled(&self.cfg, kind);
            if toggle_row(ui, look, label, &mut enabled, "include in recordings").changed() {
                set_audio(&mut self.cfg, kind, enabled);
            }
        }
    }

    fn output(&mut self, ui: &mut Ui, look: &Look) {
        row(ui, look, "folder", 7.0, |ui| {
            widgets::text_field(ui, look, &mut self.cfg.output_dir, "~/Pictures/glint", false);
        });
        glint_ui::naming::rows(ui, look, &GLINT, &mut self.cfg.file_name);
    }
}

impl Pages for Settings {
    type Page = Page;
    const APP: &'static str = "glint";

    fn pages(&self) -> &'static [Page] { &PAGES }
    fn name(&self, page: Page) -> &'static str {
        match page {
            Page::General => "general",
            Page::Screenshots => "screenshots",
            Page::Recording => "recording",
            Page::Output => "output",
        }
    }
    fn accent(&self) -> [u8; 3] { self.cfg.accent_rgb() }

    fn changes(&self, page: Page) -> usize { page.changes(&self.cfg, &self.saved) }
    fn resettable(&self, page: Page) -> Option<bool> { Some(page.changes(&self.cfg, &Config::default()) > 0) }
    fn reset(&mut self, page: Page) { page.reset(&mut self.cfg) }

    fn show(&mut self, page: Page, ui: &mut Ui, look: &Look) {
        match page {
            Page::General => self.general(ui, look),
            Page::Screenshots => self.screenshots(ui, look),
            Page::Recording => self.recording(ui, look),
            Page::Output => self.output(ui, look),
        }
    }
    fn error(&self) -> Option<String> { self.error.clone() }
    fn can_save(&self) -> bool { pattern_problem(&self.cfg.file_name).is_none() && hotkey_problem(&self.cfg).is_none() }
    fn save(&mut self) -> bool {
        let dir = output_dir(&self.cfg);
        let result = fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display())).and_then(|_| self.cfg.save());
        match result {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }
    fn revert(&mut self) { self.cfg = self.saved.clone(); }
}

macro_rules! page_fields {
    ($($page:ident: $($field:ident),+;)+) => {
        impl Page {
            fn changes(self, cfg: &Config, base: &Config) -> usize {
                let a = match self { $(Self::$page => [$(cfg.$field != base.$field),+].into_iter().filter(|&x| x).count(),)+ };
                let audio = if self == Self::Recording {
                    AUDIO.into_iter().filter(|&(kind, _)| audio_enabled(cfg, kind) != audio_enabled(base, kind)).count()
                } else { 0 };
                a + audio
            }
            fn reset(self, cfg: &mut Config) {
                let defaults = Config::default();
                if self == Self::Recording {
                    for (kind, _) in AUDIO {
                        set_audio(cfg, kind, audio_enabled(&defaults, kind));
                    }
                }
                match self { $(Self::$page => {$(cfg.$field = defaults.$field;)+},)+ }
            }
        }
    };
}

page_fields! {
    General: screenshot_hotkey, hotkey, monitor_hotkey, fullscreen_hotkey, notify_success;
    Screenshots: screenshot_cursor, screenshot_copy, screenshot_save, screenshot_format, screenshot_quality;
    Recording: fps, codec, draw_cursor;
    Output: output_dir, file_name;
}
