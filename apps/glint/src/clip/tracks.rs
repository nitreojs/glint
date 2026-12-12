//! Several videos in one editor, each on a video track of its own.
//!
//! The editor below keeps editing one video at a time, the clip in focus, with everything it
//! already does (trim, cut pieces, speed, sound lanes, crop). The strip above it shows every
//! clip on its track: click one to edit it, drag it along the timeline or onto another track.
//! Where clips overlap the higher track's is shown, and every clip is heard; a clip dragged over
//! the end of another on its track crossfades into it, drawn as a cross over the overlap. Playing runs on
//! from one clip into the next the project shows; saving puts them all into one file.

mod fades;
mod markers;
mod sound;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::thread::JoinHandle;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, CursorIcon, Id, Rect, Role, Sense, Shape, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, WidgetInfo, pos2, vec2,
};
use glint_core::clip::clicks::Clicks;
use glint_core::clip::compose::{self, ComposeJob};
use glint_core::clip::edit::{EMPTY_TRACK, Edit, MAX_VOLUME, TimedRange, Undo};
use glint_core::clip::export::{self, Source};
use glint_core::clip::export::Format;
use glint_core::clip::glide::Glide;
use glint_core::clip::index::Index;
use glint_core::clip::info::{Info, Track};
use glint_core::clip::keys::Keys;
use glint_core::clip::math::{self, SECOND};
use glint_core::clip::project::{Clip, ClipId, Project, SoundFades, crossfade_gain};
use glint_ui::widgets::{Look, anim, ease, medium, mix, mono, sans, semibold};

use self::sound::{SoundDrag, SoundSelection};
use super::clicklane::{Axis, Clock};
use super::marker_motion::MarkerMotion;
use super::projectplay::{self, Engine};
use super::timeline::{
    HEADER, LineGesture, MUTED, RENAME_W, SETTLE, UNGROUPED, View, WHEEL_PX, line_gesture, mute_level,
    step_volume, volume_at, volume_line, volume_y,
};
use super::wave::{WAVES, Waveform, Waves};
use super::scan::Stills;
use super::{Progress, Task, backend};
use super::{ClipApp, Note, Opened, Play, Then, is_sound, is_video, probe};

pub(super) mod document;

/// The time ruler over the tracks.
const HEAD_H: f32 = super::timeline::TOP;
/// A sound row as the editor's own timeline has it; a video track twice that, the clicks and keys
/// rows fixed. A taller timeline grows the tracks and rows, a shorter one shrinks them to the least.
const SOUND_H: f32 = 26.0;
const SOUND_MIN: f32 = 18.0;
const OVERLAY_H: f32 = 22.0;
/// The line over the sound rows: what muting does, and "mute all".
const SOUND_HEAD_H: f32 = 18.0;
const SCROLL_H: f32 = 10.0;
/// The row under the tracks with the buttons that add one.
const ADD_H: f32 = 28.0;
/// The zone under the video tracks for dropping a clip on a new one, drawn over the sound rows
/// while a clip is dragged (it takes no room of its own, so nothing moves as a drag starts).
const DROP_H: f32 = 36.0;
/// How close to a clip's edge the pointer trims it instead of moving it.
const EDGE_PX: f32 = 7.0;
/// The open clip's trim handles, as wide as the editor's own timeline draws them.
const HANDLE_W: f32 = 6.0;
const HANDLE_HIT: f32 = 14.0;
/// The shortest the view zooms in to.
const MIN_SPAN: i64 = SECOND / 4;
const GAP: f32 = 6.0;
const SNAP_PX: f32 = 14.0;
pub(super) const ADD_VIDEO: &str = "+ add video";
pub(super) const ADD_SOUND: &str = "+ add sound";
pub(super) const ADD_EMPTY: &str = "+ add empty track";
pub(super) const FIT: &str = "zoom to fit";
/// Over what's trimmed off, as dark as the editor's own timeline shades it.
pub(super) const TRIMMED_SHADE: Color32 = Color32::from_black_alpha(158);

/// A video the project uses.
struct Media {
    path: PathBuf,
    name: String,
    info: Info,
    index: Option<Index>,
    bytes: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Project,
    Clip(u32),
}

/// A clip edge being dragged: its start or its end.
#[derive(Clone, Copy)]
struct Edging {
    key: u32,
    start: bool,
    /// Taken with shift: the clip's speed changes to fill the new length (the editor's own
    /// shift-drag on a piece's edge), instead of trimming.
    stretch: bool,
}

/// Where a dragged clip would land: on a track, or on a new one under the last (or over the first).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Track(usize),
    New { top: bool },
}

/// A source video's frames for its clips' blocks in the strip, in time order.
#[derive(Default)]
struct SourceStills {
    job: Option<Stills>,
    frames: Vec<(i64, TextureHandle)>,
}

impl SourceStills {
    /// The frame nearest source time `t`.
    fn nearest(&self, t: i64) -> Option<&TextureHandle> {
        let i = self.frames.partition_point(|(at, _)| *at <= t);
        let before = i.checked_sub(1).and_then(|i| self.frames.get(i));
        before.into_iter().chain(self.frames.get(i)).min_by_key(|(at, _)| at.abs_diff(t)).map(|(_, tex)| tex)
    }
}

#[derive(Clone, Copy)]
struct Dragging {
    key: u32,
    /// Where the pointer took hold of the clip, from its start.
    grab: i64,
    moved: bool,
    /// Taken by its sound, clicks or keys: it moves along its own track.
    along: bool,
}

/// A clip's volume line taken hold of on a sound row: the clip, its lane, the stretch (on the
/// source's clock), the row, and the clip's edit before, for one undo step.
#[derive(Clone)]
struct LineHold {
    key: u32,
    lane: usize,
    range: math::Range,
    row: Rect,
    before: Edit,
}

struct RowWheel {
    row: usize,
    rest: f32,
    at: f64,
}

fn wheel_event(input: &egui::InputState) -> bool {
    input.events.iter().any(|e| matches!(e, egui::Event::MouseWheel { .. }))
}

pub(super) struct ProjectState {
    project: Project,
    document: Option<PathBuf>,
    sources: Vec<Media>,
    /// The clip in the editor.
    current: u32,
    project_pos: Option<i64>,
    undo: Undo<Project>,
    /// Each clip's own edit history while another is in the editor.
    histories: HashMap<u32, Undo<Edit>>,
    /// Which history each undo step (and redo step) is in, latest last.
    done: Vec<Tag>,
    undone: Vec<Tag>,
    depth: (usize, usize),
    drag: Option<Dragging>,
    sound_drag: Option<SoundDrag>,
    sound_selection: Option<SoundSelection>,
    edging: Option<Edging>,
    was_running: bool,
    /// The stretch of the project the strip was zoomed to (start, length); none fits the clips.
    view: Option<(i64, i64)>,
    /// The stretch drawn last, and the fit easing from one to the next (from, to, when).
    drawn: Option<View>,
    easing: Option<(View, View, f64)>,
    /// The strip was clicked last: delete takes its clip, not a piece of the editor's.
    focus: bool,
    /// Grabbed the scrollbar this far into its thumb.
    scrolling: Option<f32>,
    /// A drag on a clip, its sound or the empty tracks moving the playhead.
    scrubbing: bool,
    playhead: Glide,
    marker_motion: MarkerMotion,
    head_playing: bool,
    play_pan: Option<Glide>,
    /// The project as the edge being dragged leaves it, drawn until it's let go.
    shown: Option<Project>,
    /// How much of the height the timeline was dragged to take; none is its usual height.
    share: Option<f32>,
    /// Each source's sound being read for its waveforms, in the background; started once.
    waves: Vec<Option<Waves>>,
    asked: Vec<bool>,
    /// Each source's peaks so far, one list per sound track.
    peaks: Vec<Vec<Vec<u8>>>,
    /// A volume line being dragged on a sound row.
    line: Option<LineHold>,
    /// A sound row's menu (its name), open at a point.
    row_menu: Option<(String, egui::Pos2)>,
    /// A sound row being renamed: its name, and the text so far.
    renaming_row: Option<(String, String)>,
    /// A sound row's volume being dragged: the project before, for one undo step.
    row_drag: Option<Project>,
    row_wheel: Option<RowWheel>,
    discard_wheel_tail: bool,
    /// Each source's frames for the blocks, by its place in `sources`.
    stills: Vec<SourceStills>,
}

/// A video being read to add to the project.
pub(super) struct Adding {
    pub(super) thread: JoinHandle<Opened>,
    pub(super) sound_at: Option<i64>,
}

impl Media {
    fn of(path: PathBuf, info: Info, index: Option<Index>, bytes: u64) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Media { path, name, info, index, bytes }
    }
}

impl ProjectState {
    fn frame_from(&self, t: i64, steps: isize) -> i64 {
        let fps = self.sources[0].info.fps;
        let fps = if fps > 0.0 { fps } else { 30.0 };

        math::snap(t + steps as i64 * math::frame_len(fps), fps)
    }

    fn last_frame(&self) -> i64 {
        let end = self.project.duration();
        let nearest = self.frame_from(end, 0);

        if nearest < end {
            nearest
        } else {
            self.frame_from(nearest, -1)
        }
    }

    fn finish_row_volume(&mut self) {
        self.row_wheel = None;
        if let Some(before) = self.row_drag.take()
            && before != self.project
        {
            self.undo.record(before, &self.project);
            self.done.push(Tag::Project);
            self.undone.clear();
        }
    }

    fn wheel_row(&mut self, ctx: &egui::Context, row: Option<usize>) -> Option<usize> {
        if !ctx.input(wheel_event) {
            return self.row_wheel.as_ref().map(|w| w.row);
        }
        if self.row_wheel.as_ref().is_some_and(|w| Some(w.row) != row) {
            self.finish_row_volume();
        }
        row
    }

    pub(super) fn output_picture(&self, current: &Edit) -> (&Info, Option<glint_core::clip::crop::Crop>) {
        let crop = self.project.clips().map(|(_, clip)| clip).find(|clip| clip.source == 0)
            .and_then(|clip| if clip.key == self.current { current.crop } else { clip.edit.crop });

        (&self.sources[0].info, crop)
    }

    pub(super) fn output_sound_choices(&self, current: &Edit) -> usize {
        let mut first = None;
        for clip in self.project.all_clips() {
            let edit = if clip.key == self.current { current } else { &clip.edit };
            let tracks = &self.sources[clip.source].info.tracks;
            for lane in edit.lanes.iter().filter(|lane| !lane.muted && lane.source.is_some()) {
                let name = lane.name(tracks);
                if first.is_some_and(|other| other != name) {
                    return 2;
                }
                first = Some(name);
            }
        }

        usize::from(first.is_some())
    }

    #[cfg(all(test, windows))]
    pub(super) fn project_for_tests(&self) -> &Project {
        &self.project
    }

    #[cfg(all(test, windows))]
    pub(super) fn project_mut_for_tests(&mut self) -> &mut Project {
        &mut self.project
    }

    #[cfg(all(test, windows))]
    pub(super) fn current_for_tests(&self) -> u32 {
        self.current
    }

    #[cfg(all(test, windows))]
    pub(super) fn tracks_for_tests(&self, source: usize) -> Vec<Track> {
        self.sources[source].info.tracks.clone()
    }

    #[cfg(all(test, windows))]
    pub(super) fn view_for_tests(&self) -> Option<(i64, i64)> {
        self.view
    }

    #[cfg(all(test, windows))]
    /// Each source: whether its frames were asked for, and how many have come.
    pub(super) fn stills_for_tests(&self) -> Vec<(bool, usize)> {
        self.stills.iter().map(|s| (s.job.is_some(), s.frames.len())).collect()
    }

    #[cfg(all(test, windows))]
    pub(super) fn add_still_for_tests(&mut self, ctx: &egui::Context, source: usize, t: i64, image: ColorImage) {
        self.take_still(ctx, source, t, image);
    }

    /// Asks for frames of any source that has none coming yet, and takes the ones that came.
    fn poll_stills(&mut self, ctx: &egui::Context) {
        while self.stills.len() < self.sources.len() {
            let m = &self.sources[self.stills.len()];
            if m.info.is_audio_only() {
                self.stills.push(SourceStills::default());
                continue;
            }

            let keys = m.index.as_ref().map_or(&[][..], |i| i.video.keys.as_slice());
            let job = Stills::start(m.path.clone(), m.info.size, m.info.duration, keys, ctx.clone());
            self.stills.push(SourceStills { job: Some(job), frames: Vec::new() });
        }
        for source in 0..self.stills.len() {
            while let Some((t, image)) = self.stills[source].job.as_ref().and_then(Stills::poll) {
                self.take_still(ctx, source, t, image);
            }
        }
    }

    fn take_still(&mut self, ctx: &egui::Context, source: usize, t: i64, image: ColorImage) {
        let Some(st) = self.stills.get_mut(source) else { return };
        if let Err(at) = st.frames.binary_search_by_key(&t, |(ts, _)| *ts) {
            let tex = ctx.load_texture(format!("clip-strip-still-{source}-{t}"), image, TextureOptions::LINEAR);
            st.frames.insert(at, (t, tex));
        }
    }

    fn clip(&self) -> Option<(ClipId, &Clip)> {
        let id = self.project.find(self.current)?;
        Some((id, self.project.clip(id)?))
    }

    fn source(&self, i: usize) -> Source<'_> {
        let m = &self.sources[i];
        Source { info: &m.info, index: m.index.as_ref(), bytes: m.bytes, accent: [0; 3] }
    }
}

impl ClipApp {
    /// The share of the height the timeline was dragged to; none keeps it at its usual height.
    pub(super) fn timeline_share(&self) -> Option<f32> {
        self.project.as_ref().and_then(|s| s.share)
    }

