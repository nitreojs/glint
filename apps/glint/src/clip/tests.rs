use eframe::App;
use eframe::egui::{Event, PointerButton, Pos2};
use glint_core::clip::edit::{Speed, TimeMap};
use glint_core::clip::export::Format;
use glint_core::clip::info::{Snap, Track};
use glint_core::clip::index::Samples;
use glint_core::clip::math::SECOND;
use glint_core::clip::keys::KeySize;
use glint_core::record::clicks::{Button, Click, Payload};
use glint_core::record::keys;

use super::*;

mod project_preview;
mod row_motion;

const SCREEN: egui::Vec2 = vec2(WINDOW[0], WINDOW[1]);

fn info(tracks: usize, clicks: Option<Payload>, keys: Option<keys::Payload>) -> Info {
    let names = ["desktop", "spotifast.exe", "mic: HyperX QuadCast"];
    Info {
        duration: 42 * SECOND,
        size: (1920, 1080),
        fps: 60.0,
        codec: None,
        tracks: (0..tracks).map(|k| Track { stream: k as u32 + 1, name: names[k % 3].into() }).collect(),
        clicks,
        keys,
        snap: Some(Snap::Setup),
    }
}

/// 60 fps over 42 s, a keyframe every 2 s; sound in 1/4 s packets.
fn index(tracks: usize) -> Index {
    let video = Samples::new((0..42 * 60).map(|i| (i * SECOND / 60, 40_000, i % 120 == 0)).collect());
    let audio = (0..tracks).map(|_| Samples::new((0..42 * 4).map(|i| (i * SECOND / 4, 5_000, true)).collect())).collect();
    Index { video, audio }
}

struct Harness {
    ctx: egui::Context,
    app: ClipApp,
    frame: eframe::Frame,
    time: f64,
    texts: Vec<(String, Rect)>,
    rects: Vec<(Rect, Color32)>,
    /// Pictures drawn (textured rects), where they show.
    images: Vec<Rect>,
    meshes: Vec<Rect>,
    lines: Vec<[Pos2; 2]>,
    circles: Vec<(Pos2, f32, Color32)>,
    /// Files held over the window, every frame, as winit reports a drag.
    hovered: Vec<PathBuf>,
    /// Files dropped with the next frame.
    dropped: Vec<PathBuf>,
}

impl Harness {
    fn new(tracks: usize) -> Harness {
        Harness::build(tracks, None, None)
    }

    fn with_clicks(tracks: usize, clicks: Option<Payload>) -> Harness {
        Harness::build(tracks, clicks, None)
    }

    fn with_keys(tracks: usize, keys: Option<keys::Payload>) -> Harness {
        Harness::build(tracks, None, keys)
    }

    fn build(tracks: usize, clicks: Option<Payload>, keys: Option<keys::Payload>) -> Harness {
        Harness::opened(info(tracks, clicks, keys), None)
    }

    fn opened(info: Info, index: Option<Index>) -> Harness {
        let path = PathBuf::from("C:/nowhere/glint_2026-10-21_04-36.mp4");
        Harness::start(Some(Opened { path, info: Ok(info), index }))
    }

    /// The editor on `file`, or on its start screen without one.
    fn start(file: Option<Opened>) -> Harness {
        let ctx = egui::Context::default();
        glint_ui::theme::fonts(&ctx);
        let cfg = Config::default();
        let app = ClipApp::new(file, cfg.effort, cfg.after_trim, cfg.upload_destination.trim().to_string(), Saved::default(), [0xE5, 0x40, 0x2F]);
        let mut h = Harness {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            time: 0.0,
            texts: Vec::new(),
            images: Vec::new(),
            meshes: Vec::new(),
            rects: Vec::new(),
            lines: Vec::new(),
            circles: Vec::new(),
            hovered: Vec::new(),
            dropped: Vec::new(),
        };
        h.app.hevc = true;
        h.settle();
        h
    }

    fn render(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.016;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), SCREEN)),
            time: Some(self.time),
            events,
            hovered_files: self.hovered.iter().map(|p| egui::HoveredFile { path: Some(p.clone()), ..Default::default() }).collect(),
            dropped_files: self.dropped.drain(..).map(glint_ui::window::dropped_file).collect(),
            ..Default::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui, frame));
        out.textures_delta.clear();

        out
    }

    fn frame(&mut self, events: Vec<Event>) {
        let out = self.render(events);
        self.texts = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::epaint::Shape::Text(t) => Some((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                _ => None,
            })
            .collect();
        self.rects = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::epaint::Shape::Rect(r) if r.brush.is_none() => Some((r.rect.intersect(c.clip_rect), r.fill)),
                _ => None,
            })
            .collect();
        self.images = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::epaint::Shape::Rect(r) if r.brush.is_some() => Some(r.rect.intersect(c.clip_rect)),
                // a painted image is a textured mesh: its bounds
                egui::epaint::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() && !m.vertices.is_empty() => {
                    let r = Rect::from_points(&m.vertices.iter().map(|v| v.pos).collect::<Vec<_>>());
                    Some(r.intersect(c.clip_rect))
                }
                _ => None,
            })
            .filter(|r| r.is_positive())
            .collect();
        self.meshes = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::epaint::Shape::Mesh(m) if m.texture_id == egui::TextureId::default() && !m.is_empty() => Some(c.clip_rect),
                _ => None,
            })
            .collect();
        self.circles = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::epaint::Shape::Circle(dot) => Some((dot.center, dot.radius, dot.fill)),
                _ => None,
            })
            .collect();
        self.lines = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::epaint::Shape::LineSegment { points, .. } => Some(*points),
                // a curve, by its two ends
                egui::epaint::Shape::Path(path) if path.points.len() >= 2 => Some([path.points[0], *path.points.last().unwrap()]),
                _ => None,
            })
            .collect();
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.frame(Vec::new());
        }
    }

    fn has(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t == text)
    }

    fn starts(&self, prefix: &str) -> Option<String> {
        self.texts.iter().find(|(t, _)| t.starts_with(prefix)).map(|(t, _)| t.clone())
    }

    fn at(&self, text: &str) -> Pos2 {
        self.texts.iter().find(|(t, _)| t == text).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no {text:?}"))
    }

    fn click(&mut self, at: Pos2) {
        self.click_with_modifiers(at, Modifiers::NONE);
    }

    fn click_with_modifiers(&mut self, at: Pos2, modifiers: Modifiers) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
        if modifiers != Modifiers::NONE {
            self.frame(vec![Event::ModifiersChanged(modifiers), Event::PointerMoved(at), button(true)]);
        } else {
            self.frame(vec![Event::PointerMoved(at), button(true)]);
        }
        self.frame(vec![button(false)]);
        if modifiers != Modifiers::NONE {
            self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        }
        self.settle();
    }

    fn key(&mut self, key: Key, pressed: bool) {
        self.chord(key, Modifiers::NONE, pressed);
    }

    fn chord(&mut self, key: Key, modifiers: Modifiers, pressed: bool) {
        self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
    }

    fn right_click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
        self.frame(vec![Event::PointerMoved(at), button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![Event::PointerMoved(from), button(from, true)]);
        for k in 1..=8 {
            self.frame(vec![Event::PointerMoved(from + (to - from) * k as f32 / 8.0)]);
        }
        self.frame(vec![button(to, false)]);
        self.settle();
    }

    fn muted(&self) -> Vec<bool> {
        self.app.edit.lanes.iter().map(|l| l.muted).collect()
    }

    fn lanes(&self) -> Vec<String> {
        let tracks = &self.app.info().unwrap().tracks;
        self.app.edit.lanes.iter().map(|l| l.name(tracks).to_string()).collect()
    }

    fn rect_of(&self, text: &str) -> Rect {
        self.texts.iter().find(|(t, _)| t == text).map(|(_, r)| *r).unwrap_or_else(|| panic!("no {text:?}"))
    }
}

#[test]
fn the_export_panel_shows_only_the_rows_that_apply() {
    let mut h = Harness::new(3);
    for row in ["export", "output", "size goal", "picture", "resolution", "prefer source", "size limit", "1080p (source)", "save"] {
        assert!(h.has(row), "{row}");
    }
    assert!(h.has("separate") && h.has("mix down") && !h.has("≤ 10 MB"));
    assert!(h.has("frame rate") && h.has("60 fps (source)") && !h.has("reset"));
    assert!(h.has("advanced encoding") && !h.has("bitrate") && !h.has("codec"));
    assert!(h.has("1920×1080 · 60 fps · 0:42 · 3 sound tracks"));
    assert!(h.has("drag the red edges to trim · ") && h.has("all keys"));
    assert!(h.has("0:42 · mp4") && h.has("copy · 3 tracks"));
    assert!(h.texts.iter().all(|(t, _)| !t.contains("instantly")));
    assert!(h.has("full re-encode") && h.has("can't copy this file"), "no sample index to copy by");

    h.app.set_muted(1, true);
    h.settle();
    assert!(h.has("· muted, not exported"));
    assert!(h.has("mix down"));
    h.app.set_muted(2, true);
    h.settle();
    assert!(!h.has("mix down"));
    assert!(h.has("copy · 1 track"));
    assert_eq!(h.muted(), [false, true, true]);
    h.click(h.at("mute all"));
    assert_eq!(h.muted(), [true, true, true]);
    assert!(h.has("none") && !h.has("sound"));
    h.click(h.at("unmute all"));
    assert_eq!(h.muted(), [false, false, false]);

    h.click(h.at("gif"));
    assert_eq!(h.app.saved.export.format, Format::Gif);
    assert!(h.has("frame rate") && h.has("15 fps") && h.has("save gif"));
    assert!(!h.has("advanced encoding") && !h.has("60 fps (source)"));
    assert!(!h.has("mix down"));
    assert!(h.has("0:42 · gif") && h.has("none · gif"));
    assert!(h.has("auto") && !h.has("compress") && !h.has("prefer source"));

    h.app.edit.crop = Some(Crop { x: 0, y: 0, w: 1280, h: 720 });
    h.settle();
    assert!(!h.has("reset") && h.has("1280×720 (source)"));
    h.key(Key::C, true);
    h.settle();
    h.click(h.at("reset"));
    assert_eq!(h.app.edit.crop, None);
    assert!(!h.has("reset") && h.has("1080p (source)"));

    h.click(h.at("size limit"));
    h.click(h.at("≤ 25 MB"));
    assert_eq!(h.app.saved.export.target_mb, Some(25));
}

#[test]
fn export_sound_lists_unmuted_tracks_and_counts_the_mix() {
    let mut h = Harness::new(2);

    assert!(h.has("desktop + spotifast.exe") && h.has("· 2 tracks"));
    assert!(h.at("mix down").y < h.at("desktop + spotifast.exe").y);
    assert!(h.at("desktop + spotifast.exe").y < h.at("advanced encoding").y);

    h.click(h.at("mix down"));

    assert!(h.app.saved.export.combine);
    assert!(h.has("desktop + spotifast.exe") && h.has("· 1 track"));

    h.app.set_muted(1, true);
    h.settle();

    assert!(!h.has("mix down") && h.has("· 1 track"));
    assert!(!h.has("desktop + spotifast.exe"));
}

#[test]
fn export_sound_keeps_duplicate_and_empty_tracks_after_splitting_one_recording() {
    let mut h = Harness::new(2);
    h.app.edit.lanes[1].name = Some("desktop".into());
    h.app.strip_single = true;
    h.settle();
    h.click(h.at(tracks::ADD_EMPTY));
    h.app.pos = 10 * SECOND;
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();

    assert!(h.app.one_edit().is_some());
    assert!(h.has("mix down") && h.has("· 3 tracks"));

    h.click(h.at("mix down"));

    assert!(h.has("· 2 tracks"));
}

#[test]
fn export_sound_skips_empty_clips_in_a_project() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 2);
    let state = h.app.project.as_ref().unwrap();
    let mut edit = h.app.edit.clone();
    edit.range.end = edit.range.start;

    let names = state.output_sound_choices(&edit);

    assert_eq!(names, ["desktop"]);
}

#[test]
fn switching_formats_keeps_each_size_goal_and_resolution() {
    let mut h = Harness::new(1);
    h.click(h.at("compress"));
    h.click(h.at("strong"));
    h.click(h.at("1080p (source)"));
    h.click(h.at("720p"));
    h.click(h.at("gif"));

    assert!(h.has("auto") && h.has("1080p (source)"));
    assert_eq!(h.app.saved.export.compress, None);

    h.click(h.at("size limit"));
    h.click(h.at("… MB"));
    h.frame(vec![Event::Text("12".into())]);
    h.settle();
    h.click(h.at("video"));

    assert_eq!(h.app.saved.export.compress, Some(export::Compress::Strong));
    assert_eq!(h.app.saved.export.height, Some(720));
    assert_eq!(h.app.saved.export.target_mb, None);
    assert!(h.app.custom_mb.is_empty());

    h.click(h.at("gif"));

    assert_eq!(h.app.saved.export.target_mb, Some(12));
    assert_eq!(h.app.custom_mb, "12");
    assert_eq!(h.app.saved.export.height, None);

    h.click(h.at("auto"));

    assert_eq!(h.app.saved.export.target_mb, None);
    assert!(h.app.custom_mb.is_empty());
}

#[test]
fn size_pills_raise_lowercase_labels_one_pixel_and_keep_unit_labels_centered() {
    let mut h = Harness::new(1);
    h.click(h.at("size limit"));
    let center = |label| {
        let at = h.at(label);
        h.rects.iter()
            .find(|(r, _)| r.contains(at) && (r.height() - 26.0).abs() < 0.5)
            .expect("size pill").0.center().y
    };
    for label in ["prefer source", "compress", "size limit"] {
        assert_eq!(h.rect_of(label).top(), h.rect_of("prefer source").top());
        assert!((h.at(label).y - (center(label) - 1.0)).abs() <= 0.5);
    }
    assert!((h.at("≤ 25 MB").y - center("≤ 25 MB")).abs() <= 0.5);
}

#[test]
fn switching_from_quality_to_a_size_budget_restores_the_numeric_estimate() {
    let mut h = Harness::new(2);
    h.click(h.at("compress"));
    assert!(h.has("size varies") && h.starts("≈ ").is_none());
    h.click(h.at("size limit"));
    h.click(h.at("≤ 10 MB"));
    assert!(h.starts("≈ ").is_some() && !h.has("size varies"));
}

#[test]
fn more_options_hold_bitrate_and_codec_and_a_bitrate_replaces_the_size_limit() {
    let mut h = Harness::new(2);
    let top = h.at("output").y;
    let panel = h.at("resolution");
    let show_goals = |h: &mut Harness| h.wheel(panel, 12.0);
    let show_encoding = |h: &mut Harness| h.wheel(panel, -12.0);
    h.click(h.at("advanced encoding"));

    assert!(h.app.saved.more);
    assert!(h.has("bitrate") && h.has("auto") && h.has("codec") && h.has("same as source (h.264)"));

    show_goals(&mut h);
    h.click(h.at("size limit"));
    h.click(h.at("≤ 10 MB"));
    assert_eq!(h.at("output").y, top);
    show_encoding(&mut h);

    assert_eq!(h.app.saved.export.target_mb, Some(10));
    assert!(h.texts.iter().any(|(t, _)| t.starts_with("· ") && t.ends_with(" Mbps")), "the size limit's bitrate shows next to auto");

    h.click(h.at("… Mbps"));
    h.frame(vec![Event::Text("3".into())]);
    h.settle();
    show_encoding(&mut h);

    assert_eq!((h.app.saved.export.kbps, h.app.saved.export.target_mb), (Some(3000), None));
    assert!(!h.texts.iter().any(|(t, _)| t.starts_with("· ") && t.ends_with(" Mbps")));
    assert_eq!(h.starts("≈ ").as_deref(), Some("≈ 18 MB"));

    show_goals(&mut h);
    assert!(h.has("size goal · manual · 3 Mbps"));
    h.click(h.at("size limit"));
    h.click(h.at("≤ 25 MB"));

    assert_eq!((h.app.saved.export.kbps, h.app.saved.export.target_mb), (None, Some(25)));
    assert!(h.app.custom_mbps.is_empty());

    show_encoding(&mut h);
    h.click(h.at("… Mbps"));
    h.frame(vec![Event::Text("999".into())]);
    h.settle();
    assert_eq!((h.app.saved.export.kbps, h.app.saved.export.target_mb), (None, Some(25)), "out of range stays auto");

    // The advanced options can extend below the pinned save footer.
    show_encoding(&mut h);
    h.click(h.at("same as source (h.264)"));
    h.click(h.at("hevc"));
    assert_eq!(h.app.saved.export.codec, export::CodecChoice::Hevc);

    show_encoding(&mut h);
    h.click(h.at("advanced encoding"));
    assert!(!h.app.saved.more);
    assert!(!h.has("bitrate"));
}

#[test]
fn a_single_track_and_no_track_read_naturally() {
    let h = Harness::new(1);
    assert!(h.has("1920×1080 · 60 fps · 0:42 · 1 sound track"));
    assert!(!h.has("combine sound into one track"));
    assert!(h.has("0:42 · mp4") && h.has("copy · 1 track"));
    let h = Harness::new(0);
    assert!(!h.has("sound · muted tracks won't be in the file"));
    assert!(h.has("0:42 · mp4") && h.has("none"));
}

#[test]
fn space_plays_on_release_unless_the_hold_panned() {
    let mut h = Harness::new(2);
    let over = pos2(300.0, 250.0);
    h.frame(vec![Event::PointerMoved(over)]);
    h.key(Key::Space, true);
    assert!(h.app.play == Play::Paused);
    h.key(Key::Space, false);
    assert!(h.app.play != Play::Paused);
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    assert!(h.app.play == Play::Paused);

    h.key(Key::Num1, true);
    h.settle();
    assert!(!h.app.viewer.fitted);
    let before = h.app.viewer.target();
    h.key(Key::Space, true);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    h.frame(vec![button(over, true)]);
    for k in 1..=4 {
        h.frame(vec![Event::PointerMoved(over + vec2(15.0 * k as f32, 10.0 * k as f32))]);
    }
    h.frame(vec![button(over + vec2(60.0, 40.0), false)]);
    h.key(Key::Space, false);
    assert!(h.app.play == Play::Paused, "a pan doesn't toggle playback");
    assert_ne!(h.app.viewer.target().offset, before.offset);
    h.key(Key::Num0, true);
    h.settle();
    assert!(h.app.viewer.fitted);
}

#[test]
fn crop_mode_opens_with_c_and_leaves_with_enter() {
    let mut h = Harness::new(0);
    h.key(Key::C, true);
    h.settle();
    assert!(h.app.cropping.is_some());
    assert!(h.has("16:9") && h.has("done") && h.has("1920×1080"));
    h.click(h.at("1:1"));
    assert_eq!(h.app.edit.crop, Some(Crop { x: 420, y: 0, w: 1080, h: 1080 }));
    h.key(Key::Enter, true);
    h.settle();
    assert!(h.app.cropping.is_none());
    assert!(h.has("1080×1080 (source)") && !h.has("reset"));
    assert!(h.app.undo.undo(&mut h.app.edit));
    h.key(Key::C, true);
    h.key(Key::Escape, true);
    h.settle();
    assert!(h.app.cropping.is_none() && h.app.edit.crop.is_none());
}

