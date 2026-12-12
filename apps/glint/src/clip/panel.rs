use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Id, Layout, Margin, Rect, Response, RichText, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use glint_core::clip::clicks::{ClickColor, ClickSize};
use glint_core::clip::keys::KeySize;
use glint_core::clip::export::{self, CodecChoice, Compress, Format, Job, MB, Reencode, TARGETS_MB, Video, VideoJob};
use glint_core::clip::info::Snap;
use glint_core::clip::math::{GIF_FPS, GIF_WARN_BYTES, SECOND, fmt_short};
use glint_core::record::Codec;
use glint_core::record::keys::Position;
use glint_ui::widgets::{self, Look, anim, ease, glide, mix, sans, semibold};

use super::{ClipApp, Note, PAD};

const ROW_GAP: f32 = 14.0;
const SAVE_H: f32 = 44.0;
const MORE_W: f32 = 40.0;
/// The size estimate and the line under it.
const EST_H: f32 = 52.0;
/// The lossless / re-encodes lines under the estimate.
const WHY_GAP: f32 = 6.0;
const WHY_LINE: f32 = 18.0;
const CLICK_COLORS: [([u8; 3], &str); 3] = [([0xFF, 0xD6, 0x0A], "yellow"), ([0x34, 0xC7, 0x59], "green"), ([0x0A, 0x84, 0xFF], "blue")];
const HEVC_TIP: &str = "hevc makes smaller files, but some pcs need the free “hevc video extensions” to play them";

fn label(ui: &mut Ui, look: &Look, text: &str) {
    ui.label(RichText::new(text).font(sans(12.0)).color(look.p.t3));
    ui.add_space(-2.0);
}

fn gap(ui: &mut Ui) {
    ui.add_space(ROW_GAP - 6.0);
}

enum Section {
    Output,
    Picture,
    Sound,
}

fn section(ui: &mut Ui, look: &Look, section: Section) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let painter = ui.painter();
    let c = r.left_center() + vec2(8.0, 1.0);
    let stroke = Stroke::new(1.35, look.p.t2);
    let label = match section {
        Section::Output => {
            painter.rect_stroke(Rect::from_center_size(c, vec2(14.0, 11.0)), 2, stroke, StrokeKind::Inside);
            painter.add(Shape::closed_line(vec![c + vec2(-2.0, -3.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 3.0)], stroke));
            "output"
        }
        Section::Picture => {
            painter.rect_stroke(Rect::from_center_size(c, vec2(14.0, 11.0)), 2, stroke, StrokeKind::Inside);
            painter.add(Shape::line(vec![c + vec2(-6.0, 3.0), c + vec2(-2.0, -1.0), c + vec2(1.0, 2.0), c + vec2(6.0, -2.0)], stroke));
            "picture"
        }
        Section::Sound => {
            super::preview::speaker(painter, c - vec2(1.0, 0.0), look.p.t2, true);
            "sound"
        }
    };
    painter.text(r.left_center() + vec2(24.0, 0.0), Align2::LEFT_CENTER, label, semibold(13.0), look.p.t1);
}

fn section_divider(ui: &mut Ui, look: &Look) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, look.p.line2));
}

fn picture_control<R>(ui: &mut Ui, look: &Look, name: &str, draw: impl FnOnce(&mut Ui, f32) -> R) -> R {
    ui.horizontal(|ui| {
        let (label, _) = ui.allocate_exact_size(vec2(72.0, 28.0), Sense::hover());
        ui.painter().text(label.left_center(), Align2::LEFT_CENTER, name, sans(12.0), look.p.t3);
        let width = ui.available_width();

        draw(ui, width)
    }).inner
}

/// A rounded choice; the accent wash slides in when chosen.
fn pill(ui: &mut Ui, look: &Look, text: &str, on: bool) -> Response {
    pill_padded(ui, look, text, on, 20.0)
}

fn pill_padded(ui: &mut Ui, look: &Look, text: &str, on: bool, padding: f32) -> Response {
    let p = &look.p;
    let g = ui.painter().layout_no_wrap(text.to_string(), sans(12.0), p.t1);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + padding, 26.0), Sense::click());
    let t = ease(anim(ui, resp.id.with("on"), on, 0.2));
    let h = anim(ui, resp.id.with("hov"), resp.hovered(), 0.12);
    let fill = mix(p.field, p.acc.gamma_multiply(0.16), t);
    let ring = mix(mix(p.line2, p.line3, h), p.acc, t);
    ui.painter().rect(rect, 13, fill, Stroke::new(1.0, ring), StrokeKind::Inside);
    let mut center = g.size() / 2.0;
    if text.bytes().all(|b| b.is_ascii_lowercase() || b == b' ') {
        center.y += 1.0;
    }
    ui.painter().galley(rect.center() - center, g, mix(p.t2, p.t1, t.max(h)));
    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, text));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A pill-shaped number field: accent while it holds a value, warning while that value can't be used.