    /// The line between the preview and the timeline: drag it to give either more room.
    pub(super) fn divider(&mut self, ui: &mut Ui, look: &Look, strip: Rect, room: f32) {
        let r = Rect::from_x_y_ranges(strip.x_range(), (strip.top() - 7.0)..=(strip.top() - 1.0));
        let resp = ui
            .interact(r, Id::unique("clip-strip-divider"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeVertical)
            .on_hover_text("drag to give the timeline or the preview more room · double-click resets");
        let h = anim(ui, resp.id.with("hov"), resp.hovered() || resp.dragged(), 0.12);
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0 + h, mix(look.p.line, look.p.acc, h)));
        let Some(state) = &mut self.project else { return };
        if resp.dragged() {
            state.share = Some(((strip.height() - resp.drag_delta().y) / room.max(1.0)).clamp(0.0, 1.0));
        }
        if resp.double_clicked() {
            state.share = None;
        }
    }

    /// The timeline strip is the editor's timeline: always with several clips, and with one video
    /// when the app opens it that way (the tests keep the clip's own timeline unless they ask).
    pub(super) fn strip_shown(&self) -> bool {
        self.project.is_some()
    }

    /// A single video gets a project of its own, so it's edited on the strip too.
    pub(super) fn ensure_project(&mut self) {
        if !self.strip_single || self.project.is_some() || self.start.is_some() {
            return;
        }
        let Some(info) = self.info().cloned() else { return };
        let first = Media::of(self.path.clone(), info, self.index.clone(), self.file_bytes);
        self.project = Some(new_state(self.edit.clone(), first));
    }

    /// The edit saving uses with several clips that are still one recording in order (so it's
    /// saved the way a single video is, losslessly when it can be); none otherwise.
    pub(super) fn one_edit(&self) -> Option<Edit> {
        let state = self.project.as_ref().filter(|s| s.project.is_multi())?;
        let mut project = state.project.clone();
        if let Some(c) = project.find(state.current).and_then(|id| project.clip_mut(id)) {
            c.edit = self.edit.clone();
        }
        if self.saved.export.format == Format::Gif {
            project.sounds.clear();
        }

        project.as_one_edit()
    }

    /// Saving puts clips together: several of them that aren't one recording in order.
    pub(super) fn composed(&self) -> bool {
        self.multi() && self.one_edit().is_none()
    }

    /// More than one video: the strip shows and saving puts them together.
    pub(super) fn multi(&self) -> bool {
        self.project.as_ref().is_some_and(|s| s.project.is_multi())
    }

    /// The timeline's height with its tracks and rows at their usual sizes.
    pub(super) fn strip_height(&self) -> f32 {
        self.strip_height_at(SOUND_H)
    }

    /// The least the timeline shrinks to: every track and row at its smallest.
    pub(super) fn strip_min_height(&self) -> f32 {
        self.strip_height_at(SOUND_MIN)
    }

    fn strip_height_at(&self, unit: f32) -> f32 {
        let Some(s) = &self.project else { return 0.0 };
        let (sounds, overlays) = (self.sound_names().len() as f32, self.overlay_rows().count() as f32);
        let sound = if sounds > 0.0 { SOUND_HEAD_H + GAP + sounds * (unit + GAP) } else { 0.0 };

        HEAD_H + GAP + s.project.tracks.len() as f32 * (2.0 * unit + GAP) + overlays * (OVERLAY_H + GAP) + sound + ADD_H + SCROLL_H
    }

    /// The project's sound rows: each sound track name once, with the editor's edit for its clip.
    pub(super) fn sound_names(&self) -> Vec<String> {
        let Some(state) = &self.project else { return Vec::new() };
        let mut rows = sound_rows(state.project.all_clips().map(|c| {
            let edit = if c.key == state.current { &self.edit } else { &c.edit };
            (edit, state.sources[c.source].info.tracks.as_slice())
        }));
        rows.sort_by_key(|name| state.project.sound_rank(name));

        rows
    }

    /// A new edit of `info` as the editor starts one: remembered track volumes, clicks and keys.
    fn fresh_edit(&self, info: &Info) -> Edit {
        let mut edit = Edit { clicks: info.clicks.as_ref().map(Clicks::new), keys: info.keys.as_ref().map(Keys::new), ..Edit::new(info.duration, info.tracks.len()) };
        for (lane, track) in edit.lanes.iter_mut().zip(&info.tracks) {
            if let Some(&volume) = self.saved.track_volumes.get(&track.name.trim().to_lowercase()) {
                lane.volume = volume.min(MAX_VOLUME);
            }
        }
        edit
    }

    /// Asks for a video and adds it on a track of its own after the others.
    pub(super) fn browse_add(&mut self) {
        self.pause();
        let folder = self.path.parent().map(std::path::Path::to_path_buf);
        if let Some(path) = super::actions::open_dialog(self.owner(), folder.as_deref()) {
            self.add_video(path);
        }
    }

    pub(super) fn add_video(&mut self, path: PathBuf) {
        if !is_video(&path) {
            return self.toast(Note::Info(super::start::ONLY_VIDEOS.into()));
        }
        if self.busy() || self.adding.is_some() {
            return self.toast(Note::Info("one thing at a time: add it once this is done".into()));
        }
        self.adding = Some(Adding {
            thread: std::thread::spawn(move || probe(path)),
            sound_at: None,
        });
    }

    fn browse_sound(&mut self) {
        self.pause();
        if let Some(path) = backend::open_sound_dialog(self.owner(), self.path.parent()) {
            self.add_sound(path);
        }
    }

    pub(super) fn add_sound(&mut self, path: PathBuf) {
        if self.info().is_none() {
            return self.toast(Note::Info("open a video first".into()));
        }

        if !is_sound(&path) {
            return self.toast(Note::Info("choose an mp3 or wav".into()));
        }

        if self.busy() || self.adding.is_some() || self.opening.is_some() {
            return self.toast(Note::Info("add it once this is done".into()));
        }

        let at = self.after_engine.or_else(|| self.project_time()).unwrap_or(self.pos);
        self.pause();
        self.adding = Some(Adding {
            sound_at: Some(at.max(0)),
            thread: std::thread::spawn(move || Opened {
                info: backend::probe_sound(&path),
                path,
                index: None,
            }),
        });
    }

    pub(super) fn poll_adding(&mut self, ctx: &egui::Context) {
        let Some(Adding { thread, .. }) = &self.adding else { return };
        if !thread.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(30));
            return;
        }
        let Some(Adding { thread, sound_at }) = self.adding.take() else { return };
        let Ok(Opened { path, info, index }) = thread.join() else {
            return self.toast(Note::Failed("reading the file crashed".into()));
        };
        let info = match info {
            Ok(info) => info,
            Err(e) => return self.toast(Note::Failed(format!("can't add {}: {e}", path.display()))),
        };
        let Some(own) = self.info().cloned() else { return };
        self.sync_edit();
        let mut edit = self.fresh_edit(&info);
        if sound_at.is_some() {
            let Some(track) = info.tracks.first() else {
                return self.toast(Note::Failed("the file has no sound".into()));
            };
            let name = free_sound_name(&track.name, &self.sound_names());
            edit.rename(0, &name, &info.tracks);
        }
        let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        let state = self.project.get_or_insert_with(|| {
            let first = Media::of(self.path.clone(), own, self.index.clone(), self.file_bytes);
            new_state(self.edit.clone(), first)
        });
        let before = state.project.clone();
        let source = state.sources.iter()
            .position(|m| glint_core::gallery::path_id(&m.path) == glint_core::gallery::path_id(&path))
            .unwrap_or(state.sources.len());
        let added = if let Some(at) = sound_at {
            if state.project.add_sound(source, at, edit).is_none() {
                return self.toast(Note::Info("can't add this sound at the playhead".into()));
            }
            None
        } else {
            let tracks = state.sources.get(source).map_or(&info.tracks, |m| &m.info.tracks);
            edit.lanes.sort_by_key(|lane| state.project.sound_rank(lane.name(tracks)));

            Some(state.project.add_track(source, edit))
        };

        if source == state.sources.len() {
            state.sources.push(Media::of(path, info, index, bytes));
        }

        let name = state.sources[source].name.clone();
        state.undo.record(before, &state.project);
        state.done.push(Tag::Project);
        state.undone.clear();
        let Some(id) = added else {
            self.pause();
            return self.toast(Note::Info(format!("{name} added at the playhead")));
        };
        let key = state.project.clip(id).map_or(0, |c| c.key);
        self.switch_to(ctx, key, None, false);
        self.toast(Note::Info(format!("{name} is on a track of its own · drag it to move it")));
    }

    /// Puts the editor's edit back on its clip.
    pub(super) fn sync_edit(&mut self) {
        let Some(state) = &mut self.project else { return };
        let Some(id) = state.project.find(state.current) else { return };
        if let Some(c) = state.project.clip_mut(id)
            && c.edit != self.edit
        {
            c.edit = self.edit.clone();
        }
    }

    /// Opens clip `key` in the editor, at source time `at` (where it was, by default), playing
    /// when `play`.
    fn switch_to(&mut self, ctx: &egui::Context, key: u32, at: Option<i64>, play: bool) {
        // going somewhere on purpose: not back to where the project stopped playing
        self.after_engine = None;
        self.sync_edit();
        let Some(mut state) = self.project.take() else { return };
        let Some(id) = state.project.find(key) else {
            self.project = Some(state);
            return;
        };
        state.project_pos = None;
        if key == state.current {
            state.was_running = play;
            self.project = Some(state);
            if let Some(t) = at {
                self.pos = t;
                self.seek(t, play);
            }
            return;
        }
        let clip = state.project.clip(id).cloned().unwrap_or_else(|| Clip::new(0, 0, Edit::new(0, 0)));
        let m = &state.sources[clip.source];
        let opened = Opened { path: m.path.clone(), info: Ok(m.info.clone()), index: m.index.clone() };
        state.histories.insert(state.current, std::mem::take(&mut self.undo));
        let undo = state.histories.remove(&key).unwrap_or_default();
        state.depth = undo.depth();
        state.current = key;
        // a pause on the way here isn't the clip running out
        state.was_running = play;
        let pos = at.unwrap_or_else(|| clip.edit.timed().first().map_or(0, |p| p.range.start));
        self.switching = true;
        self.swap_in(ctx, opened, Some(clip.edit));
        self.switching = false;
        self.undo = undo;
        self.project = Some(state);
        self.pos = pos;
        self.playhead = glint_core::clip::glide::Glide::new(pos);
        if play {
            self.play = Play::Starting;
        }
    }

    pub(super) fn project_canvas(&self) -> Option<(u32, u32)> {
        if let Some(engine) = &self.engine {
            return Some(engine.canvas_size());
        }

        let state = self.project.as_ref()?;
        if !state.project.is_multi() || self.play != Play::Paused || self.cropping.is_some() {
            return None;
        }

        if state.project_pos.is_none()
            && let Some((id, _)) = state.clip()
            && !state.project.tracks[id.track].hidden
            && (self.pos < self.edit.range.start || self.pos >= self.edit.range.end)
        {
            return None;
        }

        Some(projectplay::canvas(state.sources[0].info.size))
    }

    pub(super) fn current_preview_time(&self) -> Option<i64> {
        if self.project_canvas().is_none() {
            return Some(self.pos);
        }

        let state = self.project.as_ref()?;
        let shown = state.project.shown_at(self.project_time()?)?;

        (state.project.find(state.current) == Some(shown.id)).then_some(shown.t)
    }

    /// The edit whose clicks and keys the preview draws, its source time and its video's size, and
    /// while the project plays, where that clip's picture sits on the canvas.
    pub(super) fn overlay_source(&self) -> Option<OverlaySource<'_>> {
        let Some(canvas) = self.project_canvas() else {
            return Some((&self.edit, self.pos, self.info()?.size, None));
        };
        let state = self.project.as_ref()?;
        let shown = state.project.shown_at(self.project_time()?)?;
        let clip = state.project.clip(shown.id)?;
        let size = state.sources.get(shown.source)?.info.size;
        let edit = if clip.key == state.current { &self.edit } else { &clip.edit };

        Some((edit, shown.t, size, Some(compose::fit(size, canvas))))
    }

    /// The overlay source's picture on screen, and its pixels' scale, given the preview's `frame`
    /// drawn at `scale`.
    pub(super) fn overlay_frame(&self, frame: Rect, scale: f32) -> (Rect, f32) {
        let Some((_, _, size, Some(place))) = self.overlay_source() else { return (frame, scale) };
        let k = scale * place.w as f32 / size.0.max(1) as f32;
        let min = frame.min + vec2(place.x as f32, place.y as f32) * scale;

        (Rect::from_min_size(min, vec2(size.0 as f32, size.1 as f32) * k), k)
    }

    /// Where the playhead is on the project's clock.
    fn project_time(&self) -> Option<i64> {
        if let Some(e) = &self.engine {
            return Some(e.time());
        }
        let state = self.project.as_ref()?;
        if let Some(t) = state.project_pos {
            return Some(t);
        }

        let (_, clip) = state.clip()?;
        let edited;
        let c = if clip.edit == self.edit {
            clip
        } else {
            edited = Clip::new(clip.source, clip.at, self.edit.clone());

            &edited
        };
        let timed = c.edit.timed();
        let t = match (timed.first(), timed.last()) {
            (Some(first), _) if self.pos < first.range.start => c.at - first.speed.output_delta(first.range.start - self.pos),
            (_, Some(last)) if self.pos > last.range.end => c.end() + last.speed.output_delta(self.pos - last.range.end),
            _ => c.project_at(self.pos),
        };

        Some(t)
    }

    /// While playing, moves on to whatever the project shows next: a clip on a higher track
    /// coming in, or the next clip once this one ends (skipping gaps).
    pub(super) fn follow_project(&mut self, ctx: &egui::Context) {
        if !self.multi() || self.engine.is_some() {
            return;
        }
        // the clip's trim and cuts as they are now, not as they were when it was last switched to
        self.sync_edit();
        let running = matches!(self.play, Play::Running { .. });
        let was = self.project.as_ref().is_some_and(|s| s.was_running);
        if let Some(s) = &mut self.project {
            s.was_running = running;
        }
        let Some(t) = self.project_time() else { return };
        let Some(state) = &self.project else { return };
        let ended = was && self.play == Play::Paused;
        if !running && !ended {
            return;
        }
        let shown = state.project.shown_at(t + if ended { 1 } else { 0 });
        let next = match shown {
            Some(f) if Some(f.id) != state.project.find(state.current) => {
                state.project.clip(f.id).map(|c| (c.key, f.t))
            }
            Some(_) => None,
            None if ended => {
                // the next clip to start after here, past any gap
                let next = state.project.shots().into_iter().find(|s| s.range.start > t && s.clip.is_some());
                next.and_then(|s| {
                    let id = s.clip?;
                    let c = state.project.clip(id)?;
                    Some((c.key, c.source_at(s.range.start)?))
                })
            }
            None => None,
        };
        if let Some((key, at)) = next {
            self.switch_to(ctx, key, Some(at), true);
        }
    }

    /// Space with several videos: the whole project plays, or stops.
    pub(super) fn toggle_project_play(&mut self) {
        if self.engine.is_some() {
            self.pause();
        } else {
            self.engine_start = true;
        }
    }

    /// The transport's time and length: the project's with several videos, the clip's otherwise.
    pub(super) fn transport_times(&self) -> (i64, i64) {
        match &self.project {
            Some(s) if s.project.is_multi() => (self.project_time().unwrap_or(0), s.project.duration()),
            _ => (self.pos, self.duration()),
        }
    }

    fn reconcile_project_pos(&mut self) {
        let Some(state) = &mut self.project else { return };
        let Some(t) = state.project_pos else { return };

        if let Some(frame) = state.project.shown_at(t)
            && state.project.find(state.current) == Some(frame.id)
        {
            state.project_pos = None;
            self.pos = frame.t;
            self.playhead.set(frame.t);
        } else if !state.project.is_multi() || t >= state.project.duration() {
            state.project_pos = None;
        }
    }

    /// Starts, runs and stops the project playing: its picture into the preview, and the editor
    /// to the clip on view once it stops.
    pub(super) fn tick_project(&mut self, ctx: &egui::Context) {
        self.sync_edit();
        self.reconcile_project_pos();

        if std::mem::take(&mut self.engine_start) && self.multi()
            && let Some(state) = &self.project
        {
            let size = state.sources[0].info.size;
            let t = self.project_time().unwrap_or(0);
            // from the start again once at the end
            let t = if state.frame_from(t, 0) >= state.last_frame() { 0 } else { t };
            self.pause();
            self.after_engine = None;
            self.engine = Some(Box::new(Engine::start(t, projectplay::canvas(size), self.saved.volume)));
        }
        if let Some(t) = self.after_engine.take() {
            self.seek_project(ctx, t);
        }
        let canvas = self.project_canvas();
        if (canvas.is_none() || self.engine.is_some()) && let Some(still) = self.still.take() {
            still.retire();
            self.player_error = None;
        }

        let Some(canvas) = canvas else { return };
        if let Some(player) = self.player.take() {
            std::thread::spawn(move || drop(player));
        }

        if self.engine.is_some() || self.live && !self.gone && self.confirm_cleanup.is_none() && !self.closing {
            self.render_project(ctx, canvas);
        }
    }

    fn render_project(&mut self, ctx: &egui::Context, canvas: (u32, u32)) {
        let Some(state) = &self.project else { return };
        let media: Vec<_> = state
            .sources
            .iter()
            .map(|m| projectplay::Media { path: &m.path, info: &m.info })
            .collect();
        let (e, stop_at) = if let Some(e) = &mut self.engine {
            let (_, ended) = e.tick(&state.project, &media, ctx);

            (e, ended.then(|| state.last_frame()))
        } else {
            let Some(t) = self.project_time() else { return };
            let e = self.still.get_or_insert_with(|| Box::new(Engine::start(t, canvas, 0.0)));
            e.still(&state.project, &media, t, ctx);

            (e, None)
        };
        self.player_error = e.error.clone();
        if e.drawn() {
            let image = e.image().clone();
            self.show_image(ctx, image);
        }

        if let Some(t) = stop_at {
            // the editor stops on the last frame, not past it
            self.pause();
            self.after_engine = Some(t);
            ctx.request_repaint();
        }
    }

    /// Ctrl+Z / Ctrl+Y on the project's own moves; false leaves the key to the clip's edit history.
    pub(super) fn project_history(&mut self, ctx: &egui::Context, undo: bool) -> bool {
        let Some(state) = &mut self.project else { return false };
        if matches!(state.sound_selection, Some(SoundSelection::Empty(_))) {
            state.sound_selection = None;
            state.focus = false;
        }

        let tag = if undo { state.done.last() } else { state.undone.last() }.copied();
        match tag {
            Some(Tag::Project) => {
                self.sync_edit();
                let Some(state) = &mut self.project else { return false };
                let was_multi = state.project.is_multi();
                let sounds = state.project.sounds.clone();
                let ok = if undo { state.undo.undo(&mut state.project) } else { state.undo.redo(&mut state.project) };
                let (from, to) = if undo { (&mut state.done, &mut state.undone) } else { (&mut state.undone, &mut state.done) };
                from.pop();
                if ok {
                    to.push(Tag::Project);
                }
                if state.project.find(state.current).is_none() {
                    let key = state.project.clips().next().map(|(_, c)| c.key);
                    state.current = 0;
                    if let Some(key) = key {
                        self.switch_to(ctx, key, None, false);
                    }
                } else {
                    // a trim on the timeline is the project's step: the editor takes it back too
                    self.take_project_edit();
                }
                if self.project.as_ref().is_some_and(|s| s.project.sounds != sounds) {
                    self.pause();
                }
                self.pause_on_mode_change(was_multi);
                self.sync_gains();

                true
            }
            Some(Tag::Clip(key)) if key != state.current => {
                if state.project.find(key).is_some() {
                    self.switch_to(ctx, key, None, false);
                } else if let Some(s) = &mut self.project {
                    if undo { s.done.pop() } else { s.undone.pop() };
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// Notes the clip's edits as undo steps, in order with the project's own: called once a frame.
    pub(super) fn track_history(&mut self) {
        let now = self.undo.depth();
        let Some(state) = &mut self.project else { return };
        let before = state.depth;
        state.depth = now;
        let key = state.current;
        if now.0 < before.0 {
            for _ in now.0..before.0 {
                if let Some(t) = state.done.pop() {
                    state.undone.push(t);
                }
            }
        } else if now.1 < before.1 && now.0 - before.0 == before.1 - now.1 {
            for _ in before.0..now.0 {
                if let Some(t) = state.undone.pop() {
                    state.done.push(t);
                }
            }
        } else if now.0 > before.0 {
            state.done.extend(std::iter::repeat_n(Tag::Clip(key), now.0 - before.0));
            state.undone.clear();
        }
    }

    fn change_project(&mut self, f: impl FnOnce(&mut Project) -> bool) -> bool {
        self.change_with_media(|project, _| f(project))
    }

    fn change_with_media(&mut self, f: impl FnOnce(&mut Project, &[Media]) -> bool) -> bool {
        self.sync_edit();
        let Some(state) = &mut self.project else { return false };
        let before = state.project.clone();
        if !f(&mut state.project, &state.sources) {
            state.project = before;

            return false;
        }

        if before == state.project {
            return true;
        }

        let was_multi = before.is_multi();
        state.undo.record(before, &state.project);
        state.done.push(Tag::Project);
        state.undone.clear();
        self.pause_on_mode_change(was_multi);

        true
    }

    fn pause_on_mode_change(&mut self, was_multi: bool) {
        self.reconcile_project_pos();
        if was_multi == self.multi() {
            return;
        }

        self.engine_start = false;
        self.pause();
        if let Some(state) = &mut self.project {
            state.was_running = false;
        }
    }

    /// The export of all the clips together.
    fn compose_job(&self) -> Result<ComposeJob, String> {
        let state = self.project.as_ref().ok_or("no project")?;
        let mut project = state.project.clone();
        if let Some(id) = project.find(state.current)
            && let Some(c) = project.clip_mut(id)
        {
            c.edit = self.edit.clone();
        }
        let sources: Vec<Source> = (0..state.sources.len()).map(|i| state.source(i)).collect();
        #[cfg(windows)]
        return compose::plan(&project, &self.saved.export, &sources);
        #[cfg(target_os = "macos")]
        compose::plan_with(&project, &self.saved.export, &sources, export::CompressionMode::Bitrate)
    }

    /// The estimate under the export options for several videos: in place of the single video's.
    pub(super) fn project_estimate(&mut self, ui: &mut Ui, look: &Look, est: Rect) {
        let p = look.p;
        let painter = ui.painter();
        let count = self.project.as_ref().map_or(0, |s| s.project.clips().count());
        match self.compose_job() {
            Ok(job) => {
                if job.qp.is_some() {
                    painter.text(est.left_top(), Align2::LEFT_TOP, "size varies", semibold(26.0), p.t1);
                } else {
                    let bytes = job.estimate();
                    let over = job.target.is_some_and(|t| bytes > t);
                    let color = if over { p.warn } else { p.t1 };
                    painter.text(est.left_top(), Align2::LEFT_TOP, format!("≈ {}", export::size_label(bytes)), semibold(26.0), color);
                }
                let sound = match job.tracks.len() {
                    0 => "no sound".to_string(),
                    1 => "1 sound track".to_string(),
                    n => format!("{n} sound tracks"),
                };
                let videos = if count == 1 { "1 video".into() } else { format!("{count} videos") };
                let sub = format!("{} · {videos} · {sound}", math::fmt_short(job.len));
                painter.text(est.left_top() + vec2(0.0, 52.0), Align2::LEFT_BOTTOM, sub, sans(12.0), p.t3);
                let line = format!("re-encodes · {}×{} at {:.0} fps", job.size.0, job.size.1, job.fps);
                painter.text(est.left_top() + vec2(0.0, 58.0), Align2::LEFT_TOP, line, sans(12.0), p.t3);
            }
            Err(e) => {
                painter.text(est.left_top(), Align2::LEFT_TOP, "can't save", semibold(26.0), p.warn);
                painter.text(est.left_top() + vec2(0.0, 52.0), Align2::LEFT_BOTTOM, e, sans(12.0), p.t3);
            }
        }
    }

    /// Saves all the clips together (or to `dest`), then does `then` with the file.
    pub(super) fn export_project(&mut self, dest: Option<PathBuf>, then: Then) {
        if self.saved.export.format == Format::Gif {
            return self.toast(Note::Info("a gif takes one video: choose video, or remove the others".into()));
        }
        let job = match self.compose_job() {
            Ok(job) => job,
            Err(e) => return self.toast(Note::Failed(format!("couldn't save: {e}"))),
        };
        let Some(state) = &self.project else { return };
        let srcs: Vec<PathBuf> = state.sources.iter().map(|m| m.path.clone()).collect();
        let infos: Vec<Info> = state.sources.iter().map(|m| m.info.clone()).collect();
        let first = srcs[0].clone();
        #[cfg(windows)]
        let out = match &dest {
            Some(d) => math::unique_sibling(d, ".part", "mp4"),
            None => math::unique_sibling(&first, "_edit", "mp4"),
        };
        #[cfg(target_os = "macos")]
        let suggested = super::suggested_export(&first, "_edit.mp4");
        #[cfg(target_os = "macos")]
        let scratch = match super::stage_export(dest.as_deref().unwrap_or(&suggested)) {
            Ok(scratch) => scratch,
            Err(error) => return self.toast(Note::Failed(error)),
        };
        #[cfg(target_os = "macos")]
        let out = scratch.path().join("clip.mp4");
        self.pause();
        let permille = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (dst, effort) = (out.clone(), self.effort);
        let (pm, c) = (permille.clone(), cancel.clone());
        let thread = std::thread::spawn(move || {
            let p = Progress { permille: &pm, cancel: &c };
            backend::export_project(&srcs, &infos, &job, &dst, effort, &p)
        });
        self.toast = None;
        self.task = Some(Task {
            out, dest, then, copy: false, edit: None, before: None, permille, cancel, thread: Some(thread),
            #[cfg(target_os = "macos")]
            _scratch: scratch,
            #[cfg(target_os = "macos")]
            suggested,
        });
    }

    /// Which of the clicks and keys rows the strip has: one when any clip has them.
    fn overlay_rows(&self) -> Overlays {
        let Some(state) = &self.project else { return Overlays::default() };
        let edits = || state.project.clips().map(|(_, c)| if c.key == state.current { &self.edit } else { &c.edit });

        Overlays { clicks: edits().any(|e| e.clicks.is_some()), keys: edits().any(|e| e.keys.is_some()) }
    }

    /// Clicks or keys shown in every clip, or hidden from all of them.
    fn show_overlay(&mut self, kind: Overlay, shown: bool) {
        self.change_project(|pr| {
            let ids: Vec<ClipId> = pr.clips().map(|(id, _)| id).collect();
            let mut changed = false;
            for id in ids {
                let Some(c) = pr.clip_mut(id) else { continue };
                let was = match kind {
                    Overlay::Clicks => c.edit.clicks.as_mut().map(|c| std::mem::replace(&mut c.shown, shown)),
                    Overlay::Keys => c.edit.keys.as_mut().map(|k| std::mem::replace(&mut k.shown, shown)),
                };
                changed |= was.is_some_and(|was| was != shown);
            }

            changed
        });
        self.take_project_edit();
    }

    /// A silent track in every clip, for editors and sites that expect a set number of tracks.
    pub(super) fn add_empty_track(&mut self) {
        self.row_action(String::new(), RowAct::AddEmpty);
    }

    /// A sound row header's action, on that track in every clip.
    fn row_action(&mut self, name: String, act: RowAct) {
        let Some(state) = &self.project else { return };
        let tracks: Vec<Vec<Track>> = state.sources.iter().map(|m| m.info.tracks.clone()).collect();
        match act {
            RowAct::Volume(v) => {
                self.sync_edit();
                let Some(state) = &mut self.project else { return };
                if state.row_drag.is_none() {
                    state.row_drag = Some(state.project.clone());
                }
                each_named(&mut state.project, &tracks, &name, |e, k, _| e.set_volume(k, v));
            }
            RowAct::VolumeDone => {
                let Some(state) = &mut self.project else { return };
                state.finish_row_volume();
            }
            RowAct::Mute(m) => {
                self.change_project(|pr| each_named(pr, &tracks, &name, |e, k, _| e.set_muted(k, m)));
            }
            RowAct::ResetVolume => {
                self.change_project(|pr| each_named(pr, &tracks, &name, |e, k, _| e.set_volume(k, glint_core::clip::edit::FULL_VOLUME)));
            }
            RowAct::Rename(new) => {
                if !new.is_empty() && new != name {
                    let mut rows = self.sound_names();
                    let changed = self.change_project(|pr| {
                        if !each_named(pr, &tracks, &name, |e, k, tr| e.rename(k, &new, tr)) {
                            return false;
                        }

                        if rows.contains(&new) {
                            let source = |i: usize| tracks[i].as_slice();
                            if pr.sounds.iter().any(|clip| {
                                clip.sound_name(source) == Some(new.as_str()) && !pr.sound_fits(clip, source)
                            }) {
                                return false;
                            }

                            rows.retain(|row| row != &name);
                        } else if let Some(row) = rows.iter_mut().find(|row| **row == name) {
                            *row = new;
                        }
                        set_sound_order(pr, |i| &tracks[i], rows);

                        true
                    });
                    if !changed {
                        self.toast(Note::Info("move the sounds apart before merging these tracks".into()));
                    }
                }
            }
            RowAct::Move(to) => {
                let mut rows = self.sound_names();
                let at = |n: &str| rows.iter().position(|row| row == n);
                let (Some(from), Some(to)) = (at(&name), at(&to)) else { return };
                if from == to {
                    return;
                }

                let row = rows.remove(from);
                rows.insert(to, row);
                self.change_project(|pr| {
                    set_sound_order(pr, |i| &tracks[i], rows);
                    true
                });
            }
            RowAct::Delete | RowAct::DeleteEmpty => {
                self.select_timeline(None);
                self.change_project(|pr| {
                    let mut keep_row = false;
                    let changed = each_named(pr, &tracks, &name, |e, k, _| {
                        if act == RowAct::DeleteEmpty && e.lanes[k].source.is_some() {
                            keep_row = true;
                            return false;
                        }

                        e.delete_lane(k)
                    });

                    if !keep_row {
                        pr.sound_order.retain(|row| row != &name);
                    }

                    changed
                });
            }
            RowAct::AddEmpty => {
                let name = free_sound_name(EMPTY_TRACK, &self.sound_names());
                self.change_project(|pr| {
                    for clip in pr.tracks.iter_mut().flat_map(|track| &mut track.clips) {
                        let lane = clip.edit.add_empty();
                        clip.edit.rename(lane, &name, &tracks[clip.source]);
                    }

                    true
                });
            }
            RowAct::Remember => {
                let volume = state
                    .project
                    .all_clips()
                    .flat_map(|c| c.edit.lanes.iter().map(move |l| (l, c.source)))
                    .find(|(l, src)| l.name(&tracks[*src]) == name)
                    .map_or(glint_core::clip::edit::FULL_VOLUME, |(l, _)| l.volume);
                let key = name.trim().to_lowercase();
                let save = super::Config::load().and_then(|mut cfg| {
                    cfg.editor_track_volumes.retain(|k, _| k.trim().to_lowercase() != key);
                    if volume != glint_core::clip::edit::FULL_VOLUME {
                        cfg.editor_track_volumes.insert(key.clone(), volume);
                    }
                    cfg.save()
                });
                match save {
                    Ok(()) => {
                        self.saved.track_volumes.insert(key, volume);
                        self.toast(Note::Info(format!("remembered track volume · {volume}%")));
                    }
                    Err(err) => self.toast(Note::Failed(format!("couldn't remember volume: {err}"))),
                }
            }
        }
        self.take_project_edit();
        self.sync_gains();
    }

    /// A sound piece right-clicked: a cut under the pointer joins its pieces; otherwise the
    /// piece goes silent or back (the whole track, with no cuts).
    fn piece_action(&mut self, key: u32, k: usize, at: i64, near_cut: Option<i64>) {
        let current = self.project.as_ref().is_some_and(|s| s.current == key);
        if current {
            match near_cut {
                Some(cut) => {
                    self.change(|e| e.merge_audio(k, cut));
                }
                None if self.edit.lanes.get(k).is_some_and(|l| !l.cuts.is_empty()) => self.silence_audio_piece(k, at, true),
                None => {
                    let muted = self.edit.lanes.get(k).is_some_and(|l| l.muted);
                    self.set_muted(k, !muted);
                }
            }
        } else {
            let duration = self.project.as_ref().and_then(|s| {
                let clip = s.project.all_clips().find(|clip| clip.key == key)?;
                Some(s.sources[clip.source].info.duration)
            });
            let Some(duration) = duration else { return };
            self.change_project(|pr| {
                let Some(c) = pr.all_clips_mut().find(|clip| clip.key == key) else { return false };
                let Some(lane) = c.edit.lanes.get(k) else { return false };
                match (near_cut, lane.piece(at, duration)) {
                    (Some(cut), _) => c.edit.merge_audio(k, cut),
                    (None, Some(piece)) => {
                        let (volume, muted) = lane.piece_mix(piece.start);
                        c.edit.set_range_mix(k, piece, volume, !muted)
                    }
                    (None, None) => {
                        let muted = lane.muted;
                        c.edit.set_muted(k, !muted)
                    }
                }
            });
        }
        self.sync_gains();
    }

    /// The editor's edit put in line with its clip in the project, after the project changed it.
    pub(super) fn take_project_edit(&mut self) {
        let Some(state) = &self.project else { return };
        let Some((_, clip)) = state.clip() else { return };
        if clip.edit != self.edit {
            let range = clip.edit.range;
            self.edit = clip.edit.clone();
            self.trim = [glint_core::clip::glide::Glide::new(range.start), glint_core::clip::glide::Glide::new(range.end)];
            self.pos = self.pos.clamp(range.start, (range.end - 1).max(range.start));
            self.refresh_playback();
        }
    }

    /// Delete with the strip in focus takes the clip in the editor off the timeline. Called before
    /// the editor's own keys, which would take a piece of it instead.
    pub(super) fn strip_keys(&mut self, ctx: &egui::Context) {
        if let Some(state) = &mut self.project {
            if let Some(wheel) = &state.row_wheel
                && (self.now - wheel.at >= SETTLE || ctx.input(|i| {
                    i.pointer.any_pressed() || !i.raw.dropped_files.is_empty() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
                }))
            {
                state.finish_row_volume();
                state.discard_wheel_tail = true;
            }
            if state.discard_wheel_tail {
                state.discard_wheel_tail = ctx.input_mut(|i| {
                    if !i.is_scrolling() || wheel_event(i) {
                        return false;
                    }
                    i.smooth_scroll_delta = egui::Vec2::ZERO;
                    true
                });
            }
        }
        if !self.strip_shown() || ctx.text_edit_focused() {
            return;
        }
        if self.sound_keys(ctx) {
            return;
        }

        // with several videos, S splits the clip under the playhead in two, like a timeline's
        // split; the parts move, trim and go on their own. On an ungrouped track's piece, S cuts
        // that track as it always does.
        let sound = matches!(self.selected, Some(super::Selected::Audio { .. }));
        if !sound && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::S)) {
            self.split_here();
        }
        let marks = !self.click_sel.is_empty() || !self.key_sel.is_empty();
        if !self.project.as_ref().is_some_and(|s| s.focus) || sound || marks {
            return;
        }
        let pressed = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) | i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        });
        if let (true, Some(key)) = (pressed, self.project.as_ref().map(|s| s.current)) {
            self.remove_clip(ctx, key);
        }
    }

    fn split_here(&mut self) {
        let Some(t) = self.project_time() else { return };
        let min_len = self.frame_len();
        let Some(key) = self.project.as_ref().map(|s| s.current) else { return };
        let split = self.change_project(|pr| pr.find(key).and_then(|id| pr.split_clip(id, t, min_len)).is_some());
        if split {
            // the editor keeps the first part
            self.take_project_edit();
        } else {
            self.toast(Note::Info("put the playhead inside a clip, away from its ends, to split it".into()));
        }
    }

    pub(super) fn remove_clip(&mut self, ctx: &egui::Context, key: u32) {
        let was_current = self.project.as_ref().is_some_and(|s| s.current == key);
        let removed = self.change_project(|pr| pr.find(key).and_then(|id| pr.remove_clip(id)).is_some());
        if removed
            && was_current
            && let Some(next) = self.project.as_ref().and_then(|s| s.project.clips().next().map(|(_, c)| c.key))
        {
            if let Some(s) = &mut self.project {
                s.current = 0;
            }
            self.switch_to(ctx, next, None, false);
        }
    }

    pub(super) fn clear_project_pos(&mut self) {
        if let Some(state) = &mut self.project {
            state.project_pos = None;
        }
    }

    pub(super) fn step_project(&mut self, ctx: &egui::Context, steps: isize) {
        let Some(state) = &self.project else { return };
        let Some(t) = self.project_time() else { return };
        let next = state.frame_from(t, steps).min(state.last_frame());

        self.seek_project(ctx, next);
    }

    fn scrub_project(&mut self, ctx: &egui::Context, t: i64, inspect_trim: bool) {
        let Some(state) = &self.project else { return };
        if inspect_trim && state.project.shown_at(t).is_none()
            && let Some((_, span, piece)) = ghosts(&state.project, state.current, &state.sources)
                .into_iter()
                .find(|(shown, ..)| shown.start <= t && t < shown.end)
        {
            let key = state.current;
            self.pause();
            self.switch_to(ctx, key, Some(source_in(span, piece, t)), false);

            return;
        }

        self.seek_project(ctx, t);
    }

    /// Puts the playhead at project time `t`: the clip shown there opens in the editor at its frame.
    fn seek_project(&mut self, ctx: &egui::Context, t: i64) {
        let Some(state) = &self.project else { return };
        let t = t.max(0);
        let shown = state.project.shown_at(t).and_then(|f| Some((state.project.clip(f.id)?.key, f.t)));
        let Some((key, at)) = shown else {
            if state.project.is_multi() && t < state.project.duration() {
                self.pause();
                self.after_engine = None;
                if let Some(state) = &mut self.project {
                    state.project_pos = Some(t);
                }
            }

            return;
        };
        if key == state.current && self.pos == at && state.project_pos.is_none() && self.engine.is_none() {
            return;
        }

        self.pause();
        self.switch_to(ctx, key, Some(at), false);
    }

    pub(super) fn strip_layout(&self, rect: Rect) -> Vec<(Id, Rect)> {
        let Some(state) = &self.project else { return Vec::new() };
        let names = self.sound_names();
        let overlays = self.overlay_rows();
        let videos = state.project.tracks.len();
        let header = if names.is_empty() { 0.0 } else { SOUND_HEAD_H + GAP };
        let fixed = HEAD_H + ADD_H + SCROLL_H + GAP + overlays.count() as f32 * (OVERLAY_H + GAP)
            + header + (videos + names.len()) as f32 * GAP;
        let unit = ((rect.height() - fixed) / (2 * videos + names.len()).max(1) as f32).max(SOUND_MIN);
        let mut layout = Vec::new();
        let mut y = rect.top() + HEAD_H + GAP;
        let mut push = |id, height| {
            let slot = Rect::from_min_size(
                pos2(rect.left() + HANDLE_HIT / 2.0, y),
                vec2(rect.width() - HANDLE_HIT, height),
            );
            layout.push((id, slot));
            y += height + GAP;
        };

        for track in &state.project.tracks {
            push(Id::unique(("video", track.number)), 2.0 * unit);
        }
        if overlays.clicks {
            push(Id::unique("strip-clicks"), OVERLAY_H);
        }
        if overlays.keys {
            push(Id::unique("strip-keys"), OVERLAY_H);
        }
        if !names.is_empty() {
            push(Id::unique("sound-header"), SOUND_HEAD_H);
            for name in names {
                push(Id::unique(("sound", name)), unit);
            }
        }

        layout
    }

    /// The video tracks, like an editor's timeline: a time ruler to scrub on, every clip on its
    /// track (the one in the editor lit), dragged to move and by its edges to trim; the wheel
    /// zooms around the pointer, shift+wheel scrolls.
    pub(super) fn strip(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        if !self.strip_shown() {
            return;
        }
        let ctx = ui.ctx().clone();
        let p = look.p;
        self.sync_edit();
        let overlays = self.overlay_rows();
        let grouped = self.grouped();
        let editor_lanes: Vec<(String, Option<bool>)> = match self.info() {
            Some(info) => self.edit.lanes.iter().map(|l| (l.name(&info.tracks).to_string(), l.source.map(|s| self.apart.contains(&s)))).collect(),
            None => Vec::new(),
        };
        let rows = self.sound_names();
        let sound_count = rows.len();
        let now_t = self.project_time().unwrap_or(0);
        let min_len = self.frame_len();
        let playing = matches!(self.play, Play::Running { .. }) || self.engine.is_some();
        // the editor reads its own file's sound already: its peaks stand in for that source's
        let editor_peaks = &self.peaks;
        let Some(state) = &mut self.project else { return };
        let editor_source = state.clip().map(|(_, c)| c.source).filter(|_| editor_peaks.iter().any(|p| !p.is_empty()));
        state.poll_waves(&ctx, editor_source);
        state.poll_stills(&ctx);
        let dur = state.project.duration().max(SECOND);
        let ruler = Rect::from_min_max(pos2(rect.left() + HANDLE_HIT / 2.0, rect.top()), pos2(rect.right() - HANDLE_HIT / 2.0, rect.top() + HEAD_H));
        let area = Rect::from_min_max(pos2(ruler.left(), ruler.bottom()), pos2(ruler.right(), rect.bottom() - SCROLL_H - ADD_H));
        let adds = Rect::from_min_max(pos2(rect.left(), area.bottom()), pos2(rect.right(), area.bottom() + ADD_H));
        let bar = Rect::from_min_max(pos2(area.left(), adds.bottom() + 2.0), pos2(area.right(), rect.bottom()));
        let layout: Vec<_> = self.row_motion.rows().collect();
        let tracks_n = state.project.tracks.len();

        // focus: the strip has it from a press inside until a press anywhere else
        let pressed_at = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.press_origin()).flatten());
        if let Some(at) = pressed_at {
            state.focus = rect.contains(at) && state.row_menu.is_none();
            if !ruler.contains(at) {
                state.sound_selection = None;
            }
        }

        let ghosted = ghosts(&state.project, state.current, &state.sources);
        let lo = state.project.all_clips().map(|c| c.at).min().unwrap_or(0);
        let ghost_lo = ghosted.iter().map(|g| g.0.start).min().unwrap_or(lo).min(lo);
        let extent = ghosted.iter().map(|g| g.0.end).max().unwrap_or(dur).max(dur);
        let pad = (dur - lo) / 12;
        let fitted = {
            let (a, b) = ((lo - pad).max(ghost_lo), (dur + pad).min(extent));
            View { start: a, span: (b - a).max(MIN_SPAN) }
        };
        let now = ctx.input(|i| i.time);
        if state.view.is_none()
            && let Some(drawn) = state.drawn
            && drawn != fitted
            && state.easing.is_none_or(|e| e.1 != fitted)
            && glint_ui::widgets::motion::motion()
        {
            state.easing = Some((drawn, fitted, now));
        }
        let (mut start, mut span) = match (state.view, state.easing) {
            (Some(view), _) => view,
            (None, Some((from, to, at))) if now - at < 0.18 => {
                ctx.request_repaint();
                let v = from.refit_between(to, ease(((now - at) / 0.18) as f32));
                (v.start, v.span)
            }
            (None, _) => (fitted.start, fitted.span),
        };
        let mut touched = false;
        // the wheel: zoom around the pointer (ctrl too, like the editor's timeline), shift or a
        // sideways swipe scrolls; out past the project too, to see it against the minutes around it
        let widest = (extent * 10).max(10 * 60 * SECOND);
        let hover = ctx.input(|i| i.pointer.hover_pos()).filter(|at| rect.contains(*at));
        let hovered = |id: &str, j| ctx.read_response(Id::unique((id, j))).is_some_and(|r| r.hovered());
        let volume_header = hover.and_then(|_| (0..sound_count).find(|&j| hovered("clip-sound-mute", j) || hovered("clip-sound-volume", j)));
        let over_header = volume_header.is_some() || hover.is_some() && (0..sound_count).any(|j| hovered("clip-sound-more", j));
        let mut volume_wheel = None;
        if let Some(at) = hover {
            let (zoom, scroll, shift) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta(), i.modifiers.shift));
            let frac = ((at.x - area.left()) / area.width()).clamp(0.0, 1.0) as f64;
            let factor = if zoom != 1.0 {
                1.0 / zoom as f64
            } else if !shift && scroll.y != 0.0 && scroll.x == 0.0 {
                if state.row_menu.is_none() && state.renaming_row.is_none()
                    && let Some(row) = state.wheel_row(&ctx, volume_header)
                {
                    volume_wheel = Some((row, scroll.y));
                    1.0
                } else {
                    (-scroll.y as f64 / 240.0).exp()
                }
            } else {
                1.0
            };
            let pan = if shift { scroll.y + scroll.x } else { scroll.x };
            if factor != 1.0 {
                let anchor = start + (frac * span as f64) as i64;
                span = ((span as f64 * factor) as i64).clamp(MIN_SPAN.min(extent), widest);
                start = anchor - (frac * span as f64) as i64;
                touched = true;
            } else if pan != 0.0 {
                start -= (pan as f64 / area.width() as f64 * span as f64) as i64;
                touched = true;
            }
            ctx.input_mut(|i| {
                i.smooth_scroll_delta = egui::Vec2::ZERO;
            });
        }
        let last_start = extent - span.min(extent) / 10;
        let active = playing || self.play == Play::Starting;
        let outside = now_t > start + span || now_t < start;
        let follow = (now_t - span / 10).clamp(0, last_start);
        let jump_px = state.playhead.target().abs_diff(now_t) as f32 * area.width() / span as f32;
        if active && !state.head_playing && jump_px >= 1.0 && glint_ui::widgets::motion() {
            state.playhead.glide(now, now_t, true, ease);
            if outside {
                let mut pan = Glide::new(start);
                pan.glide(now, follow, true, ease);
                state.play_pan = Some(pan);
            }
        }
        if !active || touched || pressed_at.is_some_and(|p| rect.contains(p)) {
            state.play_pan = None;
        }
        // playing past the view scrolls it along
        if let Some(pan) = &mut state.play_pan {
            pan.follow(now, follow);
            start = pan.at(now, ease);
            if !pan.moving(now) {
                state.play_pan = None;
            }
            touched = true;
        } else if playing && outside {
            start = follow;
            touched = true;
        }
        start = start.clamp(0, last_start);
        if state.view.is_some() || touched {
            state.view = Some((start, span));
            state.easing = None;
        }
        let view = View { start, span };
        state.drawn = Some(view);

        let x_of = move |t: i64| area.left() + ((t - start) as f64 / span as f64) as f32 * area.width();
        let t_of = move |x: f32| start + (((x - area.left()) / area.width()) as f64 * span as f64).round() as i64;
        let per_px = span as f64 / area.width().max(1.0) as f64;
        let (ctrl, shift) = ctx.input(|i| (i.modifiers.ctrl, i.modifiers.shift));
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        let within = (SNAP_PX as f64 * per_px) as i64;
        let markers = markers::visible(&state.project, view);
        let snap_trim = |t: i64, id: ClipId, ed: Edging| {
            if ctrl {
                return t;
            }

            let mut targets = state.project.edges(Some(id));
            targets.push(now_t);
            targets.extend(markers.iter().filter(|m| !ed.stretch || m.key != ed.key).map(|m| m.at));

            glint_core::clip::edit::snap_to(t, targets, within)
        };
        state.shown = match (state.edging, pointer) {
            (Some(ed), Some(pt)) => state.project.find(ed.key).map(|id| {
                let to = snap_trim(t_of(pt.x), id, ed);
                let mut shown = state.project.clone();
                if ed.stretch {
                    shown.stretch_clip(id, ed.start, to, min_len);
                } else {
                    shown.trim_clip(id, ed.start, to, min_len);
                }

                shown
            }),
            _ => None,
        };
        // the tracks, then the slim row under them to drop a clip on for a new one
        let below = layout.get(tracks_n).map_or(area.bottom(), Rect::top);
        let row = |i: usize| {
            if i < tracks_n {
                layout[i]
            } else {
                Rect::from_min_size(pos2(area.left(), below), vec2(area.width(), DROP_H))
            }
        };
        let painter = ui.painter().with_clip_rect(rect.expand(2.0));
        let lanes = painter.with_clip_rect(Rect::from_x_y_ranges(area.x_range(), rect.y_range()).expand(1.0));
        // the ruler: ticks a sensible step apart, labelled
        let steps = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000];
        let step = steps.iter().map(|ms| ms * SECOND / 1000).find(|&st| st as f64 / per_px >= 120.0).unwrap_or(600 * SECOND);
        let minor = step / 5;
        let mut t = start - start.rem_euclid(minor);
        while t <= start + span {
            let x = x_of(t);
            let major = t.rem_euclid(step) == 0;
            let h = if major { 8.0 } else { 4.0 };
            lanes.vline(x, (ruler.bottom() - h)..=ruler.bottom(), Stroke::new(1.0, if major { p.t3 } else { p.line3 }));
            if major {
                let label = if step < SECOND { math::fmt_clock(t) } else { math::fmt_short(t) };
                let g = lanes.layout_no_wrap(label, sans(11.0), p.t3);
                let left = if x + 3.0 + g.size().x > ruler.right() { x - 3.0 - g.size().x } else { x + 3.0 };
                lanes.galley(pos2(left, ruler.top() + 1.0), g, p.t3);
            }
            t += minor;
        }
        lanes.hline(ruler.x_range(), ruler.bottom(), Stroke::new(1.0, p.line2));
        let scrub = ui
            .interact(ruler, Id::unique("clip-strip-ruler"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("drag to move the playhead · wheel zooms");
        let mut scrub_to = (scrub.clicked() || scrub.dragged() || scrub.drag_started())
            .then(|| ctx.input(|i| i.pointer.interact_pos()))
            .flatten()
            .map(|at| t_of(at.x.clamp(area.left(), area.right())));

        // every clip's markers (M adds one to the clip in the editor) on the ruler, where they play:
        // click jumps there, right-click removes it, as on the editor's own timeline
        let mut unmark: Option<(u32, i64)> = None;
        let clips = state.project.clips().map(|(_, c)| (c.key, c.edit.markers.as_slice()));
        if state.marker_motion.update(now, glint_ui::widgets::motion(), clips) {
            ctx.request_repaint();
        }

        let preview_markers = state.shown.as_ref().map(|shown| markers::visible(shown, view));
        for marker in preview_markers.as_ref().unwrap_or(&markers) {
            let at = marker.at;
            let dot = Rect::from_center_size(pos2(x_of(at), ruler.top() + 7.0), vec2(14.0, 14.0));
            let resp = ui
                .interact(dot, Id::unique(("clip-strip-marker", marker.key, marker.source)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("click jumps here · right-click removes");
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("marker at {}", math::fmt_clock(at))));
            state.marker_motion.paint(
                ui.painter(),
                now,
                (marker.key, marker.source),
                dot.center(),
                resp.hovered(),
            );
            if resp.clicked() {
                scrub_to = Some(at);
            }
            if resp.secondary_clicked() {
                unmark = Some((marker.key, marker.source));
            }
        }

        for (key, source) in state.marker_motion.removed() {
            let project = state.shown.as_ref().unwrap_or(&state.project);
            let Some(clip) = project.find(key).and_then(|id| project.clip(id)) else {
                continue;
            };

            if clip.edit.playback_piece(source).is_none_or(|p| p.range.start > source) {
                continue;
            }

            let at = clip.project_at(source);
            if (start..=start + span).contains(&at) {
                let center = pos2(x_of(at), ruler.top() + 7.0);
                state.marker_motion.paint(ui.painter(), now, (key, source), center, false);
            }
        }

        let guide = |t| {
            lanes.vline(x_of(t), area.y_range(), Stroke::new(1.0, p.acc));
        };
        let marker_guide = |t: i64, moving: Option<u32>| {
            if !ctrl
                && let Some(m) = markers.iter().find(|m| {
                    Some(m.key) != moving && (x_of(m.at) - x_of(t)).abs() < 0.5
                })
            {
                guide(m.at);
            }
        };

        let tracks = state.project.tracks.len();
        let trimmed_off = ghosts(state.shown.as_ref().unwrap_or(&state.project), state.current, &state.sources);
        let clips: Vec<(ClipId, Clip)> = state.shown.as_ref().unwrap_or(&state.project).clips().map(|(id, c)| (id, c.clone())).collect();
        let current = state.current;
        let names: Vec<String> = state.sources.iter().map(|m| m.name.clone()).collect();
        // a clip dropped over the first track or under the last goes on a new track there
        let target_at = |y: f32| {
            if y < area.top() {
                return Target::New { top: true };
            }
            if y >= below {
                return Target::New { top: false };
            }

            let nearest = (0..tracks).min_by(|&a, &b| {
                (row(a).center().y - y).abs().total_cmp(&(row(b).center().y - y).abs())
            });

            nearest.map_or(Target::New { top: false }, Target::Track)
        };

        let mute_id = Id::unique(("clip-track-mute", state.sources.first().map(|m| &m.path)));
        let video_opacity: Vec<_> = state.project.tracks.iter().map(|track| {
            let clip = track.clips.first().map(|c| (c.key, c.source));
            let mute = mute_level(ui, mute_id.with((track.number, clip)), track.hidden);

            1.0 - 0.6 * mute
        }).collect();

        for i in 0..tracks {
            painter.rect_filled(row(i), CornerRadius::same(4), p.field);
        }

        // under the clips, so they take the clicks on them
        let bg = ui.interact(area, Id::unique("clip-strip-bg"), Sense::click_and_drag());
        if bg.drag_started() {
            state.scrubbing = true;
        }

        // clips
        let mut pick: Option<(u32, Option<i64>)> = None;
        let mut remove = None;
        let mut drop_at: Option<(u32, Target, i64)> = None;
        let mut fit_clip: Option<(i64, i64)> = None;
        let mut trim_to: Option<(Edging, i64)> = None;
        let mut dragging = state.drag;
        let mut handles: Vec<Rect> = Vec::new();
        let mut edging = state.edging;
        for (id, c) in &clips {
            let r = row(id.track);
            if r.height() < 3.0 {
                continue;
            }

            let block = Rect::from_min_max(pos2(x_of(c.at), r.top()), pos2(x_of(c.end()).max(x_of(c.at) + 4.0), r.bottom()));
            if !block.intersects(area) {
                continue;
            }
            let on = c.key == current;
            let resp = ui.interact(block, Id::unique(("clip-block", c.key)), Sense::click_and_drag());
            let resp = if shift { resp.on_hover_cursor(CursorIcon::Grab) } else { resp };
            let resp = resp.on_hover_text("shift-drag to move it · right-click removes it");
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, names[c.source].clone()));
            // the edges, over the block so they win near them
            let wide = block.width() > EDGE_PX * 3.0;
            let mut lit_edge = None;
            for start in [true, false].into_iter().filter(|_| wide) {
                let x = if start { block.left() } else { block.right() };
                let inside = if start { x..=x + EDGE_PX } else { x - EDGE_PX..=x };
                let grip = Rect::from_x_y_ranges(inside, block.y_range());
                let e = ui
                    .interact(grip, Id::unique(("clip-edge", c.key, start)), Sense::drag())
                    .on_hover_cursor(CursorIcon::ResizeHorizontal);
                if e.drag_started() {
                    edging = Some(Edging { key: c.key, start, stretch: ctx.input(|i| i.modifiers.shift) });
                }
                if e.hovered() || edging.is_some_and(|d| d.key == c.key && d.start == start) {
                    lit_edge = Some(start);
                }
            }
            if resp.drag_started()
                && let Some(pt) = pointer
            {
                if shift {
                    dragging = Some(Dragging { key: c.key, grab: t_of(pt.x) - c.at, moved: false, along: false });
                } else {
                    state.scrubbing = true;
                }
            }
            if resp.clicked() {
                let t = pointer.map_or(c.at, |pt| t_of(pt.x));
                pick = Some((c.key, c.source_at(t)));
            }
            if resp.double_clicked() {
                fit_clip = Some((c.at, c.len()));
            }
            if resp.secondary_clicked() {
                remove = Some(c.key);
            }
            let lifted = dragging.is_some_and(|d| d.key == c.key && d.moved);
            let h = anim(ui, resp.id.with("hov"), resp.hovered(), 0.12);
            let opacity = video_opacity[id.track] * if lifted { 0.5 } else { 1.0 };
            let fill = mix(p.ctl, p.ctlh, h).gamma_multiply(opacity);
            lanes.rect_filled(block, CornerRadius::same(4), fill);
            if on {
                handles.push(block);
            }
            // the name and length keep off the crossfades at either end
            let fade_in = clips.iter().filter(|(o, oc)| o.track == id.track && oc.at < c.at && c.at < oc.end()).map(|(_, oc)| oc.end() - c.at).max().unwrap_or(0);
            let fade_out = clips.iter().filter(|(o, oc)| o.track == id.track && c.at < oc.at && oc.at < c.end()).map(|(_, oc)| c.end() - oc.at).max().unwrap_or(0);
            let shown = Rect::from_x_y_ranges(x_of(c.at + fade_in).max(block.left())..=x_of(c.end() - fade_out).min(block.right()), block.y_range())
                .intersect(area);
            // frames along it, Vegas-style: one per frame's width, the one under its left edge
            // (taken from the nearest the source has); dimmed so the name reads over them
            let stills = state.stills.get(c.source).filter(|s| !s.frames.is_empty());
            if let Some(st) = stills {
                let inner = block.shrink(1.0);
                let size = st.frames[0].1.size_vec2();
                let tw = (inner.height() * size.x / size.y.max(1.0)).max(8.0);
                let view = inner.intersect(area);
                let frames = lanes.with_clip_rect(view);
                let dim = if on || clips.len() == 1 { 1.0 } else { 0.7 };
                let tint = Color32::WHITE.gamma_multiply(dim * opacity);
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let mut x = inner.left() + ((view.left() - inner.left()) / tw).floor().max(0.0) * tw;
                while x < view.right() {
                    let t = t_of(x).clamp(c.at, (c.end() - 1).max(c.at));
                    if let Some(tex) = c.source_at(t).and_then(|s| st.nearest(s)) {
                        frames.image(tex.id(), Rect::from_min_size(pos2(x, inner.top()), vec2(tw, inner.height())), uv, tint);
                    }
                    x += tw;
                }
            }
            if !on && clips.len() > 1 {
                lanes.rect_stroke(block, CornerRadius::same(4), Stroke::new(1.0, p.line2.gamma_multiply(opacity)), StrokeKind::Inside);
            }
            if let (Some(start), false) = (lit_edge, on) {
                let x = if start { block.left() } else { block.right() - 3.0 };
                lanes.rect_filled(Rect::from_x_y_ranges(x..=x + 3.0, block.y_range()), 2, p.acc);
            }
            let speed = clip_speed(c);
            if clips.len() == 1 {
                let label = match speed {
                    Some(speed) if speed != glint_core::clip::edit::Speed::NORMAL => Some(speed.label()),
                    None => Some("mixed speeds".to_string()),
                    _ => None,
                };
                if let Some(label) = label {
                    let g = lanes.layout_no_wrap(label, mono(11.0), p.t1);
                    let badge = Rect::from_min_size(shown.left_top() + vec2(4.0, 4.0), g.size() + vec2(10.0, 4.0));
                    lanes.rect_filled(badge, 4, p.surf.gamma_multiply(0.85));
                    lanes.galley(badge.min + vec2(5.0, 2.0), g, p.t1);
                }
                continue;
            }
            // over frames, text sits on a band of the strip's colour
            let band = |color| egui::TextFormat {
                background: if stills.is_some() { p.surf.gamma_multiply(0.8) } else { Color32::TRANSPARENT },
                expand_bg: 2.0,
                ..egui::TextFormat::simple(sans(12.0), color)
            };
            let text_clip = lanes.with_clip_rect(shown.shrink(3.0));
            // a clip not at its recorded speed says so beside its length
            let length_text = match speed {
                Some(speed) if speed != glint_core::clip::edit::Speed::NORMAL => format!("{} · {}", speed.label(), math::fmt_short(c.len())),
                _ => math::fmt_short(c.len()),
            };
            let length = lanes.layout_job(egui::text::LayoutJob::single_section(
                length_text,
                egui::TextFormat { font_id: sans(11.0), ..band(p.t3) },
            ));
            let room = shown.width() - 14.0;
            // the length only beside a name with room to read
            let with_length = room > length.size().x + 90.0;
            let name_w = if with_length { room - length.size().x - 10.0 } else { room };
            if name_w > 8.0 {
                let job = egui::text::LayoutJob {
                    wrap: egui::text::TextWrapping::truncate_at_width(name_w),
                    ..egui::text::LayoutJob::single_section(names[c.source].clone(), band(if on { p.t1 } else { p.t2 }))
                };
                let g = lanes.layout_job(job);
                text_clip.galley(pos2(shown.left() + 7.0, shown.center().y - g.size().y / 2.0), g, p.t2);
            }
            if with_length {
                let at = pos2(shown.right() - 7.0 - length.size().x, shown.center().y - length.size().y / 2.0);
                text_clip.galley(at, length, p.t3);
            }
        }

        if let Some((id, c)) = clips.iter().find(|(_, c)| c.key == current) {
            let r = row(id.track);
            let opacity = video_opacity[id.track];
            let stills = state.stills.get(c.source).filter(|s| !s.frames.is_empty());
            for (shown, span, piece) in &trimmed_off {
                let ghost = Rect::from_x_y_ranges(x_of(shown.start)..=x_of(shown.end), r.y_range()).intersect(area);
                if !ghost.is_positive() {
                    continue;
                }
                lanes.rect_filled(ghost, CornerRadius::same(4), p.ctl.gamma_multiply(opacity));
                if let Some(st) = stills {
                    let inner = ghost.shrink(1.0);
                    let size = st.frames[0].1.size_vec2();
                    let tw = (inner.height() * size.x / size.y.max(1.0)).max(8.0);
                    let frames = lanes.with_clip_rect(inner);
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    let base = x_of(c.at) + 1.0;
                    let mut x = base + ((inner.left() - base) / tw).floor() * tw;
                    while x < inner.right() {
                        if let Some(tex) = st.nearest(source_in(*span, *piece, t_of(x))) {
                            frames.image(tex.id(), Rect::from_min_size(pos2(x, inner.top()), vec2(tw, inner.height())), uv, Color32::WHITE.gamma_multiply(opacity));
                        }
                        x += tw;
                    }
                }
                lanes.rect_filled(ghost, CornerRadius::same(4), TRIMMED_SHADE);
            }
        }

        let mut hide = None;
        let mut video_move = None;
        for i in (0..tracks).filter(|&i| tracks > 1 || state.project.tracks[i].hidden) {
            let r = row(i);
            if r.height() < 24.0 {
                continue;
            }

            let track = &state.project.tracks[i];
            let hidden = track.hidden;
            let text = format!("video {}", track.number);
            let action = if hidden { "show" } else { "hide" };
            let g = painter.layout_no_wrap(text.clone(), medium(12.0), p.t1);
            let h = 20.0;
            let eye = Rect::from_min_size(pos2(area.left() + 8.0, r.top() + 4.0), vec2(h + 4.0 + g.size().x + 8.0, h));
            let up = Rect::from_min_size(eye.right_top(), vec2(if i > 0 { h } else { 0.0 }, h));
            let eye_resp = ui
                .interact(eye, Id::unique(("clip-track-eye", track.number)), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::Grab)
                .on_hover_text(format!("click to {action} {text} · drag to reorder"));
            eye_resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, !hidden, format!("show {text}")));
            if eye_resp.clicked() {
                hide = Some((i, !hidden));
            } else if let Some(to) = row_drop(&eye_resp, i, tracks, row, &lanes, p.acc) {
                video_move = Some((i, to));
            }
            let fill = if self.row_motion.moving() { p.ctl } else { p.ctl.gamma_multiply(0.9) };
            lanes.rect_filled(eye.union(up), 5, fill);
            let hv = anim(ui, eye_resp.id.with("hov"), eye_resp.hovered(), 0.12);
            let icon = Rect::from_min_size(eye.min, vec2(h, h));
            lanes.rect_filled(icon, 5, p.line2.gamma_multiply(hv));
            let ink = if hidden { p.t3 } else { p.t1 };
            lanes.circle_stroke(icon.center(), 4.5, Stroke::new(1.2, ink));
            if hidden {
                lanes.line_segment([icon.center() + vec2(-6.0, 6.0), icon.center() + vec2(6.0, -6.0)], Stroke::new(1.2, ink));
            } else {
                lanes.circle_filled(icon.center(), 2.0, ink);
            }
            lanes.galley(pos2(icon.right() + 4.0, eye.center().y - g.size().y / 2.0), g, ink);
            if i > 0 {
                let up_resp = ui
                    .interact(up, Id::unique(("clip-track-up", track.number)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!("move {text} up"));
                up_resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("move {text} up")));
                if up_resp.clicked() {
                    video_move = Some((i, i - 1));
                }
                let hu = anim(ui, up_resp.id.with("hov"), up_resp.hovered(), 0.12);
                lanes.rect_filled(up, 5, p.line2.gamma_multiply(hu));
                lanes.text(up.center(), Align2::CENTER_CENTER, "▲", sans(9.0), mix(p.t3, p.t1, hu));
            }
        }

        // crossfades: a cross over each overlap on a track, the outgoing clip's fade and the
        // incoming one's
        for (a, ca) in &clips {
            for (b, cb) in &clips {
                if a.track == b.track && ca.at < cb.at && cb.at < ca.end() && ca.end() < cb.end() {
                    fade_curves(&lanes, row(a.track), x_of(cb.at), x_of(ca.end()), p.t1.gamma_multiply(video_opacity[a.track]), true);
                }
            }
        }

        // sound, under the video tracks: a row per sound track name, as the save mixes them, and
        // each clip's track on it where the clip plays, its waveform and volume line as in the
        // editor below (a muted track dimmed)
        // under the video tracks and the row for dropping a clip on a new one
        let overlay_row = |i: usize| layout[tracks + i];
        let head = tracks + overlays.count();
        let sound_head = layout.get(head).copied().unwrap_or(Rect::NOTHING);
        let sound_row = |j: usize| layout[head + 1 + j];
        let overlay_at = (overlays.clicks.then(|| overlay_row(0)), overlays.keys.then(|| overlay_row(usize::from(overlays.clicks))));
        let mut sound_drag = state.sound_drag;
        let mut sound_pick = None;
        let mut sound_released = false;
        let new_sound = Rect::from_x_y_ranges(area.x_range(), adds.y_range());
        let target = pointer.and_then(|pt| {
            if new_sound.contains(pt) {
                return Some(sound_count);
            }

            (0..sound_count).find(|&j| sound_row(j).expand(GAP / 2.0).y_range().contains(pt.y))
        });
        if pressed_at.is_some() && target.is_some() {
            state.focus = false;
        }

        let along = sound_drag.and_then(|drag| drag.along(target));
        let preview = sound_drag.filter(|_| along.is_none()).and_then(|drag| {
            let pt = pointer?;
            let snap = if ctrl { 0 } else { within };

            drag.preview(state, (&rows, target), t_of(pt.x), now_t, (snap, &markers), min_len)
        });
        let shown_sound = preview.as_ref().map(|drop| &drop.clip);
        let imported_clips = || state.project.sounds.iter()
            .map(|c| shown_sound.filter(|shown| shown.key == c.key).unwrap_or(c));
        let sound_clips = || clips.iter().map(|(_, c)| c).chain(&state.project.sounds)
            .map(|c| shown_sound.filter(|shown| shown.key == c.key).unwrap_or(c));
        let shown_project = state.shown.as_ref().unwrap_or(&state.project);
        let sound_end = shown_sound.map_or(dur, |clip| dur.max(clip.end()));
        let mut fade_rows = Vec::new();
        if sound_head.height() >= 14.0 {
            let (header, color) = if grouped { (HEADER, p.t3) } else { (UNGROUPED, p.acct) };
            painter.text(sound_head.left_center(), Align2::LEFT_CENTER, header, sans(12.0), color);
        }
        for j in 0..rows.len() {
            painter.rect_filled(sound_row(j), CornerRadius::same(4), p.field);
        }
        let held = state.line.clone();
        let mut line_grab: Option<LineHold> = None;
        let mut line_reset = None;
        // a sound piece clicked (its track, the source time), and one right-clicked
        let mut pick_sound: Option<(usize, i64)> = None;
        let mut piece_act: Option<(u32, usize, i64, Option<i64>)> = None;
        for (id, c) in clips.iter().map(|(id, c)| (Some(*id), shown_sound.filter(|shown| shown.key == c.key).unwrap_or(c)))
            .chain(imported_clips().map(|c| (None, c)))
        {
            let info = &state.sources[c.source].info;
            let imported = id.is_none();
            let clip_span = c.span();
            let cross = id.map_or((0, 0), |id| shown_project.fades(id));
            let played = played(c);
            let on = c.key == current;
            for (k, lane) in c.edit.lanes.iter().enumerate() {
                let Some(j) = rows.iter().position(|n| n == lane.name(&info.tracks)) else { continue };
                if lane.source.is_none() && target == Some(j) && shown_sound.is_some() {
                    continue;
                }

                let id_mute = mute_id.with((c.key, c.source, lane.source.ok_or(k)));
                let mute = mute_level(ui, id_mute, lane.muted);
                let fade = 1.0 - 0.62 * mute;
                let visual = self.sound_reset.as_ref().and_then(|reset| reset.preview(Some(c.key), k, lane));
                let lane = visual.as_ref().unwrap_or(lane);
                let r = sound_row(j);
                if r.height() < 12.0 {
                    continue;
                }

                let block = Rect::from_min_max(pos2(x_of(c.at), r.top()), pos2(x_of(c.end()).max(x_of(c.at) + 4.0), r.bottom()));
                let peaks = lane.source.and_then(|track| {
                    if editor_source == Some(c.source) { editor_peaks.get(track) } else { state.peaks.get(c.source)?.get(track) }
                }).filter(|p| !p.is_empty());
                if on && let Some(track) = lane.source {
                    for (shown, span, piece) in &trimmed_off {
                        let ghost = Rect::from_x_y_ranges(x_of(shown.start)..=x_of(shown.end), r.y_range()).intersect(area);
                        if !ghost.is_positive() {
                            continue;
                        }
                        lanes.rect_filled(ghost, CornerRadius::same(4), p.ctl.gamma_multiply(fade));
                        if let Some(peaks) = peaks {
                            let wave = Waveform::new(&ctx, look, Id::unique(("clip-sound-ghost", c.key, k)), WAVES[track % WAVES.len()], lane.volume, mute);
                            wave.paint(&lanes.with_clip_rect(ghost.shrink(1.0)), ghost, peaks, |x| source_in(*span, *piece, t_of(x)), &lane.gains, |_| 1.0);
                        }
                        lanes.rect_filled(ghost, CornerRadius::same(4), TRIMMED_SHADE);
                    }
                }
                if !block.intersects(area) {
                    continue;
                }
                if on {
                    handles.push(block);
                }
                let resp = ui.interact(block, Id::unique(("clip-sound-block", c.key, k)), Sense::click_and_drag());
                let resp = if over_header {
                    resp
                } else if lane.source.is_none() {
                    resp.on_hover_text("click to select · delete to remove the empty track")
                } else if imported {
                    let resp = if shift { resp.on_hover_cursor(CursorIcon::Grab) } else { resp };
                    resp.on_hover_text("click to select · shift-drag to move · drag edges to trim · drag top corners to fade · right-click to silence")
                } else {
                    let resp = if shift { resp.on_hover_cursor(CursorIcon::Grab) } else { resp };
                    resp.on_hover_text("click, then S to cut · drag top corners to fade · right-click to silence · shift-drag to move")
                };
                if !over_header && resp.drag_started()
                    && let Some(pt) = pointer
                {
                    if imported {
                        sound_pick = Some(SoundSelection::Imported(c.key));
                    }
                    if shift && imported {
                        let origin = ctx.input(|i| i.pointer.press_origin()).unwrap_or(pt);
                        sound_drag = Some(SoundDrag::Move { key: c.key, grab: t_of(origin.x) - c.at });
                    } else if shift && lane.source.is_some() {
                        state.focus = false;
                        sound_drag = Some(SoundDrag::Linked {
                            key: c.key,
                            lane: k,
                            row: j,
                            grab: t_of(pt.x) - c.at,
                        });
                    } else {
                        state.scrubbing = true;
                    }
                }
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} · {}", names[c.source], rows[j])));
                let src_at = pointer.and_then(|pt| c.source_at(t_of(pt.x))).or_else(|| c.source_at(c.at));
                if imported && resp.clicked() {
                    sound_pick = Some(SoundSelection::Imported(c.key));
                    scrub_to = pointer.map(|pt| t_of(pt.x));
                } else if resp.clicked() {
                    pick = Some((c.key, src_at));
                    if lane.source.is_none() {
                        sound_pick = Some(SoundSelection::Empty(rows[j].clone()));
                    } else if let (Some(track), Some(at)) = (lane.source, src_at) {
                        pick_sound = Some((track, at));
                    }
                }
                if resp.secondary_clicked()
                    && let (Some(pt), Some(at)) = (pointer, src_at)
                {
                    // on a cut (within a few pixels): join; else the piece's silence, or the track's
                    let near_cut = lane.cuts.iter().copied().find(|&cut| {
                        (Clip { edit: c.edit.clone(), ..c.clone() }.project_at(cut) as f64 - t_of(pt.x) as f64).abs() / per_px <= 5.0
                    });
                    piece_act = Some((c.key, k, at, near_cut));
                }
                let Some(track) = lane.source.filter(|&t| t < info.tracks.len()) else {
                    // an empty track: a silent stretch, a dashed line through it
                    lanes.rect(block, CornerRadius::same(4), p.ctl.gamma_multiply(0.5 * fade), Stroke::new(1.0, p.line2.gamma_multiply(fade)), StrokeKind::Inside);
                    lanes.extend(Shape::dashed_line(&[pos2(block.left() + 4.0, r.center().y), pos2(block.right() - 4.0, r.center().y)], Stroke::new(1.0, p.t3.gamma_multiply(fade)), 4.0, 4.0));
                    if matches!(&state.sound_selection, Some(SoundSelection::Empty(name)) if name == &rows[j]) {
                        lanes.rect_stroke(block, 4, Stroke::new(1.5, p.acc), StrokeKind::Inside);
                    }
                    continue;
                };
                let h = anim(ui, resp.id.with("hov"), !over_header && resp.hovered(), 0.12);
                lanes.rect_filled(block, CornerRadius::same(4), mix(p.ctl, p.ctlh, h).gamma_multiply(fade));
                if !on && clips.len() > 1 {
                    lanes.rect_stroke(block, CornerRadius::same(4), Stroke::new(1.0, p.line2.gamma_multiply(fade)), StrokeKind::Inside);
                }
                let inner = lanes.with_clip_rect(block.intersect(area).shrink(1.0));
                let wave = Waveform::new(&ctx, look, Id::unique(("clip-sound-wave", c.key, k)), WAVES[track % WAVES.len()], lane.volume, mute);
                let fades = if imported {
                    c.sound_fades_among(imported_clips(), sound_end, |i| &state.sources[i].info.tracks)
                } else {
                    SoundFades::new(lane.fades, cross, clip_span.len())
                };

                let fade_row = fades::FadeRow {
                    key: c.key,
                    lane: id.map(|_| k),
                    row: j,
                    span: clip_span,
                    fades,
                };
                let preview = fade_row.preview(&ctx, t_of, self.sound_reset.as_ref());
                fade_rows.push((fade_row, preview));
                let quiet = held.as_ref().filter(|d| d.key == c.key && d.lane == k).map(|d| d.range);
                // flat at 100 % the line only hints; it says how much once it moves
                let wanted = !lane.gains.is_empty() || quiet.is_some() || (!over_header && resp.contains_pointer()) || (on && self.apart.contains(&track));
                let line_shown = ease(anim(ui, resp.id.with("line"), wanted, 0.15));
                let line_fade = line_shown * fade * if lane.gains.is_empty() { 0.45 } else { 1.0 };
                for &(span, piece) in &played {
                    let pr = Rect::from_x_y_ranges(x_of(span.start)..=x_of(span.end), r.y_range());
                    if !pr.intersects(area) {
                        continue;
                    }
                    if let Some(peaks) = peaks {
                        wave.paint(
                            &inner,
                            pr,
                            peaks,
                            |x| source_in(span, piece, t_of(x)),
                            &lane.gains,
                            |x| preview.level(clip_span, t_of(x)),
                        );
                    }
                    if line_shown > 0.0 {
                        volume_line(&inner, look, pr, &lane.gains, &|s| x_of(project_in(span, piece, s)), line_fade, quiet);
                    }
                }
                // its cuts, and the piece picked for S and delete
                let picked = (on && self.apart.contains(&track))
                    .then(|| match self.selected {
                        Some(super::Selected::Audio { source, at }) if source == track => lane.piece(at, info.duration),
                        _ => None,
                    })
                    .flatten();
                for &(span, piece) in &played {
                    if let Some(sel) = picked {
                        let (a, b) = (sel.start.max(piece.range.start), sel.end.min(piece.range.end));
                        if a < b {
                            let pr = Rect::from_x_y_ranges(x_of(project_in(span, piece, a))..=x_of(project_in(span, piece, b)), r.y_range());
                            inner.rect_filled(pr, CornerRadius::ZERO, p.acc.gamma_multiply(0.18));
                        }
                    }
                    for &cut in lane.cuts.iter().filter(|&&cut| piece.range.start < cut && cut < piece.range.end) {
                        inner.vline(x_of(project_in(span, piece, cut)), r.y_range(), Stroke::new(1.0, p.t2));
                    }
                }
                // each stretch of the line (between cuts and piece edges, as in the editor below)
                // drags up and down, wherever the clip plays it
                for stretch in stretches(lane, info.duration).into_iter().filter(|_| !shift) {
                    let (v, muted) = lane.piece_mix(stretch.start);
                    let volume = if muted { 0 } else { v };
                    let y = volume_y(r, volume);
                    for &(span, piece) in &played {
                        let (a, b) = (stretch.start.max(piece.range.start), stretch.end.min(piece.range.end));
                        if b <= a {
                            continue;
                        }
                        let (xa, xb) = (x_of(project_in(span, piece, a)).max(area.left()), x_of(project_in(span, piece, b)).min(area.right()));
                        if xb - xa < 6.0 {
                            continue;
                        }
                        let band = Rect::from_x_y_ranges(xa..=xb, (y - 6.0)..=(y + 6.0)).intersect(r);
                        let id = Id::unique(("clip-sound-line", c.key, k, a, piece.range.start));
                        let resp = ui.interact(band, id, Sense::click_and_drag());
                        if over_header {
                            continue;
                        }

                        match line_gesture(resp, held.is_some(), self.sound_reset.as_mut()) {
                            Some(LineGesture::Drag) => {
                                line_grab = Some(LineHold {
                                    key: c.key,
                                    lane: k,
                                    range: stretch,
                                    row: r,
                                    before: c.edit.clone(),
                                });
                            }
                            Some(LineGesture::Reset) => line_reset = Some((id, c.key, k, stretch, volume)),
                            None => {}
                        }
                    }
                }
                if imported {
                    let selected = state.sound_selection == Some(SoundSelection::Imported(c.key));
                    sound::edges(ui, look, &lanes, block, c.key, selected, &mut sound_drag);
                }
            }
        }
        let moving_sound = matches!(sound_drag, Some(SoundDrag::Move { .. } | SoundDrag::Linked { .. }));
        let mut new_ghost = None;
        if let Some(drag) = sound_drag {
            let cursor = match drag {
                SoundDrag::Trim { key, .. } => {
                    sound_pick = Some(SoundSelection::Imported(key));
                    CursorIcon::ResizeHorizontal
                }
                SoundDrag::Move { .. } | SoundDrag::Linked { .. } => CursorIcon::Grabbing,
            };
            if matches!(drag, SoundDrag::Linked { .. }) {
                dragging = along;
            }
            ctx.set_cursor_icon(if shown_sound.is_some() || along.is_some() { cursor } else { CursorIcon::NotAllowed });
            if moving_sound && target == Some(sound_count)
                && let Some(clip) = shown_sound
            {
                new_ghost = Some(Rect::from_x_y_ranges(x_of(clip.at)..=x_of(clip.end()), new_sound.y_range()));
            }
            if !ctx.input(|i| i.pointer.primary_down()) {
                sound_released = ctx.input(|i| i.pointer.primary_released());
                sound_drag = None;
            }
        }
        state.sound_drag = sound_drag;
        if line_grab.is_some() {
            self.sound_reset = None;
            state.line = line_grab;
        }
        let mut shaded = HashSet::new();
        for (row, preview) in &fade_rows {
            row.curves(&lanes, look, sound_row(row.row), x_of, *preview, &mut shaded);
        }
        let mut row_act: Option<(String, RowAct)> = None;
        let playhead = lanes.add(Shape::Noop);
        let pill_w = painter.layout_no_wrap("200%".into(), mono(11.0), p.t2).size().x + 14.0;
        for (j, name) in rows.iter().enumerate() {
            let r = sound_row(j);
            if r.height() < 12.0 {
                continue;
            }

            let lanes_named: Vec<&glint_core::clip::edit::Lane> = sound_clips()
                .flat_map(|c| {
                    let tr = &state.sources[c.source].info.tracks;
                    c.edit.lanes.iter().filter(move |l| l.name(tr) == name)
                })
                .collect();
            let muted = lanes_named.iter().all(|l| l.muted);
            let volume = lanes_named.first().map_or(glint_core::clip::edit::FULL_VOLUME, |l| l.volume);
            if let Some((row, delta)) = volume_wheel.filter(|(row, _)| *row == j) {
                let rest = state.row_wheel.as_ref().map_or(0.0, |w| w.rest);
                let (v, rest) = step_volume(volume, rest, delta / WHEEL_PX, false);
                state.row_wheel = Some(RowWheel { row, at: now, rest });
                if v != volume {
                    row_act = Some((name.clone(), RowAct::Volume(v)));
                }
            }
            let source = lanes_named.iter().find_map(|l| l.source);
            let renaming = state.renaming_row.as_ref().is_some_and(|(old, _)| old == name);
            let h = (r.height() - 6.0).clamp(12.0, 26.0);
            let g = painter.layout_no_wrap(name.clone(), medium(12.0), p.t1);
            let name_w = if renaming { RENAME_W } else { g.size().x };
            let extra = if muted { painter.layout_no_wrap(MUTED.into(), sans(12.0), p.t2).size().x + 6.0 } else { 0.0 };
            let chip = Rect::from_min_size(pos2(area.left() + 8.0, r.center().y - h / 2.0), vec2(h + 6.0 + name_w + extra + 8.0, h));
            let dots = Rect::from_min_size(pos2(chip.right() + 4.0, chip.top()), vec2(h, h));
            let full = Rect::from_min_size(pos2(dots.right() + 4.0, chip.top()), vec2(pill_w, h));
            let pill_id = Id::unique(("clip-sound-volume", j));
            let held_pill = ctx.read_response(pill_id).is_some_and(|r| r.dragged());
            let over = pointer.is_some_and(|at| chip.union(full).contains(at)) && !pointer.is_some_and(|at| dots.contains(at));
            let wanted = volume != glint_core::clip::edit::FULL_VOLUME || held_pill || over;
            let shown = ease(anim(ui, pill_id.with("shown"), wanted, 0.18));
            let vol = Rect::from_min_size(full.min, vec2(pill_w * shown, h));

            let sense = if renaming { Sense::hover() } else { Sense::click_and_drag() };
            let tip = if muted { "click to unmute" } else { "click to mute" };
            let reorder = if sound_count > 1 { " · drag to reorder" } else { "" };
            let resp = ui
                .interact(chip, Id::unique(("clip-sound-mute", j)), sense)
                .on_hover_cursor(if sound_count > 1 { CursorIcon::Grab } else { CursorIcon::PointingHand })
                .on_hover_text(format!("{tip}{reorder} · scroll for volume · right-click for more"));
            resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, !muted, format!("{name} sound")));
            if resp.clicked() {
                row_act = Some((name.clone(), RowAct::Mute(!muted)));
            } else if let Some(to) = row_drop(&resp, j, sound_count, sound_row, &lanes, p.acc) {
                row_act = Some((name.clone(), RowAct::Move(rows[to].clone())));
            }
            let more = ui
                .interact(dots, Id::unique(("clip-sound-more", j)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("track options");
            more.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}: more")));
            if resp.secondary_clicked() || more.clicked() {
                let open = state.row_menu.as_ref().is_some_and(|(n, _)| n == name);
                state.row_menu = (!open || resp.secondary_clicked()).then(|| (name.clone(), pointer.unwrap_or(dots.left_bottom())));
            }
            let pill = (shown > 0.5 && !renaming).then(|| {
                let pr = ui
                    .interact(vol, pill_id, Sense::click_and_drag())
                    .on_hover_cursor(CursorIcon::ResizeHorizontal)
                    .on_hover_text("scroll or drag sideways · double-click for 100%");
                pr.widget_info(|| WidgetInfo::slider(true, f64::from(volume), format!("{name} volume")));
                if pr.double_clicked() {
                    row_act = Some((name.clone(), RowAct::ResetVolume));
                } else if pr.dragged() {
                    let dx = pr.drag_delta().x;
                    if dx != 0.0 {
                        let v = (f32::from(volume) + dx * 0.5).round().clamp(0.0, f32::from(MAX_VOLUME)) as u16;
                        row_act = Some((name.clone(), RowAct::Volume(v)));
                    }
                } else if pr.drag_stopped() {
                    row_act = Some((name.clone(), RowAct::VolumeDone));
                }

                pr
            });

            let clip = painter.with_clip_rect(r.intersect(painter.clip_rect()));
            clip.rect_filled(chip, 5, p.ctl);
            let button = Rect::from_min_size(chip.min, vec2(h, h));
            let hb = anim(ui, resp.id.with("hov"), resp.hovered(), 0.12);
            clip.rect_filled(button, 5, p.line2.gamma_multiply(hb));
            super::preview::speaker(&clip, button.center() - vec2(1.0, 0.0), if muted { p.t2 } else { p.t1 }, !muted);
            let at = pos2(button.right() + 6.0, chip.center().y);
            if let Some((old, text)) = state.renaming_row.as_mut().filter(|(old, _)| old == name) {
                let field = Rect::from_min_size(pos2(at.x - 2.0, chip.top() + 1.0), vec2(RENAME_W + 4.0, h - 2.0));
                let edit = egui::TextEdit::singleline(text).font(sans(12.0)).desired_width(field.width()).margin(egui::Margin::symmetric(2, 1));
                let field_resp = ui.put(field, edit);
                field_resp.request_focus();
                let (enter, esc) = ctx.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                if enter || field_resp.lost_focus() && !esc {
                    row_act = Some((old.clone(), RowAct::Rename(text.trim().to_string())));
                }
                if esc || row_act.as_ref().is_some_and(|(_, act)| matches!(act, RowAct::Rename(_))) {
                    state.renaming_row = None;
                }
            } else {
                clip.galley(at - vec2(0.0, g.size().y / 2.0), g, p.t1);
            }
            if muted {
                clip.text(pos2(at.x + name_w + 6.0, at.y), Align2::LEFT_CENTER, MUTED, sans(12.0), p.t2);
            }
            if shown > 0.01 {
                let lit = pill.as_ref().map_or(0.0, |r| anim(ui, r.id.with("hov"), r.hovered() || r.dragged(), 0.12));
                let pc = painter.with_clip_rect(vol.intersect(painter.clip_rect()));
                pc.rect_filled(vol, 5, p.ctl);
                pc.rect_filled(vol, 5, p.line2.gamma_multiply(lit));
                let gauge = full.height() >= 20.0;
                let y = full.center().y - if gauge { 2.0 } else { 0.0 };
                let ink = if volume == glint_core::clip::edit::FULL_VOLUME { mix(p.t3, p.t2, lit) } else { mix(p.t2, p.t1, lit) };
                pc.text(pos2(full.center().x, y), Align2::CENTER_CENTER, format!("{volume}%"), mono(11.0), ink.gamma_multiply(shown));
                if gauge {
                    let level = ctx.animate_value_with_time(pill_id.with("level"), f32::from(volume) / f32::from(MAX_VOLUME), 0.15);
                    let line = Rect::from_min_max(pos2(full.left() + 7.0, full.bottom() - 6.0), pos2(full.right() - 7.0, full.bottom() - 4.0));
                    let fill = source.map_or(p.t2, |s| WAVES[s % WAVES.len()]);
                    pc.rect_filled(line, 1, p.line2.gamma_multiply(shown));
                    pc.rect_filled(Rect::from_min_max(line.min, pos2(line.left() + line.width() * level, line.bottom())), 1, fill.gamma_multiply(shown));
                }
            }
            let open = state.row_menu.as_ref().is_some_and(|(n, _)| n == name);
            let hd = anim(ui, more.id.with("hov"), more.hovered() || open, 0.12);
            clip.rect_filled(dots, 5, p.ctl);
            clip.rect_filled(dots, 5, p.line2.gamma_multiply(hd));
            for dx in [-4.0, 0.0, 4.0] {
                clip.circle_filled(dots.center() + vec2(dx, 0.0), 1.3, mix(p.t2, p.t1, hd));
            }
        }
        let mut fade_change = None;
        for (row, preview) in fade_rows {
            let header = (rows[row.row].as_str(), sound_row(row.row));
            let (picked, change) = row.handles(ui, look, &lanes, header, x_of, preview);
            sound_pick = picked.or(sound_pick);
            fade_change = fade_change.or(change);
        }

        let picked_sound = sound_pick.is_some();
        if let Some(selection) = sound_pick {
            if selection == SoundSelection::LinkedFade {
                state.focus = false;
            }

            state.sound_selection = Some(selection);
        }

        // a sound row's menu
        let mut grouping: Option<Option<String>> = None;
        if let Some((name, at)) = state.row_menu.clone() {
            let j = rows.iter().position(|n| *n == name).unwrap_or(0);
            let editor_lane = editor_lanes.iter().find(|(n, _)| *n == name);
            let items = [
                ("rename", RowItem::Rename, true),
                ("move up", RowItem::Up, j > 0),
                ("move down", RowItem::Down, j + 1 < rows.len()),
                ("remember track volume", RowItem::Remember, true),
                (if editor_lane.is_some_and(|l| l.1 == Some(true)) { "group this track" } else { "ungroup this track" }, RowItem::Group, editor_lane.is_some_and(|l| l.1.is_some())),
                (if grouped { "ungroup all tracks" } else { "group all tracks" }, RowItem::GroupAll, !editor_lanes.is_empty()),
                ("delete track", RowItem::Delete, true),
            ];
            let size = vec2(190.0, items.len() as f32 * 28.0 + 8.0);
            let screen = ctx.content_rect();
            let at = pos2(at.x.min(screen.right() - 4.0 - size.x), if at.y + size.y > screen.bottom() - 4.0 { at.y - size.y } else { at.y });
            let menu_rect = Rect::from_min_size(at, size);
            let mut picked = None;
            egui::Area::new(Id::unique("clip-sound-menu")).order(egui::Order::Foreground).fixed_pos(at).show(&ctx, |ui| {
                ui.set_min_size(size);
                ui.painter().rect(menu_rect, 8, p.surf, Stroke::new(1.0, p.line2), StrokeKind::Inside);
                for (i, (label, item, on)) in items.into_iter().enumerate() {
                    let r = Rect::from_min_size(at + vec2(4.0, 4.0 + i as f32 * 28.0), vec2(size.x - 8.0, 28.0));
                    let resp = ui.interact(r, Id::unique(("clip-sound-menu-item", i)), if on { Sense::click() } else { Sense::hover() });
                    let resp = if on { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
                    resp.widget_info(|| WidgetInfo::labeled(Role::MenuItem, on, label));
                    let h = anim(ui, resp.id.with("hov"), on && resp.hovered(), 0.1);
                    ui.painter().rect_filled(r, 5, p.ctlh.gamma_multiply(h));
                    let color = match (item, on) {
                        (_, false) => p.t3,
                        (RowItem::Delete, _) => p.warn,
                        _ => mix(p.t2, p.t1, h),
                    };
                    ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, label, sans(13.0), color);
                    if on && resp.clicked() {
                        picked = Some(item);
                    }
                }
            });
            let outside = ctx.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !menu_rect.contains(p)));
            if picked.is_some() || outside {
                state.row_menu = None;
            }
            match picked {
                Some(RowItem::Rename) => state.renaming_row = Some((name.clone(), name.clone())),
                Some(RowItem::Up) => row_act = Some((name, RowAct::Move(rows[j - 1].clone()))),
                Some(RowItem::Down) => row_act = Some((name, RowAct::Move(rows[j + 1].clone()))),
                Some(RowItem::Remember) => row_act = Some((name, RowAct::Remember)),
                Some(RowItem::Group) => grouping = Some(Some(name)),
                Some(RowItem::GroupAll) => grouping = Some(None),
                Some(RowItem::Delete) => row_act = Some((name, RowAct::Delete)),
                None => {}
            }
        }

        if let (Some(ed), Some(pt), true) = (edging, pointer, ctx.input(|i| i.pointer.any_released())) {
            if let Some(id) = state.project.find(ed.key) {
                trim_to = Some((ed, snap_trim(t_of(pt.x), id, ed)));
            }
            edging = None;
        }
        // a clip edge being dragged: the clip as the trim would leave it
        if let (Some(ed), Some(shown)) = (edging, &state.shown)
            && let Some(id) = shown.find(ed.key)
        {
            if let (Some(c), Some(pt)) = (shown.clip(id), pointer) {
                let r = row(id.track);
                let edge = if ed.start { c.at } else { c.end() };
                marker_guide(edge, ed.stretch.then_some(ed.key));
                let label = match (ed.stretch, clip_speed(c)) {
                    (true, Some(speed)) => format!("{} · {}", speed.label(), math::fmt_time(c.len())),
                    (true, None) => format!("mixed speeds · {}", math::fmt_time(c.len())),
                    _ => format!("{} · {}", math::fmt_clock(edge), math::fmt_time(c.len())),
                };
                let g = lanes.layout_no_wrap(label, mono(11.0), p.t1);
                let size = g.size() + vec2(12.0, 6.0);
                let left = (pt.x - size.x / 2.0).clamp(area.left(), (area.right() - size.x).max(area.left()));
                let badge = Rect::from_min_size(pos2(left, r.bottom() - size.y - 4.0), size);
                lanes.rect_filled(badge, 4, p.surf);
                lanes.galley(badge.min + vec2(6.0, 3.0), g, p.t1);
            }
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        state.edging = edging;

        if let (Some(drag), Some(clip)) = (sound_drag, shown_sound) {
            match drag {
                SoundDrag::Trim { start, .. } => marker_guide(if start { clip.at } else { clip.end() }, None),
                SoundDrag::Move { .. } | SoundDrag::Linked { .. } => {
                    marker_guide(clip.at, None);
                    marker_guide(clip.end(), None);
                }
            }
        }

        // a clip being dragged: where it lands, snapped to the others' edges and kept off them
        let mut edges = Vec::new();
        if !ctrl && let Some(drag) = dragging {
            edges = state.project.edges(state.project.find(drag.key));
            edges.extend(markers.iter().filter(|m| m.key != drag.key).map(|m| m.at));
        }
        if let (Some(d), Some(pt), true) = (dragging, pointer, ctx.input(|i| i.pointer.any_released())) {
            if let (true, Some(id)) = (d.moved, state.project.find(d.key)) {
                let target = if d.along { Target::Track(id.track) } else { target_at(pt.y) };
                drop_at = Some((d.key, target, t_of(pt.x) - d.grab));
            }
            dragging = None;
        }
        if let Some(Dragging { key, grab, moved, along }) = dragging
            && let Some(pt) = pointer
        {
            let moved = moved || ctx.input(|i| i.pointer.is_decidedly_dragging());
            if let (true, Some(id)) = (moved, state.project.find(key)) {
                let c = state.project.clip(id).unwrap();
                let target = if along { Target::Track(id.track) } else { target_at(pt.y) };
                // the drop zones for a new track: a row under the last, always there while
                // dragging; the ruler over the first only once the pointer's over it
                let under = Rect::from_min_max(pos2(area.left(), row(tracks).top()), row(tracks).max);
                let over = Rect::from_min_max(pos2(area.left(), ruler.top() + 1.0), pos2(area.right(), ruler.bottom() - 1.0));
                for (zone, top) in [(under, false), (over, true)].into_iter().filter(|_| !along) {
                    let lit = target == Target::New { top };
                    if top && !lit {
                        continue;
                    }
                    lanes.rect_filled(zone, CornerRadius::same(4), p.surf);
                    let edge = if lit { p.acc } else { p.line3 };
                    lanes.extend(Shape::dashed_line(&super::start::outline(zone.shrink(0.5), 4.0), Stroke::new(1.2, edge), 7.0, 5.0));
                    let text = if top { "new track on top" } else { "new track" };
                    let at = if top { pos2(zone.right() - 8.0, zone.center().y) } else { pos2(rect.left() + 22.0, zone.center().y) };
                    let align = if top { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
                    painter.text(at, align, text, sans(12.0), if lit { p.t1 } else { p.t3 });
                }
                let (at, r) = match target {
                    Target::Track(track) => (place(&state.project, id, track, t_of(pt.x) - grab, &edges, within), row(track)),
                    Target::New { top } => {
                        (Some(snap_start(&state.project, id, t_of(pt.x) - grab, &edges, within)), if top { over } else { under })
                    }
                };
                let len = c.len();
                let fits = at.is_some();
                let color = if fits { p.acc } else { p.warn };
                let at = at.unwrap_or(t_of(pt.x) - grab).max(0);
                let ghost = Rect::from_min_max(pos2(x_of(at), r.top()), pos2(x_of(at + len), r.bottom()));
                lanes.rect_stroke(ghost, CornerRadius::same(4), Stroke::new(1.5, color), StrokeKind::Inside);
                // the crossfades it would make there (a new track has nothing to fade with)
                let onto = match target {
                    Target::Track(track) => Some(track),
                    Target::New { .. } => None,
                };
                for (_, oc) in clips.iter().filter(|(o, _)| Some(o.track) == onto && *o != id && fits) {
                    let (from, to) = (at.max(oc.at), (at + len).min(oc.end()));
                    if from < to {
                        fade_curves(&lanes, r, x_of(from), x_of(to), color, false);
                    }
                }
                // the edge it locked onto
                for t in [at, at + len] {
                    if fits && edges.contains(&t) {
                        guide(t);
                    }
                }
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            state.drag = Some(Dragging { key, grab, moved, along });
        } else {
            state.drag = None;
        }

        // the scrollbar, when zoomed in
        if span < extent || start > 0 {
            let scroll_len = (last_start + span) as f64;
            let w = bar.width();
            let thumb = Rect::from_x_y_ranges(
                (bar.left() + (start as f64 / scroll_len) as f32 * w)..=(bar.left() + ((start + span) as f64 / scroll_len) as f32 * w),
                (bar.top() + 2.0)..=(bar.bottom() - 2.0),
            );
            let resp = ui.interact(bar, Id::unique("clip-strip-scroll"), Sense::click_and_drag());
            let hot = resp.hovered() || resp.dragged();
            lanes.rect_filled(thumb, CornerRadius::same(3), if hot { p.t3 } else { p.line3 });
            if let Some(at) = ctx.input(|i| i.pointer.interact_pos()) {
                if resp.drag_started() {
                    state.scrolling = Some(if thumb.contains(at) { at.x - thumb.left() } else { thumb.width() / 2.0 });
                }
                if let (true, Some(grab)) = (resp.dragged() || resp.clicked(), state.scrolling.or(Some(thumb.width() / 2.0))) {
                    let left = ((at.x - grab - bar.left()) / w) as f64 * scroll_len;
                    let s = (left as i64).clamp(0, last_start);
                    state.view = Some((s, span));
                }
            }
            if resp.drag_stopped() {
                state.scrolling = None;
            }
        }

        // the playhead, on the project's clock, with a handle on the ruler
        if state.scrubbing || scrub.dragged() {
            state.playhead.set(now_t);
        } else if active {
            state.playhead.follow(now, now_t);
        } else if state.playhead.target() != now_t || state.head_playing {
            state.playhead.set(now_t);
        }
        state.head_playing = active;
        if state.playhead.moving(now) {
            ctx.request_repaint();
        }
        let x = x_of(state.playhead.at(now, ease));
        if x >= area.left() - 1.0 && x <= area.right() + 1.0 {
            let top = ruler.bottom() - 8.0;
            let line = Shape::vline(x, top..=area.bottom(), Stroke::new(2.0, p.t1));
            lanes.set(playhead, line);
            lanes.add(egui::Shape::convex_polygon(
                vec![pos2(x - 6.0, top - 1.0), pos2(x + 6.0, top - 1.0), pos2(x, top + 7.0)],
                p.t1,
                Stroke::NONE,
            ));
        }

        // clicking a track's empty stretch jumps there
        if bg.clicked()
            && let Some(pt) = pointer
        {
            scrub_to = Some(t_of(pt.x));
        }
        if state.scrubbing {
            match pointer.filter(|_| ctx.input(|i| i.pointer.primary_down())) {
                Some(pt) => scrub_to = Some(t_of(pt.x.clamp(area.left(), area.right()))),
                None => state.scrubbing = false,
            }
        }

        // a double-clicked clip fills the view, a little room either side
        if let Some((at, len)) = fit_clip {
            let pad = len / 20;
            let span = (len + 2 * pad).max(MIN_SPAN);
            state.view = Some(((at - pad).clamp(0, (extent - span).max(0)), span));
        }
        if picked_sound || moving_sound {
            self.select_timeline(None);
            self.click_sel.clear();
            self.key_sel.clear();
        }
        if sound_released && let Some(drop) = preview {
            self.pause();
            if self.change_with_media(|project, media| drop.apply(project, media, &rows)) {
                self.take_project_edit();
                self.sync_gains();
            }
        }
        if let Some((i, hidden)) = hide {
            self.change_project(|pr| pr.set_hidden(i, hidden));
            ctx.request_repaint();
        }
        if let Some((from, to)) = video_move {
            self.change_project(|pr| {
                if rows.len() > 1 {
                    pr.sound_order = rows;
                }

                pr.move_track(from, to)
            });
            ctx.request_repaint();
        }
        if let Some(change) = fade_change
            && self.change_project(|pr| change.apply(pr))
        {
            self.sound_reset = change.reset;
            self.take_project_edit();
            self.sync_gains();
        }
        if let Some((name, act)) = row_act {
            self.row_action(name, act);
        }
        match grouping {
            Some(Some(name)) => {
                let k = self.info().and_then(|info| self.edit.lanes.iter().position(|l| l.name(&info.tracks) == name));
                if let Some(k) = k {
                    self.toggle_lane(k);
                }
            }
            Some(None) => self.toggle_group(),
            None => {}
        }
        if let Some((key, k, at, near_cut)) = piece_act {
            self.piece_action(key, k, at, near_cut);
        }
        if let Some((key, m)) = unmark {
            if self.project.as_ref().is_some_and(|s| s.current == key) {
                self.change(|e| {
                    let before = e.markers.len();
                    e.markers.retain(|&x| x != m);
                    e.markers.len() != before
                });
            } else {
                self.change_project(|pr| {
                    let Some(c) = pr.find(key).and_then(|id| pr.clip_mut(id)) else { return false };
                    let before = c.edit.markers.len();
                    c.edit.markers.retain(|&x| x != m);
                    c.edit.markers.len() != before
                });
            }
        }
        if let Some((key, target, at)) = drop_at {
            let moved = self.change_project(|pr| {
                let Some(id) = pr.find(key) else { return false };
                match target {
                    Target::Track(track) => {
                        let Some(at) = place(pr, id, track, at, &edges, within) else { return false };
                        pr.move_clip(id, track, at).is_some()
                    }
                    Target::New { top } => {
                        let at = snap_start(pr, id, at, &edges, within);

                        // the only clip of the end track dropped past it, where it was: no step
                        pr.move_to_new_track(id, at, top).is_some()
                    }
                }
            });
            if !moved && matches!(target, Target::Track(_)) {
                self.toast(Note::Info("it'd cover another clip on that track: overlap only its end to crossfade".into()));
            }
        }
        if let Some((ed, to)) = trim_to {
            let trimmed = self.change_project(|pr| {
                pr.find(ed.key).is_some_and(|id| if ed.stretch { pr.stretch_clip(id, ed.start, to, min_len) } else { pr.trim_clip(id, ed.start, to, min_len) })
            });
            if trimmed && self.project.as_ref().is_some_and(|s| s.current == ed.key) {
                self.take_project_edit();
            }
        }
        if let Some(key) = remove {
            self.remove_clip(&ctx, key);
        }
        if let Some(t) = scrub_to {
            let origin = ctx.input(|i| i.pointer.press_origin()).or(pointer);
            let inspect_trim = !self.multi() || clips.iter().any(|(id, clip)| {
                clip.key == current && origin.is_some_and(|pt| row(id.track).contains(pt))
            });

            self.scrub_project(&ctx, t, inspect_trim);
        } else if let Some((key, at)) = pick {
            self.pause();
            self.switch_to(&ctx, key, at, false);
            // a sound piece picked: its track out of the group in that clip, so S cuts it
            if let Some((track, at)) = pick_sound {
                self.apart.insert(track);
                self.select_timeline(Some(super::Selected::Audio { source: track, at }));
            }
        }
        let open = clips.iter().find(|(_, c)| c.key == current).map(|(_, c)| (x_of(c.at), x_of(c.end())));
        let sound_head = (sound_head.height() >= 14.0).then_some(sound_head);
        let under = Under { rect, area, adds, start, span, playhead: x, clicks: overlay_at.0, keys: overlay_at.1, sound_head, handles, open };
        self.strip_overlays(ui, look, &under);
        if self.play == Play::Paused && self.engine.is_none() && ctx.input(|i| i.pointer.primary_clicked()) && glint_ui::widgets::motion()
            && let Some(t) = self.project_time()
            && t != now_t
            && let Some(state) = &mut self.project
        {
            state.playhead.glide(now, t, true, ease);
            state.head_playing = false;
            ctx.request_repaint();
        }
        self.strip_buttons(ui, look, &under);
        if moving_sound {
            let edge = if new_ghost.is_some() { p.acc } else { p.line3 };
            lanes.rect_filled(new_sound, 4, p.surf);
            lanes.extend(Shape::dashed_line(&super::start::outline(new_sound.shrink(0.5), 4.0), Stroke::new(1.2, edge), 7.0, 5.0));
            lanes.text(new_sound.left_center() + vec2(15.0, 0.0), Align2::LEFT_CENTER, "new sound track", sans(12.0), p.t1);
            if let Some(ghost) = new_ghost {
                lanes.rect_stroke(ghost, 4, Stroke::new(1.5, p.acc), StrokeKind::Inside);
            }
        }
        if let Some((id, key, lane, stretch, volume)) = line_reset {
            self.reset_volume_line(&ctx, id, Some(key), lane, stretch, volume);
        }

        self.drag_sound_line(&ctx, look);
    }

    /// The clicks and keys rows: each clip's where it plays, the editor's clip's to pick, move and
    /// delete as on its own timeline; another clip's opens it. The header shows or hides them in
    /// every clip; right-click it for their style.
    fn strip_overlays(&mut self, ui: &mut Ui, look: &Look, under: &Under) {
        let p = look.p;
        let Some(state) = &self.project else { return };
        let current = state.current;
        let settled = state.shown.is_none();
        let clips: Vec<(Clip, i64, f64)> = state
            .shown
            .as_ref()
            .unwrap_or(&state.project)
            .clips()
            .map(|(_, c)| {
                let info = &state.sources[c.source].info;
                let edit = if settled && c.key == current { self.edit.clone() } else { c.edit.clone() };
                (Clip { edit, ..c.clone() }, info.duration, info.fps)
            })
            .collect();
        let ctx = ui.ctx().clone();
        let pressed_at = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.press_origin()).flatten());
        let on_rows = |at: egui::Pos2| [under.clicks, under.keys].into_iter().flatten().any(|r| r.contains(at));
        if pressed_at.is_some_and(|at| under.rect.contains(at) && !on_rows(at)) {
            self.click_focus = false;
            self.click_sel.clear();
            self.key_focus = false;
            self.key_sel.clear();
        }
        let painter = ui.painter().with_clip_rect(under.rect.expand(2.0));
        let lanes = painter.with_clip_rect(Rect::from_min_max(pos2(under.area.left(), under.rect.top()), under.rect.max).expand(1.0));
        let (snapping, shift) = ctx.input(|i| (!i.modifiers.ctrl, i.modifiers.shift));
        let mut open: Option<(u32, i64)> = None;
        let mut handles = under.handles.clone();
        for (kind, row) in [(Overlay::Clicks, under.clicks), (Overlay::Keys, under.keys)] {
            let Some(row) = row.filter(|r| r.height() >= 12.0) else { continue };
            let lists = clips.iter().filter_map(|(c, ..)| match kind {
                Overlay::Clicks => c.edit.clicks.as_ref().map(|l| (l.list.len(), l.shown)),
                Overlay::Keys => c.edit.keys.as_ref().map(|l| (l.list.len(), l.shown)),
            });
            let (total, shown) = lists.fold((0, false), |(n, any), (len, on)| (n + len, any || on));
            let (what, label) = match kind {
                Overlay::Clicks => ("clicks", super::clicklane::count(total)),
                Overlay::Keys => ("keys", super::keylane::count(total)),
            };
            lanes.rect_filled(row, CornerRadius::same(4), p.field);

            for (clip, source_dur, fps) in &clips {
                let has = match kind {
                    Overlay::Clicks => clip.edit.clicks.is_some(),
                    Overlay::Keys => clip.edit.keys.is_some(),
                };
                let view = super::timeline::View { start: under.start, span: under.span };
                let (left, right) = (view.x(clip.at, under.area.left(), under.area.width()), view.x(clip.end(), under.area.left(), under.area.width()));
                let block = Rect::from_x_y_ranges(left..=right.max(left + 4.0), row.y_range()).intersect(under.area.expand2(vec2(0.0, f32::INFINITY)));
                if !has || block.width() <= 0.0 {
                    continue;
                }
                let axis = Axis {
                    left: under.area.left(),
                    width: under.area.width(),
                    clock: Clock::Project { clip, start: under.start, span: under.span },
                    source_dur: *source_dur,
                    fps: *fps,
                    snapping,
                };
                let live = clip.key == current;
                let lane = if live {
                    match kind {
                        Overlay::Clicks => self.clicks_input(ui, look, block, &axis, true),
                        Overlay::Keys => self.keys_input(ui, look, block, &axis, true),
                    }
                } else {
                    let resp = ui.interact(block, Id::unique(("clip-strip-overlay-block", what, clip.key)), Sense::click_and_drag());
                    let resp = if shift { resp.on_hover_cursor(CursorIcon::Grab) } else { resp };
                    let resp = resp.on_hover_text(format!("click to edit its {what} · shift-drag to move"));
                    if resp.clicked() {
                        let t = resp.interact_pointer_pos().map_or(clip.edit.range.start, |at| axis.t(at.x));
                        open = Some((clip.key, t));
                    }
                    let press = resp.drag_started().then(|| ctx.input(|i| i.pointer.press_origin())).flatten();
                    if let (Some(o), Some(state)) = (press, &mut self.project) {
                        if shift {
                            let at = under.start + (((o.x - under.area.left()) / under.area.width()) as f64 * under.span as f64) as i64;
                            state.drag = Some(Dragging { key: clip.key, grab: at - clip.at, moved: false, along: true });
                        } else {
                            state.scrubbing = true;
                        }
                    }
                    let id = Id::unique(("clip-strip-overlay-fade", what, clip.key));
                    Some(super::clicklane::Lane { rect: block, chip: None, marks: Vec::new(), id })
                };
                let Some(lane) = lane else { continue };
                match kind {
                    Overlay::Clicks => {
                        let list = if live { self.edit.clicks.clone() } else { clip.edit.clicks.clone() };
                        if let Some(list) = &list {
                            self.clicks_paint(ui, look, list, &lane, &axis, &lanes);
                        }
                    }
                    Overlay::Keys => {
                        let list = if live { self.edit.keys.clone() } else { clip.edit.keys.clone() };
                        if let Some(list) = &list {
                            self.keys_paint(ui, look, list, &lane, &axis, &lanes);
                        }
                    }
                }
                if live {
                    handles.push(block);
                } else {
                    lanes.rect_stroke(block, CornerRadius::same(4), Stroke::new(1.0, p.line2), StrokeKind::Inside);
                }
            }
            if (under.area.left() - 1.0..=under.area.right() + 1.0).contains(&under.playhead) {
                lanes.vline(under.playhead, row.y_range(), Stroke::new(2.0, p.t1));
            }

            let fade = if shown { 1.0 } else { 0.6 };
            let g = painter.layout_no_wrap(label, medium(12.0), p.t1.gamma_multiply(fade));
            let extra = if shown { 0.0 } else { painter.layout_no_wrap(super::clicklane::HIDDEN.into(), sans(12.0), p.t3).size().x + 6.0 };
            let h = (row.height() - 4.0).min(20.0);
            let chip = Rect::from_min_size(pos2(under.area.left() + 8.0, row.center().y - h / 2.0), vec2(h + 4.0 + g.size().x + extra + 8.0, h));
            let toggle = ui
                .interact(chip, Id::unique(("clip-strip-overlay", what)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(format!("{} · right-click for style", super::clicklane::shown_tip(what, shown)));
            toggle.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, shown, format!("show {what}")));
            egui::Popup::context_menu(&toggle)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_width(216.0);
                    match kind {
                        Overlay::Clicks => self.clicks_style(ui, look),
                        Overlay::Keys => self.keys_style(ui, look),
                    }
                });
            let clip = painter.with_clip_rect(row.intersect(painter.clip_rect()));
            clip.rect_filled(chip, 5, p.ctl.gamma_multiply(0.9));
            let hv = anim(ui, toggle.id.with("hov"), toggle.hovered(), 0.12);
            let icon = Rect::from_min_size(chip.min, vec2(h, h));
            clip.rect_filled(icon, 5, p.line2.gamma_multiply(hv));
            let c = icon.center();
            let ink = p.t1.gamma_multiply(fade);
            match kind {
                Overlay::Clicks => {
                    clip.circle_stroke(c, 5.0, Stroke::new(1.5, ink));
                    if shown {
                        clip.circle_filled(c, 2.0, ink);
                    }
                }
                Overlay::Keys => {
                    clip.rect_stroke(Rect::from_center_size(c, vec2(11.0, 11.0)), 2, Stroke::new(1.5, ink), StrokeKind::Inside);
                    if shown {
                        clip.rect_filled(Rect::from_center_size(c, vec2(3.0, 3.0)), 1, ink);
                    }
                }
            }
            if !shown {
                clip.line_segment([c + vec2(-6.0, 6.0), c + vec2(6.0, -6.0)], Stroke::new(1.5, ink));
            }
            let at = pos2(icon.right() + 4.0, chip.center().y - g.size().y / 2.0);
            let w = g.size().x;
            clip.galley(at, g, p.t1);
            if !shown {
                clip.text(pos2(at.x + w + 6.0, chip.center().y), Align2::LEFT_CENTER, super::clicklane::HIDDEN, sans(12.0), p.t3);
            }
            if toggle.clicked() {
                self.show_overlay(kind, !shown);
            }
        }
        self.strip_handles(ui, look, under, &handles);
        if let Some((key, at)) = open {
            self.pause();
            self.switch_to(&ctx, key, Some(at), false);
        }
    }

    /// The open clip's red trim handles on every row it has, over everything else: drag one to
    /// trim, shift-drag to change its speed.
    fn strip_handles(&mut self, ui: &mut Ui, look: &Look, under: &Under, rows: &[Rect]) {
        let (Some((left, right)), Some(state)) = (under.open, &mut self.project) else { return };
        if right - left < EDGE_PX * 3.0 {
            return;
        }
        let p = look.p;
        let painter = ui.painter().with_clip_rect(under.area.expand2(vec2(HANDLE_W, 0.0)).union(under.rect));
        let shift = ui.input(|i| i.modifiers.shift);
        let mut sorted = rows.to_vec();
        sorted.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let mut bands: Vec<Rect> = Vec::new();
        for r in sorted {
            match bands.last_mut() {
                Some(band) if r.top() - band.bottom() <= GAP + 1.0 => *band = band.union(r),
                _ => bands.push(r),
            }
        }
        for (k, x) in [left, right].into_iter().enumerate() {
            if x < under.area.left() - 1.0 || x > under.area.right() + 1.0 {
                continue;
            }
            let start = k == 0;
            let mut lit = state.edging.is_some_and(|e| e.key == state.current && e.start == start);
            for (i, band) in bands.iter().enumerate() {
                let grip = ui
                    .interact(Rect::from_center_size(pos2(x, band.center().y), vec2(HANDLE_HIT, band.height() + 4.0)), Id::unique(("clip-strip-handle", k, i)), Sense::drag())
                    .on_hover_cursor(CursorIcon::ResizeHorizontal)
                    .on_hover_text("drag to trim · shift-drag to change its speed");
                lit |= grip.hovered() || grip.dragged();
                if grip.drag_started() {
                    state.edging = Some(Edging { key: state.current, start, stretch: shift });
                }
            }
            let h = ease(anim(ui, Id::unique(("clip-strip-handle-hov", k)), lit, 0.2));
            for band in &bands {
                let bar = Rect::from_center_size(pos2(x, band.center().y), vec2(HANDLE_W + 2.0 * h, band.height()));
                painter.rect_filled(bar.expand(2.0 + 2.0 * h), 3.0 + 2.0 * h, p.acc.gamma_multiply(0.15 + 0.07 * h));
                painter.rect_filled(bar, 3, mix(p.acc, p.acch, h));
            }
        }
    }

    /// The buttons under the tracks (a silent track in every clip, another video, and back to
    /// the clips filling the view), and "mute all" over the sound rows.
    fn strip_buttons(&mut self, ui: &mut Ui, look: &Look, under: &Under) {
        let row = under.adds;
        let mut x = row.left();
        let buttons = [
            (ADD_EMPTY, "a silent track in every clip, for editors and sites that expect a set number of tracks"),
            (ADD_VIDEO, "another video on a track of its own · or drop one onto the timeline"),
            (ADD_SOUND, "add an mp3 or wav at the playhead · or drop one here"),
        ];
        for (i, (text, tip)) in buttons.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, row.center().y - 11.0), vec2(pill_width(ui, text), 22.0));
            if pill(ui, look, r, Id::unique(("clip-strip-add", i)), text, tip).clicked() {
                match text {
                    ADD_EMPTY => self.add_empty_track(),
                    ADD_VIDEO => self.browse_add(),
                    _ => self.browse_sound(),
                }
            }
            x = r.right() + 8.0;
        }
        let w = pill_width(ui, FIT);
        let r = Rect::from_min_size(pos2(row.right() - w, row.center().y - 11.0), vec2(w, 22.0));
        if pill(ui, look, r, Id::unique("clip-strip-fit"), FIT, "the clips fill the timeline again").clicked()
            && let Some(state) = &mut self.project
        {
            state.view = None;
        }

        let Some(head) = under.sound_head else { return };
        let all_muted = self.project.as_ref().is_some_and(|s| {
            s.project.all_clips().all(|c| {
                let edit = if c.key == s.current { &self.edit } else { &c.edit };
                edit.lanes.iter().all(|l| l.muted)
            })
        });
        let text = if all_muted { "unmute all" } else { "mute all" };
        let w = pill_width(ui, text);
        let r = Rect::from_min_size(pos2(head.right() - w, head.center().y - 10.0), vec2(w, 20.0));
        if pill(ui, look, r, Id::unique("clip-strip-mute-all"), text, "").clicked() {
            self.mute_all(!all_muted);
        }
    }

    /// Every sound track of every clip muted, or none: one undo step.
    fn mute_all(&mut self, muted: bool) {
        self.change_project(|pr| {
            let mut changed = false;
            for c in pr.all_clips_mut() {
                for k in 0..c.edit.lanes.len() {
                    changed |= c.edit.set_muted(k, muted);
                }
            }

            changed
        });
        self.take_project_edit();
        self.sync_gains();
    }

    pub(super) fn reset_volume_line(
        &mut self,
        ctx: &egui::Context,
        id: Id,
        key: Option<u32>,
        lane: usize,
        range: math::Range,
        volume: u16,
    ) {
        let reset = |edit: &mut Edit| {
            edit.set_range_mix(lane, range, glint_core::clip::edit::FULL_VOLUME, false)
        };

        let changed = if let Some(key) = key
            && self.project.as_ref().is_none_or(|state| state.current != key)
        {
            self.change_project(|project| {
                project
                    .all_clips_mut()
                    .find(|clip| clip.key == key)
                    .is_some_and(|clip| reset(&mut clip.edit))
            })
        } else {
            let changed = self.change(reset);
            if changed {
                self.sync_gains();
            }

            changed
        };

        if changed {
            self.sound_reset = super::sound_reset::SoundReset::line(ctx, id, key, lane, range, volume);
        }
    }

    /// Moves a volume line held on a sound row with the pointer, live, and makes the drag one undo
    /// step on release: the editor's own for the clip in it, the project's for any other.
    fn drag_sound_line(&mut self, ctx: &egui::Context, look: &Look) {
        let Some(hold) = self.project.as_ref().and_then(|s| s.line.clone()) else { return };
        let Some(state) = &mut self.project else { return };
        let current = state.current == hold.key;
        let (down, pointer) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
        if !down {
            state.line = None;
            if current {
                self.undo.record(hold.before, &self.edit);
            } else if state.project.all_clips().any(|c| c.key == hold.key && c.edit != hold.before) {
                let mut before = state.project.clone();
                if let Some(c) = before.all_clips_mut().find(|c| c.key == hold.key) {
                    c.edit = hold.before;
                }
                state.undo.record(before, &state.project);
                state.done.push(Tag::Project);
                state.undone.clear();
            }
            return;
        }
        let Some(at) = pointer else { return };
        let volume = volume_at(hold.row, at.y);
        if current {
            if self.edit.set_range_mix(hold.lane, hold.range, volume, false) {
                self.sync_gains();
            }
        } else if let Some(c) = state.project.all_clips_mut().find(|c| c.key == hold.key) {
            c.edit.set_range_mix(hold.lane, hold.range, volume, false);
        }
        ctx.set_cursor_icon(CursorIcon::ResizeVertical);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("clip-sound-line-readout")));
        let g = painter.layout_no_wrap(format!("{volume}%"), sans(11.0), look.p.t1);
        let r = Rect::from_min_size(at + vec2(12.0, -g.size().y - 8.0), g.size() + vec2(10.0, 4.0));
        painter.rect_filled(r, 4, look.p.ctl);
        painter.galley(r.min + vec2(5.0, 2.0), g, look.p.t1);
        ctx.request_repaint();
    }
}