#[test]
fn right_click_toggles_pieces_and_only_merges_kept_neighbors_at_a_split() {
    let mut h = Harness::new(1);
    let header = h.rect_of("sound · muted tracks won't be in the file");
    let left = header.left() + 6.0;
    let right = h.rect_of("mute all").right() - 6.0;
    let at = |fraction| pos2(left + (right - left) * fraction, header.center().y - 41.0);
    let seam = at(0.5) + vec2(2.0, 0.0);
    let retained = h.app.edit.kept();

    h.app.jump(21 * SECOND);
    h.key(Key::S, true);
    h.key(Key::S, false);
    for (pointer, tip) in [
        (at(0.75), "shift-drag an edge to change speed · right-click to remove"),
        (seam, "shift-drag to change speed · park playhead between cuts to pick a piece · right-click to merge"),
    ] {
        h.frame(vec![Event::PointerMoved(pointer)]);
        for _ in 0..90 {
            h.frame(Vec::new());
        }
        let label = h.rect_of(tip);
        assert!((label.left() - pointer.x).abs() < 32.0 && label.top() >= pointer.y, "{label:?} at {pointer:?}");
    }
    h.click(at(0.25));
    h.right_click(at(0.75));
    assert!(!h.app.edit.segments[0].removed && h.app.edit.segments[1].removed);
    let with_removed = h.app.edit.segments.clone();
    h.right_click(seam);
    assert_eq!(h.app.edit.segments, with_removed, "a blocked seam click doesn't merge or toggle");

    h.right_click(at(0.25));
    assert!(!h.app.edit.segments[0].removed, "the last kept piece cannot be removed");
    h.right_click(at(0.75));
    assert!(!h.app.edit.segments[1].removed);
    let split = h.app.edit.segments.clone();
    assert_eq!(h.app.edit.kept(), retained);

    h.right_click(seam);
    assert_eq!(h.app.edit.segments.len(), 1);
    assert_eq!(h.app.edit.kept(), retained, "merging doesn't change the retained duration");

    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert_eq!(h.app.edit.segments, split);
    assert_eq!(h.app.edit.kept(), retained);
}

#[test]
fn shift_drag_at_either_side_of_a_split_stretches_only_the_piece_under_the_press() {
    for (piece_index, target) in [(0, 671), (1, 1337)] {
        let mut h = Harness::opened(info(1, None, None), Some(index(1)));
        let header = h.rect_of("sound · muted tracks won't be in the file");
        let left = header.left() + 6.0;
        let width = h.rect_of("mute all").right() - 6.0 - left;
        let y = header.center().y - 41.0;
        let piece_len = 14 * SECOND;
        let seam = piece_len;
        let next_seam = 2 * piece_len;
        assert!(h.app.edit.split(seam, 1));
        assert!(h.app.edit.split(next_seam, 1));
        h.app.jump(2 * SECOND);
        h.settle();

        let before = h.app.edit.clone();
        let view = h.app.view;
        let speed = Speed::from_milli(target);
        let duration = speed.output_delta(piece_len);
        let (side, anchor) = if piece_index == 0 { (-1.0, 0) } else { (1.0, next_seam) };
        let from = pos2(view.x(seam, left, width) + 2.0 * side, y);
        let to = from - vec2(side * width * ((duration - piece_len) as f64 / view.span as f64) as f32, 0.0);
        let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
        h.app.toggle_play();
        assert!(h.app.play != Play::Paused);

        h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(from), button(from, true, Modifiers::SHIFT)]);
        assert!(matches!(h.app.drag, Some(Drag::Stretch(_))));
        assert!(h.app.play == Play::Paused);
        h.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        assert_ne!(h.app.edit.segments[piece_index].speed, Speed::NORMAL);
        h.frame(vec![Event::ModifiersChanged(Modifiers::NONE), Event::PointerMoved(to)]);

        let map = TimeMap::new(&h.app.edit);
        assert_eq!(h.app.edit.segments[piece_index].speed, speed);
        assert_eq!(map.to_edit(next_seam), next_seam + duration - piece_len);
        assert_eq!(map.duration(), 42 * SECOND + duration - piece_len);
        assert!((h.app.view.x(map.to_edit(anchor), left, width) - view.x(anchor, left, width)).abs() < 0.01);
        assert_eq!(h.app.view.span, view.span);
        assert_eq!(h.app.pos, 2 * SECOND);
        let live = format!("{} · {}", speed.label(), math::fmt_time(duration));
        assert!(h.has(&live), "{live}");

        h.frame(vec![button(to, false, Modifiers::NONE)]);
        assert!(h.app.drag.is_none() && !h.has(&live));
        let mut expected = before.clone();
        expected.segments[piece_index].speed = speed;
        assert_eq!(h.app.edit, expected, "source bounds and all other edits stay unchanged");
        h.settle();
        h.right_click(pos2(h.app.view.x(map.to_edit(seam), left, width) + 2.0, y));
        assert_eq!(h.app.edit, expected, "pieces at different speeds cannot merge");

        assert!(h.app.undo.undo(&mut h.app.edit));
        assert_eq!(h.app.edit, before);
        assert!(!h.app.undo.undo(&mut h.app.edit), "one gesture makes one undo step");
    }
}

#[test]
fn double_click_resets_only_the_recut_piece_and_undo_restores_its_exact_speed() {
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    h.app.edit.set_speed(0, Speed::from_milli(444));
    h.app.edit.split(10 * SECOND, 1);
    h.app.edit.split(20 * SECOND, 1);
    h.settle();
    let before = h.app.edit.clone();
    let header = h.rect_of("sound · muted tracks won't be in the file");
    let left = header.left() + 6.0;
    let width = h.rect_of("mute all").right() - 6.0 - left;
    let map = TimeMap::new(&h.app.edit);
    let at = pos2(h.app.view.x(map.to_edit(15 * SECOND), left, width), header.center().y - 41.0);
    let slowed = h.starts("≈ ").unwrap_or_default();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.frame(vec![Event::PointerMoved(at), button(true)]);
    h.frame(vec![button(false)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.frame(Vec::new());
    if glint_ui::widgets::motion() {
        assert!(h.texts.iter().any(|(s, _)| s.strip_suffix('×').and_then(|v| v.parse::<f32>().ok()).is_some_and(|v| v > 0.444 && v < 1.0)));
    }
    h.settle();
    let mut expected = before.clone();
    expected.segments[1].speed = Speed::NORMAL;
    assert_eq!(h.app.edit, expected);
    let reset = h.starts("≈ ").unwrap_or_default();
    assert_ne!(slowed, reset, "the estimate on screen follows the piece's speed");
    assert!(h.app.undo.undo(&mut h.app.edit));
    h.settle();
    assert_eq!(h.starts("≈ ").unwrap_or_default(), slowed, "the estimate follows undo back");
    assert_eq!(h.app.edit, before);
    assert!(!h.app.undo.undo(&mut h.app.edit));
}

#[test]
fn a_parked_piece_wins_at_both_its_cuts_and_the_focus_matches_the_locked_drag() {
    let cuts = [10 * SECOND, 20 * SECOND, 30 * SECOND];
    for (cut, from_dx, drag_dx, target) in [
        (cuts[0], -2.0, -20.0, 1),
        (cuts[1], 2.0, 20.0, 1),
        (cuts[2], 2.0, -20.0, 3),
    ] {
        let mut h = Harness::new(1);
        let header = h.rect_of("sound · muted tracks won't be in the file");
        let left = header.left() + 6.0;
        let width = h.rect_of("mute all").right() - 6.0 - left;
        let video_y = header.center().y - 41.0;
        let audio_y = h.at("desktop").y;
        for cut in cuts {
            assert!(h.app.edit.split(cut, 1));
        }
        h.app.jump(15 * SECOND);
        h.settle();

        let assert_focus = |h: &Harness, target| {
            let map = TimeMap::new(&h.app.edit);
            for (index, source) in [5, 15, 25, 36].into_iter().enumerate() {
                let x = h.app.view.x(map.to_edit(source * SECOND), left, width);
                for y in [video_y, audio_y] {
                    let dimmed = h.rects.iter().any(|(rect, fill)| {
                        *fill == Color32::from_black_alpha(64) && rect.contains(pos2(x, y))
                    });
                    assert_eq!(dimmed, index != target, "piece {index} at {y}");
                }
            }
        };
        let from = pos2(h.app.view.x(cut, left, width) + from_dx, video_y);
        let to = from + vec2(drag_dx, -35.0);
        let button = |pos, pressed, modifiers| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };

        assert_focus(&h, 1);
        h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(from)]);
        assert_focus(&h, target);
        h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), button(from, true, Modifiers::SHIFT)]);
        assert!(matches!(h.app.drag, Some(Drag::Stretch(_))));
        h.frame(vec![Event::ModifiersChanged(Modifiers::NONE), Event::PointerMoved(to)]);
        assert_focus(&h, target);
        for (index, piece) in h.app.edit.segments.iter().enumerate() {
            assert_eq!(piece.speed != Speed::NORMAL, index == target, "piece {index}");
        }
        h.frame(vec![button(to, false, Modifiers::NONE)]);
        assert!(h.app.drag.is_none());
        assert_focus(&h, 1);
    }
}

#[test]
fn idle_piece_focus_leaves_single_removed_and_trimmed_content_alone_and_hides_in_playback() {
    let mut h = Harness::new(1);
    let x_of = h.timeline_x();
    let video_y = h.at("sound · muted tracks won't be in the file").y - 41.0;
    let dimmed = |h: &Harness, source| {
        h.rects.iter().any(|(rect, fill)| {
            *fill == Color32::from_black_alpha(64) && rect.contains(pos2(x_of(source), video_y))
        })
    };
    let dim_count = |h: &Harness| {
        h.rects.iter().filter(|(_, fill)| *fill == Color32::from_black_alpha(64)).count()
    };

    h.app.jump(15 * SECOND);
    h.settle();
    assert_eq!(dim_count(&h), 0);

    assert!(h.app.edit.split(10 * SECOND, 1));
    assert!(h.app.edit.split(20 * SECOND, 1));
    assert!(h.app.edit.toggle_removed(0));
    h.app.edit.range.set_end(38 * SECOND, 42 * SECOND, 1);
    h.settle();

    assert_eq!(dim_count(&h), 2, "only the other kept piece is dimmed, once per band");
    assert!(!dimmed(&h, 5 * SECOND), "removal hatch is unchanged");
    assert!(dimmed(&h, 30 * SECOND));
    assert!(!dimmed(&h, 40 * SECOND), "trim shading is unchanged");

    h.app.play = Play::Running { at: std::time::Instant::now(), from: 0 };
    h.frame(Vec::new());
    assert_eq!(dim_count(&h), 0);
    h.app.pos = 30 * SECOND;
    h.frame(Vec::new());
    assert_eq!(dim_count(&h), 0, "the focus does not flicker as playback crosses a cut");

    h.app.pause();
    h.frame(Vec::new());
    assert!(dimmed(&h, 15 * SECOND));
    assert!(!dimmed(&h, 30 * SECOND));
}

#[test]
fn shift_drag_on_either_trimmed_edge_uses_the_kept_duration_and_anchors_the_other_edge() {
    for (edge, anchor, target, sign) in [
        (12 * SECOND, 30 * SECOND, 671, -1.0),
        (30 * SECOND, 12 * SECOND, 1337, 1.0),
    ] {
        let mut h = Harness::new(1);
        let header = h.rect_of("sound · muted tracks won't be in the file");
        let left = header.left() + 6.0;
        let width = h.rect_of("mute all").right() - 6.0 - left;
        let y = header.center().y - 41.0;
        h.app.edit.range.set_start(12 * SECOND, 1);
        h.app.edit.range.set_end(30 * SECOND, 42 * SECOND, 1);
        h.settle();

        let before = h.app.edit.clone();
        let view = h.app.view;
        let speed = Speed::from_milli(target);
        let kept = before.range.len();
        let delta = speed.output_delta(kept) - kept;
        let from = pos2(view.x(edge, left, width) + sign * 2.0, y);
        let to = from + vec2(sign * width * (delta as f64 / view.span as f64) as f32, 0.0);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT };

        h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(from), button(from, true)]);
        h.frame(vec![Event::PointerMoved(to)]);

        let map = TimeMap::new(&h.app.edit);
        assert_eq!(h.app.edit.segments[0].speed, speed);
        assert!((h.app.view.x(map.to_edit(anchor), left, width) - view.x(anchor, left, width)).abs() < 0.01);

        h.frame(vec![button(to, false)]);
        let mut expected = before;
        expected.segments[0].speed = speed;
        assert_eq!(h.app.edit, expected, "Shift-dragging a trim handle leaves the trim and source bounds intact");
    }
}
#[test]
fn speed_drags_ease_the_painted_edge_into_the_fitted_timeline() {
    let mut h = Harness::new(1);
    let header = h.rect_of("sound · muted tracks won't be in the file");
    let left = header.left() + 6.0;
    let width = h.rect_of("mute all").right() - 6.0 - left;
    let video_y = header.center().y - 41.0;

    let from = pos2(left + width - 2.0, video_y);
    let to = pos2(left + 4.0, video_y);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT };

    h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(from), button(from, true)]);
    h.frame(vec![Event::PointerMoved(to)]);
    assert!(matches!(h.app.drag, Some(Drag::Stretch(_))));
    h.frame(vec![button(to, false)]);

    let shade_edge = |h: &Harness| {
        h.rects
            .iter()
            .filter(|(rect, fill)| *fill == Color32::from_black_alpha(158) && rect.y_range().contains(video_y))
            .map(|(rect, _)| rect.left())
            .max_by(f32::total_cmp)
            .expect("the painted trim shade")
    };
    let animate = glint_ui::widgets::motion();
    let released = shade_edge(&h);
    assert!(released < left + width * 0.2, "the extreme speed-up leaves most of the strip empty at release: {released}");

    h.frame(Vec::new());
    if animate {
        for _ in 0..3 {
            h.frame(Vec::new());
        }
        let mid = shade_edge(&h);
        assert!(mid > released + (left + width - released) * 0.5, "most of the visible travel should happen early: {released} -> {mid}");
        assert!(mid < left + width * 0.95, "the visible clip edge should not snap to the final fit early: {mid}");
        h.settle();
    }

    let done = shade_edge(&h);
    assert!(done > released, "the visible clip edge should fill the strip: {released} -> {done}");
    assert!(done > left + width * 0.95, "the final fitted edge should reach the end of the strip: {done}");

    h.app.edit.range.set_end(21 * SECOND, 42 * SECOND, 1);
    h.settle();
    let fitted = shade_edge(&h);
    let from = pos2(fitted - 2.0, video_y);
    let to = from + vec2(width / 4.0, 0.0);
    h.frame(vec![Event::PointerMoved(from), button(from, true)]);
    h.frame(vec![Event::PointerMoved(to)]);
    h.frame(vec![button(to, false)]);
    let released = shade_edge(&h);
    assert!(released > fitted + width * 0.2, "slowing down stretches the piece under the pointer");

    h.frame(Vec::new());
    if animate {
        for _ in 0..3 {
            h.frame(Vec::new());
        }
        let mid = shade_edge(&h);
        assert!(fitted + 5.0 < mid && mid < released - 5.0, "the painted edge moves back as the view fits");
        h.settle();
    }
    assert!((shade_edge(&h) - fitted).abs() < 1.0, "the full recording fits again");
}

#[test]
fn shift_click_does_not_open_a_speed_picker_and_removed_edges_cannot_stretch() {
    let mut h = Harness::new(1);
    let header = h.rect_of("sound · muted tracks won't be in the file");
    let left = header.left() + 6.0;
    let right = h.rect_of("mute all").right() - 6.0;
    let at = |frac| pos2(left + (right - left) * frac, header.center().y - 41.0);
    assert!(h.app.edit.split(21 * SECOND, 1));
    assert!(h.app.edit.toggle_removed(0));
    h.settle();

    let before = h.app.edit.clone();
    h.click_with_modifiers(at(0.75), Modifiers::SHIFT);
    assert!(!h.has("piece speed"));

    let from = at(0.5) - vec2(2.0, 0.0);
    let to = at(0.6);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT };
    h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(from), button(from, true)]);
    h.frame(vec![Event::PointerMoved(to)]);
    h.frame(vec![button(to, false)]);

    assert_eq!(h.app.edit, before);
    assert!(!h.app.undo.undo(&mut h.app.edit));
}

#[test]
fn either_trim_edge_snaps_to_the_parked_playhead_between_keyframes() {
    for start in [true, false] {
        let mut h = Harness::opened(Info { snap: None, ..info(1, None, None) }, Some(index(1)));
        let header = h.rect_of("sound · muted tracks won't be in the file");
        let left = header.left() + 6.0;
        let right = h.rect_of("mute all").right() - 6.0;
        let y = header.center().y - 41.0;
        let head = 3663 * SECOND / 100;
        h.app.jump(head);
        h.settle();
        let from = pos2(if start { left } else { right }, y);
        let to = pos2(left + (right - left) * (36.63 / 42.0) + 3.0, y);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        h.frame(vec![Event::PointerMoved(from), button(from, true)]);
        h.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        assert_ne!(h.app.pos, head, "the preview follows the edge");
        assert_eq!(h.app.playhead.at(h.app.now, widgets::ease), head, "the line stays parked");
        h.frame(vec![Event::PointerMoved(to)]);
        h.frame(vec![button(to, false)]);
        let range = h.app.edit.range;
        assert_eq!(if start { range.start } else { range.end }, head);
        assert_eq!(h.app.pos, head, "release returns to the parked moment");
    }
}

#[test]
fn sound_controls_stay_legible_over_the_waveform_and_playhead_when_muted() {
    use egui::epaint::Shape;

    for strip in [false, true] {
        let mut h = Harness::new(1);
        h.app.strip_single = strip;
        h.app.edit.set_volume(0, 110);
        h.app.edit.set_muted(0, true);
        h.app.peaks = vec![vec![255; (42 * SECOND / wave::BUCKET) as usize]];
        h.app.pos = 5 * SECOND;
        h.settle();

        let controls = if strip {
            ["clip-sound-mute", "clip-sound-more", "clip-sound-volume"]
        } else {
            ["clip-lane", "clip-lane-more", "clip-lane-volume"]
        };

        let [name, menu, volume] = controls.map(|id| h.widget((id, 0_usize)));
        let shapes = h.render(Vec::new()).shapes;
        let head = shapes
            .iter()
            .position(|c| {
                matches!(&c.shape,
                    Shape::LineSegment { points: [a, b], .. }
                        if a.x == b.x && name.x_range().contains(a.x)
                            && a.y < name.top() && b.y > name.bottom()
                )
            })
            .expect("playhead crossing the sound name");

        assert!(shapes[..head].iter().any(|c| {
            matches!(&c.shape, Shape::Mesh(_)) && c.clip_rect.contains(name.center())
        }));
        for control in [name, menu, volume] {
            assert!(
                shapes[head + 1..].iter().any(|c| matches!(&c.shape,
                    Shape::Rect(r) if r.rect == control && r.fill.a() == 255
                )),
                "opaque background for {control:?}"
            );
        }

        for label in ["desktop", timeline::MUTED, "110%"] {
            assert!(
                shapes[head + 1..].iter().any(|c| matches!(&c.shape,
                    Shape::Text(t) if t.galley.text() == label
                        && t.galley.job.sections[0].format.color.a() == 255
                )),
                "opaque {label}"
            );
        }
    }
}