fn pill_field(ui: &mut Ui, look: &Look, text: &mut String, hint: &str, name: &str, width: f32, warn: bool) -> Response {
    let p = &look.p;
    let (r, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    let bg = ui.painter().add(Shape::Noop);
    let edit = egui::TextEdit::singleline(text)
        .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(9, 0)))
        .font(sans(12.0))
        .text_color(p.t1)
        .hint_text(RichText::new(hint).font(sans(12.0)).color(p.t3))
        .align(Align2::LEFT_CENTER)
        .desired_width(width)
        .min_size(vec2(width, 26.0))
        .char_limit(6);
    let resp = ui.put(r, edit);
    ui.ctx().accesskit_node_builder(resp.id, |n| n.set_label(name));
    let f = anim(ui, resp.id.with("foc"), resp.has_focus(), 0.12);
    let on = !text.is_empty();
    let ring = if warn { p.warn } else if on { p.acc } else { mix(p.line2, p.t2, f) };
    let fill = if on && !warn { p.acc.gamma_multiply(0.16) } else { p.field };
    ui.painter().set(bg, egui::epaint::RectShape::new(r, 13, fill, Stroke::new(1.0, ring), StrokeKind::Inside));
    resp
}

fn sound_line(job: &Job, tracks: usize) -> String {
    match job {
        Job::Gif(_) => "no sound (gif)".into(),
        Job::Video(v) if v.tracks.is_empty() => "no sound".into(),
        Job::Video(v) if v.combine => match v.tracks.iter().filter(|t| t.source.is_none()).count() {
            0 => "sound combined into 1 track".into(),
            n => format!("sound combined into 1 track + {n} empty"),
        },
        Job::Video(v) if v.tracks.len() == 1 && v.tracks[0].source.is_some() && tracks == 1 => "with sound".into(),
        Job::Video(v) => format!("{} sound track{}", v.tracks.len(), if v.tracks.len() == 1 { "" } else { "s" }),
    }
}

fn fps_label(fps: f64) -> String {
    if (fps - fps.round()).abs() < 0.01 { format!("{fps:.0} fps") } else { format!("{fps:.2} fps") }
}

fn mbps(bps: u32) -> String {
    let m = bps as f64 / 1e6;
    if m >= 10.0 { format!("{m:.0} Mbps") } else { format!("{m:.1} Mbps") }
}

fn codec_name(c: Codec) -> &'static str {
    match c {
        Codec::H264 => "h.264",
        Codec::Hevc => "hevc",
    }
}

/// A reason the picture is made anew, in a few words.
fn why_label(r: Reencode) -> String {
    match r {
        Reencode::Gif => "gif".into(),
        Reencode::Clicks => "clicks drawn in".into(),
        Reencode::Keys => "keys drawn in".into(),
        Reencode::Crop => "cropped".into(),
        Reencode::Speed => "speed changed".into(),
        Reencode::Fade => "audio fade at a cut".into(),
        Reencode::Height(h) => format!("{h}p"),
        Reencode::Fps(f) => format!("{f} fps"),
        Reencode::Compress => "compress".into(),
        Reencode::Bitrate => "custom bitrate".into(),
        Reencode::Codec(c) => codec_name(c).into(),
        Reencode::Size(mb) => format!("≤ {mb} MB"),
        Reencode::Unindexed => "can't copy this file".into(),
    }
}

/// What undoing a reason does, for the ones a click undoes.
fn undo_label(r: Reencode) -> Option<&'static str> {
    Some(match r {
        Reencode::Clicks => "hide clicks",
        Reencode::Keys => "hide keys",
        Reencode::Crop => "reset the crop",
        Reencode::Speed => "reset pieces to 1× speed",
        Reencode::Height(_) => "original resolution",
        Reencode::Fps(_) => "original frame rate",
        Reencode::Compress => "don't compress",
        Reencode::Bitrate => "auto bitrate",
        Reencode::Codec(_) => "same codec as the source",
        Reencode::Size(_) => "no size limit",
        Reencode::Gif | Reencode::Fade | Reencode::Unindexed => return None,
    })
}

/// Why a copy starts on the keyframe before the trim, in a few words.
fn snap_label(s: Snap) -> &'static str {
    match s {
        Snap::Setup => "its encoding can't be matched",
        Snap::Reordered => "it has b-frames",
        Snap::Codec => "windows lacks its codec",
    }
}