impl ProjectState {
    /// Starts reading each source's sound for its waveforms, once, in the background (not the
    /// editor's file while the editor reads it), and takes in what's arrived.
    fn poll_waves(&mut self, ctx: &egui::Context, editor: Option<usize>) {
        let n = self.sources.len();
        self.waves.resize_with(n, || None);
        self.asked.resize(n, false);
        self.peaks.resize_with(n, Vec::new);
        for (i, m) in self.sources.iter().enumerate() {
            if !self.asked[i] && editor != Some(i) {
                self.asked[i] = true;
                if !m.info.tracks.is_empty() && m.path.exists() {
                    let streams = m.info.tracks.iter().map(|t| t.stream).collect();
                    self.peaks[i] = vec![Vec::new(); m.info.tracks.len()];
                    self.waves[i] = Some(Waves::start(m.path.clone(), streams, m.info.duration, ctx.clone()));
                }
            }
            if let Some(w) = &self.waves[i] {
                w.poll(&mut self.peaks[i]);
            }
        }
    }
}

/// The sound rows of clips with these edits of files with these tracks: each sound track's name
/// once, in the order the clips first have it, as the save mixes them by name. Muted tracks too;
/// empty ones have no sound.
#[derive(Clone, Copy, Default)]
struct Overlays {
    clicks: bool,
    keys: bool,
}