#[test]
fn trim_handles_and_their_shade_stay_off_the_sound_header() {
    let mut h = Harness::new(3);
    let header = h.rect_of("sound · muted tracks won't be in the file");
    let link = h.rect_of("mute all");
    let (left, right) = (header.left() + 6.0, link.right() - 6.0);
    let x_of = |t: i64| left + (right - left) * t as f32 / (42 * SECOND) as f32;
    h.app.edit.range.end = ((link.center().x - left) / (right - left) * (42 * SECOND) as f32) as i64;
    h.settle();
    let p = widgets::palette(false, [0xE5, 0x40, 0x2F]);
    let shade = Color32::from_black_alpha(158);
    let over = |r: &Rect| r.intersects(header.shrink(1.0)) || r.intersects(link.shrink(1.0));
    let covering: Vec<_> = h.rects.iter().filter(|(r, fill)| (*fill == shade || *fill == p.acc) && over(r)).collect();
    assert!(covering.is_empty(), "{covering:?}");
    assert!(h.rects.iter().any(|(r, fill)| *fill == p.acc && (r.center().x - link.center().x).abs() < 1.0), "the handle is under the link");

    h.click(link.center());
    assert_eq!(h.muted(), [true, true, true], "the link is clickable above the handle");
    let end = h.app.edit.range.end;
    let x = x_of(end);
    h.drag(pos2(x, header.center().y), pos2(x - 150.0, header.center().y));
    assert_eq!(h.app.edit.range.end, end, "the header doesn't grab the handle");
    h.drag(pos2(x, h.at("desktop").y), pos2(x - 150.0, h.at("desktop").y));
    let moved = h.app.edit.range.end;
    assert!(moved < end - 5 * SECOND, "a sound lane grabs it: {end} -> {moved}");
    let x = x_of(moved);
    h.drag(pos2(x, header.center().y - 41.0), pos2(x + 100.0, header.center().y - 41.0));
    assert!(h.app.edit.range.end > moved + 3 * SECOND, "the video lane grabs it");
}

#[test]
fn tracks_get_added_moved_deleted_renamed_and_undone_from_the_lanes() {
    let mut h = Harness::new(2);
    h.click(h.at("+ add empty track"));
    assert_eq!(h.lanes(), ["desktop", "spotifast.exe", "empty"]);
    h.right_click(h.at("empty"));
    assert!(h.has("rename") && h.has("move up") && h.has("move down") && h.has("delete track"));
    h.click(h.at("move up"));
    assert_eq!(h.lanes(), ["desktop", "empty", "spotifast.exe"]);
    assert!(!h.has("delete track"), "picking closes the menu");
    h.right_click(h.at("desktop"));
    h.click(h.at("delete track"));
    assert_eq!(h.lanes(), ["empty", "spotifast.exe"]);
    assert!(h.has("sound · muted tracks won't be in the file"));

    h.right_click(h.at("spotifast.exe"));
    h.click(h.at("rename"));
    assert!(h.ctx.text_edit_focused());
    h.chord(Key::A, Modifiers::COMMAND, true);
    h.frame(vec![Event::Text("music".into())]);
    h.key(Key::Enter, true);
    h.settle();
    assert_eq!(h.lanes(), ["empty", "music"]);
    assert_eq!(h.app.edit.lanes[1].name.as_deref(), Some("music"));

    h.drag(h.at("music"), h.at("empty"));
    assert_eq!(h.lanes(), ["music", "empty"]);
    let Some(Job::Video(v)) = h.app.job() else { panic!() };
    assert_eq!(v.tracks.iter().map(|t| (t.source, t.name.as_str())).collect::<Vec<_>>(), [(Some(1), "music"), (None, "empty")]);
    assert!(h.has("copy · 1 track") && h.has("+ 1 empty track"));

    let back: [&[&str]; 5] = [
        &["empty", "music"],
        &["empty", "spotifast.exe"],
        &["desktop", "empty", "spotifast.exe"],
        &["desktop", "spotifast.exe", "empty"],
        &["desktop", "spotifast.exe"],
    ];
    for want in back {
        h.chord(Key::Z, Modifiers::COMMAND, true);
        h.settle();
        assert_eq!(h.lanes(), want);
    }
}

#[test]
fn track_menu_button_stays_put_and_menu_padding_does_not_seek() {
    let mut h = Harness::new(1);
    let name = h.rect_of("desktop");
    let dots = pos2(name.right() + 20.0, name.center().y);
    h.hover(dots);
    assert!(!h.has("100%"), "hovering the dots alone doesn't open volume");
    h.hover(name.center());
    assert!(h.has("100%"));
    h.click(dots);
    assert!(h.has("rename"), "the dots still work at the same position");

    let before = h.app.pos;
    let rename = h.at("rename");
    h.click(rename - vec2(0.0, 17.0));
    assert_eq!(h.app.pos, before, "clicking menu padding doesn't seek");
    assert!(h.has("rename"), "padding is not an outside click");
}

#[test]
fn g_toggles_grouping_once_per_press_without_editing_the_clip() {
    let mut h = Harness::new(1);
    let before = h.app.edit.clone();
    h.chord(Key::G, Modifiers::COMMAND, true);
    assert!(h.app.grouped());
    h.chord(Key::G, Modifiers::COMMAND, false);
    h.key(Key::G, true);
    assert!(!h.app.grouped());
    h.frame(vec![Event::Key {
        key: Key::G, physical_key: None, pressed: true, repeat: true, modifiers: Modifiers::NONE,
    }]);
    assert!(!h.app.grouped(), "holding g does not toggle again");
    h.key(Key::G, false);
    h.key(Key::G, true);
    assert!(h.app.grouped());
    assert_eq!(h.app.edit, before);
}

#[test]
fn arrow_keys_step_each_frame_without_waiting_for_the_decoder() {
    let times = [0, 166_667, 500_000, 1_333_333];
    let video = Samples::new(times.into_iter().map(|at| (at, 40_000, at == 0)).collect());
    let mut h = Harness::opened(info(0, None, None), Some(Index { video, audio: Vec::new() }));
    h.app.shown = Some((0, 166_667));
    h.key(Key::ArrowLeft, true);
    assert_eq!(h.app.pos, 0);

    h.key(Key::ArrowRight, true);
    assert_eq!(h.app.pos, times[1]);
    h.frame(vec![Event::Key {
        key: Key::ArrowRight, physical_key: None, pressed: true, repeat: true, modifiers: Modifiers::NONE,
    }; 2]);
    assert_eq!(h.app.pos, times[2], "a frame held longer is walked through a frame at a time");
    h.key(Key::ArrowRight, true);
    assert_eq!(h.app.pos, times[2] + 166_667, "not on to the next sample, 0.8 s later");
    h.key(Key::ArrowLeft, true);
    assert_eq!(h.app.pos, times[2]);
    h.key(Key::ArrowLeft, true);
    assert_eq!(h.app.pos, times[2] - 166_667);
    h.key(Key::ArrowLeft, true);
    assert_eq!(h.app.pos, times[1]);
    h.key(Key::ArrowLeft, true);
    assert_eq!(h.app.pos, 0);
}

#[test]
fn the_preview_decodes_at_fit_size_and_keeps_room_to_shrink_when_zoomed() {
    use super::preview::crisp;
    assert!(crisp(1.0, true) && crisp(1.0, false), "100 % stays 1:1");
    assert!(!crisp(0.5, true) && !crisp(0.5, false) && !crisp(1.5, false) && !crisp(1.999 - 0.01, false));
    assert!(!crisp(2.6, true), "fitting a small video up stays smooth");
    assert!(crisp(2.0, false) && crisp(8.0, false), "zooming in to 200 % and past shows pixels");
    let info = Info { duration: SECOND, size: (1920, 1080), fps: 60.0, codec: None, tracks: Vec::new(), clicks: None, keys: None, snap: None };
    assert_eq!(decode_size(&info, vec2(480.0, 270.0), true), (480, 270));
    assert_eq!(decode_size(&info, vec2(480.0, 270.0), false), (960, 540));
    assert_eq!(decode_size(&info, vec2(1200.0, 675.0), false), (1920, 1080));
    assert_eq!(decode_size(&info, vec2(3840.0, 2160.0), true), (1920, 1080));
}

fn clicks_harness() -> Harness {
    let at = |button, down: i64, up: Option<i64>, x: f32| Click { button, down, up, x, y: 300.5 };
    let clicks = vec![
        at(Button::Left, 5 * SECOND, Some(5 * SECOND + SECOND / 10), 400.5),
        at(Button::Right, 10 * SECOND, Some(12 * SECOND), 800.5),
        at(Button::Middle, 20 * SECOND, None, 1200.5),
    ];
    Harness::with_clicks(1, Some(Payload { version: 1, scale: 1.0, clicks }))
}

impl Harness {
    fn clicks(&self) -> Vec<Click> {
        self.app.edit.clicks.as_ref().map_or(Vec::new(), |c| c.list.clone())
    }

    fn timeline_x(&self) -> impl Fn(i64) -> f32 + use<> {
        let (left, right) = (self.rect_of("sound · muted tracks won't be in the file").left() + 6.0, self.rect_of("mute all").right() - 6.0);
        move |t| left + (right - left) * t as f32 / (42 * SECOND) as f32
    }

    fn double_click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![Event::PointerMoved(at), button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }
}

#[test]
fn the_clicks_lane_selects_moves_deletes_relabels_and_hides_with_undo() {
    let mut h = clicks_harness();
    assert!(h.has("3 clicks") && !h.has("· hidden, not exported"));
    let x_of = h.timeline_x();
    let y = h.at("3 clicks").y;
    let downs = |h: &Harness| h.clicks().iter().map(|c| c.down).collect::<Vec<_>>();

    h.click(pos2(x_of(5 * SECOND), y));
    assert_eq!((h.app.click_sel.clone(), h.app.pos, h.app.click_focus), (vec![0], 5 * SECOND, true));
    assert!(!h.app.preview_shapes().is_empty(), "the preview shows the click at the playhead");
    h.key(Key::Delete, true);
    assert_eq!(downs(&h), [10 * SECOND, 20 * SECOND]);
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert_eq!(downs(&h), [5 * SECOND, 10 * SECOND, 20 * SECOND]);

    let px = x_of(SECOND) - x_of(0);
    h.drag(pos2(x_of(10 * SECOND), y), pos2(x_of(10 * SECOND) + 4.0 * px, y));
    let moved = h.clicks()[1];
    assert!((moved.down - 14 * SECOND).abs() < SECOND / 10, "{}", moved.down);
    assert_eq!(math::snap(moved.down, 60.0), moved.down, "snapped to a frame");
    assert_eq!(moved.up, Some(moved.down + 2 * SECOND), "the release moves along");
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert_eq!(h.clicks()[1].down, 10 * SECOND);

    h.drag(pos2(x_of(13 * SECOND), y), pos2(x_of(4 * SECOND + SECOND / 2), y));
    let mut picked = h.app.click_sel.clone();
    picked.sort();
    assert_eq!(picked, [0, 1], "box select");
    h.key(Key::Delete, true);
    assert_eq!(downs(&h), [20 * SECOND]);
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();

    h.right_click(pos2(x_of(20 * SECOND), y));
    assert!(h.has("delete") && h.has("left click") && h.has("right click") && h.has("middle click"));
    h.click(h.at("left click"));
    assert_eq!(h.clicks()[2].button, Button::Left);
    assert!(!h.has("left click"));

    let burning = |h: &Harness| matches!(h.app.job(), Some(Job::Video(v)) if v.burn.is_some());
    assert!(burning(&h));
    h.click(h.at("3 clicks"));
    assert!(h.has("· hidden, not exported") && !burning(&h));
    assert!(h.app.preview_shapes().is_empty(), "hidden clicks aren't drawn");
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert!(burning(&h) && h.app.edit.clicks.as_ref().unwrap().shown);

    assert!(!h.has("large"));
    h.right_click(h.at("3 clicks"));
    assert!(h.has("click style") && h.has("large"));
    h.click(h.at("large"));
    let Some(Job::Video(v)) = h.app.job() else { panic!() };
    assert_eq!(v.burn.unwrap().style.radius, 42.0);
    h.click(pos2(10.0, 50.0));
    h.click(h.at("3 clicks"));
    assert!(!h.app.edit.clicks.as_ref().unwrap().shown && !burning(&h));
}

#[test]
fn clicks_move_on_the_preview_and_a_double_click_adds_one() {
    let mut h = clicks_harness();
    let x_of = h.timeline_x();
    let y = h.at("3 clicks").y;
    h.click(pos2(x_of(10 * SECOND), y));
    let (frame, scale) = (h.app.frame_rect, h.app.frame_rect.width() / 1920.0);
    let handle = frame.min + vec2(800.5, 300.5) * scale;
    h.drag(handle, handle + vec2(60.0, 30.0));
    let c = h.clicks()[1];
    assert!((c.x - (800.5 + 60.0 / scale)).abs() < 0.5 && (c.y - (300.5 + 30.0 / scale)).abs() < 0.5, "{c:?}");
    assert!(h.app.play == Play::Paused);
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert_eq!((h.clicks()[1].x, h.clicks()[1].y), (800.5, 300.5));

    h.click(pos2(x_of(10 * SECOND), y));
    h.double_click(frame.center());
    let list = h.clicks();
    assert_eq!(list.len(), 4);
    assert_eq!((list[3].down, list[3].button), (10 * SECOND, Button::Left));
    assert!((list[3].x - 960.0).abs() < 2.0 && (list[3].y - 540.0).abs() < 2.0, "{:?}", list[3]);
    assert!(h.app.play == Play::Paused, "adding doesn't start playback");
    assert_eq!(h.app.click_sel, [3]);
}

#[test]
fn files_without_clicks_get_no_lane() {
    let h = Harness::new(1);
    assert!(h.app.edit.clicks.is_none() && !h.texts.iter().any(|(t, _)| t.ends_with("clicks") || t == "show clicks"));
}

fn keys_harness() -> Harness {
    let txt = |s: &str| keys::KeyLabel::Text(s.into());
    let key = |at: i64, hold: Option<i64>, mods: keys::Mods, main: keys::KeyLabel| keys::Key { at, hold, mods, main };
    let list = vec![
        key(5 * SECOND, Some(5 * SECOND + SECOND / 10), keys::Mods::default(), txt("a")),
        key(10 * SECOND, Some(12 * SECOND), keys::Mods { ctrl: true, ..Default::default() }, txt("c")),
        key(20 * SECOND, None, keys::Mods::default(), keys::KeyLabel::Named(keys::Named::Enter)),
    ];
    Harness::with_keys(1, Some(keys::Payload { version: 1, scale: 1.0, keys: list }))
}

impl Harness {
    fn keys(&self) -> Vec<keys::Key> {
        self.app.edit.keys.as_ref().map_or(Vec::new(), |k| k.list.clone())
    }
}

#[test]
fn the_keys_lane_selects_moves_deletes_realigns_and_hides_with_undo() {
    let mut h = keys_harness();
    assert!(h.has("3 keys") && !h.has("· hidden, not exported"));
    let x_of = h.timeline_x();
    let y = h.at("3 keys").y;
    let ats = |h: &Harness| h.keys().iter().map(|k| k.at).collect::<Vec<_>>();

    h.click(pos2(x_of(5 * SECOND), y));
    assert_eq!((h.app.key_sel.clone(), h.app.pos, h.app.key_focus), (vec![0], 5 * SECOND, true));
    assert!(!h.app.preview_pills(&h.ctx).is_empty(), "the preview shows the key at the playhead");
    h.key(Key::Delete, true);
    assert_eq!(ats(&h), [10 * SECOND, 20 * SECOND]);
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert_eq!(ats(&h), [5 * SECOND, 10 * SECOND, 20 * SECOND]);

    let px = x_of(SECOND) - x_of(0);
    h.drag(pos2(x_of(10 * SECOND), y), pos2(x_of(10 * SECOND) + 4.0 * px, y));
    let moved = h.keys()[1].clone();
    assert!((moved.at - 14 * SECOND).abs() < SECOND / 10, "{}", moved.at);
    assert_eq!(math::snap(moved.at, 60.0), moved.at, "snapped to a frame");
    assert_eq!(moved.hold, Some(moved.at + 2 * SECOND), "the release moves along");
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert_eq!(h.keys()[1].at, 10 * SECOND);

    h.drag(pos2(x_of(13 * SECOND), y), pos2(x_of(4 * SECOND + SECOND / 2), y));
    let mut picked = h.app.key_sel.clone();
    picked.sort();
    assert_eq!(picked, [0, 1], "box select");
    h.key(Key::Delete, true);
    assert_eq!(ats(&h), [20 * SECOND]);
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();

    h.right_click(pos2(x_of(20 * SECOND), y));
    assert!(h.has("delete") && h.has("align left") && h.has("align centre") && h.has("align right"));
    h.click(h.at("align left"));
    assert_eq!(h.app.saved.export.keys.pos, keys::Position::Left);
    assert!(!h.has("align left"), "the menu closes");

    let burning = |h: &Harness| matches!(h.app.job(), Some(Job::Video(v)) if v.keys.is_some());
    assert!(burning(&h));
    h.click(h.at("3 keys"));
    assert!(h.has("· hidden, not exported") && !burning(&h));
    assert!(h.app.preview_pills(&h.ctx).is_empty(), "hidden keys aren't drawn");
    h.chord(Key::Z, Modifiers::COMMAND, true);
    h.settle();
    assert!(burning(&h) && h.app.edit.keys.as_ref().unwrap().shown);

    assert!(!h.has("large"));
    h.right_click(h.at("3 keys"));
    assert!(h.has("keystroke style") && h.has("large"));
    h.click(h.at("large"));
    let Some(Job::Video(v)) = h.app.job() else { panic!() };
    assert!((v.keys.unwrap().style.radius - 6.0 * KeySize::Large.factor()).abs() < 0.001, "the size reaches the burn");
    h.click(pos2(10.0, 50.0));
    h.click(h.at("3 keys"));
    assert!(!h.app.edit.keys.as_ref().unwrap().shown && !burning(&h));
}

#[test]
fn files_without_keys_get_no_lane() {
    let h = Harness::new(1);
    let chip = h.texts.iter().any(|(t, _)| t.ends_with("keys") && t.chars().next().is_some_and(|c| c.is_ascii_digit()));
    assert!(h.app.edit.keys.is_none() && !h.has("show keys") && !chip);
}

impl Harness {
    fn volumes(&self) -> Vec<u16> {
        self.app.edit.lanes.iter().map(|l| l.volume).collect()
    }

    fn hover(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.settle();
    }

    fn wheel(&mut self, at: Pos2, notches: f32) {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, notches),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at), wheel]);
        self.settle();
    }

    fn undo(&mut self) {
        self.chord(Key::Z, Modifiers::COMMAND, true);
        self.settle();
    }
}

