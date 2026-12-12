use eframe::egui::{self, Context, Id, Rect, Ui, epaint::ClippedShape};
use glint_ui::widgets::{ease, motion};

const DURATION: f64 = 0.16;

#[derive(Default)]
pub(super) struct RowMotion {
    shown: Vec<(Id, Rect)>,
    start: Option<f64>,
    top: f32,
    from_top: f32,
    target: Option<Rect>,
    origins: Vec<Rect>,
    removed: Vec<Removed>,
    last: Vec<ClippedShape>,
}

struct Removed {
    id: Id,
    rect: Rect,
    at: f64,
    shapes: Vec<ClippedShape>,
}

impl Removed {
    fn visible(&self, now: f64) -> Rect {
        let t = ease(((now - self.at) / DURATION) as f32);

        self.rect
            .shrink2(egui::vec2(0.0, self.rect.height() * t / 2.0))
    }
}

fn folded(rows: &[(Id, Rect)], at: usize, other: &[(Id, Rect)]) -> Rect {
    let mut slot = rows[at].1;
    let next = rows[at + 1..]
        .iter()
        .find_map(|(id, _)| other.iter().find(|r| r.0 == *id));
    let y = next.map_or(rows.last().unwrap().1.bottom(), |r| r.1.top());
    slot.min.y = y;
    slot.max.y = y;

    slot
}

impl RowMotion {
    pub(super) fn update(
        &mut self,
        ctx: &Context,
        now: f64,
        mut rect: Rect,
        mut rows: Vec<(Id, Rect)>,
    ) -> Rect {
        let changed = self.shown.len() != rows.len()
            || self
                .shown
                .iter()
                .zip(&rows)
                .any(|(old, new)| old.0 != new.0 && rows.iter().any(|r| r.0 == old.0));
        let resized = self.target.is_some_and(|last| {
            last.x_range() != rect.x_range()
                || last.bottom() != rect.bottom()
                || !changed && last.top() != rect.top()
        });
        self.target = Some(rect);
        if resized || !motion() {
            self.start = None;
            self.removed.clear();
            self.last.clear();
        } else if changed && !self.shown.is_empty() {
            self.from_top = self.top;
            self.start = Some(now);
            self.origins.clear();
            for (i, (id, _)) in rows.iter().enumerate() {
                let prior = self
                    .shown
                    .iter()
                    .find(|r| r.0 == *id)
                    .map(|r| r.1)
                    .or_else(|| {
                        self.removed
                            .iter()
                            .find(|r| r.id == *id)
                            .map(|r| r.visible(now))
                    });
                self.origins
                    .push(prior.unwrap_or_else(|| folded(&rows, i, &self.shown)));
            }

            self.removed
                .retain(|old| !rows.iter().any(|r| r.0 == old.id));
            for &(id, rect) in &self.shown {
                if !rect.is_positive() || rows.iter().any(|r| r.0 == id) {
                    continue;
                }

                let shapes = self
                    .last
                    .iter()
                    .filter(|s| {
                        let bounds = s.shape.visual_bounding_rect().intersect(s.clip_rect);

                        bounds.is_positive() && rect.expand(2.0).contains_rect(bounds)
                    })
                    .cloned()
                    .collect();

                self.removed.push(Removed {
                    id,
                    rect,
                    at: now,
                    shapes,
                });
            }
        }

        if let Some(start) = self.start {
            let t = ease(((now - start) / DURATION) as f32);
            if t < 1.0 {
                rect.min.y = egui::lerp(self.from_top..=rect.top(), t);
                for ((_, rect), from) in rows.iter_mut().zip(&self.origins) {
                    rect.min.y = egui::lerp(from.top()..=rect.top(), t);
                    rect.max.y = egui::lerp(from.bottom()..=rect.bottom(), t);
                }
                self.removed.retain(|old| now - old.at < DURATION);
                ctx.request_repaint();
            } else {
                self.start = None;
                self.removed.clear();
                self.last.clear();
            }
        }
        self.shown = rows;
        self.top = rect.top();

        rect
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = Rect> + '_ {
        self.shown.iter().map(|r| r.1)
    }

    pub(super) fn moving(&self) -> bool {
        self.start.is_some()
    }

    pub(super) fn begin(&self, ui: &Ui, now: f64) -> Option<usize> {
        if !motion() {
            return None;
        }

        for old in &self.removed {
            let visible = old.visible(now);
            let top = visible.top().max(self.top + super::timeline::TOP);
            let clip = visible.with_min_y(top);
            if !clip.is_positive() {
                continue;
            }

            for s in &old.shapes {
                let mut painter = ui.painter().with_clip_rect(clip.intersect(s.clip_rect));
                painter.multiply_opacity(visible.height() / old.rect.height());
                painter.add(s.shape.clone());
            }
        }

        Some(
            ui.ctx()
                .graphics(|g| g.get(ui.layer_id()).map_or(0, |l| l.next_idx().0)),
        )
    }

    pub(super) fn remember(&mut self, ui: &Ui, start: Option<usize>) {
        let Some(start) = start else { return };
        self.last.clear();
        ui.ctx().graphics(|g| {
            if let Some(list) = g.get(ui.layer_id()) {
                self.last.extend(list.all_entries().skip(start).cloned());
            }
        });
    }
}
