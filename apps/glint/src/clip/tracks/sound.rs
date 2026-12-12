use eframe::egui::{self, CursorIcon, Key, Modifiers, Rect, Stroke, StrokeKind, Ui, pos2};
use glint_core::clip::edit::snap_to;
use glint_core::clip::project::Clip;
use glint_ui::widgets::Look;

use super::{ClipApp, EDGE_PX, Id, Note, ProjectState, Sense, snapped};

#[derive(Clone, Copy)]
pub(super) enum SoundDrag {
    Move { key: u32, grab: i64 },
    Trim { key: u32, start: bool },
}

impl SoundDrag {
    pub(super) fn preview(
        self,
        state: &ProjectState,
        row: Option<&str>,
        time: i64,
        now: i64,
        snap: i64,
        min_len: i64,
    ) -> Option<(Clip, bool)> {
        let project = &state.project;
        let key = match self {
            Self::Move { key, .. } | Self::Trim { key, .. } => key,
        };
        let mut clip = project.sound(key)?.clone();
        let tracks = |i: usize| state.sources[i].info.tracks.as_slice();
        let mut edges = project.edges(None);
        edges.extend(project.sounds.iter().filter(|c| c.key != key).flat_map(|c| [c.at, c.end()]));
        match self {
            Self::Move { grab, .. } => {
                let name = row?;
                if !project.sounds.iter().any(|c| c.sound_name(tracks) == Some(name)) {
                    return None;
                }

                let at = time - grab;
                let end = (project.duration() - clip.len()).max(0);
                clip.at = snapped(at, clip.len(), &edges, snap).unwrap_or(at).clamp(0, end);
                clip.edit.rename(0, name, tracks(clip.source));
            }
            Self::Trim { start, .. } => {
                edges.push(now);
                let to = snap_to(time, edges, snap);
                clip.trim_sound(start, to, project.duration(), min_len);
            }
        }

        let valid = project.sound_fits(&clip, tracks);

        Some((clip, valid))
    }
}

pub(super) fn edges(
    ui: &mut Ui,
    look: &Look,
    lanes: &egui::Painter,
    block: Rect,
    key: u32,
    selected: bool,
    drag: &mut Option<SoundDrag>,
) {
    if selected {
        lanes.rect_stroke(block, 4, Stroke::new(1.5, look.p.acc), StrokeKind::Inside);
    }

    if block.width() <= EDGE_PX * 3.0 {
        return;
    }

    for start in [true, false] {
        let x = if start { block.left() } else { block.right() };
        let inside = if start { x..=x + EDGE_PX } else { x - EDGE_PX..=x };
        let grip = ui.interact(
            Rect::from_x_y_ranges(inside, block.y_range()),
            Id::unique(("clip-sound-edge", key, start)),
            Sense::drag(),
        ).on_hover_cursor(CursorIcon::ResizeHorizontal).on_hover_text("drag to trim sound");

        if grip.drag_started_by(egui::PointerButton::Primary) {
            *drag = Some(SoundDrag::Trim { key, start });
        }

        if grip.hovered() || selected {
            let x = x + if start { 2.0 } else { -2.0 };
            lanes.line_segment(
                [pos2(x, block.top() + 2.0), pos2(x, block.bottom() - 2.0)],
                Stroke::new(4.0, look.p.acc),
            );
        }
    }
}

impl ClipApp {
    pub(in crate::clip) fn deselect_sound(&mut self) -> bool {
        let Some(state) = &mut self.project else { return false };
        if state.sound_selection.take().is_none() {
            return false;
        }

        state.sound_drag = None;
        state.focus = false;

        true
    }

    pub(super) fn sound_keys(&mut self, ctx: &egui::Context) -> bool {
        let Some(state) = &self.project else { return false };
        let Some(key) = state.sound_selection else { return false };
        if state.project.sound(key).is_none() {
            self.deselect_sound();
            return false;
        }

        let (split, duplicate, delete) = ctx.input_mut(|input| (
            input.consume_key(Modifiers::NONE, Key::S),
            input.consume_key(Modifiers::COMMAND, Key::D),
            input.consume_key(Modifiers::NONE, Key::Delete) | input.consume_key(Modifiers::NONE, Key::Backspace),
        ));
        if !(split || duplicate || delete) {
            return false;
        }

        let time = self.project_time().unwrap_or(0);
        let min_len = self.frame_len();
        let mut selected = None;
        let changed = self.change_with_media(|project, media| {
            let tracks = |i: usize| media[i].info.tracks.as_slice();
            if delete {
                project.sounds.retain(|c| c.key != key);
                return true;
            }

            selected = if split {
                project.split_sound(key, time, min_len, tracks)
            } else {
                project.duplicate_sound(key, tracks)
            };

            selected.is_some()
        });
        if changed {
            self.pause();
            if let Some(state) = &mut self.project {
                state.sound_selection = selected;
                state.focus = !delete;
            }
        } else if split {
            self.toast(Note::Info("put the playhead inside the sound, clear of its ends and overlaps".into()));
        }

        true
    }
}