#[test]
fn a_lanes_volume_shows_off_100_and_moves_by_wheel_drag_and_slider_one_undo_each() {
    let mut h = Harness::new(2);
    assert!(!h.has("100%"), "at 100 % the volume stays out of sight");
    let name = h.at("spotifast.exe");
    h.hover(name);
    assert!(h.has("100%"), "pointing at the lane's head shows it");

    h.wheel(name, 2.0);
    assert_eq!(h.volumes(), [100, 110]);
    let Some(Job::Video(v)) = h.app.job() else { panic!() };
    assert_eq!(v.tracks.iter().map(|t| v.copies(t)).collect::<Vec<_>>(), [true, false], "only the louder track is encoded again");
    h.hover(pos2(20.0, 20.0));
    assert!(h.has("110%") && !h.has("100%"), "off 100 % it stays shown");
    h.undo();
    assert_eq!(h.volumes(), [100, 100], "two notches, one undo");

    h.hover(name);
    let pill = h.at("100%");
    h.drag(pill, pill + vec2(50.0, 0.0));
    assert!((140..=150).contains(&h.volumes()[1]), "{:?}", h.volumes());
    h.undo();
    assert_eq!(h.volumes(), [100, 100]);

    h.hover(name);
    h.click(h.at("100%"));
    let label = h.texts.iter().rev().find(|(t, _)| t == "100%").map(|(_, r)| *r).unwrap();
    let right = label.right() + 14.0;
    let (left, end) = (right - 240.0 + 16.0, right - 60.0);
    h.click(pos2(left + (end - left) * 0.25, label.center().y));
    assert_eq!(h.volumes(), [100, 50]);
    assert_eq!(h.texts.iter().filter(|(t, _)| t == "50%").count(), 2, "the pill and the slider");
    h.double_click(h.at("50%"));
    assert_eq!(h.volumes(), [100, 100]);
    assert!(h.app.volume_pop.is_none());
    h.undo();
    assert_eq!(h.volumes(), [100, 50]);
}

#[test]
fn editor_track_defaults_match_names_not_lane_order() {
    let mut info = info(2, None, None);
    info.tracks.swap(0, 1);
    info.tracks[1].name = "DESKTOP".into();
    let mut saved = Saved::default();
    saved.track_volumes = std::collections::BTreeMap::from([("desktop".into(), 0), ("spotifast.exe".into(), 70)]);
    let opened = Opened { path: PathBuf::new(), info: Ok(info), index: None };
    let app = ClipApp::new(Some(opened), 60, AfterTrim::KeepBoth, String::new(), saved, [0; 3]);
    let Some(Job::Video(job)) = app.job() else { panic!() };
    assert_eq!(job.tracks.iter().map(|t| (t.name.as_str(), t.volume)).collect::<Vec<_>>(), [("spotifast.exe", 70), ("DESKTOP", 0)]);
    assert!(app.edit.lanes.iter().all(|lane| !lane.muted));
}

#[test]
fn ungrouped_audio_splits_reuse_lane_controls_and_survive_regrouping() {
    let mut h = Harness::new(2);
    let x = h.timeline_x();
    let name = "spotifast.exe";
    let y = h.at(name).y;
    let middle = pos2(x(16 * SECOND), y);
    h.click(middle);
    h.key(Key::S, true);
    assert_eq!(h.app.edit.segments.len(), 2, "grouped audio clicks still target the linked clip");
    h.key(Key::S, false);
    h.undo();

    h.right_click(h.at(name));
    h.click(h.at("ungroup all tracks"));
    assert!(!h.app.grouped());
    for at in [12, 20] {
        h.click(pos2(x(at * SECOND), y));
        h.key(Key::S, true);
        h.key(Key::S, false);
    }
    h.click(middle);
    h.wheel(middle, -2.0);
    assert_eq!(h.volumes(), [100, 100]);
    assert_eq!(h.app.edit.lanes[1].piece_mix(16 * SECOND), (90, false));
    h.key(Key::Delete, true);
    assert_eq!(h.app.edit.lanes[1].piece_mix(16 * SECOND), (90, true));
    h.right_click(middle);
    assert_eq!(h.app.edit.lanes[1].piece_mix(16 * SECOND), (90, false));
    h.key(Key::Backspace, true);

    h.right_click(h.at(name));
    h.click(h.at("group all tracks"));
    assert!(h.app.grouped());
    let Some(Job::Video(job)) = h.app.job() else { panic!() };
    assert_eq!(job.pieces.iter().map(|piece| piece.len()).sum::<i64>(), 42 * SECOND);
    assert!(job.tracks[0].gains.is_empty());
    let [gain] = &*job.tracks[1].gains else { panic!("expected one edited audio piece") };
    assert_eq!((gain.volume, gain.muted), (90, true));
    assert!((gain.range.start - 12 * SECOND).abs() < SECOND / 10);
    assert!((gain.range.end - 20 * SECOND).abs() < SECOND / 10);
    h.undo();
    assert_eq!(h.app.edit.lanes[1].piece_mix(16 * SECOND), (90, false));

    h.right_click(h.at(name));
    h.click(h.at("ungroup all tracks"));
    let seam = pos2(x(12 * SECOND), y);
    h.right_click(seam);
    assert_eq!(h.app.edit.lanes[1].cuts.len(), 2, "different gains cannot merge by accident");
    h.click(middle);
    h.wheel(middle, 2.0);
    h.right_click(seam);
    let [cut] = &*h.app.edit.lanes[1].cuts else { panic!("the first seam should be gone") };
    assert!((*cut - 20 * SECOND).abs() < SECOND / 10);
}

impl Harness {
    /// The last text drawn as `text`: the export panel's lines come after its rows.
    fn at_last(&self, text: &str) -> Pos2 {
        self.texts.iter().rev().find(|(t, _)| t == text).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no {text:?}"))
    }

    /// Frames until the file being read is opened (or isn't).
    fn opened_by_now(&mut self) {
        for _ in 0..500 {
            if self.app.opening.is_none() {
                return self.settle();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.frame(Vec::new());
        }
        panic!("still opening");
    }
}

fn file(name: &str, tracks: usize) -> Opened {
    Opened { path: PathBuf::from(format!("C:/nowhere/{name}")), info: Ok(info(tracks, None, None)), index: None }
}

#[test]
fn without_a_file_the_editor_offers_a_drop_zone_and_tells_videos_apart() {
    let mut h = Harness::start(None);
    assert!(h.has("drop a video or project") && h.has("mp4 · mov · m4v · mkv · glint") && h.has("open file…"));
    assert!(!h.has("export") && !h.has("save"), "no panel without a file");

    h.hovered = vec![PathBuf::from("C:/clips/run.mkv")];
    h.settle();
    assert!(h.has("drop to open") && h.has("run.mkv") && !h.has("open file…"));
    h.hovered = vec![PathBuf::from("C:/clips/notes.txt")];
    h.settle();
    assert!(h.has("not a video") && h.has("notes.txt"));
    h.hovered.clear();
    h.dropped = vec![PathBuf::from("C:/clips/notes.txt")];
    h.settle();
    assert!(h.has("opens mp4, mov, m4v, mkv and .glint projects") && h.app.opening.is_none());
    assert!(h.has("drop a video or project"));
}

#[test]
fn projects_share_the_save_menu_and_open_even_over_the_timeline() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let more = h.ctx.read_response(Id::unique("clip-more")).unwrap().rect;
    h.click(more.center());
    assert!(h.has("save as…") && h.has("save project…") && h.has("copy file"));
    h.click(more.center());

    let over = h.at("+ add empty track");
    h.frame(vec![Event::PointerMoved(over)]);
    let path = PathBuf::from("C:/nowhere/missing.glint");
    h.hovered = vec![path.clone()];
    h.settle();
    assert!(h.has("drop to open") && !h.has("drop to add it on a track of its own"));

    h.hovered.clear();
    h.dropped = vec![path];
    h.frame(Vec::new());
    h.opened_by_now();

    assert!(h.starts("can't open missing.glint").is_some());
    assert!(h.has("video 1") && h.has("video 2"));
    assert!(h.app.adding.is_none());
}

#[test]
fn another_file_opens_in_place_and_unsaved_edits_stay_a_click_away() {
    let mut h = Harness::start(None);
    let ctx = h.ctx.clone();
    h.app.swap_in(&ctx, file("a.mp4", 1), None);
    h.settle();
    assert!(h.app.start.is_none() && h.has("a.mp4") && h.has("export"));
    assert!(h.app.toast.is_none() && h.app.previous.is_none(), "the start screen had nothing to keep");

    h.app.change(|e| e.add_marker(SECOND, 1));
    h.app.saved.export.exact_start = true;
    h.app.swap_in(&ctx, file("b.mp4", 2), None);
    assert!(!h.app.saved.export.exact_start);
    h.settle();
    assert!(h.has("b.mp4") && h.has("a.mp4: edits kept · ") && h.has("back"));
    assert_eq!(h.app.edit.lanes.len(), 2, "b.mp4's own timeline");
    let (path, kept) = h.app.previous.clone().unwrap();
    assert_eq!((path, kept.markers.clone()), (PathBuf::from("C:/nowhere/a.mp4"), vec![SECOND]));

    // "back" reads a.mp4 again; one that can't be read leaves what's open alone
    h.click(h.at("back"));
    assert!(h.app.previous.is_none());
    h.opened_by_now();
    assert!(h.starts("can't open a.mp4: ").is_some() && h.has("b.mp4"));

    // read, its edits go back on
    h.app.swap_in(&ctx, file("a.mp4", 1), Some(kept));
    h.settle();
    assert_eq!(h.app.edit.markers, [SECOND]);
    assert!(h.app.previous.is_none(), "b.mp4 had no edits to keep");
}

#[test]
fn a_file_held_over_an_open_clip_shows_where_it_goes() {
    let mut h = Harness::new(1);
    assert!(!h.has("drop to open"));
    h.hovered = vec![PathBuf::from("C:/clips/next.mp4")];
    h.settle();
    assert!(h.has("drop to open") && h.has("next.mp4"));
    h.hovered.clear();
    h.settle();
    assert!(!h.has("drop to open"));
    h.dropped = vec![PathBuf::from("C:/nowhere/glint_2026-10-21_04-36.mp4")];
    h.settle();
    assert!(h.app.opening.is_none(), "the file that's open stays as it is");
}

#[test]
fn a_video_held_over_the_timeline_is_added_instead_of_opened() {
    let mut h = Harness::new(1);
    let over = h.at("+ add empty track");
    h.frame(vec![Event::PointerMoved(over)]);
    h.hovered = vec![PathBuf::from("C:/clips/next.mp4")];
    h.settle();
    assert!(h.has("drop to add it on a track of its own") && !h.has("drop to open"));
    h.hovered.clear();
    h.dropped = vec![PathBuf::from("C:/clips/next.mp4")];
    h.settle();
    assert!(h.app.adding.is_some() || h.app.toast.is_some(), "it's being added, not opened");
    assert!(h.app.opening.is_none());
}

#[test]
fn the_saved_export_drags_only_from_its_card_and_only_after_moving() {
    let mut h = Harness::new(1);
    let output = std::env::temp_dir().join(format!("glint-missing-{}", std::process::id())).join("edited clip.mp4");
    h.app.finish_export(output.clone(), Then::Nothing, Some(1_000_000), Some(2_000_000));
    h.settle();
    let file = h.at("edited clip.mp4");
    let link = h.ctx.read_response(egui::Id::unique(share::LINK_ID)).unwrap().rect.center();
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    assert!(h.has("1.0 MB (−50%) · drag to share · click to copy"));

    h.frame(vec![Event::PointerMoved(link), button(link, true)]);
    h.frame(vec![Event::PointerMoved(file)]);
    h.frame(vec![button(file, false)]);
    assert!(matches!(&h.app.toast, Some(Toast { note: Note::Saved, .. })));

    h.frame(vec![Event::PointerMoved(file), button(file, true)]);
    h.time += 10.0;
    h.frame(vec![Event::PointerMoved(file + vec2(0.5, 0.0))]);
    assert!(h.has("edited clip.mp4"), "a hold isn't a drag and keeps the card alive");

    let dx = (glint_shell::drag::threshold().0 + 1) as f32 / h.ctx.pixels_per_point();
    h.frame(vec![Event::PointerMoved(file + vec2(dx, 0.0))]);
    let note = h.app.toast.as_ref().map(|t| &t.note);
    assert!(matches!(note, Some(Note::Failed(err)) if err.contains(&*output.to_string_lossy())), "the drag checks the finished export, not the input");
    assert!(h.app.task.is_none() && h.app.upload.is_none());
}

#[test]
fn the_saved_export_remains_shareable_after_idle_and_is_scoped_to_the_open_clip() {
    let mut h = Harness::new(1);
    let missing = std::env::temp_dir().join(format!("glint-last-export-{}", std::process::id()));
    let first = missing.join("first.mp4");
    let second = missing.join("second.gif");
    let tile_id = egui::Id::unique(share::LAST_ID);
    h.app.finish_export(first.clone(), Then::Nothing, Some(1_599_000), Some(1_600_000));
    h.settle();
    assert!(h.has("1.6 MB · drag to share · click to copy"));
    assert!(h.ctx.read_response(tile_id).is_none());

    h.time += 8.0;
    h.settle();
    let tile = h.ctx.read_response(tile_id).unwrap().rect;
    assert!(tile.right() < h.app.save_rect.left());
    assert!(!h.has("first.mp4"));
    h.time += 120.0;
    h.click(tile.center());
    assert!(matches!(&h.app.toast, Some(Toast { note: Note::Failed(e), .. }) if e.contains(&*first.to_string_lossy())));
    assert!(h.app.task.is_none(), "a missing export isn't regenerated");

    h.app.finish_export(second.clone(), Then::Nothing, Some(420_000), None);
    h.settle();
    h.app.toast(Note::Info("cancelled, nothing was saved".into()));
    h.settle();
    let tile = h.ctx.read_response(tile_id).unwrap().rect;
    h.click(tile.center());
    assert!(matches!(&h.app.toast, Some(Toast { note: Note::Failed(e), .. }) if e.contains(&*second.to_string_lossy())));

    h.app.swap_in(&h.ctx, file("another.mp4", 1), None);
    h.settle();
    assert!(h.ctx.read_response(tile_id).is_none());
}

#[test]
fn the_panel_distinguishes_whole_file_copy_remux_and_full_encode() {
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    assert!(h.has("copy · whole file") && h.has("copy · 1 track"));
    assert!(h.starts("starts ").is_none(), "the whole file starts on its first keyframe");
    let frame = h.app.frame_len();
    h.app.change(|e| {
        e.range.set_start(3 * SECOND, frame);
        true
    });
    h.settle();
    assert!(h.has("starts 1.0 s early at the prior keyframe"));
    assert!(h.has("0:40 · mp4") && h.has("copy · remux"));
    h.click(h.at("re-encode for an exact start"));
    assert!(h.app.saved.export.exact_start);
    assert!(h.has("full re-encode") && h.has("0:39 · mp4"));
    assert!(h.has("copy · 1 track") && h.starts("starts ").is_none());
    h.click(h.at("allow early start"));
    assert!(!h.app.saved.export.exact_start && h.has("copy · remux"));

    h.app.saved.export.height = Some(720);
    h.settle();
    assert!(h.has("full re-encode") && !h.has("copy · remux"));
    h.click(h.at_last("720p"));
    assert_eq!(h.app.saved.export.height, None);
    assert!(h.has("copy · remux"));

    h.app.saved.export.fps = Some(30);
    h.app.change(|e| {
        e.crop = Some(Crop { x: 0, y: 0, w: 960, h: 540 });
        true
    });
    h.settle();
    assert!(h.has("cropped") && h.has("30 fps"));
    h.click(h.at_last("cropped"));
    assert!(h.app.edit.crop.is_none() && h.has("30 fps") && !h.has("cropped"));
    h.click(h.at_last("30 fps"));
    assert!(h.app.saved.export.fps.is_none() && h.has("copy · remux"));
}

#[test]
fn a_smart_cut_shows_both_durations_and_exact_audio() {
    let mut h = Harness::opened(Info { snap: None, ..info(1, None, None) }, Some(index(1)));
    fn cut(h: &mut Harness, start: i64, end: i64) {
        let frame = h.app.frame_len();
        h.app.change(|e| {
            e.range.set_end(end, 42 * SECOND, frame);
            e.range.set_start(start, frame);
            true
        });
        h.settle();
    }
    cut(&mut h, 36 * SECOND / 10, 20 * SECOND);
    assert!(h.has("smart cut") && h.has("0.4 s re-encoded · 16.0 s copied"), "the next keyframe is at 4 s");
    assert!(h.starts("starts ").is_none(), "it starts on the frame");
    assert!(h.has("0:16.4 · mp4") && h.has("re-encode · exact cut"));
    cut(&mut h, 4 * SECOND, 20 * SECOND);
    assert!(h.has("copy · remux") && h.has("copy · 1 track"));
    cut(&mut h, 9 * SECOND / 2, 11 * SECOND / 2);
    assert!(h.has("full re-encode") && h.has("no keyframe inside the cut") && !h.has("smart cut"));
}

#[test]
fn audio_edits_do_not_force_a_video_encode() {
    let mut h = Harness::opened(info(2, None, None), Some(index(2)));
    h.click(h.at("mix down"));
    assert!(h.has("copy · remux") && h.has("re-encode · mix down"));
    h.click(h.at("keep tracks separate"));
    assert!(!h.app.saved.export.combine && h.has("copy · 2 tracks"));

    h.app.change(|edit| edit.set_volume(1, 50));
    h.settle();
    assert!(h.has("copy · remux") && h.has("copy 1 · re-encode 1"));
}

#[test]
fn the_summary_reacts_to_the_size_limit_and_gif_format() {
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    h.app.saved.export.set_target(Some(200));
    h.settle();
    assert!(h.has("already fits under 200 MB") && h.has("copy · whole file"));

    h.app.saved.export.set_target(Some(10));
    h.settle();
    assert!(h.has("full re-encode") && h.starts("already fits").is_none());
    h.click(h.at_last("≤ 10 MB"));
    assert!(h.app.saved.export.target_mb.is_none() && h.has("copy · whole file"));

    h.click(h.at("gif"));
    assert!(h.has("none · gif") && h.has("full re-encode"));
    h.click(h.at("switch to video"));
    assert!(h.has("copy · whole file") && h.has("copy · 1 track"));
}

#[test]
fn drawn_in_clicks_are_the_reason_and_a_click_hides_them() {
    let down = 5 * SECOND;
    let clicks = vec![Click { button: Button::Left, down, up: Some(down + SECOND / 10), x: 10.0, y: 10.0 }];
    let mut h = Harness::opened(info(1, Some(Payload { version: 1, scale: 1.0, clicks }), None), Some(index(1)));
    assert!(h.has("full re-encode") && h.has("clicks drawn in"));
    h.click(h.at_last("clicks drawn in"));
    assert!(h.app.edit.clicks.as_ref().is_some_and(|c| !c.shown) && h.has("copy · remux"));
    let without = Harness::opened(info(1, None, None), None);
    assert!(without.has("can't copy this file"), "no sample index, no copy");
}

