use eframe::egui::Ui;
use glint_core::config::Config;
use glint_core::naming::GLINT;
use glint_ui::{naming, widgets::{self, Kind, Look, row}};

use crate::settings::{SettingsApp, output_dir};

impl SettingsApp {
    pub(in crate::settings) fn output(&mut self, ui: &mut Ui, look: &Look) {
        let default_dir = output_dir(&Config { output_dir: String::new(), ..Config::default() });
        row(ui, look, "folder", 7.0, |ui| {
            widgets::text_field(ui, look, &mut self.cfg.output_dir, &default_dir.display().to_string(), false);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                #[cfg(windows)]
                self.browse_output(ui, look);
                #[cfg(target_os = "macos")]
                if widgets::button(ui, look, "browse…", Kind::Secondary, 28.0, true).clicked()
                    && let Some(dir) = glint_shell::macos::pick_folder(&output_dir(&self.cfg))
                {
                    self.cfg.output_dir = dir.display().to_string();
                }
                if widgets::button(ui, look, "open", Kind::Secondary, 28.0, true).clicked() {
                    let dir = output_dir(&self.cfg);
                    #[cfg(windows)]
                    {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = glint_shell::files::open_path(&dir);
                    }
                    #[cfg(target_os = "macos")]
                    if let Err(error) = std::fs::create_dir_all(&dir)
                        .map_err(|error| format!("{}: {error}", dir.display()))
                        .and_then(|()| glint_shell::files::open_path(&dir))
                    {
                        self.error = Some(error);
                    }
                }
            });
        });
        #[cfg(windows)]
        self.older_captures(ui, look);
        naming::rows(ui, look, &GLINT, &mut self.cfg.file_name);
    }
}
