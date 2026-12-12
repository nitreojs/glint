use std::collections::HashMap;

use eframe::egui::{Painter, Pos2, Stroke};
use glint_ui::widgets::ease;

use super::timeline::MARKER;

const ENTER: f64 = 0.18;
const EXIT: f64 = 0.14;

#[derive(Default)]
pub(super) struct MarkerMotion {
    previous: HashMap<u32, (Vec<i64>, bool)>,
    pulses: HashMap<(u32, i64), Pulse>,
}

struct Pulse {
    start: f64,
    from: f32,
    adding: bool,
}

impl Pulse {
    fn progress(&self, now: f64) -> f32 {
        let duration = if self.adding { ENTER } else { EXIT };

        ((now - self.start) / duration).clamp(0.0, 1.0) as f32
    }

    fn level(&self, now: f64) -> f32 {
        let target = if self.adding { 1.0 } else { 0.0 };
        let progress = ease(self.progress(now));

        self.from + (target - self.from) * progress
    }
}

impl MarkerMotion {
    pub(super) fn update<'a>(
        &mut self,
        now: f64,
        animate: bool,
        clips: impl Iterator<Item = (u32, &'a [i64])>,
    ) -> bool {
        if !animate {
            self.pulses.clear();
            self.previous.clear();

            return false;
        }

        for (key, markers) in clips {
            let (old, present) = self
                .previous
                .entry(key)
                .or_insert_with(|| (markers.to_vec(), true));
            *present = true;
            if old.as_slice() == markers {
                continue;
            }

            for (list, other, adding) in [
                (markers, old.as_slice(), true),
                (old.as_slice(), markers, false),
            ] {
                for &source in list {
                    if other.binary_search(&source).is_ok() {
                        continue;
                    }

                    let id = (key, source);
                    let initial = if adding { 0.0 } else { 1.0 };
                    let from = self
                        .pulses
                        .get(&id)
                        .map_or(initial, |pulse| pulse.level(now));
                    self.pulses.insert(
                        id,
                        Pulse {
                            start: now,
                            from,
                            adding,
                        },
                    );
                }
            }

            old.clear();
            old.extend_from_slice(markers);
        }
        self.previous
            .retain(|_, (_, present)| std::mem::take(present));
        self.pulses
            .retain(|(key, _), pulse| self.previous.contains_key(key) && pulse.progress(now) < 1.0);

        !self.pulses.is_empty()
    }

    pub(super) fn removed(&self) -> impl Iterator<Item = (u32, i64)> + '_ {
        self.pulses
            .iter()
            .filter_map(|(&id, pulse)| (!pulse.adding).then_some(id))
    }

    pub(super) fn paint(
        &self,
        painter: &Painter,
        now: f64,
        id: (u32, i64),
        center: Pos2,
        hovered: bool,
    ) -> f32 {
        let pulse = self.pulses.get(&id);
        let level = pulse.map_or(1.0, |pulse| pulse.level(now));
        let radius = if hovered { 6.0 } else { 5.0 };
        let mut scale = 0.5 + 0.5 * level;
        if let Some(pulse) = pulse.filter(|p| p.adding) {
            let remaining = 1.0 - pulse.progress(now);
            let ring = 15.0 - 8.0 * remaining * remaining;
            let stroke = Stroke::new(2.0, MARKER.gamma_multiply(remaining));

            painter.circle_stroke(center, ring, stroke);
            scale += 2.8 * level * (1.0 - level);
        }
        painter.circle_filled(center, radius * scale, MARKER.gamma_multiply(level));

        level
    }
}