// ---- several videos ------------------------------------------------------------------------------

impl Harness {
    /// Adds `name` (`secs` long, `tracks` sound tracks) as "+ add video" would once it's read.
    fn add_video(&mut self, name: &str, secs: i64, tracks: usize) {
        self.queue_video(name, secs, tracks);
        self.settle();
    }

    fn queue_video(&mut self, name: &str, secs: i64, tracks: usize) {
        let mut i = info(tracks, None, None);
        i.duration = secs * SECOND;
        let opened = Opened { path: PathBuf::from(format!("C:/nowhere/{name}")), info: Ok(i), index: Some(index(tracks)) };
        let thread = std::thread::spawn(move || opened);
        while !thread.is_finished() {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.app.adding = Some(tracks::Adding { thread, sound_at: None });
    }

    fn redo(&mut self) {
        self.chord(Key::Y, Modifiers::COMMAND, true);
        self.settle();
    }

    /// The width of the smallest box drawn under a clip's name in the strip: its block.
    fn block_width(&self, text: &str) -> f32 {
        let at = self.block(text);
        self.rects.iter().filter(|(r, _)| r.contains(at)).map(|(r, _)| r.width()).fold(f32::MAX, f32::min)
    }

    /// A clip's block in the strip: the last `text` drawn (the file row above shows the open one's).
    fn block(&self, text: &str) -> Pos2 {
        self.texts.iter().rev().find(|(t, _)| t == text).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no {text:?}"))
    }
}

const FIRST: &str = "glint_2026-10-21_04-36.mp4";

#[test]
fn a_project_reports_its_own_audio_mix_and_recovers_from_an_unsupported_gif() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at("mix down"));
    assert!(h.has("full re-encode") && h.has("re-encode · mix down"));
    h.click(h.at("keep tracks separate"));
    assert!(h.has("re-encode · 2 tracks"));

    h.click(h.at("gif"));
    assert!(h.has("can't save") && h.starts("a gif takes one video").is_some());
    h.click(h.at("switch to video"));
    assert!(h.has("0:52 · mp4") && !h.has("can't save"));
}

#[test]
fn wrapped_reasons_stay_above_save_and_can_each_be_reversed() {
    let mut h = Harness::new(2);
    h.app.saved.export.set_kbps(Some(4_000));
    h.app.saved.export.height = Some(360);
    h.app.saved.export.fps = Some(24);
    h.app.saved.export.combine = true;
    h.app.change(|edit| {
        edit.crop = Some(Crop { x: 0, y: 0, w: 960, h: 540 });

        true
    });
    h.settle();

    let save = h.app.save_rect;
    let width = save.expand(0.5).x_range();
    for label in ["cropped", "360p", "24 fps", "custom bitrate", "can't copy this file", "keep tracks separate"] {
        let (_, bounds) = h.texts.iter().rev().find(|(text, _)| text == label).unwrap();

        assert!(
            width.contains(bounds.left()) && width.contains(bounds.right()) && bounds.bottom() < save.top(),
            "{label} at {bounds:?} must fit above save at {save:?}",
        );
    }
    h.click(h.at_last("custom bitrate"));
    assert_eq!(h.app.saved.export.kbps, None);
    h.click(h.at_last("cropped"));
    assert!(h.app.edit.crop.is_none());
    assert_eq!(h.app.save_rect, save);
}

#[test]
fn a_second_video_gets_a_track_and_clips_switch_move_and_undo_in_order() {
    let mut h = Harness::new(2);
    assert!(h.has(tracks::ADD_VIDEO), "the timeline offers another video");
    assert!(!h.has("video 1"), "one video has no strip");

    h.add_video("second.mp4", 10, 1);
    assert!(h.app.multi());
    assert!(h.has("video 1") && h.has("video 2"));
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"), "the new clip opens in the editor");
    assert_eq!(h.lanes(), ["desktop"]);
    assert!(h.has("0:52 · mp4") && h.starts("2 videos · ").is_some(), "the panel sums both: {:?}", h.starts("0:5"));
    assert!(h.has("mix down"), "both project tracks can be mixed even with the one-track clip selected");

    // clicking the first clip in the strip edits it, its edit as it was
    h.click(h.block(FIRST));
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));
    assert_eq!(h.lanes(), ["desktop", "spotifast.exe"]);
    h.click(h.at("+ add empty track"));
    assert_eq!(h.lanes(), ["desktop", "spotifast.exe", "empty"]);

    // drag the second clip up onto the first's track: it lands after it, and its own track goes
    let from = h.block("second.mp4");
    h.shift_drag(from, pos2(from.x + 10.0, h.at("video 1").y));
    assert!(!h.has("video 2"), "the emptied track is gone");
    assert!(h.app.multi());

    // undo walks back through both histories in the order things happened
    h.undo();
    assert!(h.has("video 2"), "the move is undone first");
    assert_eq!(h.lanes(), ["desktop", "spotifast.exe", "empty"]);
    h.undo();
    assert_eq!(h.lanes(), ["desktop", "spotifast.exe"], "then the first clip's own edit");
    h.undo();
    assert!(!h.app.multi() && !h.has("second.mp4"), "then adding the video: one clip again, on its timeline");
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));

    h.redo();
    assert!(h.app.multi() && h.has("video 2"));
    h.redo();
    assert_eq!(h.lanes(), ["desktop", "spotifast.exe", "empty"]);
    h.redo();
    assert!(!h.has("video 2"));
}

#[test]
fn right_click_removes_a_clip_and_the_editor_moves_to_one_that_is_left() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.right_click(h.block("second.mp4"));
    assert!(!h.app.multi() && !h.has("second.mp4"), "one clip left");
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));
    h.undo();
    assert!(h.app.multi() && h.has("second.mp4"));
}

#[test]
fn hiding_and_raising_tracks_are_undo_steps() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at("▲"));
    let state = h.app.project.as_ref().unwrap();
    let top = state.project_for_tests().tracks[0].clips[0].source;
    assert_eq!(top, 1, "the second video's track is on top now");
    h.undo();
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests().tracks[0].clips[0].source, 0);
}

#[test]
fn trimming_the_clip_in_the_editor_resizes_its_block_at_once() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let wide = h.block_width("second.mp4");
    h.app.change(|e| {
        e.range.end = 5 * SECOND;
        true
    });
    h.settle();
    let narrow = h.block_width("second.mp4");
    let state = h.app.project.as_ref().unwrap();
    let len = state.project_for_tests().clips().map(|(_, c)| c.len()).max().unwrap();
    assert_eq!(len, 42 * SECOND, "the first clip is the longest; the second is 5 s now");
    assert!(narrow < wide, "{narrow} < {wide}");
}

impl Harness {
    /// The strip's view of the project: none while it shows all of it.
    fn strip_view(&self) -> Option<(i64, i64)> {
        self.app.project.as_ref().unwrap().view_for_tests()
    }

    /// The left and right x of a clip's block in the strip.
    fn block_edges(&self, text: &str) -> (f32, f32) {
        let at = self.block(text);
        let r = self.rects.iter().filter(|(r, _)| r.contains(at)).map(|(r, _)| *r).min_by(|a, b| a.width().total_cmp(&b.width())).unwrap();
        (r.left(), r.right())
    }
}

#[test]
fn the_wheel_zooms_the_strip_around_the_pointer_and_shift_scrolls_it() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    assert_eq!(h.strip_view(), None, "it opens showing everything");
    let over = h.block("second.mp4");
    h.wheel(over, 3.0);
    let (start, span) = h.strip_view().expect("zoomed in");
    assert!(span < 52 * SECOND && start > 0, "{start} {span}");
    // shift+wheel scrolls without zooming
    let shift = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::SHIFT,
    };
    h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(over), shift]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h.settle();
    let (later, same) = h.strip_view().unwrap();
    assert_eq!(same, span);
    assert_ne!(later, start);
    // and "fit" goes back to all of it
    h.click(h.at(tracks::FIT));
    assert_eq!(h.strip_view(), None);
}

impl Harness {
    fn strip_head(&self) -> f32 {
        let ruler = self.widget("clip-strip-ruler");
        self.lines.iter()
            .find(|[a, b]| a.x == b.x && (a.y - (ruler.bottom() - 8.0)).abs() < 1.0 && b.y > ruler.bottom() + 10.0)
            .expect("playhead from ruler across clip")[0].x
    }
}

#[test]
fn playback_from_either_trimmed_end_glides_into_the_running_clock() {
    for leading in [true, false] {
        let mut h = Harness::new(1);
        h.app.strip_single = true;
        h.settle();
        let key = h.app.project.as_ref().unwrap().current_for_tests();
        let block = h.widget(("clip-block", key));
        let edge = if leading { block.left() + 2.0 } else { block.right() - 2.0 };
        let fraction = if leading { 0.25 } else { 0.75 };
        h.drag(pos2(edge, block.center().y), pos2(block.left() + block.width() * fraction, block.center().y));
        let kept = h.widget(("clip-block", key));
        let x = if leading { kept.left() - 30.0 } else { kept.right() + 30.0 };
        h.click(pos2(x, kept.center().y));
        assert!((h.strip_head() - x).abs() < 1.0);
        let start = h.app.edit.range.start;
        h.key(Key::Space, true);
        h.key(Key::Space, false);
        assert!(h.app.play == Play::Starting && h.app.pos == start);
        h.app.play = Play::Running { at: Instant::now(), from: 0 };
        h.app.pos += SECOND / 60;
        h.frame(Vec::new());
        if widgets::motion() {
            assert!(if leading { x < h.strip_head() && h.strip_head() < kept.left() } else { kept.left() < h.strip_head() && h.strip_head() < x });
        } else {
            assert!((h.strip_head() - kept.left()).abs() < 1.0);
        }
        h.time += glint_core::clip::glide::GLIDE_SECS;
        h.app.pos = start + SECOND / 8;
        h.frame(Vec::new());
        let expected = kept.left() + kept.width() * (SECOND / 8) as f32 / h.project_clip(0).len() as f32;
        assert!((h.strip_head() - expected).abs() < 0.5);
    }
}

#[test]
fn a_subframe_jump_to_the_trimmed_start_glides_when_zoomed_in() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let block = h.widget(("clip-block", key));
    h.drag(pos2(block.left() + 2.0, block.center().y), block.center());
    let kept = h.widget(("clip-block", key));
    h.wheel(kept.left_center(), 50.0);
    let (left, span) = h.strip_view().unwrap();
    let ruler = h.widget("clip-strip-ruler");
    let x = |t| ruler.left() + (t - left) as f32 * ruler.width() / span as f32;
    let start = h.project_clip(0).at;
    let before = start - SECOND / 100;
    assert!(start - before < h.app.frame_len() && x(start) - x(before) > 10.0);
    h.click(pos2(x(before), ruler.center().y));
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    assert_eq!(h.app.pos, h.app.edit.range.start);
    h.frame(Vec::new());
    if widgets::motion() {
        assert!(x(before) < h.strip_head() && h.strip_head() < x(start));
    }
    h.settle();
    assert!((h.strip_head() - x(start)).abs() < 1.0);
}

#[test]
fn playback_out_of_a_zoomed_trimmed_end_pans_with_the_playhead() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let block = h.widget(("clip-block", key));
    h.drag(pos2(block.left() + 2.0, block.center().y), block.center());
    h.wheel(pos2(block.left() + 4.0, block.center().y), 24.0);
    let (left, span) = h.strip_view().unwrap();
    let kept = h.project_clip(0).at;
    assert!(left + span < kept);
    h.click(block.center());
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    h.app.play = Play::Running { at: Instant::now(), from: 0 };
    let ruler = h.widget("clip-strip-ruler");
    for frame in 1..=9 {
        h.app.pos += 16 * SECOND / 1000;
        h.frame(Vec::new());
        assert!(ruler.x_range().contains(h.strip_head()));
        if frame == 1 {
            let (during, width) = h.strip_view().unwrap();
            assert_eq!(width, span);
            if widgets::motion() {
                assert!(left < during && during < kept - span / 10);
            } else {
                assert!((h.strip_head() - (ruler.left() + ruler.width() / 10.0)).abs() < 1.0);
            }
        }
    }

    let (start, width) = h.strip_view().unwrap();
    let clock = h.project_clip(0).project_at(h.app.pos);
    let expected = ruler.left() + (clock - start) as f32 * ruler.width() / width as f32;
    assert!((h.strip_head() - expected).abs() < 1.0);
    if widgets::motion() {
        assert!((h.strip_head() - (ruler.left() + ruler.width() / 10.0)).abs() < 0.1 * ruler.width());
    }
}

#[test]
fn a_strip_click_seeks_at_once_but_only_the_drawn_playhead_glides() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let ruler = h.widget("clip-strip-ruler");
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let block = h.widget(("clip-block", key));
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let at = |fraction| pos2(block.left() + fraction * block.width(), block.center().y);
    let from = at(0.25);
    let to = at(0.75);
    h.click(from);
    assert!((h.strip_head() - from.x).abs() < 1.0);
    h.frame(vec![Event::PointerMoved(to), button(to, true)]);
    h.frame(vec![button(to, false)]);
    assert!((h.app.pos - 42 * SECOND * 3 / 4).abs() < SECOND / 10);
    h.frame(Vec::new());
    if widgets::motion() {
        assert!(from.x < h.strip_head() && h.strip_head() < to.x);
    } else {
        assert!((h.strip_head() - to.x).abs() < 1.0);
    }
    h.time += glint_core::clip::glide::GLIDE_SECS;
    h.frame(Vec::new());
    assert!((h.strip_head() - to.x).abs() < 1.0);

    let back = pos2(from.x, ruler.center().y);
    h.frame(vec![Event::PointerMoved(back), button(back, true)]);
    h.frame(vec![button(back, false)]);
    h.frame(Vec::new());
    if widgets::motion() {
        assert!(from.x < h.strip_head() && h.strip_head() < to.x);
    }
    let drag = at(0.9);
    h.frame(vec![Event::PointerMoved(from), button(from, true)]);
    h.frame(vec![Event::PointerMoved(drag)]);
    h.frame(Vec::new());
    assert!((h.strip_head() - drag.x).abs() < 1.0, "scrubbing interrupts the glide");
    h.frame(vec![button(drag, false)]);
}

#[test]
fn the_ruler_moves_the_playhead_across_clips() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.block(FIRST));
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));
    // the ruler is just above the first track, over the second clip's block
    let (left, right) = h.block_edges("second.mp4");
    let y = h.at("video 1").y - 30.0;
    h.click(pos2((left + right) / 2.0, y));
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"), "the playhead went into the second clip");
    assert!(h.app.pos > 3 * SECOND && h.app.pos < 7 * SECOND, "{}", h.app.pos);
}

#[test]
fn dragging_a_clips_edge_trims_it_on_the_timeline_and_undo_puts_it_back() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    assert_eq!(h.app.edit.range.end, 10 * SECOND);
    let (left, right) = h.block_edges("second.mp4");
    let y = h.block("second.mp4").y;
    // the end in by about half
    h.drag(pos2(right - 1.0, y), pos2((left + right) / 2.0, y));
    let end = h.app.edit.range.end;
    assert!(end > 3 * SECOND && end < 7 * SECOND, "the editor's trim follows: {end}");
    let len = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().clips().map(|(_, c)| c.len()).min().unwrap();
    assert!(len(&h) < 7 * SECOND, "the clip on the timeline is shorter: {}", len(&h));
    h.undo();
    assert_eq!(h.app.edit.range.end, 10 * SECOND, "undo is one step and the editor takes it too");
    // the start in: the clip's end stays put
    let (left, right) = h.block_edges("second.mp4");
    h.drag(pos2(left + 1.0, y), pos2(left + (right - left) / 4.0, y));
    assert!(h.app.edit.range.start > SECOND);
    let (_, still) = h.block_edges("second.mp4");
    assert!((still - right).abs() < 2.0, "{still} vs {right}");
}

#[test]
fn dragging_a_clip_over_the_end_of_another_crossfades_and_covering_one_is_refused() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let project = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().clone();
    let (left, right) = h.block_edges(FIRST);
    let per_s = (right - left) / 42.0;
    // the second clip onto the first's track, its start 4 s before the first's end
    let from = h.block("second.mp4");
    let (second_left, _) = h.block_edges("second.mp4");
    let to = pos2(from.x - (second_left - right) - 4.0 * per_s, h.at("video 1").y);
    h.shift_drag(from, to);
    let p = project(&h);
    assert_eq!(p.tracks.len(), 1, "both on one track: {:?}", p.tracks.iter().map(|t| t.clips.len()).collect::<Vec<_>>());
    let second = p.tracks[0].clips[1].clone();
    assert!((second.at - 38 * SECOND).abs() < SECOND / 2, "it overlaps the first's end: {}", second.at);
    let (fade_in, _) = p.fades(glint_core::clip::project::ClipId { track: 0, clip: 1 });
    assert_eq!(fade_in, 42 * SECOND - second.at);
    assert!(p.view_at(40 * SECOND).is_some_and(|v| v.into.is_some()), "a crossfade plays there");
    // drawn as two fade curves crossing over the overlap: one falling, one rising
    let (x0, x1) = h.block_edges("second.mp4");
    let x1 = x0 + (x1 - x0) * fade_in as f32 / second.len() as f32;
    let curves = |h: &Harness, y: f32| {
        let crossing = h.lines.iter().filter(|[a, b]| {
            (a.x - x0).abs() < 2.0
                && (b.x - x1).abs() < 2.0
                && ((a.y + b.y) / 2.0 - y).abs() < 2.0
        });

        let falling = crossing.clone().filter(|[a, b]| a.y < b.y).count();
        let rising = crossing.filter(|[a, b]| a.y > b.y).count();

        (falling, rising)
    };

    assert_eq!(curves(&h, h.block("second.mp4").y), (1, 1));
    assert_eq!(curves(&h, h.at("desktop").y), (1, 1));

    let from = h.widget(("clip-sound-block", second.key, 0_usize)).center() + vec2(0.0, 5.0);
    h.shift_drag(from, pos2(from.x, h.at("+ add sound").y));
    let outgoing = curves(&h, h.at("desktop").y);
    let incoming = curves(&h, h.at("desktop 2").y);

    assert_eq!(outgoing, (1, 0));
    assert_eq!(incoming, (0, 1));
    assert_eq!(curves(&h, h.block("second.mp4").y), (1, 1));
    h.undo();
    assert_eq!(curves(&h, h.at("desktop").y), (1, 1));

    // all of it over the first is refused, and nothing moves
    let from = h.block("second.mp4");
    h.shift_drag(from, pos2(left + 15.0 * per_s, from.y));
    assert_eq!(project(&h), p);
    assert!(h.starts("it'd cover another clip on that track").is_some());

    // one undo step takes the crossfade away
    h.undo();
    assert_eq!(project(&h).tracks.len(), 2);
    assert!(project(&h).view_at(40 * SECOND).is_some_and(|v| v.into.is_none()));
}

#[test]
fn delete_with_the_strip_in_focus_removes_the_clip_not_a_piece() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.block("second.mp4"));
    h.key(Key::Delete, true);
    h.settle();
    assert!(!h.app.multi(), "the clip is gone");
    h.undo();
    assert!(h.app.multi());
    // after a click outside the strip, delete is the editor's again
    h.click(h.at("export"));
    h.key(Key::Delete, true);
    h.settle();
    assert!(h.app.multi(), "the strip lost focus");
}