/// `t` in seconds, with a tenth (a hundredth under 0.1 s).
fn secs(t: i64) -> String {
    let s = t as f64 / SECOND as f64;
    if s < 0.1 { format!("{s:.2} s") } else { format!("{s:.1} s") }
}

/// What a copied picture does at its cuts, for the line under the estimate.
#[derive(Clone, Copy)]
struct Cuts {
    /// How much sooner than the trim start it starts, on a keyframe.
    early: i64,
    /// How much is encoded again at the cuts, and at how many.
    anew: i64,
    at: usize,
    /// All of it: no keyframe falls inside the cut.
    all: bool,
    snap: Option<Snap>,
}

impl ClipApp {
    pub(super) fn panel(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        let p = look.p;
        ui.painter().vline(rect.left() + 0.5, rect.y_range(), Stroke::new(1.0, p.line));
        let inner = rect.shrink(PAD);
        let gif = self.saved.export.format == Format::Gif;
        let save_row = Rect::from_min_max(pos2(inner.left(), inner.bottom() - SAVE_H), inner.max);
        let est_h = if gif { EST_H } else { EST_H + WHY_GAP + 3.0 * WHY_LINE };
        let est = Rect::from_min_max(pos2(inner.left(), save_row.top() - 14.0 - est_h), pos2(inner.right(), save_row.top() - 14.0));
        let top = Rect::from_min_max(inner.min, pos2(inner.right(), est.top() - ROW_GAP));
        ui.painter().hline(est.x_range(), est.top() - 8.0, Stroke::new(1.0, p.line2));
        if self.info().is_none() {
            ui.painter().text(inner.left_top(), Align2::LEFT_TOP, "export", semibold(15.0), p.t1);
            return;
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(top).layout(Layout::top_down(Align::Min)));
        let planned = egui::ScrollArea::vertical()
            .id_salt("clip-panel-rows")
            .auto_shrink([false, false])
            .max_height(top.height())
            .show(&mut child, |ui| {
                self.rows(ui, look);
                let plan = self.plan();
                let settings = self.saved.export;
                if settings.format == Format::Video {
                    let bitrate = match &plan {
                        Some((Job::Video(VideoJob { video: Video::Encode { bitrate, .. }, .. }), _)) => Some(*bitrate),
                        _ => None,
                    };
                    self.more_options(ui, look, bitrate);
                    if self.saved.export != settings {
                        return self.plan();
                    }
                }

                plan
            }).inner;
        let mut lines = None;
        if self.composed() {
            self.project_estimate(ui, look, est);
        } else if let (Some((job, why)), Some(src)) = (&planned, self.source()) {
            let painter = ui.painter();
            if matches!(job, Job::Video(VideoJob { video: Video::Encode { qp: Some(_), .. }, .. })) {
                let r = painter.text(est.left_top(), Align2::LEFT_TOP, "size varies", semibold(26.0), p.t1);
                ui.interact(r, Id::unique("clip-variable-size"), Sense::hover())
                    .on_hover_text("constant quality uses as many bytes as the footage needs · choose a size limit for a byte budget");
            } else {
                let bytes = export::estimate(job, &src);
                let over = self.saved.export.target_mb.is_some_and(|mb| bytes > mb as u64 * MB)
                    || matches!(job, Job::Gif(_)) && bytes > GIF_WARN_BYTES;
                let color = mix(p.t1, p.warn, anim(ui, Id::unique("clip-est-over"), over, 0.3));
                painter.text(est.left_top(), Align2::LEFT_TOP, format!("≈ {}", export::size_label(bytes)), semibold(26.0), color);
            }
            let tracks = src.info.tracks.len();
            let sub = format!("{} of {} · {}", fmt_short(job.len()), fmt_short(src.info.duration), sound_line(job, tracks));
            painter.text(est.left_top() + vec2(0.0, EST_H), Align2::LEFT_BOTTOM, sub, sans(12.0), p.t3);
            if let Job::Video(v) = job {
                let anew = v.cut_anew();
                let at = v.pieces.iter().filter(|pc| pc.key > pc.lead).count();
                lines = Some((why, Cuts { early: v.early(), anew, at, all: anew > 0 && anew >= job.len(), snap: export::snap(&src) }));
                if v.tracks.iter().any(|track| track.source.is_some() && !v.copies(track)) {
                    painter.text(pos2(est.left(), est.bottom() - WHY_LINE / 2.0), Align2::LEFT_CENTER,
                        "sound re-encoded", sans(12.0), p.t3);
                }
            }
        }
        if let Some((why, cuts)) = lines {
            let area = Rect::from_min_max(est.left_top() + vec2(0.0, EST_H + WHY_GAP), est.right_bottom());
            self.why_line(ui, look, area, why, cuts);
        }
        self.save_button(ui, look, save_row, gif);
    }

