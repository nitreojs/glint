use eframe::egui::{self, CursorIcon, Key, Modifiers, Rect, Stroke, StrokeKind, Ui, pos2};
use glint_core::clip::edit::{EMPTY_TRACK, snap_to};
use glint_core::clip::project::{Clip, Project};
use glint_ui::widgets::Look;

use super::markers::Marker;
use super::{
    ClipApp, Dragging, EDGE_PX, Id, Media, Note, ProjectState, RowAct, Sense, set_sound_order, snapped,
};

#[derive(PartialEq)]
pub(super) enum SoundSelection {
    Imported(u32),
    LinkedFade,
    Empty(String),
}

fn default_empty_name(name: &str) -> bool {
    name == EMPTY_TRACK
        || name.split_once(' ').is_some_and(|(base, suffix)| {
            base == EMPTY_TRACK && suffix.parse::<usize>().is_ok_and(|n| n >= 2)
        })
}

#[derive(Clone, Copy)]
pub(super) enum SoundDrag {
    Move {
        key: u32,
        grab: i64,
    },
    Linked {
        key: u32,
        lane: usize,
        row: usize,
        grab: i64,
    },
    Trim {
        key: u32,
        start: bool,
    },
}

pub(super) struct SoundDrop {
    pub(super) clip: Clip,
    destination: Option<RowMove>,
}

struct RowMove {
    lane: usize,
    to: usize,
    remove: Option<usize>,
    name: String,
}

impl RowMove {
    fn new(
        state: &ProjectState,
        clip: &Clip,
        lane: usize,
        rows: &[String],
        to: usize,
    ) -> Option<Self> {
        let project = &state.project;
        let tracks = |i: usize| state.sources[i].info.tracks.as_slice();
        let source = tracks(clip.source);
        let audio = clip.edit.lanes.get(lane)?;
        let old = audio.name(source);
        let target = rows.get(to).map(String::as_str);
        let mut imported = false;
        if let Some(name) = target {
            let video = project.clips().any(|(_, c)| {
                c.edit
                    .lanes
                    .iter()
                    .any(|l| l.source.is_some() && l.name(tracks(c.source)) == name)
            });

            imported = project
                .sounds
                .iter()
                .any(|c| c.sound_name(tracks) == Some(name));
            if video || imported && !state.sources[clip.source].info.is_audio_only() {
                return None;
            }
        }

        let shared =
            project.all_clips().any(|c| {
                c.edit.lanes.iter().enumerate().any(|(i, l)| {
                    (c.key != clip.key || i != lane) && l.name(tracks(c.source)) == old
                })
            });

        let name = match target {
            Some(name) if imported || !default_empty_name(name) => name.to_string(),
            _ if !shared => old.to_string(),
            _ => super::free_sound_name(audio.default_name(source), rows),
        };

        let remove = if shared {
            None
        } else {
            rows.iter().position(|row| row == old)
        };

        Some(Self {
            lane,
            to,
            remove,
            name,
        })
    }
}

impl SoundDrop {
    pub(super) fn apply(self, project: &mut Project, media: &[Media], rows: &[String]) -> bool {
        let tracks = |i: usize| media[i].info.tracks.as_slice();
        let Some(original) = project.all_clips_mut().find(|c| c.key == self.clip.key) else {
            return false;
        };

        let mut clip = self.clip;
        if let Some(row) = &self.destination {
            clip.edit.rename(row.lane, &row.name, tracks(clip.source));
        }

        let changed = *original != clip;
        *original = clip;
        let Some(RowMove {
            to, remove, name, ..
        }) = self.destination
        else {
            return changed;
        };

        let mut order = rows.to_vec();
        if let Some(target) = order.get_mut(to) {
            for clip in project.all_clips_mut() {
                let source = tracks(clip.source);
                clip.edit
                    .lanes
                    .retain(|l| l.source.is_some() || l.name(source) != target.as_str());
            }
            *target = name;
        } else {
            order.push(name);
        }

        if let Some(from) = remove {
            order.remove(from);
        }

        if !changed && order == rows {
            return false;
        }

        set_sound_order(project, tracks, order);

        true
    }
}

impl SoundDrag {
    pub(super) fn along(self, target: Option<usize>) -> Option<Dragging> {
        let Self::Linked { key, row, grab, .. } = self else {
            return None;
        };

        (target == Some(row)).then_some(Dragging {
            key,
            grab,
            moved: true,
            along: true,
        })
    }

    pub(super) fn preview(
        self,
        state: &ProjectState,
        (rows, target): (&[String], Option<usize>),
        time: i64,
        now: i64,
        (snap, markers): (i64, &[Marker]),
        min_len: i64,
    ) -> Option<SoundDrop> {
        let project = &state.project;
        let tracks = |i: usize| state.sources[i].info.tracks.as_slice();
        let (original, lane) = match self {
            Self::Move { key, .. } | Self::Trim { key, .. } => (project.sound(key)?, 0),
            Self::Linked { key, lane, .. } => (project.clip(project.find(key)?)?, lane),
        };

        let mut clip = original.clone();
        let mut destination = None;
        if !matches!(self, Self::Trim { .. }) {
            let to = target?;
            let source = tracks(clip.source);
            let audio = clip.edit.lanes.get(lane)?;
            if rows.get(to).is_none_or(|name| name != audio.name(source)) {
                let row = RowMove::new(state, &clip, lane, rows, to)?;
                clip.edit
                    .rename(lane, rows.get(to).unwrap_or(&row.name), source);
                destination = Some(row);
            }
        }

        let key = clip.key;
        let edges = || {
            let mut edges = project.edges(None);
            edges.extend(
                project
                    .sounds
                    .iter()
                    .filter(|c| c.key != key)
                    .flat_map(|c| [c.at, c.end()]),
            );

            edges.extend(markers.iter().map(|m| m.at));

            edges
        };

        match self {
            Self::Move { grab, .. } => {
                let at = time - grab;
                if at != clip.at {
                    clip.at = snapped(at, clip.len(), &edges(), snap)
                        .unwrap_or(at)
                        .max(0);
                }
            }
            Self::Trim { start, .. } => {
                let mut edges = edges();
                edges.push(now);
                let to = snap_to(time, edges, snap);
                clip.trim_sound(start, to, min_len);
            }
            Self::Linked { .. } => return Some(SoundDrop { clip, destination }),
        }

        project
            .sound_fits(&clip, tracks)
            .then_some(SoundDrop { clip, destination })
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
        let Some(selection) = &state.sound_selection else { return false };
        if let SoundSelection::Imported(key) = selection && state.project.sound(*key).is_none() {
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

        let key = match selection {
            SoundSelection::Imported(key) => *key,
            SoundSelection::LinkedFade => return true,
            SoundSelection::Empty(name) => {
                if delete {
                    self.row_action(name.clone(), RowAct::DeleteEmpty);
                    self.deselect_sound();
                }

                return true;
            }
        };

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
                state.sound_selection = selected.map(SoundSelection::Imported);
                state.focus = !delete;
            }
        } else if split {
            self.toast(Note::Info("put the playhead inside the sound, clear of its ends and overlaps".into()));
        }

        true
    }
}