#[test]
fn s_splits_the_clip_under_the_playhead_into_two_with_several_videos() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    assert!(h.has("split · "), "the hint says what S does now");
    let clips = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().clips().count();
    assert_eq!(clips(&h), 2);
    // the playhead 4 s into the second video
    h.app.pos = 4 * SECOND;
    h.key(Key::S, true);
    h.settle();
    assert_eq!(clips(&h), 3);
    assert_eq!(h.app.edit.range.end, 4 * SECOND, "the editor keeps the first part");
    assert_eq!(h.app.edit.segments.len(), 1, "no piece cut inside it");
    h.undo();
    assert_eq!(clips(&h), 2);
    assert_eq!(h.app.edit.range.end, 10 * SECOND);
}

#[test]
fn zooming_back_in_with_space_on_the_right_keeps_the_time_under_the_pointer() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let pointer = h.widget("clip-strip-ruler").center();
    h.wheel(pointer, -3.0);
    let (left, wide) = h.strip_view().unwrap();
    let anchor = left + wide / 2;
    let end = 52 * SECOND;
    assert!(anchor < end && wide > end);
    for steps in [1.0, 3.0] {
        h.wheel(pointer, steps);
        let (start, span) = h.strip_view().unwrap();
        assert!(start > 0 && start + span > end);
        assert!((start + span / 2 - anchor).abs() < SECOND / 1000);
    }
    let bar = h.widget("clip-strip-scroll");
    h.click(bar.left_center() + vec2(1.0, 0.0));
    assert_eq!(h.strip_view().unwrap().0, 0);
}

#[test]
fn the_strip_zooms_out_past_the_project_and_fit_brings_it_back() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let over = h.block("second.mp4");
    h.wheel(over, -3.0);
    let (_, wide) = h.strip_view().expect("zoomed out past it");
    assert!(wide > 60 * SECOND, "{wide}");
    assert!(h.has("2:00") || h.has("1:00"), "the ruler counts the minutes around it");
    h.click(h.at(tracks::FIT));
    assert_eq!(h.strip_view(), None);
}

#[test]
fn quieting_part_of_a_sound_track_still_works_with_several_videos_and_reaches_the_save() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    h.click(h.block(FIRST));
    let clips = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().clips().count();
    let name = "spotifast.exe";
    h.right_click(h.at(name));
    h.click(h.at("ungroup all tracks"));
    assert!(!h.app.grouped());
    let (fl, fr) = h.block_edges(FIRST);
    let x = |t: i64| fl + (fr - fl) * (t as f32 / (42 * SECOND) as f32);
    let y = h.sound_row(name).center().y + 6.0;
    for at in [12, 20] {
        h.click(pos2(x(at * SECOND), y));
        assert!(h.has("cut · "), "on an ungrouped track's piece, S cuts the sound");
        h.key(Key::S, true);
        h.key(Key::S, false);
    }
    assert_eq!(clips(&h), 2, "S didn't split the clip on the timeline");
    assert_eq!(h.app.edit.lanes[1].cuts.len(), 2, "it cut the sound track");
    h.drag_sound_line(name, x(16 * SECOND));
    let (volume, muted) = h.app.edit.lanes[1].piece_mix(16 * SECOND);
    assert!(!muted && volume < 100, "{volume}");
    assert_eq!(h.app.edit.lanes[1].piece_mix(25 * SECOND), (100, false), "only that piece");
    // the project's copy of the clip carries it, and so does what gets saved
    assert_eq!(h.project_clip(0).edit.lanes[1].piece_mix(16 * SECOND), (volume, false));
    let Some(Job::Video(job)) = h.app.job() else { panic!() };
    let [gain] = &*job.tracks[1].gains else { panic!("expected the quieted piece") };
    assert_eq!(gain.volume, volume);

    // grouped again, S splits clips
    h.right_click(h.at(name));
    h.click(h.at("group all tracks"));
    h.app.pos = 30 * SECOND;
    h.key(Key::S, true);
    h.settle();
    assert_eq!(clips(&h), 3);
}

#[test]
fn ungrouping_says_so_and_piece_volumes_read_off_a_line_not_a_label_in_the_piece() {
    let mut h = Harness::new(2);
    let x = h.timeline_x();
    let name = "spotifast.exe";
    let y = h.at(name).y;
    assert!(h.has("sound · muted tracks won't be in the file"));
    h.right_click(h.at(name));
    h.click(h.at("ungroup all tracks"));
    assert!(h.has("sound · outlined tracks are ungrouped: S cuts them, drag their line for volume · G groups all"), "the header says how it works now");
    assert!(matches!(&h.app.toast, Some(t) if matches!(&t.note, Note::Info(m) if m.starts_with("all tracks ungrouped"))));
    for at in [10, 30] {
        h.click(pos2(x(at * SECOND), y));
        h.key(Key::S, true);
        h.key(Key::S, false);
    }
    let middle = pos2(x(20 * SECOND), y);
    h.click(middle);
    h.wheel(middle, -2.0);
    h.hover(pos2(10.0, 10.0));
    assert!(h.has("90%"), "a wide piece shows its level by the line");
    h.key(Key::Delete, true);
    h.settle();
    assert!(h.has("muted") && !h.has("silent"));
    h.key(Key::G, true);
    h.key(Key::G, false);
    h.settle();
    assert!(h.has("sound · muted tracks won't be in the file"));
}

#[test]
fn a_tracks_volume_line_drags_up_and_down_like_an_envelope_in_one_undo_step() {
    let mut h = Harness::new(2);
    let x = h.timeline_x();
    let name = "spotifast.exe";
    let y = h.at(name).y;
    h.right_click(h.at(name));
    h.click(h.at("ungroup all tracks"));
    // clear of the name and volume pills over the track's left end
    for at in [15, 30] {
        h.click(pos2(x(at * SECOND), y));
        h.key(Key::S, true);
        h.key(Key::S, false);
    }
    // the track's lane, and its line at 100 %, a quarter of the way down
    let at = pos2(x(22 * SECOND), y);
    let lane = h.rects.iter().filter(|(r, _)| r.contains(at) && r.width() > 300.0).map(|(r, _)| *r).min_by(|a, b| a.height().total_cmp(&b.height())).unwrap();
    let line = lane.top() + lane.height() * 0.25;
    // held halfway down: one readout, by the pointer
    let to = pos2(at.x, lane.bottom() - 3.0 - (lane.bottom() - 3.0 - line) / 2.0);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.frame(vec![Event::PointerMoved(pos2(at.x, line)), button(pos2(at.x, line), true)]);
    for k in 1..=8 {
        h.frame(vec![Event::PointerMoved(pos2(at.x, line) + (to - pos2(at.x, line)) * k as f32 / 8.0)]);
    }
    let readouts = h.texts.iter().filter(|(t, _)| t.ends_with('%') && t != "100%").count();
    assert_eq!(readouts, 1, "{:?}", h.texts.iter().filter(|(t, _)| t.ends_with('%')).collect::<Vec<_>>());
    h.frame(vec![button(to, false)]);
    h.settle();
    let (volume, muted) = h.app.edit.lanes[1].piece_mix(22 * SECOND);
    assert!(!muted && (40..=60).contains(&volume), "dragged halfway down: {volume}");
    assert_eq!(h.app.edit.lanes[1].piece_mix(5 * SECOND), (100, false), "only that stretch");
    assert_eq!(h.app.edit.lanes[0].piece_mix(22 * SECOND), (100, false), "only that track");
    h.undo();
    assert_eq!(h.app.edit.lanes[1].piece_mix(22 * SECOND), (100, false), "the whole drag is one step");
}

#[test]
fn one_track_ungroups_on_its_own_and_the_rest_stay_grouped() {
    let mut h = Harness::new(2);
    let x = h.timeline_x();
    h.right_click(h.at("spotifast.exe"));
    h.click(h.at("ungroup this track"));
    assert!(!h.app.grouped() && h.app.lane_apart(1) && !h.app.lane_apart(0), "only that track");
    assert!(matches!(&h.app.toast, Some(t) if matches!(&t.note, Note::Info(m) if m.starts_with("spotifast.exe ungrouped"))));
    // clicking the grouped track's waveform doesn't pick a sound piece; the ungrouped one's does
    h.click(pos2(x(20 * SECOND), h.at("desktop").y));
    assert!(!matches!(h.app.selected, Some(Selected::Audio { .. })));
    h.click(pos2(x(20 * SECOND), h.at("spotifast.exe").y));
    assert!(matches!(h.app.selected, Some(Selected::Audio { source: 1, .. })));
    h.key(Key::S, true);
    h.key(Key::S, false);
    assert_eq!((h.app.edit.lanes[0].cuts.len(), h.app.edit.lanes[1].cuts.len()), (0, 1));
    // its menu groups it again; the cut stays in the data but no longer shows as one
    h.right_click(h.at("spotifast.exe"));
    h.click(h.at("group this track"));
    assert!(h.app.grouped());
    // G takes them all out, and back
    h.key(Key::G, true);
    h.key(Key::G, false);
    h.settle();
    assert!(h.app.lane_apart(0) && h.app.lane_apart(1));
    h.key(Key::G, true);
    h.key(Key::G, false);
    h.settle();
    assert!(h.app.grouped());
}

#[test]
fn space_plays_the_whole_project_and_stopping_opens_the_clip_on_view() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    assert!(h.has("/ 0:52.00"), "the transport counts the project, not the clip");
    h.click(h.block(FIRST));
    assert!(h.app.engine.is_none());
    // start at 41 s, a second before the second video comes on
    h.app.pos = 41 * SECOND;
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    h.frame(Vec::new());
    assert!(h.app.engine.is_some(), "space plays the project");
    let started = h.app.engine.as_ref().unwrap().time();
    assert!((started - 41 * SECOND).abs() < SECOND / 2, "{started}");
    // let it run on into the second video
    std::thread::sleep(Duration::from_millis(1500));
    h.frame(Vec::new());
    let now = h.app.engine.as_ref().unwrap().time();
    assert!(now > 42 * SECOND, "{now}");
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    h.settle();
    assert!(h.app.engine.is_none(), "space stops it");
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"), "the editor is on the clip that was on view");
    assert!(h.app.pos > 0 && h.app.pos < 2 * SECOND, "{}", h.app.pos);
}

#[test]
fn a_click_in_the_strip_while_the_project_plays_stops_it_there() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    h.frame(Vec::new());
    assert!(h.app.engine.is_some());
    h.click(h.block(FIRST));
    assert!(h.app.engine.is_none());
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")), "it went where it was clicked");
}

#[test]
fn the_project_playing_ripples_the_clicks_of_the_clip_on_view_on_its_own_clock() {
    let mut h = Harness::new(1);
    let click = Click { button: Button::Left, down: SECOND, up: Some(SECOND + SECOND / 10), x: 540.5, y: 540.5 };
    let mut square = info(1, Some(Payload { version: 1, scale: 1.0, clicks: vec![click] }), None);
    (square.duration, square.size) = (10 * SECOND, (1080, 1080));
    let opened = Opened { path: PathBuf::from("C:/nowhere/square.mp4"), info: Ok(square), index: Some(index(1)) };
    let thread = std::thread::spawn(move || opened);
    while !thread.is_finished() {
        std::thread::sleep(Duration::from_millis(1));
    }
    h.app.adding = Some(tracks::Adding { thread, sound_at: None });
    h.settle();
    h.click(h.block(FIRST));
    h.app.pos = 41 * SECOND + 9 * SECOND / 10;
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    h.frame(Vec::new());
    assert!(h.app.engine.is_some());

    let ripple = |h: &mut Harness| {
        let started = h.app.engine.as_ref().unwrap().time();
        std::thread::sleep(Duration::from_millis(80));
        h.frame(Vec::new());
        let (edit, t, size, _) = h.app.overlay_source().unwrap();
        assert_eq!((edit.clicks.as_ref().map(|c| c.list.len()), size), (Some(1), (1080, 1080)), "the clip on view's clicks");
        assert!(t > started - 42 * SECOND, "on the clip's own clock: {t} after {started}");
        h.app.preview_shapes().iter().map(|s| s.radius).fold(0.0, f32::max)
    };
    while h.app.engine.as_ref().unwrap().time() < 43 * SECOND + SECOND / 10 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let early = ripple(&mut h);
    let later = ripple(&mut h);
    assert!(early > 0.0 && later > early, "the ring grows as the project plays: {early} then {later}");

    let canvas = h.app.engine.as_ref().unwrap().canvas_size();
    let frame = Rect::from_min_size(pos2(100.0, 50.0), vec2(canvas.0 as f32, canvas.1 as f32) * 0.5);
    let (shown, k) = h.app.overlay_frame(frame, 0.5);
    assert_eq!(canvas, (1280, 720));
    assert_eq!((shown.min, shown.size(), k), (pos2(100.0 + 140.0, 50.0), vec2(360.0, 360.0), 0.5 * 720.0 / 1080.0), "where the square sits on the canvas");
}

impl Harness {
    /// The strip's sound row of `name` (drawn before the editor's lane of that name).
    fn sound_row(&self, name: &str) -> Rect {
        let y = self.at(name).y;
        self.rects
            .iter()
            .map(|(r, _)| *r)
            .filter(|r| r.y_range().contains(y) && r.height() >= 25.0 && r.height() < 90.0 && r.width() > 300.0)
            .min_by(|a, b| a.width().total_cmp(&b.width()))
            .unwrap_or_else(|| panic!("no sound row {name:?}"))
    }

    /// Drags the volume line of a clip's block on a sound row at `x`, from 100 % halfway down.
    fn drag_sound_line(&mut self, name: &str, x: f32) {
        let row = self.sound_row(name);
        let line = row.top() + row.height() * 0.25;
        let to = row.bottom() - 3.0 - (row.bottom() - 3.0 - line) / 2.0;
        self.drag(pos2(x, line), pos2(x, to));
    }

    fn project_clip(&self, source: usize) -> glint_core::clip::project::Clip {
        let state = self.app.project.as_ref().unwrap();
        state.project_for_tests().clips().map(|(_, c)| c.clone()).find(|c| c.source == source).unwrap()
    }
}

#[test]
fn sound_rows_go_under_the_video_tracks_one_per_track_name_and_open_their_clip() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let count = |h: &Harness, t: &str| h.texts.iter().filter(|(s, _)| s == t).count();
    // the strip's rows: desktop (both clips) and spotifast.exe (the first only)
    assert_eq!((count(&h, "desktop"), count(&h, "spotifast.exe")), (1, 1));
    let (desktop, spotify) = (h.sound_row("desktop"), h.sound_row("spotifast.exe"));
    assert!(desktop.top() > h.at("video 2").y && spotify.top() > desktop.bottom(), "under the video tracks, in order");
    // each clip has a block on the shared row, where its video block is
    let (fl, fr) = h.block_edges(FIRST);
    let (sl, sr) = h.block_edges("second.mp4");
    let blocks = |h: &Harness, x: f32, row: Rect| h.rects.iter().filter(|(r, _)| r.contains(pos2(x, row.center().y)) && r.height() <= row.height() + 1.0 && r.width() < fr - fl + 2.0).count();
    assert!(blocks(&h, (fl + fr) / 2.0, desktop) > 0 && blocks(&h, (sl + sr) / 2.0, desktop) > 0);
    assert!(blocks(&h, (fl + fr) / 2.0, spotify) > 0 && blocks(&h, (sl + sr) / 2.0, spotify) == 0, "the second has no such track");

    // clicking one opens its clip in the editor, at the frame under the pointer
    h.click(pos2((fl + fr) / 2.0, spotify.center().y + 6.0));
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));
    assert!((h.app.pos - 21 * SECOND).abs() < 2 * SECOND, "{}", h.app.pos);
    h.click(pos2((sl + sr) / 2.0, desktop.center().y + 6.0));
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"));

    // a muted track still has its row
    h.click(pos2((fl + fr) / 2.0, spotify.center().y + 6.0));
    h.app.change(|e| {
        e.lanes[1].muted = true;
        true
    });
    h.settle();
    assert_eq!(count(&h, "spotifast.exe"), 1, "a muted track keeps its row");
}

#[test]
fn a_sound_blocks_volume_line_drags_another_clips_volume_in_one_project_undo_step() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"));
    let (fl, fr) = h.block_edges(FIRST);
    h.drag_sound_line("spotifast.exe", (fl + fr) / 2.0);
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"), "the editor stays where it was");
    let (volume, muted) = h.project_clip(0).edit.lanes[1].piece_mix(21 * SECOND);
    assert!(!muted && (40..=60).contains(&volume), "dragged halfway down: {volume}");
    assert_eq!(h.project_clip(0).edit.lanes[0].piece_mix(21 * SECOND), (100, false), "only that track");
    assert!(h.has(&format!("{volume}%")), "the line says it");
    // and the save hears it
    h.undo();
    assert_eq!(h.project_clip(0).edit.lanes[1].piece_mix(21 * SECOND), (100, false), "the whole drag is one step");
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"));
    h.redo();
    assert!(h.project_clip(0).edit.lanes[1].piece_mix(21 * SECOND).0 < 100);
    // opening that clip, the editor has it
    h.click(h.block(FIRST));
    assert!(h.app.edit.lanes[1].piece_mix(21 * SECOND).0 < 100);
}

#[test]
fn a_sound_blocks_volume_line_on_the_clip_in_the_editor_is_the_editors_edit() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let (sl, sr) = h.block_edges("second.mp4");
    h.drag_sound_line("desktop", (sl + sr) / 2.0);
    let (volume, _) = h.app.edit.lanes[0].piece_mix(5 * SECOND);
    assert!((40..=60).contains(&volume), "the editor's edit: {volume}");
    assert_eq!(h.project_clip(1).edit.lanes[0].piece_mix(5 * SECOND).0, volume, "and the project's copy");
    assert_eq!(h.project_clip(0).edit.lanes[0].piece_mix(5 * SECOND), (100, false), "not the other clip's desktop");
    h.undo();
    assert_eq!(h.app.edit.lanes[0].piece_mix(5 * SECOND), (100, false), "one undo step");
    assert_eq!(h.project_clip(1).edit.lanes[0].piece_mix(5 * SECOND), (100, false));
    assert!(h.app.multi(), "the clip is still there");
}