impl Overlays {
    fn count(self) -> usize {
        usize::from(self.clicks) + usize::from(self.keys)
    }
}

#[derive(Clone, Copy)]
enum Overlay {
    Clicks,
    Keys,
}

/// An edit, the time in its source, its video's size, and where it sits on the project's canvas.
type OverlaySource<'a> = (&'a Edit, i64, (u32, u32), Option<compose::Place>);

/// Where the strip put what's drawn under its video tracks.
struct Under {
    rect: Rect,
    area: Rect,
    adds: Rect,
    start: i64,
    span: i64,
    playhead: f32,
    clicks: Option<Rect>,
    keys: Option<Rect>,
    /// The line over the sound rows, when there are any.
    sound_head: Option<Rect>,
    /// The rows the open clip has a block on, and where its edges are.
    handles: Vec<Rect>,
    open: Option<(f32, f32)>,
}

/// What a sound row's header asks of that track in every clip.
#[derive(Clone, PartialEq, Debug)]
enum RowAct {
    Mute(bool),
    /// While its volume pill is dragged: no undo step yet.
    Volume(u16),
    VolumeDone,
    ResetVolume,
    Rename(String),
    /// Next to the row of this name: above it when it's above, below when below.
    Move(String),
    Delete,
    DeleteEmpty,
    Remember,
    AddEmpty,
}

