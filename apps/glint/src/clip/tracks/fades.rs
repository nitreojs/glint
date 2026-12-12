use eframe::egui::{
    CursorIcon, Id, Painter, PointerButton, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2,
};
use glint_core::clip::math::{SECOND, fmt_time};
use glint_core::clip::project::{Clip, Project};
use glint_ui::widgets::Look;

use super::{ProjectState, fade_curve, fade_curves};

pub(super) struct FadeChange {
    key: u32,
    incoming: bool,
    length: i64,
}

impl FadeChange {
    pub(super) fn apply(self, project: &mut Project) -> bool {
        let Some(clip) = project.sounds.iter_mut().find(|clip| clip.key == self.key) else {
            return false;
        };

        let (start, end) = &mut clip.sound_fades;
        let edge = if self.incoming { start } else { end };
        if *edge == self.length {
            return false;
        }

        *edge = self.length;

        true
    }
}

impl ProjectState {
    pub(super) fn fade_controls(
        &self,
        ui: &mut Ui,
        look: &Look,
        painter: &Painter,
        row: impl Fn(&str) -> Option<Rect>,
        (x_of, t_of): (impl Fn(i64) -> f32, impl Fn(f32) -> i64),
        shown: Option<&Clip>,
    ) -> (Option<u32>, Option<FadeChange>) {
        let mut picked = None;
        let mut change = None;
        let tracks = |i: usize| self.sources[i].info.tracks.as_slice();
        let duration = self.project.duration();
        let sounds = self.project.sounds.iter().map(|clip| {
            shown
                .filter(|candidate| candidate.key == clip.key)
                .unwrap_or(clip)
        });
        for clip in sounds.clone() {
            let Some(name) = clip.sound_name(tracks) else {
                continue;
            };
            let Some(rect) = row(name) else { continue };
            let end = clip.end().min(duration);
            let (left, right) = (x_of(clip.at), x_of(end));
            if right <= rect.left() || left >= rect.right() || end <= clip.at {
                continue;
            }

            let fades = clip.sound_fades_among(sounds.clone(), duration, tracks);
            if fades.cross_in {
                fade_curves(
                    painter,
                    rect,
                    left,
                    x_of(clip.at + fades.fade_in),
                    look.p.t1,
                    true,
                );
            }

            let hover = ui.input(|i| i.pointer.hover_pos());
            let over = hover.is_some_and(|p| rect.contains(p) && (left..=right).contains(&p.x));
            let x_in = x_of(clip.at + fades.fade_in);
            let x_out = x_of(end - fades.fade_out);
            let split = ((x_in + x_out) * 0.5).max(left + 10.0).min(right - 10.0);
            for (incoming, length, opposite, automatic) in [
                (true, fades.fade_in, fades.fade_out, fades.cross_in),
                (false, fades.fade_out, fades.fade_in, fades.cross_out),
            ] {
                if automatic {
                    continue;
                }

                let mut preview = length;
                let mut hot = false;
                let knob_x = |x: f32| {
                    let x = if incoming {
                        x.min(split - 5.0)
                    } else {
                        x.max(split + 5.0)
                    };

                    x.clamp(left + 5.0, right - 5.0)
                };
                if right - left >= 20.0 {
                    let x = knob_x(if incoming { x_in } else { x_out });
                    let label = if incoming { "fade in" } else { "fade out" };
                    let at = pos2(x, rect.top() + 2.0);
                    let hit =
                        Rect::from_center_size(at, vec2(10.0, 9.0)).intersect(painter.clip_rect());
                    if hit.is_positive() {
                        let id = Id::unique(("clip-sound-fade-knob", clip.key, incoming));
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
                        hot = resp.hovered() || resp.dragged_by(primary);
                        if resp.is_pointer_button_down_on() || released || resp.clicked() {
                            picked = Some(clip.key);
                        }

                        if resp.double_clicked() {
                            preview = 0;
                        } else if (resp.dragged_by(primary) || released)
                            && let Some(pt) = ui.input(|i| i.pointer.interact_pos())
                        {
                            let t = t_of(pt.x);
                            let delta = if incoming { t - clip.at } else { end - t };
                            preview = delta.clamp(0, (end - clip.at - opposite).max(0));
                        }

                        if released || resp.double_clicked() {
                            change = Some(FadeChange {
                                key: clip.key,
                                incoming,
                                length: preview,
                            });
                        }
                    }
                }

                let (from, to) = if incoming {
                    (left, x_of(clip.at + preview))
                } else {
                    (x_of(end - preview), right)
                };
                let ink = if hot { look.p.acc } else { look.p.t1 };
                if preview > 0 {
                    fade_curve(painter, rect, from, to, ink, incoming);
                }

                if (hot || over) && right - left >= 20.0 {
                    let x = if preview != length {
                        (if incoming { to } else { from }).clamp(left + 5.0, right - 5.0)
                    } else {
                        knob_x(if incoming { to } else { from })
                    };
                    let at = pos2(x, rect.top() + 2.0);
                    painter.circle(
                        at,
                        if hot { 4.0 } else { 3.0 },
                        ink,
                        Stroke::new(1.0, look.p.field),
                    );
                }
            }
        }

        (picked, change)
    }
}