#[test]
fn the_strip_asks_each_video_for_frames_and_draws_them_along_its_clips() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let stills = |h: &Harness| h.app.project.as_ref().unwrap().stills_for_tests();
    assert_eq!(stills(&h), [(true, 0), (true, 0)], "frames asked for once per video");
    let in_block = |h: &Harness, name: &str| {
        let (left, right) = h.block_edges(name);
        let y = h.block(name).y;
        h.images.iter().filter(|r| r.y_range().contains(y) && r.left() >= left - 0.5 && r.right() <= right + 0.5).count()
    };
    assert_eq!(in_block(&h, "second.mp4"), 0, "none drawn before any came");

    // they come in from the readers: each clip's block fills with its own video's
    let ctx = h.ctx.clone();
    let state = h.app.project.as_mut().unwrap();
    for (source, t) in [(0, 0), (0, 20 * SECOND), (1, 0), (1, 5 * SECOND)] {
        state.add_still_for_tests(&ctx, source, t, ColorImage::new([16, 9], vec![Color32::RED; 16 * 9]));
    }
    // the same frame twice is kept once
    state.add_still_for_tests(&ctx, 1, 0, ColorImage::new([16, 9], vec![Color32::RED; 16 * 9]));
    h.settle();
    assert_eq!(stills(&h), [(true, 2), (true, 2)]);
    let (left, right) = h.block_edges("second.mp4");
    let tiles = in_block(&h, "second.mp4");
    assert!(tiles >= 1, "frames along the clip, {tiles} in {}px", right - left);
    assert!(in_block(&h, FIRST) > tiles, "the longer clip has more");
    assert!(h.has("second.mp4"), "its name still shows over them");

    // zoomed in, the clip is wider and still filled with them
    let width = right - left;
    h.wheel(h.block("second.mp4"), 3.0);
    let (left, right) = h.block_edges("second.mp4");
    assert!(right - left > width && in_block(&h, "second.mp4") >= tiles);

    // the same video again needs nothing new; another one is asked for
    h.add_video("second.mp4", 10, 1);
    assert_eq!(stills(&h).len(), 2);
    h.add_video("third.mp4", 5, 1);
    assert_eq!(stills(&h), [(true, 2), (true, 2), (true, 0)]);
}

#[test]
fn dragging_a_clip_under_the_last_track_puts_it_on_a_new_one_and_over_the_first_on_top() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let tracks = |h: &Harness| -> Vec<Vec<usize>> {
        let p = h.app.project.as_ref().unwrap().project_for_tests();
        p.tracks.iter().map(|t| t.clips.iter().map(|c| c.source).collect()).collect()
    };
    // both on one track first
    let from = h.block("second.mp4");
    h.shift_drag(from, pos2(from.x + 10.0, h.at("video 1").y));
    assert_eq!(tracks(&h), [vec![0, 1]]);
    assert!(!h.has("new track"), "no drop zone until a clip moves");

    // under the last track: a dashed row says where a new one would go
    let from = h.block("second.mp4");
    // under the last track, over the sound rows
    let to = pos2(from.x, h.at("desktop").y);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT };
    h.frame(vec![Event::ModifiersChanged(Modifiers::SHIFT), Event::PointerMoved(from), button(from, true)]);
    for k in 1..=8 {
        h.frame(vec![Event::PointerMoved(from + (to - from) * k as f32 / 8.0)]);
    }
    assert!(h.has("new track"), "the drop zone shows while dragging");
    h.frame(vec![button(to, false)]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h.settle();
    assert!(!h.has("new track"));
    assert_eq!(tracks(&h), [vec![0], vec![1]], "the clip went on a new track at the bottom");
    assert!(h.has("video 2"));
    h.undo();
    assert_eq!(tracks(&h), [vec![0, 1]], "one undo step");
    h.redo();
    assert_eq!(tracks(&h), [vec![0], vec![1]]);

    // over the first track, on the ruler: a new track on top
    let from = h.block("second.mp4");
    h.shift_drag(from, pos2(from.x, h.at("0:00").y));
    assert_eq!(tracks(&h), [vec![1], vec![0]], "it covers the others now");
    assert!(h.at("video 2").y < h.at("video 1").y);
    h.undo();
    assert_eq!(tracks(&h), [vec![0], vec![1]]);
}

#[test]
fn double_clicking_a_clip_fits_the_strip_to_it() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    assert_eq!(h.strip_view(), None);
    let wide = h.block_width("second.mp4");
    h.double_click(h.block("second.mp4"));
    // 42 s in, 10 s long, a second of room: before it, as the view ends with the project
    assert_eq!(h.strip_view(), Some((41 * SECOND, 11 * SECOND)));
    assert!(h.block_width("second.mp4") > wide * 3.0);
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"), "and it's the clip in the editor");
    h.click(h.at(tracks::FIT));
    assert_eq!(h.strip_view(), None);
}

impl Harness {
    /// `drag`, with shift held from the press.
    fn shift_drag(&mut self, from: Pos2, to: Pos2) {
        let shift = Modifiers::SHIFT;
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: shift };
        self.frame(vec![Event::ModifiersChanged(shift), Event::PointerMoved(from), button(from, true)]);
        for k in 1..=8 {
            self.frame(vec![Event::PointerMoved(from + (to - from) * k as f32 / 8.0)]);
        }
        self.frame(vec![button(to, false)]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle();
    }
}

#[test]
fn shift_dragging_a_clips_edge_on_the_timeline_changes_its_speed() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let second = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().clips().map(|(_, c)| c.clone()).find(|c| c.source == 1).unwrap();
    let (left, right) = h.block_edges("second.mp4");
    let y = h.block("second.mp4").y;
    // the end out: the same 10 s plays slower, over more of the timeline
    h.shift_drag(pos2(right - 1.0, y), pos2(right + (right - left) * 0.6, y));
    let c = second(&h);
    let speed = c.edit.segments[0].speed.milli();
    assert!(speed < 800 && c.len() > 12 * SECOND, "slower and longer: {speed} {}", c.len());
    assert_eq!(c.edit.range.end - c.edit.range.start, 10 * SECOND, "the same footage, not more of it");
    assert!(h.texts.iter().any(|(t, _)| t.contains('×')), "its speed shows on it");
    assert_eq!(h.app.edit.segments[0].speed.milli(), speed, "the editor has it too");
    h.undo();
    assert_eq!(second(&h).edit.segments[0].speed.milli(), 1000);
    // without shift the same drag trims (nothing past the source to add)
    let (left, right) = h.block_edges("second.mp4");
    h.drag(pos2(right - 1.0, y), pos2(left + (right - left) / 2.0, y));
    assert_eq!(second(&h).edit.segments[0].speed.milli(), 1000);
    assert!(second(&h).edit.range.end < 8 * SECOND);
}

#[test]
fn markers_show_on_the_ruler_where_they_play_and_click_jump_right_click_remove() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let key = h.app.project.as_ref().unwrap().project_for_tests().clips().find(|(_, c)| c.source == 1).unwrap().1.key;
    h.app.pos = 4 * SECOND;
    h.key(Key::M, true);
    h.settle();
    assert_eq!(h.app.edit.markers, [4 * SECOND]);
    let dot = |h: &Harness| h.ctx.read_response(egui::Id::unique(("clip-strip-marker", key, 4 * SECOND))).map(|r| r.rect.center());
    let at = dot(&h).expect("the marker is on the ruler");
    let (left, right) = h.block_edges("second.mp4");
    assert!((at.x - (left + (right - left) * 0.4)).abs() < 3.0, "4 s into the second clip: {} in {left}..{right}", at.x);
    // from the other clip, clicking it goes there
    h.click(h.block(FIRST));
    h.click(at);
    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"));
    assert!((h.app.pos - 4 * SECOND).abs() < SECOND / 10, "{}", h.app.pos);
    // right-click takes it off, undo puts it back
    h.right_click(dot(&h).unwrap());
    assert!(h.app.edit.markers.is_empty() && dot(&h).is_none());
    h.undo();
    assert_eq!(h.app.edit.markers, [4 * SECOND]);
}

impl Harness {
    fn widget(&self, id: impl std::hash::Hash + std::fmt::Debug) -> Rect {
        self.ctx.read_response(egui::Id::unique(id)).map(|r| r.rect).expect("no such widget")
    }

    /// Every clip's lanes named `name`: (muted, volume) each.
    fn named_lanes(&self, name: &str) -> Vec<(bool, u16)> {
        let state = self.app.project.as_ref().unwrap();
        let p = state.project_for_tests();
        let mut out = Vec::new();
        for (_, c) in p.clips() {
            let edit = if c.key == state.current_for_tests() { &self.app.edit } else { &c.edit };
            let tracks = &state.tracks_for_tests(c.source);
            out.extend(edit.lanes.iter().filter(|l| l.name(tracks) == name).map(|l| (l.muted, l.volume)));
        }
        out
    }
}

#[test]
fn interrupting_a_volume_wheel_gesture_never_zooms_until_the_next_notch() {
    let mut h = Harness::new(1);
    h.app.strip_single = true;
    h.settle();
    let name = h.at("desktop");
    let row = h.sound_row("desktop");
    h.frame(vec![Event::PointerMoved(name), Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }]);
    let volume = h.app.edit.lanes[0].volume;
    assert!(volume > 100);
    h.key(Key::Space, true);
    h.key(Key::Space, false);
    h.frame(vec![Event::PointerMoved(row.center())]);
    h.settle();
    assert_eq!(h.strip_view(), None);
    assert_eq!(h.app.edit.lanes[0].volume, volume);
    h.wheel(row.center(), 2.0);
    assert!(h.strip_view().is_some());
}

#[test]
fn wheel_over_the_sound_name_or_volume_adjusts_every_clip_without_zooming() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let row = h.sound_row("desktop");
    h.wheel(row.center(), 3.0);
    let zoomed = h.strip_view();
    assert!(zoomed.is_some());
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)]);

    h.wheel(h.at("desktop"), 2.0);
    assert_eq!(h.named_lanes("desktop"), [(false, 110), (false, 110)]);
    assert_eq!(h.strip_view(), zoomed);
    h.undo();
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)]);

    h.hover(h.at("desktop"));
    let pill = h.widget(("clip-sound-volume", 0)).center();
    h.wheel(pill, -3.0);
    assert_eq!(h.named_lanes("desktop"), [(false, 85), (false, 85)]);
    h.wheel(h.at("spotifast.exe"), 1.0);
    assert_eq!(h.named_lanes("spotifast.exe"), [(false, 105)]);
    assert_eq!(h.strip_view(), zoomed);
    h.undo();
    assert_eq!(h.named_lanes("spotifast.exe"), [(false, 100)]);
    assert_eq!(h.named_lanes("desktop"), [(false, 85), (false, 85)]);
    h.undo();
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)]);
}

#[test]
fn disjoint_sound_rows_move_in_both_directions_and_keep_their_order_on_rename() {
    let mut first = info(1, None, None);
    first.tracks[0].name = "voice".into();
    let mut h = Harness::opened(first, None);
    h.add_video("second.mp4", 10, 1);
    assert_eq!(h.app.sound_names(), ["voice", "desktop"]);

    h.right_click(h.at("desktop"));
    h.click(h.at("move up"));
    assert!(h.at("desktop").y < h.at("voice").y);
    assert_eq!(h.app.sound_names(), ["desktop", "voice"]);
    assert_eq!(h.project_clip(0).edit.lanes.len(), 1);
    assert_eq!(h.project_clip(1).edit.lanes.len(), 1);
    h.undo();
    assert_eq!(h.app.sound_names(), ["voice", "desktop"]);
    h.redo();
    assert_eq!(h.app.sound_names(), ["desktop", "voice"]);

    h.right_click(h.at("desktop"));
    h.click(h.at("rename"));
    h.chord(Key::A, Modifiers::COMMAND, true);
    h.frame(vec![Event::Text("game".into())]);
    h.key(Key::Enter, true);
    h.settle();
    assert_eq!(h.app.sound_names(), ["game", "voice"]);

    h.right_click(h.at("game"));
    h.click(h.at("move down"));
    assert_eq!(h.app.sound_names(), ["voice", "game"]);
    h.right_click(h.at("voice"));
    h.click(h.at("delete track"));
    assert_eq!(h.app.sound_names(), ["game"]);
    h.undo();
    assert_eq!(h.app.sound_names(), ["voice", "game"]);
}

#[test]
fn moving_a_muted_row_past_a_shared_row_preserves_the_source_lanes() {
    let mut first = info(2, None, None);
    first.tracks[1].name = "voice".into();
    let mut h = Harness::opened(first, None);
    h.add_video("second.mp4", 10, 2);
    h.click(h.at("spotifast.exe"));
    assert_eq!(h.app.sound_names(), ["desktop", "voice", "spotifast.exe"]);
    assert_eq!(h.named_lanes("spotifast.exe"), [(true, 100)]);

    h.right_click(h.at("spotifast.exe"));
    h.click(h.at("move up"));
    assert_eq!(h.app.sound_names(), ["desktop", "spotifast.exe", "voice"]);
    h.right_click(h.at("spotifast.exe"));
    h.click(h.at("move up"));
    assert_eq!(h.app.sound_names(), ["spotifast.exe", "desktop", "voice"]);
    assert_eq!(h.named_lanes("spotifast.exe"), [(true, 100)]);
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)]);
    assert_eq!(h.project_clip(0).edit.lanes[0].source, Some(0));
    assert_eq!(h.app.edit.lanes[0].source, Some(1));
    h.undo();
    assert_eq!(h.app.edit.lanes[0].source, Some(0));
    assert_eq!(h.app.sound_names(), ["desktop", "spotifast.exe", "voice"]);
}

#[test]
fn a_reordered_single_recording_still_saves_in_row_order_after_a_split() {
    let mut h = Harness::opened(info(2, None, None), Some(index(2)));
    h.app.strip_single = true;
    h.settle();
    h.right_click(h.at("desktop"));
    h.click(h.at("move down"));
    assert_eq!(h.app.edit.lanes[0].source, Some(1));
    assert_eq!(h.app.sound_names(), ["spotifast.exe", "desktop"]);

    h.app.pos = 10 * SECOND;
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();
    let edit = h.app.one_edit().unwrap();
    assert_eq!(edit.lanes[0].source, Some(1));
    h.right_click(h.at("desktop"));
    h.click(h.at("move up"));
    let edit = h.app.one_edit().unwrap();
    assert_eq!(edit.lanes[0].source, Some(0));
}

#[test]
fn dragging_a_video_name_reorders_whole_tracks_without_seeking_or_hiding() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let initial = h.app.project.as_ref().unwrap().project_for_tests().clone();
    let time = h.app.pos;
    let path = h.app.path.clone();

    h.drag(h.at("video 1"), h.at("video 2"));
    let project = h.app.project.as_ref().unwrap().project_for_tests();

    assert!(h.at("video 2").y < h.at("video 1").y);
    assert_eq!(project.tracks[0], initial.tracks[1]);
    assert_eq!(project.tracks[1], initial.tracks[0]);
    assert_eq!(h.app.pos, time);
    assert_eq!(h.app.path, path);

    h.undo();
    assert!(h.at("video 1").y < h.at("video 2").y);
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &initial);
    h.redo();
    assert!(h.at("video 2").y < h.at("video 1").y);
    h.drag(h.at("video 2"), h.at("video 1"));
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &initial);

    h.click(h.at("video 2"));
    assert!(h.app.project.as_ref().unwrap().project_for_tests().tracks[1].hidden);
    h.click(h.widget(("clip-track-up", 2_u32)).center());
    assert!(h.at("video 2").y < h.at("video 1").y);
    assert!(h.app.project.as_ref().unwrap().project_for_tests().tracks[0].hidden);
    h.click(h.at("video 2"));
    assert!(!h.app.project.as_ref().unwrap().project_for_tests().tracks[0].hidden);
}

#[test]
fn raising_a_video_by_drag_or_arrow_preserves_disjoint_audio_rows() {
    let mut first = info(1, None, None);
    first.tracks[0].name = "voice".into();
    let mut h = Harness::opened(first, None);
    h.add_video("second.mp4", 10, 1);
    let initial = h.app.project.as_ref().unwrap().project_for_tests().clone();
    assert!(initial.sound_order.is_empty());
    assert_eq!(h.app.sound_names(), ["voice", "desktop"]);

    for drag in [true, false] {
        if drag {
            h.drag(h.at("video 2"), h.at("video 1"));
        } else {
            h.click(h.widget(("clip-track-up", 2_u32)).center());
        }

        let project = h.app.project.as_ref().unwrap().project_for_tests();

        assert!(h.at("video 2").y < h.at("video 1").y);
        assert_eq!(project.tracks[0], initial.tracks[1]);
        assert_eq!(project.sound_order, ["voice", "desktop"]);
        assert_eq!(h.app.sound_names(), ["voice", "desktop"]);

        h.undo();
        assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &initial);
    }
}

#[test]
fn dragging_an_audio_name_moves_across_sources_in_one_step_without_muting_or_seeking() {
    let mut first = info(2, None, None);
    first.tracks[0].name = "voice".into();
    let mut h = Harness::opened(first, None);
    h.add_video("second.mp4", 10, 1);
    let time = h.app.pos;
    let path = h.app.path.clone();
    let order = h.app.sound_names();

    h.drag(h.at("desktop"), h.at("voice"));
    assert_eq!(h.app.sound_names(), ["desktop", "voice", "spotifast.exe"]);
    assert_eq!(h.named_lanes("desktop"), [(false, 100)]);
    assert_eq!(h.named_lanes("voice"), [(false, 100)]);
    assert_eq!(h.app.pos, time);
    assert_eq!(h.app.path, path);

    h.undo();
    assert_eq!(h.app.sound_names(), order);
    h.redo();
    h.drag(h.at("desktop"), h.at("spotifast.exe"));
    assert_eq!(h.app.sound_names(), order);
}

#[test]
fn dropping_a_track_outside_its_group_cancels_the_drag_and_adds_no_undo_step() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let before = h.app.project.as_ref().unwrap().project_for_tests().clone();
    let time = h.app.pos;

    h.drag(h.at("video 1"), h.at("spotifast.exe"));
    h.drag(h.at("desktop"), h.at("video 2"));
    h.drag(h.at("spotifast.exe"), pos2(0.0, h.at("desktop").y));
    assert_eq!(h.app.project.as_ref().unwrap().project_for_tests(), &before);
    assert_eq!(h.app.pos, time);

    h.undo();
    assert!(!h.app.multi());
}

#[test]
fn a_sound_rows_header_mutes_sets_volume_renames_and_deletes_that_track_in_every_clip() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    assert!(h.has("sound · muted tracks won't be in the file"), "the sound rows say what muting does");
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)], "both clips have a desktop track");
    // mute: row 0 is "desktop"
    h.click(h.widget(("clip-sound-mute", 0)).center());
    assert_eq!(h.named_lanes("desktop"), [(true, 100), (true, 100)]);
    h.undo();
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)], "one step");
    // volume: its pill slides out once the name is pointed at; drag it left, one undo step for
    // the whole drag
    h.frame(vec![Event::PointerMoved(h.at("desktop"))]);
    h.settle();
    let pill = h.widget(("clip-sound-volume", 0)).center();
    h.drag(pill, pill - vec2(60.0, 0.0));
    let after = h.named_lanes("desktop");
    assert!(after.iter().all(|&(m, v)| !m && v < 90) && after[0].1 == after[1].1, "{after:?}");
    h.undo();
    assert_eq!(h.named_lanes("desktop"), [(false, 100), (false, 100)]);
    // rename from its menu
    h.right_click(h.at("desktop"));
    h.click(h.at("rename"));
    h.frame(vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
    h.frame(vec![Event::Text("game".into())]);
    h.key(Key::Enter, true);
    h.settle();
    assert_eq!(h.named_lanes("game").len(), 2, "renamed in both clips: {:?}", h.texts.iter().map(|(t, _)| t).collect::<Vec<_>>());
    // delete from its menu
    h.right_click(h.at("game"));
    h.click(h.at("delete track"));
    assert!(h.named_lanes("game").is_empty() && !h.has("game"));
    h.undo();
    assert_eq!(h.named_lanes("game").len(), 2);
}