#[derive(Clone, Copy, PartialEq)]
enum RowItem {
    Rename,
    Up,
    Down,
    Remember,
    Group,
    GroupAll,
    Delete,
}

fn row_drop(
    response: &egui::Response,
    from: usize,
    count: usize,
    row: impl Fn(usize) -> Rect,
    painter: &egui::Painter,
    accent: Color32,
) -> Option<usize> {
    let primary = egui::PointerButton::Primary;
    let released = response.drag_stopped_by(primary);
    if count < 2 || !(released || response.dragged_by(primary)) {
        return None;
    }

    let at = response.ctx.input(|i| i.pointer.interact_pos())?;
    if !released {
        response.ctx.set_cursor_icon(CursorIcon::Grabbing);
        painter.rect_stroke(row(from), 4, Stroke::new(1.5, accent), StrokeKind::Inside);
    }

    let to = (0..count).find(|&i| row(i).expand2(vec2(0.0, GAP / 2.0)).contains(at))?;
    if to == from {
        return None;
    }

    if released {
        return Some(to);
    }

    let target = row(to);
    let y = if to < from { target.top() - GAP / 2.0 } else { target.bottom() + GAP / 2.0 };
    painter.hline(target.x_range(), y, Stroke::new(2.0, accent));
    painter.circle_filled(pos2(target.left(), y), 3.0, accent);

    None
}

