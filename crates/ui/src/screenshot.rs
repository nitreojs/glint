use eframe::egui::{Id, Ui};
use glint_core::config::{Config, ShotFormat};

use crate::widgets::{self, Look, row};

fn shot_quality_word(q: u32) -> &'static str {
    match q {
        95.. => "near lossless",
        85..=94 => "high",
        70..=84 => "good",
        _ => "small files",
    }
}

pub fn format_rows(ui: &mut Ui, look: &Look, cfg: &mut Config) {
    row(ui, look, "format", 7.0, |ui| {
        let formats = [(ShotFormat::Png, "png"), (ShotFormat::Jpg, "jpg")];
        widgets::segmented(ui, look, &mut cfg.screenshot_format, &formats, Some(168.0));
    });
    // The quality row only matters for jpg.
    let jpg = cfg.screenshot_format == ShotFormat::Jpg;
    widgets::reveal(ui, Id::unique("jpg-quality"), jpg, |ui| {
        row(ui, look, "quality", 0.0, |ui| {
            let word = shot_quality_word(cfg.screenshot_quality);
            let q = &mut cfg.screenshot_quality;
            widgets::slider(ui, look, q, 50..=100, word, "50 ← smaller", "sharper → 100");
        });
    });
}
