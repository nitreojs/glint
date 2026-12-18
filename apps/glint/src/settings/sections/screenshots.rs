use eframe::egui::{Id, Ui};
#[cfg(not(target_os = "linux"))]
use glint_core::config::ShotStyle;
use glint_ui::widgets::{self, Look, hint, row};

use crate::settings::SettingsApp;

impl SettingsApp {
    #[cfg(target_os = "linux")]
    pub(in crate::settings) fn valid_folder(&self) -> bool {
        self.cfg.output_dir.is_empty() || std::path::Path::new(&self.cfg.output_dir).is_absolute()
    }

    pub(in crate::settings) fn screenshots(&mut self, ui: &mut Ui, look: &Look) {
        let p = look.p;
        #[cfg(target_os = "linux")]
        row(ui, look, "shortcut", 1.0, |ui| {
            ui.label("glint --screenshot");
            hint(ui, "bind this command in your desktop's keyboard settings", p.t3);
        });
        #[cfg(not(target_os = "linux"))]
        row(ui, look, "style", 7.0, |ui| {
            let styles = [(ShotStyle::Select, "select first"), (ShotStyle::Sharex, "draw first")];
            widgets::segmented(ui, look, &mut self.cfg.screenshot_style, &styles, Some(220.0));
            let text = match self.cfg.screenshot_style {
                ShotStyle::Select => "pick an area, then edit it".to_string(),
                ShotStyle::Sharex => {
                    let frozen = if self.cfg.freeze_screen { "" } else { " · freezes the screen" };
                    format!("like sharex: release to capture, hold shift to edit{frozen}")
                }
            };
            hint(ui, text, p.t3);
        });
        glint_ui::screenshot::format_rows(ui, look, &mut self.cfg);
        #[cfg(not(target_os = "linux"))]
        let text = if !self.cfg.screenshot_cursor {
            "left out"
        } else if cfg!(windows) {
            "kept, as a mark you can move"
        } else {
            "shown in captures"
        };
        #[cfg(not(target_os = "linux"))]
        widgets::toggle_row(ui, look, "mouse cursor", &mut self.cfg.screenshot_cursor, text);
        row(ui, look, "after capture", 1.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            widgets::checkbox(ui, look, &mut self.cfg.screenshot_copy, "copy to clipboard");
            widgets::checkbox(ui, look, &mut self.cfg.screenshot_save, "save to the output folder");
            #[cfg(not(target_os = "linux"))]
            widgets::checkbox(ui, look, &mut self.cfg.screenshot_upload, "upload");
            let upload = !cfg!(target_os = "linux") && self.cfg.screenshot_upload;
            let none = !(self.cfg.screenshot_copy || self.cfg.screenshot_save || upload);
            ui.spacing_mut().item_spacing.y = 6.0;
            widgets::reveal(ui, Id::unique("no-capture-action"), none, |ui| hint(ui, "with all off, enter still copies", p.warn));
        });
        #[cfg(windows)]
        self.find_text(ui, look);
        #[cfg(target_os = "linux")]
        row(ui, look, "folder", 7.0, |ui| {
            let default = crate::settings::output_dir(&Default::default());
            widgets::text_field(ui, look, &mut self.cfg.output_dir, &default.display().to_string(), false);
            if !self.valid_folder() {
                hint(ui, "use an absolute path or leave blank for the default", p.warn);
            }
        });
        row(ui, look, "in the editor", 1.0, |ui| {
            #[cfg(target_os = "linux")]
            let keys = [("enter", "runs the above"), ("ctrl+c", "copy"), ("ctrl+s", "save"), ("esc", "cancel")];
            #[cfg(windows)]
            let keys =
                [("enter", "runs the above"), ("ctrl+c", "copy"), ("ctrl+s", "save"), ("ctrl+u", "upload"), ("esc", "cancel")];
            #[cfg(target_os = "macos")]
            let keys = [("enter", "runs the above"), ("cmd+c", "copy"), ("cmd+s", "save"), ("cmd+u", "upload"), ("esc", "cancel")];
            widgets::shortcuts(ui, look, &keys);
        });
    }
}