/// How wide a button saying `text` is.
fn pill_width(ui: &Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), sans(12.0), Color32::WHITE).size().x + 20.0
}

/// A rounded button in `rect`, as the editor's other buttons look: lit while pointed at, darker
/// while held.
fn pill(ui: &Ui, look: &Look, rect: Rect, id: Id, text: &str, tip: &str) -> egui::Response {
    let p = look.p;
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    let h = ease(anim(ui, id.with("hov"), resp.hovered(), 0.12));
    let d = anim(ui, id.with("prs"), resp.is_pointer_button_down_on(), 0.08);
    let fill = mix(mix(p.ctl, p.ctlh, h), p.ctlp, d);
    let round = CornerRadius::same((rect.height() / 2.0) as u8);
    ui.painter().rect(rect, round, fill, Stroke::new(1.0, mix(p.line, p.line2, h)), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, sans(12.0), mix(p.t2, p.t1, h));

    resp
}

/// Calls `f` with every clip's edit and the index of each of its sound lanes named `name`, last
/// first (so a lane can be deleted); whether any call changed something.
fn each_named(project: &mut Project, tracks: &[Vec<Track>], name: &str, mut f: impl FnMut(&mut Edit, usize, &[Track]) -> bool) -> bool {
    let mut changed = false;
    for c in project.all_clips_mut() {
        let tr = tracks.get(c.source).map_or(&[][..], |t| t.as_slice());
        for k in (0..c.edit.lanes.len()).rev() {
            if c.edit.lanes[k].name(tr) == name {
                changed |= f(&mut c.edit, k, tr);
            }
        }
    }
    project.sounds.retain(|c| !c.edit.lanes.is_empty());

    changed
}