    /// Whether the video is copied as recorded or made anew, and why, each reason a click away
    /// from undone; under a copy, how much of it is encoded again at the cuts, or how much earlier
    /// than the trim it starts.
    fn why_line(&mut self, ui: &mut Ui, look: &Look, area: Rect, why: &[Reencode], cuts: Cuts) {
        let p = look.p;
        // a changed line fades in rather than snapping
        let state = (cuts.early > self.frame_len(), cuts.anew > 0, cuts.all);
        let key = Id::unique("clip-why").with(format!("{why:?}")).with(state);
        let since = ui.ctx().data_mut(|d| {
            let at = d.get_temp_mut_or_insert_with(Id::unique("clip-why-at"), || (key, self.now));
            if at.0 != key {
                *at = (key, self.now);
            }
            self.now - at.1
        });
        let fade = ease((since / 0.2).min(1.0) as f32);
        if fade < 1.0 {
            ui.ctx().request_repaint();
        }
        let mut painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        painter.set_opacity(fade);
        let line = |k: usize| area.top() + WHY_LINE * (k as f32 + 0.5);
        let font = sans(12.0);
        if why.is_empty() && cuts.all {
            let x = painter.text(pos2(area.left(), line(0)), Align2::LEFT_CENTER, "re-encodes ·", font.clone(), p.t3).right() + 5.0;
            let r = painter.text(pos2(x, line(0)), Align2::LEFT_CENTER, "no keyframe inside the cut", font, p.t2);
            ui.interact(r, Id::unique("clip-no-key"), Sense::hover())
                .on_hover_text("only frames from a keyframe on can be copied, and none falls inside this cut");
            return;
        }
        if why.is_empty() {
            let (x, y) = (area.left(), line(0));
            let check = vec![pos2(x + 1.0, y), pos2(x + 4.5, y + 3.5), pos2(x + 11.0, y - 3.5)];
            painter.add(Shape::line(check, Stroke::new(1.6, p.acc)));
            let word = painter.text(pos2(x + 17.0, y), Align2::LEFT_CENTER, "lossless", font.clone(), p.t1);
            let (rest, tip) = if cuts.anew > 0 {
                let s = if cuts.at > 1 { "s" } else { "" };
                let rest = format!("· {} re-encoded at the cut{s}", secs(cuts.anew));
                (rest, "copied as recorded, frame for frame, but for the few from each cut to the next keyframe")
            } else {
                ("· no re-encode".to_string(), "the video is copied as recorded, frame for frame")
            };
            painter.text(pos2(word.right() + 5.0, y), Align2::LEFT_CENTER, rest, font.clone(), p.t3);
            ui.interact(word.union(Rect::from_center_size(pos2(x + 6.0, y), vec2(12.0, 12.0))), Id::unique("clip-lossless"), Sense::hover())
                .on_hover_text(tip);
            if cuts.early > self.frame_len() {
                let (text, tip) = match cuts.snap.map(snap_label) {
                    Some(why) => (
                        format!("starts {} early: {why}", secs(cuts.early)),
                        format!("{why}, so a copy can't start on any frame: it starts on the keyframe just before your trim start"),
                    ),
                    None => (
                        format!("starts {} early, on a keyframe", secs(cuts.early)),
                        "a copy can only start on a keyframe: the one just before your trim start".to_string(),
                    ),
                };
                let r = painter.text(pos2(x, line(1)), Align2::LEFT_CENTER, text, font, p.t3);
                ui.interact(r, Id::unique("clip-early"), Sense::hover()).on_hover_text(tip);
            }
            return;
        }
        let mut x = painter.text(pos2(area.left(), line(0)), Align2::LEFT_CENTER, "re-encodes ·", font.clone(), p.t3).right() + 5.0;
        let mut row = 0;
        let mut undo = None;
        let shown: Vec<Reencode> = why.iter().copied().filter(|r| *r != Reencode::Gif).collect();
        for (i, &r) in shown.iter().enumerate() {
            let last = i + 1 == shown.len();
            let text = if last { why_label(r) } else { format!("{},", why_label(r)) };
            let g = painter.layout_no_wrap(text, font.clone(), p.t2);
            if x + g.size().x > area.right() && row == 0 {
                (row, x) = (1, area.left());
            }
            let y = line(row);
            let r_text = Rect::from_min_size(pos2(x, y - g.size().y / 2.0), g.size());
            let color = match undo_label(r) {
                Some(action) => {
                    let tip = if shown.len() == 1 { format!("{action}: lossless again") } else { action.to_string() };
                    let resp = ui
                        .interact(r_text.expand2(vec2(2.0, 2.0)), Id::unique(("clip-why-item", i)), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(tip);
                    resp.widget_info(|| WidgetInfo::labeled(Role::Link, true, action));
                    let h = anim(ui, resp.id.with("hov"), resp.hovered(), 0.1);
                    let underline = r_text.left()..=r_text.right() - if last { 0.0 } else { 3.0 };
                    painter.hline(underline, r_text.bottom() + 1.0, Stroke::new(1.0, mix(p.line2, p.t2, h)));
                    if resp.clicked() {
                        undo = Some(r);
                    }
                    mix(p.t2, p.t1, h)
                }
                None => p.t3,
            };
            painter.galley(r_text.min, g, color);
            x = r_text.right() + 5.0;
        }
        if let Some(r) = undo {
            self.undo_reencode(r);
        }
    }

    /// Takes back the one choice that makes the picture be made anew.
    fn undo_reencode(&mut self, r: Reencode) {
        let s = &mut self.saved.export;
        match r {
            Reencode::Clicks => {
                self.change(|e| e.clicks.as_mut().map(|c| c.shown = false).is_some());
            }
            Reencode::Keys => {
                self.change(|e| e.keys.as_mut().map(|k| k.shown = false).is_some());
            }
            Reencode::Crop => {
                self.cropping = None;
                self.change(|e| e.crop.take().is_some());
            }
            Reencode::Speed => {
                self.reset_piece_speeds();
            }
            Reencode::Height(_) => s.height = None,
            Reencode::Fps(_) => s.fps = None,
            Reencode::Compress => s.set_compress(None),
            Reencode::Bitrate => {
                s.set_kbps(None);
                self.custom_mbps.clear();
            }
            Reencode::Codec(_) => s.codec = CodecChoice::Same,
            Reencode::Size(_) => {
                s.set_target(None);
                self.custom_mb.clear();
            }
            Reencode::Gif | Reencode::Fade | Reencode::Unindexed => {}
        }
    }

    fn rows(&mut self, ui: &mut Ui, look: &Look) {
        let p = look.p;
        let Some(info) = self.info() else { return };
        let project = self.project.as_ref().filter(|_| self.multi());
        let (info, crop) = project.map_or((info, self.edit.crop), |state| state.output_picture(&self.edit));
        let (size, src_fps) = (info.size, info.fps);
        let unmuted = project.map_or_else(
            || self.edit.lanes.iter().filter(|lane| !lane.muted && lane.source.is_some()).count(),
            |state| state.output_sound_choices(&self.edit),
        );
        let show_sound = unmuted > 0 || (project.is_none() && self.edit.lanes.iter().any(|lane| !lane.muted));
        let width = ui.available_width();
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.label(RichText::new("export").font(semibold(15.0)).color(p.t1));
        gap(ui);

        section(ui, look, Section::Output);
        let s = &mut self.saved.export;
        let formats = [(Format::Video, "video"), (Format::Gif, "gif")];
        widgets::segmented(ui, look, &mut s.format, &formats, Some(width));
        gap(ui);
        let video = s.format == Format::Video;

        label(ui, look, "size");
        let (custom, custom_mbps) = (&mut self.custom_mb, &mut self.custom_mbps);
        let compressing = video && s.compress.is_some();
        let limited = s.target_mb.is_some() || !custom.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if pill(ui, look, "original", !limited && !compressing).clicked() {
                s.set_target(None);
                s.set_compress(None);
                custom.clear();
                s.set_kbps(None);
                custom_mbps.clear();
            }
            if video
                && pill(ui, look, "compress", compressing)
                    .on_hover_text(if cfg!(target_os = "macos") {
                        "re-encodes at a lower target bitrate. stronger compression uses fewer bits"
                    } else {
                        "re-encodes at one steady quality: much smaller and hard to tell apart; how much smaller depends on the video"
                    })
                    .clicked()
                && !compressing
            {
                s.set_compress(Some(Compress::default()));
                custom.clear();
                custom_mbps.clear();
            }
            if pill(ui, look, "size limit", limited).clicked() && !limited {
                s.set_target(Some(25));
                custom_mbps.clear();
            }
        });
        if s.target_mb.is_some() || !custom.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 6.0);
                for mb in TARGETS_MB {
                    if pill_padded(ui, look, &format!("≤ {mb} MB"), s.target_mb == Some(mb) && custom.is_empty(), 12.0).clicked() {
                        s.set_target(Some(mb));
                        custom.clear();
                        custom_mbps.clear();
                    }
                }
                let resp = pill_field(ui, look, custom, "… MB", "size limit in MB", 48.0, false)
                    .on_hover_text("your own limit in MB");
                if resp.changed() {
                    custom.retain(|c| c.is_ascii_digit());
                    s.set_target(custom.parse::<u32>().ok().filter(|&mb| mb > 0));
                    if s.target_mb.is_some() {
                        custom_mbps.clear();
                    }
                }
            });
        }
        if compressing && let Some(level) = &mut s.compress {
            gap(ui);
            label(ui, look, "compression");
            let levels = [(Compress::Light, "light"), (Compress::Medium, "medium"), (Compress::Strong, "strong")];
            widgets::segmented(ui, look, level, &levels, Some(width))
                .on_hover_text("stronger is smaller and loses a little more detail in busy scenes");
        }
        gap(ui);
        section_divider(ui, look);
        section(ui, look, Section::Picture);

        let crop = crop.filter(|c| !c.is_full(size)).map(|c| c.even(size));
        let base = export::base_size(size, crop);
        let labels = |h: Option<u32>| {
            let (w, h) = export::scaled(base, h);
            if crop.is_some() { format!("{w}×{h}") } else { format!("{h}p") }
        };
        let heights = export::heights(base);
        let chosen = s.height.filter(|h| heights.contains(h));
        let mut items = vec![format!("{} (original)", labels(None))];
        items.extend(heights.iter().map(|&h| labels(Some(h))));
        let current = match chosen {
            Some(h) => labels(Some(h)),
            None => items[0].clone(),
        };
        if let Some(i) = picture_control(ui, look, "resolution", |ui, w| widgets::dropdown(ui, look, &current, &items, w)) {
            s.height = i.checked_sub(1).map(|i| heights[i]);
        }

        if s.format == Format::Gif {
            let items: Vec<String> = GIF_FPS.iter().map(|f| format!("{f} fps")).collect();
            let picked = picture_control(ui, look, "frame rate", |ui, w| {
                widgets::dropdown(ui, look, &format!("{} fps", s.gif_fps), &items, w)
            });
            if let Some(i) = picked {
                s.gif_fps = GIF_FPS[i];
            }
        } else {
            let rates = export::frame_rates(src_fps);
            if !rates.is_empty() {
                let original = format!("{} (original)", fps_label(src_fps));
                let mut items = vec![original.clone()];
                items.extend(rates.iter().map(|&f| format!("{f} fps")));
                let rows: Vec<(&str, &str)> = items.iter().map(|i| (i.as_str(), "")).collect();
                let current = s.fps.filter(|f| rates.contains(f)).map_or(original, |f| format!("{f} fps"));
                let d = picture_control(ui, look, "frame rate", |ui, w| {
                    widgets::dropdown_detail(ui, look, &current, &rows, w, width)
                });
                ui.ctx().accesskit_node_builder(d.response.id, |n| n.set_label("frame rate"));
                d.response.on_hover_text("fewer frames per second make a smaller file; the timing stays exact");
                if let Some(i) = d.picked {
                    s.fps = i.checked_sub(1).map(|i| rates[i]);
                }
            }
        }
        if video && show_sound {
            gap(ui);
            section_divider(ui, look);
            section(ui, look, Section::Sound);
            if unmuted > 1 {
                let modes = [(false, "separate"), (true, "mix down")];
                widgets::segmented(ui, look, &mut s.combine, &modes, Some(width))
                    .on_hover_text("mix down puts the sound in one track, for players that only play the first one");
            } else {
                label(ui, look, "no mix needed");
            }
        }
    }

    /// The advanced encoding disclosure: bitrate and codec, sliding open under its header.
    fn more_options(&mut self, ui: &mut Ui, look: &Look, bitrate: Option<u32>) {
        let p = look.p;
        let width = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(width, 22.0), Sense::click());
        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() {
            self.saved.more = !self.saved.more;
        }
        let open = self.saved.more;
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "advanced encoding"));
        ui.ctx().accesskit_node_builder(resp.id, |n| n.set_expanded(open));
        let t = ease(anim(ui, Id::unique("clip-more-open"), open, 0.22));
        let h = anim(ui, resp.id.with("hov"), resp.hovered(), 0.12);
        let color = mix(p.t2, p.t1, h);
        let c = pos2(r.left() + 5.0, r.center().y);
        let turn = std::f32::consts::FRAC_PI_2 * t;
        let point = |x: f32, y: f32| c + vec2(x * turn.cos() - y * turn.sin(), x * turn.sin() + y * turn.cos());
        ui.painter().add(Shape::line(vec![point(-2.0, -4.0), point(2.0, 0.0), point(-2.0, 4.0)], Stroke::new(1.5, color)));
        ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, "advanced encoding", sans(13.0), color);
        if t <= 0.0 {
            return;
        }
        let height_id = Id::unique("clip-more-height");
        let full = ui.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(140.0);
        let at = ui.cursor().min + vec2(0.0, 6.0);
        let shown = Rect::from_min_size(at, vec2(width, full * t));
        let mut body = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(width, 2000.0))).layout(Layout::top_down(Align::Min)),
        );
        body.set_clip_rect(shown.intersect(ui.clip_rect()));
        body.set_opacity(t);
        body.spacing_mut().item_spacing = vec2(6.0, 6.0);
        self.more_rows(&mut body, look, bitrate);
        let measured = body.min_rect().height();
        ui.data_mut(|d| d.insert_temp(height_id, measured));
        ui.advance_cursor_after_rect(shown);
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
    }

    fn more_rows(&mut self, ui: &mut Ui, look: &Look, effective: Option<u32>) {
        let p = look.p;
        let width = ui.available_width();
        let source = self.info().and_then(|i| i.codec);
        let s = &mut self.saved.export;
        label(ui, look, "bitrate");
        let (text, sizes) = (&mut self.custom_mbps, &mut self.custom_mb);
        let warn = !text.is_empty() && export::parse_mbps(text).is_none();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            let auto = s.kbps.is_none() && (text.is_empty() || warn);
            if pill(ui, look, "auto", auto)
                .on_hover_text("from the size limit when one is set, otherwise about the source's quality")
                .clicked()
            {
                s.set_kbps(None);
                text.clear();
            }
            let resp = pill_field(ui, look, text, "… Mbps", "bitrate in Mbps", 72.0, warn)
                .on_hover_text("your own video bitrate, 0.2 to 200 Mbps; replaces the size limit");
            if resp.changed() {
                text.retain(|c| c.is_ascii_digit() || c == '.' || c == ',');
                s.set_kbps(export::parse_mbps(text));
                if s.kbps.is_some() {
                    sizes.clear();
                }
            }
            if let (None, Some(_), Some(bps)) = (s.kbps, s.target_mb, effective) {
                ui.label(RichText::new(format!("· {}", mbps(bps))).font(sans(12.0)).color(p.t3));
            }
        });
        gap(ui);

        label(ui, look, "codec");
        let mut choices = vec![(CodecChoice::Same, format!("same as source ({})", codec_name(source.unwrap_or(Codec::H264))))];
        choices.push((CodecChoice::H264, "h.264".into()));
        if self.hevc || s.codec == CodecChoice::Hevc {
            choices.push((CodecChoice::Hevc, "hevc".into()));
        }
        let rows: Vec<(&str, &str)> = choices.iter().map(|(_, n)| (n.as_str(), "")).collect();
        let current = choices.iter().find(|(c, _)| *c == s.codec).map_or(choices[0].1.clone(), |(_, n)| n.clone());
        let d = widgets::dropdown_detail(ui, look, &current, &rows, width, width);
        ui.ctx().accesskit_node_builder(d.response.id, |n| n.set_label("codec"));
        d.response.on_hover_text(HEVC_TIP);
        if let Some(i) = d.picked {
            s.codec = choices[i].0;
        }
    }

    pub(super) fn clicks_style(&mut self, ui: &mut Ui, look: &Look) {
        let width = ui.available_width();
        label(ui, look, "click style");
        let look_ = &mut self.saved.export.clicks;
        let sizes = [(ClickSize::Small, "small"), (ClickSize::Normal, "normal"), (ClickSize::Large, "large")];
        widgets::segmented(ui, look, &mut look_.size, &sizes, Some(width));
        let accent = Color32::from_rgb(self.accent[0], self.accent[1], self.accent[2]);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            let mut choices = vec![(ClickColor::Accent, accent, "accent"), (ClickColor::White, Color32::WHITE, "white")];
            choices.extend(CLICK_COLORS.iter().map(|&(rgb, name)| (ClickColor::Custom(rgb), Color32::from_rgb(rgb[0], rgb[1], rgb[2]), name)));
            for (choice, color, name) in choices {
                let resp = widgets::swatch(ui, look, color, look_.color == choice).on_hover_text(name);
                resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, look_.color == choice, format!("click colour: {name}")));
                if resp.clicked() {
                    look_.color = choice;
                }
            }
        });
    }

    pub(super) fn keys_style(&mut self, ui: &mut Ui, look: &Look) {
        let width = ui.available_width();
        label(ui, look, "keystroke style");
        let look_ = &mut self.saved.export.keys;
        let places = [(Position::Left, "left"), (Position::Centre, "centre"), (Position::Right, "right")];
        widgets::segmented(ui, look, &mut look_.pos, &places, Some(width));
        let sizes = [(KeySize::Small, "small"), (KeySize::Normal, "normal"), (KeySize::Large, "large")];
        widgets::segmented(ui, look, &mut look_.size, &sizes, Some(width));
    }

    fn save_button(&mut self, ui: &mut Ui, look: &Look, mut row: Rect, gif: bool) {
        let p = look.p;
        if !matches!(self.toast.as_ref().map(|t| &t.note), Some(Note::Saved))
            && let Some(file) = &mut self.last_export
        {
            let tile = Rect::from_min_size(row.min, vec2(56.0, row.height()));
            row.min.x = tile.right() + 8.0;
            if let Some(action) = file.compact(ui, look, tile) {
                self.share_export(action);
            }
        }

        self.save_rect = row;
        let go = Rect::from_min_max(row.min, pos2(row.right() - MORE_W, row.bottom()));
        let more = Rect::from_min_max(pos2(go.right(), row.top()), row.max);
        let ready = self.info.is_ok();
        let go_resp = ui.interact(go, Id::unique("clip-save"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let more_resp = ui
            .interact(more, Id::unique("clip-more"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("more ways to save");
        let since = self.now - self.flash;
        let progress = self.task.as_ref().map(|t| t.permille.load(Ordering::Relaxed) as f32 / 1000.0);
        let label = match (&self.task, &self.upload) {
            (Some(_), _) if go_resp.hovered() => "cancel".to_string(),
            (Some(t), _) if t.copy => "saving…".to_string(),
            (Some(_), _) => format!("saving {} %", (progress.unwrap_or(0.0) * 100.0).round()),
            #[cfg(target_os = "macos")]
            (None, Some(_)) if go_resp.hovered() => "cancel upload".to_string(),
            (None, Some(u)) => format!("uploading to {}…", u.host),
            _ if since < super::SAVED_FLASH => "saved ✓".to_string(),
            _ if gif => "save gif".to_string(),
            _ => "save".to_string(),
        };
        if since < super::SAVED_FLASH {
            ui.ctx().request_repaint();
        }
        go_resp.widget_info(|| WidgetInfo::labeled(Role::Button, ready, &label));
        more_resp.widget_info(|| WidgetInfo::labeled(Role::Button, ready, "more ways to save"));
        let h = anim(ui, go_resp.id.with("hov"), go_resp.hovered(), 0.12);
        let hm = anim(ui, more_resp.id.with("hov"), more_resp.hovered() || self.menu, 0.12);
        let d = anim(ui, go_resp.id.with("prs"), go_resp.is_pointer_button_down_on(), 0.08);
        let painter = ui.painter();
        let left = egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 };
        let right = egui::CornerRadius { nw: 0, sw: 0, ne: 8, se: 8 };
        painter.rect_filled(go, left, mix(mix(p.acc, p.acch, h), p.accp, d));
        painter.rect_filled(more, right, mix(p.acc, p.acch, hm));
        painter.vline(more.left(), more.y_range(), Stroke::new(1.0, Color32::from_black_alpha(50)));
        let target = match (progress, since < super::SAVED_FLASH) {
            (Some(f), _) => f,
            (None, true) => 1.0,
            _ => 0.0,
        };
        let fill = glide(ui, Id::unique("clip-save-fill"), target, if target == 0.0 { 0.0 } else { 0.1 });
        let fade = if self.task.is_none() && since >= super::SAVED_FLASH { 0.0 } else { 1.0 };
        if fill > 0.0 && fade > 0.0 {
            let r = Rect::from_min_size(go.min, vec2(go.width() * fill, go.height()));
            painter.rect_filled(r, left, Color32::from_white_alpha(56));
        }
        painter.with_clip_rect(go.intersect(painter.clip_rect())).text(go.center(), Align2::CENTER_CENTER, &label, semibold(15.0), p.on_acc);
        let c = more.center();
        let chevron = vec![c + vec2(-4.5, -2.0), c + vec2(0.0, 2.5), c + vec2(4.5, -2.0)];
        painter.add(Shape::line(chevron, Stroke::new(1.6, p.on_acc)));
        if go_resp.clicked() && ready {
            match &self.task {
                Some(t) => t.cancel.store(true, Ordering::Relaxed),
                None if self.upload.is_none() => self.save(),
                #[cfg(target_os = "macos")]
                None => crate::upload::cancel(self.upload.as_ref().map(|upload| upload.path.as_path())),
                #[cfg(windows)]
                None => {}
            }
        }
        if more_resp.clicked() {
            self.menu = !self.menu;
            self.sheet = false;
        }
    }
}
