use std::collections::HashSet;

use eframe::egui::{
    Context, CursorIcon, Id, Painter, PointerButton, Rect, Sense, Stroke, Ui, WidgetInfo, pos2,
    vec2,
};
use glint_core::clip::math::{Range, SECOND, fmt_time};
use glint_core::clip::project::{Project, SoundFades};
use glint_ui::widgets::Look;

use super::super::sound_reset::SoundReset;
use super::{HANDLE_HIT, SoundSelection, fade_curve, shade_fade};

pub(super) struct FadeChange {
    key: u32,
    lane: Option<usize>,
    incoming: bool,
    length: i64,
    pub(super) reset: Option<SoundReset>,
}

impl FadeChange {
    pub(super) fn apply(&self, project: &mut Project) -> bool {
        let Some(clip) = project.all_clips_mut().find(|clip| clip.key == self.key) else {
            return false;
        };

        let (start, end) = match self.lane {
            Some(k) => {
                let Some(lane) = clip.edit.lanes.get_mut(k) else {
                    return false;
                };

                &mut lane.fades
            }
            None => &mut clip.sound_fades,
        };
        let edge = if self.incoming { start } else { end };
        if *edge == self.length {
            return false;
        }

        *edge = self.length;

        true
    }
}

pub(super) struct FadeRow {
    pub(super) key: u32,
    pub(super) lane: Option<usize>,
    pub(super) row: usize,
    pub(super) span: Range,
    pub(super) fades: SoundFades,
}

impl FadeRow {
    fn id(&self, incoming: bool) -> Id {
        match self.lane {
            Some(k) => Id::unique(("clip-lane-fade-knob", self.key, k, incoming)),
            None => Id::unique(("clip-sound-fade-knob", self.key, incoming)),
        }
    }

    pub(super) fn preview(
        &self,
        ctx: &Context,
        t_of: impl Fn(f32) -> i64,
        reset: Option<&SoundReset>,
    ) -> SoundFades {
        let Some(drag) = ctx.dragged_id().or_else(|| ctx.drag_stopped_id()) else {
            let mut fades = self.fades;
            if let Some(reset) = reset {
                if fades.fade_in == 0 && !fades.cross_in {
                    fades.fade_in = reset.fade_length(self.id(true)).unwrap_or(0);
                }

                if fades.fade_out == 0 && !fades.cross_out {
                    fades.fade_out = reset.fade_length(self.id(false)).unwrap_or(0);
                }
            }

            return fades;
        };
        let Some(pt) = ctx.input(|i| i.pointer.interact_pos()) else {
            return self.fades;
        };

        let mut fades = self.fades;
        let span = self.span;
        if !fades.cross_in && drag == self.id(true) {
            fades.fade_in = (t_of(pt.x) - span.start).clamp(0, span.len() - fades.fade_out);
        } else if !fades.cross_out && drag == self.id(false) {
            fades.fade_out = (span.end - t_of(pt.x)).clamp(0, span.len() - fades.fade_in);
        }

        fades
    }

    pub(super) fn curves(
        &self,
        painter: &Painter,
        look: &Look,
        rect: Rect,
        x_of: impl Fn(i64) -> f32,
        fades: SoundFades,
        shaded: &mut HashSet<(usize, i64, i64)>,
    ) {
        let Range { start, end } = self.span;
        for (incoming, automatic, from, to) in [
            (true, fades.cross_in, start, start + fades.fade_in),
            (false, fades.cross_out, end - fades.fade_out, end),
        ] {
            if from >= to {
                continue;
            }

            let (left, right) = (x_of(from), x_of(to));
            if automatic && right - left < 2.0 {
                continue;
            }

            if automatic && shaded.insert((self.row, from, to)) {
                shade_fade(painter, rect, left, right);
            }

            let ink = if automatic && !incoming {
                look.p.t1.gamma_multiply(0.6)
            } else if !automatic && painter.ctx().is_being_dragged(self.id(incoming)) {
                look.p.acc
            } else {
                look.p.t1
            };
            fade_curve(painter, rect, left, right, ink, incoming);
        }
    }

    pub(super) fn handles(
        &self,
        ui: &mut Ui,
        look: &Look,
        painter: &Painter,
        (name, rect): (&str, Rect),
        x_of: impl Fn(i64) -> f32,
        preview: SoundFades,
    ) -> (Option<SoundSelection>, Option<FadeChange>) {
        let (left, right) = (x_of(self.span.start), x_of(self.span.end));
        if right - left < 20.0 {
            return (None, None);
        }

        let inset = (HANDLE_HIT / 2.0 + 5.0).min((right - left - 10.0) / 2.0);
        let x_in = x_of(self.span.start + preview.fade_in);
        let x_out = x_of(self.span.end - preview.fade_out);
        let split = ((x_in + x_out) * 0.5)
            .max(left + inset + 5.0)
            .min(right - inset - 5.0);
        let hover = ui.input(|i| i.pointer.hover_pos());
        let over = hover.is_some_and(|p| rect.contains(p) && (left..=right).contains(&p.x));
        let mut picked = None;
        let mut change = None;
        for (incoming, length, automatic) in [
            (true, preview.fade_in, preview.cross_in),
            (false, preview.fade_out, preview.cross_out),
        ] {
            if automatic {
                continue;
            }

            let x = if incoming {
                x_in.min(split - 5.0)
            } else {
                x_out.max(split + 5.0)
            };
            let at = pos2(x.clamp(left + inset, right - inset), rect.top() + 2.0);
            let hit = Rect::from_center_size(at, vec2(10.0, 9.0)).intersect(painter.clip_rect());
            let id = self.id(incoming);
            if !hit.is_positive() && ui.ctx().drag_stopped_id() != Some(id) {
                continue;
            }

            let label = if incoming { "fade in" } else { "fade out" };
            let resp = ui
                .interact(hit, id, Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal)
                .on_hover_text(format!(
                    "{label} · {} · drag to adjust · double-click to reset",
                    fmt_time(length)
                ));
            resp.widget_info(|| {
                WidgetInfo::slider(
                    true,
                    length as f64 / SECOND as f64,
                    format!("{name} {label}"),
                )
            });

            let primary = PointerButton::Primary;
            let released = resp.drag_stopped_by(primary);
            if resp.is_pointer_button_down_on() || released || resp.clicked() {
                picked = Some(match self.lane {
                    Some(_) => SoundSelection::LinkedFade,
                    None => SoundSelection::Imported(self.key),
                });
            }

            if released || resp.double_clicked() {
                change = Some(FadeChange {
                    key: self.key,
                    lane: self.lane,
                    incoming,
                    length: if released { length } else { 0 },
                    reset: if released {
                        None
                    } else {
                        SoundReset::fade(ui.ctx(), id, length)
                    },
                });
            }

            let hot = resp.hovered() || resp.dragged_by(primary);
            let ink = if hot {
                look.p.acc
            } else if over {
                look.p.t1
            } else {
                look.p.t2
            };
            painter.circle(
                at,
                if hot { 4.0 } else { 3.0 },
                ink,
                Stroke::new(1.0, look.p.field),
            );
        }

        (picked, change)
    }
}