/// A project of one video, `edit` on it, as the editor opens one.
fn new_state(edit: Edit, first: Media) -> Box<ProjectState> {
    project_state(Project::single(edit), vec![first], 1)
}

fn project_state(project: Project, sources: Vec<Media>, current: u32) -> Box<ProjectState> {
    Box::new(ProjectState {
        project,
        document: None,
        sources,
        current,
        project_pos: None,
        undo: Undo::default(),
        histories: HashMap::new(),
        done: Vec::new(),
        undone: Vec::new(),
        depth: (0, 0),
        drag: None,
        sound_drag: None,
        sound_selection: None,
        edging: None,
        was_running: false,
        view: None,
        focus: false,
        scrolling: None,
        scrubbing: false,
        playhead: Glide::new(0),
        marker_motion: MarkerMotion::default(),
        head_playing: false,
        play_pan: None,
        drawn: None,
        easing: None,
        shown: None,
        share: None,
        stills: Vec::new(),
        waves: Vec::new(),
        asked: Vec::new(),
        peaks: Vec::new(),
        line: None,
        row_menu: None,
        renaming_row: None,
        row_drag: None,
        row_wheel: None,
        discard_wheel_tail: false,
    })
}

fn free_sound_name(base: &str, rows: &[String]) -> String {
    let mut name = base.to_string();
    for suffix in 2.. {
        if !rows.contains(&name) {
            break;
        }
        name = format!("{base} {suffix}");
    }

    name
}