#[test]
fn clicks_get_a_row_on_the_strip_shown_or_hidden_in_every_clip_and_picked_in_the_clip_they_belong_to() {
    let click = |down| Click { button: Button::Left, down, up: Some(down + SECOND / 10), x: 100.5, y: 100.5 };
    let mut h = Harness::with_clicks(1, Some(Payload { version: 1, scale: 1.0, clicks: vec![click(10 * SECOND), click(30 * SECOND)] }));
    h.add_video("second.mp4", 10, 1);
    assert!(h.has("2 clicks"), "the row's header counts them");
    let counted = |t: &str| t.split_once(' ').is_some_and(|(n, what)| n.parse::<usize>().is_ok() && what.starts_with("key"));
    assert!(!h.texts.iter().any(|(t, _)| counted(t)), "no keys anywhere: no row for them");
    let row = h.widget(("clip-strip-overlay", "clicks"));
    assert!(row.top() > h.at("video 2").y && row.bottom() < h.at("desktop").y, "between the video tracks and the sound");
    assert!(!h.has("clip details") && !h.has("+ empty track"), "one timeline, one way to add a track");
    assert!(h.has(tracks::ADD_EMPTY) && h.has(tracks::ADD_VIDEO));

    h.click(row.center());
    assert!(!h.project_clip(0).edit.clicks.unwrap().shown, "hidden from the file");
    h.undo();
    assert!(h.project_clip(0).edit.clicks.unwrap().shown, "one undo step");

    assert_eq!(h.app.path, PathBuf::from("C:/nowhere/second.mp4"));
    let (fl, fr) = h.block_edges(FIRST);
    let x = |t: i64| fl + (fr - fl) * (t as f32 / (42 * SECOND) as f32);
    h.click(pos2(x(20 * SECOND), row.center().y));
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));
    h.click(pos2(x(10 * SECOND), row.center().y));
    assert_eq!(h.app.click_sel, [0]);
    h.key(Key::Delete, true);
    h.settle();
    assert_eq!(h.app.edit.clicks.as_ref().map(|c| c.list.len()), Some(1));
    assert!(h.app.multi(), "the clip stays");
}

#[test]
fn keys_get_a_row_on_the_strip_and_their_marks_move_in_the_clips_time() {
    let mut h = keys_harness();
    h.add_video("second.mp4", 10, 1);
    let row = h.widget(("clip-strip-overlay", "keys"));
    assert!(h.has("3 keys") && row.top() > h.at("video 2").y);
    let (fl, fr) = h.block_edges(FIRST);
    let x = |t: i64| fl + (fr - fl) * (t as f32 / (42 * SECOND) as f32);
    h.click(pos2(x(20 * SECOND), row.center().y));
    h.click(pos2(x(5 * SECOND), row.center().y));
    assert_eq!(h.app.key_sel, [0]);
    h.drag(pos2(x(5 * SECOND), row.center().y), pos2(x(7 * SECOND), row.center().y));
    let at = h.app.edit.keys.as_ref().unwrap().list[0].at;
    assert!((at - 7 * SECOND).abs() < SECOND / 5, "moved along the strip's clock: {at}");
}

#[test]
fn every_row_of_a_clip_drags_it_along_its_own_track() {
    let click = Click { button: Button::Left, down: 10 * SECOND, up: Some(10 * SECOND + SECOND / 10), x: 100.5, y: 100.5 };
    let mut h = Harness::with_clicks(1, Some(Payload { version: 1, scale: 1.0, clicks: vec![click] }));
    h.add_video("second.mp4", 10, 1);
    let place = |h: &Harness, source: usize| {
        let clip = h.project_clip(source);
        let track = h.app.project.as_ref().unwrap().project_for_tests().find(clip.key).unwrap().track;
        (track, clip.at)
    };
    assert_eq!(place(&h, 1), (1, 42 * SECOND));

    let (sl, sr) = h.block_edges("second.mp4");
    let desktop = h.sound_row("desktop");
    let from = pos2((sl + sr) / 2.0, desktop.bottom() - 4.0);
    h.shift_drag(from, from + vec2(40.0, 0.0));
    let (track, at) = place(&h, 1);
    assert!(track == 1 && at > 42 * SECOND, "by its sound, along its track: {track} {at}");
    h.undo();
    assert_eq!(place(&h, 1), (1, 42 * SECOND), "one step");

    let row = h.widget(("clip-strip-overlay", "clicks"));
    let (fl, fr) = h.block_edges(FIRST);
    let x = |t: i64| fl + (fr - fl) * (t as f32 / (42 * SECOND) as f32);
    let from = pos2(x(30 * SECOND), row.center().y);
    h.shift_drag(from, from + vec2(40.0, 0.0));
    let (track, at) = place(&h, 0);
    assert!(track == 0 && at > 0, "by its clicks: {track} {at}");
    h.undo();

    h.click(h.block(FIRST));
    let (fl, fr) = h.block_edges(FIRST);
    let x = |t: i64| fl + (fr - fl) * (t as f32 / (42 * SECOND) as f32);
    h.shift_drag(pos2(x(5 * SECOND), row.center().y), pos2(x(15 * SECOND), row.center().y));
    assert_eq!(h.app.click_sel, [0], "shift-drag picks clicks");
    assert_eq!(place(&h, 0), (0, 0), "and leaves the clip where it is");
}

#[test]
fn shift_dragging_the_end_of_a_piece_between_two_others_slows_that_piece_and_carries_the_rest() {
    use glint_core::clip::project::ClipId;
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    h.app.strip_single = true;
    h.settle();
    let keys = {
        let p = h.app.project.as_mut().unwrap().project_mut_for_tests();
        let b = p.split_clip(ClipId { track: 0, clip: 0 }, 10 * SECOND, SECOND / 30).unwrap();
        p.split_clip(b, 20 * SECOND, SECOND / 30).unwrap();
        [0, 1, 2].map(|i| p.clip(ClipId { track: 0, clip: i }).unwrap().key)
    };
    h.app.take_project_edit();
    h.settle();
    let clip = |h: &Harness, key: u32| {
        let p = h.app.project.as_ref().unwrap().project_for_tests();
        p.clip(p.find(key).unwrap()).unwrap().clone()
    };

    let block = h.widget(("clip-block", keys[1]));
    let after = h.widget(("clip-block", keys[2]));
    let (y, from, to) = (block.center().y, block.right() - 2.0, block.right() + block.width() * 0.5);
    let shift = Modifiers::SHIFT;
    let button = |x: f32, pressed| Event::PointerButton { pos: pos2(x, y), button: PointerButton::Primary, pressed, modifiers: shift };
    h.frame(vec![Event::ModifiersChanged(shift), Event::PointerMoved(pos2(from, y)), button(from, true)]);
    for k in 1..=8 {
        h.frame(vec![Event::PointerMoved(pos2(from + (to - from) * k as f32 / 8.0, y))]);
    }
    let held = (h.widget(("clip-block", keys[1])), h.widget(("clip-block", keys[2])));
    assert!(held.0.width() > block.width() * 1.3, "the piece grows under the pointer while it's held");
    assert!(held.1.left() > after.left() + 10.0, "and the one after it moves along before letting go");
    h.frame(vec![button(to, false)]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h.settle();
    let (first, middle, last) = (clip(&h, keys[0]), clip(&h, keys[1]), clip(&h, keys[2]));

    assert_eq!(first.len(), 10 * SECOND, "the piece before is untouched");
    assert!(middle.len() > 13 * SECOND && middle.edit.segments.iter().filter(|s| !s.removed).all(|s| s.speed.milli() < 1000), "the middle one plays slower: {}", middle.len());
    assert_eq!(last.at, middle.end(), "the rest follows on, no gap");
    assert_eq!(last.len(), 22 * SECOND);
}

#[test]
fn the_open_pieces_red_end_is_its_own_across_its_whole_width_even_over_the_next_piece() {
    use glint_core::clip::project::ClipId;
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    h.app.strip_single = true;
    h.settle();
    let keys = {
        let p = h.app.project.as_mut().unwrap().project_mut_for_tests();
        let b = p.split_clip(ClipId { track: 0, clip: 0 }, 10 * SECOND, SECOND / 30).unwrap();
        p.split_clip(b, 20 * SECOND, SECOND / 30).unwrap();
        [0, 1, 2].map(|i| p.clip(ClipId { track: 0, clip: i }).unwrap().key)
    };
    h.app.take_project_edit();
    h.settle();
    h.click(h.widget(("clip-block", keys[1])).center());
    h.settle();
    assert_eq!(h.app.project.as_ref().unwrap().current_for_tests(), keys[1]);
    let clip = |h: &Harness, key: u32| {
        let p = h.app.project.as_ref().unwrap().project_for_tests();
        p.clip(p.find(key).unwrap()).unwrap().clone()
    };

    let (block, last_block) = (h.widget(("clip-block", keys[1])), h.widget(("clip-block", keys[2])));
    let y = block.center().y;
    let edge_lit = |h: &Harness| h.rects.iter().any(|(r, _)| (r.right() - last_block.right()).abs() < 0.5 && (r.width() - 3.0).abs() < 0.5);
    h.frame(vec![Event::PointerMoved(last_block.center())]);
    assert!(!edge_lit(&h));
    h.frame(vec![Event::PointerMoved(pos2(last_block.right() - 2.0, y))]);
    assert!(edge_lit(&h), "a closed piece's edge lights up on its own side before it's taken");

    h.drag(pos2(block.right() + 3.0, y), pos2(block.right() - block.width() * 0.3, y));
    let (middle, last) = (clip(&h, keys[1]), clip(&h, keys[2]));

    assert!(middle.len() < 9 * SECOND, "the open piece is trimmed: {}", middle.len());
    assert_eq!(last.len(), 22 * SECOND, "the next piece keeps its start");
}

#[test]
fn the_open_clips_red_edges_trim_it_from_any_of_its_rows_and_mute_all_takes_every_track() {
    let mut h = Harness::opened(info(2, None, None), Some(index(2)));
    h.app.strip_single = true;
    h.settle();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let block = h.widget(("clip-block", key));
    let row = h.sound_row("spotifast.exe");
    let x = block.right() - 2.0;
    h.drag(pos2(x, row.center().y), pos2(x - block.width() * 0.25, row.center().y));
    let len = h.project_clip(0).len();
    assert!(len < 34 * SECOND && len > 28 * SECOND, "trimmed by its sound row's edge: {len}");
    assert_eq!(h.app.edit.range.end, len, "the editor has it");

    h.click(h.at("mute all"));
    assert_eq!(h.muted(), [true, true]);
    h.click(h.at("unmute all"));
    assert_eq!(h.muted(), [false, false]);
}

#[test]
fn trimmed_waveforms_stay_visible_with_the_whole_kept_clip_offscreen() {
    let mut h = Harness::opened(info(2, None, None), Some(index(2)));
    h.app.strip_single = true;
    h.app.peaks = vec![vec![128; (42 * SECOND / wave::BUCKET) as usize]; 2];
    h.settle();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let block = h.widget(("clip-block", key));
    let start = pos2(block.left() + 2.0, block.center().y);
    h.drag(start, block.center());
    let kept = h.widget(("clip-block", key));
    h.wheel(pos2(block.left() + 4.0, kept.center().y), 24.0);
    let (left, span) = h.strip_view().unwrap();
    assert!(left + span < h.project_clip(0).at);
    for name in ["desktop", "spotifast.exe"] {
        let row = h.sound_row(name);
        assert!(h.rects.iter().any(|(r, fill)| *fill == tracks::TRIMMED_SHADE && r.contains(row.center())));
        assert!(h.meshes.iter().any(|r| r.contains(row.center()) && r.width() > row.width() * 0.9 && r.height() <= row.height()), "{name}");
    }
}

#[test]
fn a_trimmed_start_shows_dimmed_beside_the_clip_the_view_fits_the_rest_and_a_click_there_shows_it() {
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    h.app.strip_single = true;
    h.settle();
    let key = h.app.project.as_ref().unwrap().current_for_tests();
    let block = h.widget(("clip-block", key));
    let y = block.center().y;
    h.drag(pos2(block.left() + 2.0, y), pos2(block.left() + block.width() * 0.25, y));
    let clip = h.project_clip(0);
    assert!(clip.at > 8 * SECOND && clip.at < 13 * SECOND, "trimmed where it plays: {}", clip.at);

    let kept = h.widget(("clip-block", key));
    assert_eq!(h.strip_view(), None, "not zoomed by hand");
    assert!(kept.width() > block.width() * 0.85, "the view fits what's left: {} of {}", kept.width(), block.width());
    let shade = |h: &Harness| h.rects.iter().any(|(r, fill)| *fill == tracks::TRIMMED_SHADE && (r.right() - kept.left()).abs() < 2.0 && r.width() > 20.0);
    assert!(shade(&h), "what's trimmed off shows dimmed before it");

    h.click(pos2(kept.left() - 30.0, y));
    let start = h.app.edit.range.start;
    assert!(h.app.pos > 0 && h.app.pos < start, "the playhead shows a trimmed frame: {} before {start}", h.app.pos);
}

#[test]
fn dragging_a_clip_moves_the_playhead_and_shift_dragging_moves_the_clip() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    let (fl, fr) = h.block_edges(FIRST);
    let y = h.block(FIRST).y;
    h.drag(pos2(fl + (fr - fl) * 0.2, y), pos2(fl + (fr - fl) * 0.6, y));
    assert_eq!(h.project_clip(0).at, 0, "the clip stays");
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")));
    assert!((h.app.pos - 25 * SECOND).abs() < 2 * SECOND, "the playhead followed: {}", h.app.pos);

    h.shift_drag(pos2(fl + (fr - fl) * 0.2, y), pos2(fl + (fr - fl) * 0.3, y));
    assert!(h.project_clip(0).at > 0, "shift moves it");
}

#[test]
fn the_timeline_grows_as_tall_as_its_top_edge_is_dragged_and_a_double_click_puts_it_back() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let before = h.sound_row("desktop").height();
    let edge = h.widget("clip-strip-divider").center();
    h.drag(edge, edge - vec2(0.0, 120.0));
    let taller = h.sound_row("desktop").height();
    assert!(taller > before + 10.0, "its rows grew: {before} to {taller}");

    let edge = h.widget("clip-strip-divider").center();
    let button = |pressed| Event::PointerButton { pos: edge, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.frame(vec![Event::PointerMoved(edge), button(true)]);
    h.frame(vec![button(false)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.settle();
    assert_eq!(h.sound_row("desktop").height(), before);
}

#[test]
fn an_empty_track_goes_in_every_clip_from_the_strip() {
    let mut h = Harness::new(1);
    h.add_video("second.mp4", 10, 1);
    h.click(h.at(tracks::ADD_EMPTY));
    assert_eq!(h.named_lanes("empty").len(), 2);
    assert!(h.has("empty"), "it has a row");
    h.undo();
    assert!(h.named_lanes("empty").is_empty());
}

#[test]
fn a_sound_piece_on_the_strip_is_picked_cut_with_s_and_silenced_by_right_click_or_delete() {
    let mut h = Harness::new(2);
    h.add_video("second.mp4", 10, 1);
    let clips = |h: &Harness| h.app.project.as_ref().unwrap().project_for_tests().clips().count();
    // the first clip's spotifast track, at 20 s
    let (fl, fr) = h.block_edges(FIRST);
    let row = h.widget(("clip-sound-mute", 1));
    let at20 = pos2(fl + (fr - fl) * 20.0 / 42.0, row.center().y + 1.0);
    h.click(at20);
    assert_eq!(h.app.path, PathBuf::from(format!("C:/nowhere/{FIRST}")), "it opens its clip");
    assert!(matches!(h.app.selected, Some(Selected::Audio { source: 1, .. })), "and picks the piece");
    assert!(h.has("cut · "), "S cuts sound now");
    h.key(Key::S, true);
    h.key(Key::S, false);
    h.settle();
    assert_eq!(h.app.edit.lanes[1].cuts.len(), 1, "cut there");
    assert_eq!(clips(&h), 2, "not a clip split");
    let cut = h.app.edit.lanes[1].cuts[0];
    // right-click the piece after the cut: silent; again: back
    let after = pos2(fl + (fr - fl) * 30.0 / 42.0, at20.y);
    h.right_click(after);
    assert!(h.app.edit.lanes[1].piece_mix(30 * SECOND).1);
    h.right_click(after);
    assert!(!h.app.edit.lanes[1].piece_mix(30 * SECOND).1);
    // delete on the picked piece silences it, the clip stays
    h.click(after);
    h.key(Key::Delete, true);
    h.settle();
    assert_eq!(clips(&h), 2);
    assert!(h.app.edit.lanes[1].piece_mix(30 * SECOND).1);
    assert!(!h.app.edit.lanes[1].piece_mix(cut - SECOND).1, "only that piece");
}

#[test]
fn one_video_is_edited_on_the_strip_and_still_saves_losslessly_when_it_can() {
    use glint_core::clip::project::ClipId;
    let mut h = Harness::opened(info(1, None, None), Some(index(1)));
    h.app.strip_single = true;
    h.settle();
    assert!(!h.has("video 1") && h.has("sound · muted tracks won't be in the file"), "the strip is its timeline, its one track unnamed as on the editor's own");
    let copied = |h: &Harness| matches!(h.app.job(), Some(Job::Video(v)) if v.video == Video::Copy);
    assert!(copied(&h), "untouched: copied as recorded");
    // cut 10–20 s out on the timeline: split at both, take the middle off
    let third = {
        let p = h.app.project.as_mut().unwrap().project_mut_for_tests();
        let b = p.split_clip(ClipId { track: 0, clip: 0 }, 10 * SECOND, SECOND / 30).unwrap();
        let c = p.split_clip(b, 20 * SECOND, SECOND / 30).unwrap();
        let key = p.clip(c).unwrap().key;
        p.remove_clip(b).unwrap();
        key
    };
    h.app.take_project_edit();
    h.settle();
    assert!(h.app.composed(), "a gap where the piece was: black there, so it's put together");
    // the rest pulled back against the first part: one recording in order again
    {
        let p = h.app.project.as_mut().unwrap().project_mut_for_tests();
        let id = p.find(third).unwrap();
        p.move_clip(id, 0, 10 * SECOND).unwrap();
    }
    h.settle();
    assert!(!h.app.composed(), "back to back: still one recording");
    assert!(copied(&h), "so it's still copied, losslessly");
    let Some(Job::Video(v)) = h.app.job() else { panic!() };
    let kept: Vec<_> = v.pieces.iter().map(|p| (p.start, p.end)).collect();
    assert_eq!(kept, [(0, 10 * SECOND), (20 * SECOND, 42 * SECOND)], "the cut-out stretch is a removed piece");
}

#[path = "marker_motion_tests.rs"]
mod marker_motion_tests;

#[path = "marker_snap_tests.rs"]
mod marker_snap_tests;

#[path = "mute_motion_tests.rs"]
mod mute_motion_tests;

#[path = "sound_tests.rs"]
mod sound_tests;