fn set_sound_order<'a>(
    project: &mut Project,
    tracks: impl Fn(usize) -> &'a [Track],
    rows: Vec<String>,
) {
    for clip in project.tracks.iter_mut().flat_map(|track| &mut track.clips) {
        let tracks = tracks(clip.source);
        clip.edit.lanes.sort_by_key(|lane| {
            let name = lane.name(tracks);
            rows.iter().position(|row| row == name).unwrap_or(usize::MAX)
        });
    }
    project.sound_order = rows;
}

fn sound_rows<'a>(clips: impl IntoIterator<Item = (&'a Edit, &'a [Track])>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (edit, tracks) in clips {
        // a recorded track, or an empty one (a silent track the save keeps)
        for lane in edit.lanes.iter().filter(|l| l.source.is_none_or(|k| k < tracks.len())) {
            let name = lane.name(tracks);
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    }
    names
}

/// Where each kept piece of `clip` plays on the project's clock, with the piece.
fn played(clip: &Clip) -> Vec<(math::Range, TimedRange)> {
    let mut at = clip.at;
    clip.edit
        .timed()
        .into_iter()
        .map(|piece| {
            let span = math::Range { start: at, end: at + piece.len() };
            at = span.end;
            (span, piece)
        })
        .collect()
}

/// What clip `key` has trimmed off before its first kept piece and after its last, where it would
/// play at those pieces' speeds: the stretch of the project's clock it's shown on (kept off the
/// clips beside it and the project's start), the stretch it would play over, and the piece.
fn ghosts(project: &Project, key: u32, sources: &[Media]) -> Vec<(math::Range, math::Range, TimedRange)> {
    let Some(id) = project.find(key) else { return Vec::new() };
    let Some(c) = project.clip(id) else { return Vec::new() };
    let Some(source_dur) = sources.get(c.source).map(|m| m.info.duration) else { return Vec::new() };
    let timed = c.edit.timed();
    let (Some(first), Some(last)) = (timed.first(), timed.last()) else { return Vec::new() };
    let (before, after) = project.room(id);
    let head = TimedRange { range: math::Range { start: 0, end: first.range.start }, speed: first.speed };
    let tail = TimedRange { range: math::Range { start: last.range.end, end: source_dur }, speed: last.speed };
    let spans = [
        (math::Range { start: c.at - head.len(), end: c.at }, head),
        (math::Range { start: c.end(), end: c.end() + tail.len() }, tail),
    ];

    spans
        .into_iter()
        .filter(|(_, piece)| piece.range.start < piece.range.end)
        .map(|(span, piece)| (math::Range { start: span.start.max(before).max(0), end: span.end.min(after.unwrap_or(i64::MAX)) }, span, piece))
        .filter(|(shown, ..)| shown.start < shown.end)
        .collect()
}

/// The source time a piece playing over `span` plays at project time `t`, held inside the piece.
fn source_in(span: math::Range, piece: TimedRange, t: i64) -> i64 {
    let t = t.clamp(span.start, span.end);
    (piece.range.start + piece.speed.source_delta(t - span.start)).clamp(piece.range.start, piece.range.end)
}

/// The project time source time `s` of a piece playing over `span` plays at, held inside it.
fn project_in(span: math::Range, piece: TimedRange, s: i64) -> i64 {
    let s = s.clamp(piece.range.start, piece.range.end);
    (span.start + piece.speed.output_delta(s - piece.range.start)).min(span.end)
}

/// A sound lane's stretches of volume line on the source's clock, as the editor drags them:
/// between its cuts and the edges of its volume changes.
fn stretches(lane: &glint_core::clip::edit::Lane, duration: i64) -> Vec<math::Range> {
    let mut edges: Vec<i64> = vec![0, duration];
    edges.extend(lane.cuts.iter().copied());
    edges.extend(lane.gains.iter().flat_map(|g| [g.range.start, g.range.end]));
    edges.retain(|e| (0..=duration).contains(e));
    edges.sort_unstable();
    edges.dedup();
    edges.windows(2).map(|w| math::Range { start: w[0], end: w[1] }).collect()
}

/// A crossfade between `left` and `right` on track `row`: the outgoing clip's line falling across
/// it, the incoming one's rising.
/// A crossfade over `left..right` of a track's `row`, as an editor draws one: the overlap shaded,
/// the outgoing clip's level falling and the incoming one's rising along the equal-power curves
/// the sound follows, crossing in the middle.
fn fade_curves(painter: &egui::Painter, row: Rect, left: f32, right: f32, color: egui::Color32, shade: bool) {
    if right - left < 2.0 {
        return;
    }
    if shade {
        shade_fade(painter, row, left, right);
    }
    fade_curve(painter, row, left, right, color.gamma_multiply(0.6), false);
    fade_curve(painter, row, left, right, color, true);
}

fn shade_fade(painter: &egui::Painter, row: Rect, left: f32, right: f32) {
    let r = Rect::from_x_y_ranges(left..=right, row.y_range());
    painter.rect_filled(r, CornerRadius::ZERO, egui::Color32::from_black_alpha(90));
}

fn fade_curve(painter: &egui::Painter, row: Rect, left: f32, right: f32, color: Color32, rising: bool) {
    let (top, bottom) = (row.top() + 3.0, row.bottom() - 3.0);
    let n = ((right - left) / 3.0).clamp(8.0, 48.0) as usize;
    let line = (0..=n)
        .map(|i| {
            let k = i as f32 / n as f32;
            let level = crossfade_gain(if rising { k } else { 1.0 - k });

            pos2(left + (right - left) * k, bottom - (bottom - top) * level)
        })
        .collect();
    painter.add(egui::Shape::line(line, Stroke::new(1.5, color)));
}

/// The one speed every kept piece of `c` plays at; none when they differ.
fn clip_speed(c: &Clip) -> Option<glint_core::clip::edit::Speed> {
    let mut speeds = c.edit.timed().into_iter().map(|p| p.speed);
    let first = speeds.next()?;
    speeds.all(|s| s == first).then_some(first)
}

/// `at` moved so the clip's start or end (`len` after it) meets the nearest of `edges` within
/// `within`; none when neither is near one.
fn snapped(at: i64, len: i64, edges: &[i64], within: i64) -> Option<i64> {
    let near = |t: i64| edges.iter().copied().filter(|&e| (e - t).abs() <= within).min_by_key(|&e| (e - t).abs());
    let by_start = near(at).map(|e| (e, (e - at).abs()));
    let by_end = near(at + len).map(|e| (e - len, (e - at - len).abs()));
    [by_start, by_end].into_iter().flatten().min_by_key(|&(_, d)| d).map(|(t, _)| t)
}

/// Where clip `id` lands on `track` near `at`: snapped to other clips' edges within a few pixels
/// (not with ctrl held), then moved off any clip it would cover; none when nothing near fits.
fn place(project: &Project, id: ClipId, track: usize, at: i64, edges: &[i64], within: i64) -> Option<i64> {
    let len = project.clip(id)?.len();
    let at = snap_start(project, id, at, edges, within);

    project.nearest_fit(id, track, at, len.max(within * 4))
}

/// Where clip `id` starts dropped at `at`: snapped to other clips' edges within a few pixels
/// (not with ctrl held), never before 0.
fn snap_start(project: &Project, id: ClipId, at: i64, edges: &[i64], within: i64) -> i64 {
    let at = at.max(0);
    let Some(len) = project.clip(id).map(Clip::len) else { return at };

    snapped(at, len, edges, within).unwrap_or(at).max(0)
}

#[cfg(test)]
mod tests {
    use super::{played, project_in, snapped, sound_rows, source_in, stretches};
    use glint_core::clip::edit::{Edit, GainRange, Speed};
    use glint_core::clip::info::Track;
    use glint_core::clip::math::{Range, SECOND as S};
    use glint_core::clip::project::Clip;

    fn tracks(names: &[&str]) -> Vec<Track> {
        names.iter().enumerate().map(|(k, n)| Track { stream: k as u32 + 1, name: (*n).into() }).collect()
    }

    #[test]
    fn sound_rows_go_by_name_once_each_in_the_order_clips_have_them() {
        let a = tracks(&["desktop", "discord", "mic"]);
        let b = tracks(&["desktop", "mic"]);
        let (mut ea, eb) = (Edit::new(10 * S, 3), Edit::new(10 * S, 2));
        ea.lanes[1].muted = true;
        assert_eq!(sound_rows([(&ea, a.as_slice()), (&eb, b.as_slice())]), ["desktop", "discord", "mic"], "muted still shows");
        // a renamed lane goes by its new name, as the save mixes it
        let mut renamed = eb.clone();
        renamed.lanes[1].name = Some("voice".into());
        assert_eq!(sound_rows([(&eb, b.as_slice()), (&renamed, b.as_slice())]), ["desktop", "mic", "voice"]);
    }

    #[test]
    fn a_clips_pieces_map_between_the_project_and_the_source() {
        // 0..10 s kept, 2..4 s removed, 6..10 s at double speed, starting 5 s into the project
        let mut e = Edit::new(10 * S, 1);
        e.segments = vec![
            glint_core::clip::edit::Segment { start: 0, end: 2 * S, removed: false, speed: Speed::NORMAL },
            glint_core::clip::edit::Segment { start: 2 * S, end: 4 * S, removed: true, speed: Speed::NORMAL },
            glint_core::clip::edit::Segment { start: 4 * S, end: 6 * S, removed: false, speed: Speed::NORMAL },
            glint_core::clip::edit::Segment { start: 6 * S, end: 10 * S, removed: false, speed: Speed::from_milli(2000) },
        ];
        let clip = Clip::new(0, 5 * S, e);
        let spans = played(&clip);
        let starts: Vec<(i64, i64)> = spans.iter().map(|(span, p)| (span.start, p.range.start)).collect();
        assert_eq!(spans.last().unwrap().0.end, clip.end(), "the pieces fill the clip");
        assert_eq!(starts.first(), Some(&(5 * S, 0)));
        for &(span, piece) in &spans {
            for t in [span.start, (span.start + span.end) / 2] {
                assert_eq!(Some(source_in(span, piece, t)), clip.source_at(t), "at {t}");
                assert_eq!(project_in(span, piece, source_in(span, piece, t)), t);
            }
        }
        // the doubled piece: 4 s of source over 2 s of the project
        let (span, piece) = *spans.last().unwrap();
        assert_eq!((span.len(), piece.range), (2 * S, Range { start: 6 * S, end: 10 * S }));
        assert_eq!(source_in(span, piece, span.end + S), 10 * S, "held inside the piece");
    }

    #[test]
    fn a_lanes_line_stretches_run_between_cuts_and_volume_changes() {
        let mut e = Edit::new(10 * S, 1);
        e.lanes[0].cuts = vec![3 * S].into();
        e.lanes[0].gains = vec![GainRange { range: Range { start: 5 * S, end: 7 * S }, volume: 50, muted: false }].into();
        let edges: Vec<(i64, i64)> = stretches(&e.lanes[0], 10 * S).iter().map(|r| (r.start / S, r.end / S)).collect();
        assert_eq!(edges, [(0, 3), (3, 5), (5, 7), (7, 10)]);
        assert_eq!(stretches(&Edit::new(10 * S, 1).lanes[0], 10 * S), [Range { start: 0, end: 10 * S }]);
    }

    #[test]
    fn either_edge_snaps_whichever_is_closer() {
        let edges = [0, 100, 250];
        assert_eq!(snapped(105, 50, &edges, 10), Some(100), "the start meets an end");
        assert_eq!(snapped(196, 50, &edges, 10), Some(200), "the end meets a start");
        assert_eq!(snapped(103, 150, &edges, 10), Some(100), "both near: the closer wins");
        assert_eq!(snapped(160, 30, &edges, 10), None);
    }
}
