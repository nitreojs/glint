use eframe::egui::{Align2, CursorIcon, Id, RichText, Role, Sense, Stroke, Ui, WidgetInfo, vec2};
use glint_core::clip::export::{self, CodecChoice, Format, Job, MB, Reencode, Video, VideoJob};
use glint_core::clip::info::Snap;
use glint_core::clip::math::{GIF_WARN_BYTES, SECOND, fmt_clock};
use glint_ui::widgets::{Look, anim, ease, mix, sans, semibold};

use super::super::{ClipApp, backend, preview};
use super::{codec_name, video_icon};

pub(super) struct Summary {
    pub(super) bitrate: Option<u32>,
    bytes: Option<u64>,
    duration: i64,
    video: &'static str,
    reasons: Vec<Reencode>,
    detail: Option<String>,
    early: Option<Snap>,
    fits: Option<u64>,
    audio: String,
    empty: usize,
    mixed: bool,
}

fn audio_status(count: usize, copied: usize, mixed: bool, exact: bool) -> String {
    let tracks = if count == 1 { "track" } else { "tracks" };

    if count == 0 {
        "none".into()
    } else if mixed {
        "re-encode · mix down".into()
    } else if exact {
        "re-encode · exact cut".into()
    } else if count == copied {
        format!("copy · {count} {tracks}")
    } else if copied == 0 {
        format!("re-encode · {count} {tracks}")
    } else {
        format!("copy {copied} · re-encode {}", count - copied)
    }
}

fn early_warning(video: &VideoJob) -> String {
    let mut cuts = video.pieces.iter().filter(|p| p.lead < p.start);
    let Some(first) = cuts.next() else {
        return String::new();
    };
    let count = cuts.count() + 1;
    let offset = secs(first.start - first.lead);

    if count > 1 {
        format!("{count} cuts start early at prior keyframes")
    } else if video.early() > 0 {
        format!("starts {offset} early at the prior keyframe")
    } else {
        format!("one cut starts {offset} early at a keyframe")
    }
}

impl ClipApp {
    pub(super) fn export_summary(&self, composed: bool) -> Result<Summary, String> {
        if composed {
            let job = self.compose_job()?;
            let count = job.parts.len();
            let videos = if count == 1 { "video" } else { "videos" };
            let mixed = self.saved.export.combine
                && self
                    .project
                    .as_ref()
                    .is_some_and(|s| s.output_sound_choices(&self.edit).len() > 1);

            return Ok(Summary {
                bitrate: Some(job.bitrate),
                bytes: job.qp.is_none().then(|| job.estimate()),
                duration: job.len,
                video: "full re-encode",
                reasons: Vec::new(),
                detail: Some(format!(
                    "{count} {videos} · {}×{} at {:.0} fps",
                    job.size.0, job.size.1, job.fps
                )),
                early: None,
                fits: None,
                audio: audio_status(job.tracks.len(), 0, mixed, false),
                empty: 0,
                mixed,
            });
        }

        let (job, reasons) = self.plan().ok_or("no video")?;
        let source = self.source().ok_or("no video")?;
        let duration = job.len();
        let mut plan = Summary {
            bitrate: None,
            bytes: None,
            duration,
            video: "full re-encode",
            reasons,
            detail: None,
            early: None,
            fits: None,
            audio: String::new(),
            empty: 0,
            mixed: false,
        };

        if let Job::Video(video) = &job {
            let encoded = video.cut_anew();
            let copied = video
                .tracks
                .iter()
                .filter(|track| backend::copies_audio(video, track))
                .count();
            plan.empty = video
                .tracks
                .iter()
                .filter(|track| track.source.is_none())
                .count();
            let recorded = video.tracks.len() - plan.empty;
            plan.audio = audio_status(recorded, copied, video.combine, encoded > 0);
            plan.mixed = video.combine;
            match video.video {
                Video::Encode { bitrate, qp, .. } => {
                    plan.bitrate = Some(bitrate);
                    if qp.is_some() {
                        return Ok(plan);
                    }
                }
                Video::Copy => {
                    plan.fits = video.target;
                    if encoded > 0 && encoded >= duration {
                        plan.detail = Some("no keyframe inside the cut".into());
                    } else if encoded > 0 {
                        plan.video = "smart cut";
                        plan.detail = Some(format!(
                            "{} re-encoded · {} copied",
                            secs(encoded),
                            secs(duration - encoded)
                        ));
                    } else if video.whole(source.info) && backend::can_copy(&self.path, video) {
                        plan.video = "copy · whole file";
                        if source.bytes > 0 {
                            plan.bytes = Some(source.bytes);
                            plan.fits = video.target.filter(|limit| source.bytes <= *limit);
                        }
                    } else {
                        plan.video = "copy · remux";
                    }

                    if video.needs_exact_start(&source) {
                        plan.early = export::snap(&source);
                        plan.detail = Some(early_warning(video));
                    }
                }
            }
        } else {
            plan.audio = "none · gif".into();
        }
        plan.bytes
            .get_or_insert_with(|| export::estimate(&job, &source));

        Ok(plan)
    }

    pub(super) fn draw_summary(&mut self, ui: &mut Ui, look: &Look, plan: Result<Summary, String>) {
        let p = look.p;
        let gif = self.saved.export.format == Format::Gif;
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                ui.label(
                    RichText::new("can't save")
                        .font(semibold(24.0))
                        .color(p.warn),
                );
                ui.label(RichText::new(error).font(sans(12.0)).color(p.t2));
                if gif && link(ui, look, "switch to video", "switch to video") {
                    self.set_format(Format::Video);
                }

                return;
            }
        };

        estimate(ui, look, &plan, self.saved.export.target_mb, gif);
        let key = Id::unique("clip-why").with((
            plan.video,
            format!("{:?}", plan.reasons),
            plan.early.is_some(),
            &plan.audio,
        ));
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

        ui.set_opacity(fade);
        status(ui, look, "video", plan.video);
        if !plan.reasons.is_empty() {
            ui.spacing_mut().interact_size.y = 18.0;
            ui.horizontal_wrapped(|ui| {
                for &reason in plan.reasons.iter().rev() {
                    let text = why_label(reason);
                    if let Some(action) = undo_label(reason) {
                        if link(ui, look, &text, action) {
                            self.undo_reencode(reason);
                        }
                    } else {
                        ui.label(RichText::new(text).font(sans(12.0)).color(p.t3));
                    }
                }
            });
        }

        if let Some(text) = plan.detail {
            let color = if plan.early.is_some() { p.warn } else { p.t2 };
            let note = ui.label(RichText::new(text).font(sans(12.0)).color(color));
            if let Some(snap) = plan.early {
                note.on_hover_text(snap_label(snap));
                let action = "re-encode for an exact start";
                if link(ui, look, action, action) {
                    self.saved.export.exact_start = true;
                }
            }
        }

        if let Some(limit) = plan.fits {
            let text = format!("already fits under {} MB", limit / MB);
            ui.label(RichText::new(text).font(sans(12.0)).color(p.t2));
        }

        status(ui, look, "audio", &plan.audio);
        if plan.empty > 0 {
            let suffix = if plan.empty == 1 { "" } else { "s" };
            let text = format!("+ {} empty track{suffix}", plan.empty);
            ui.label(RichText::new(text).font(sans(12.0)).color(p.t2));
        }

        let separate = "keep tracks separate";
        if plan.mixed && link(ui, look, separate, separate) {
            self.saved.export.combine = false;
        }
    }
}

fn estimate(ui: &mut Ui, look: &Look, plan: &Summary, target_mb: Option<u32>, gif: bool) {
    let p = look.p;
    let over = plan.bytes.is_some_and(|bytes| {
        target_mb.is_some_and(|mb| bytes > u64::from(mb) * MB) || gif && bytes > GIF_WARN_BYTES
    });

    let color = mix(
        p.t1,
        p.warn,
        anim(ui, Id::unique("clip-est-over"), over, 0.3),
    );
    let size = plan.bytes.map_or_else(
        || "size varies".into(),
        |bytes| format!("≈ {}", export::size_label(bytes)),
    );
    let format = if gif { "gif" } else { "mp4" };
    let time = fmt_clock(plan.duration);
    let duration = time.trim_end_matches('0').trim_end_matches('.');
    let stamp = format!("{duration} · {format}");
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let painter = ui.painter();
    let stamp = painter.text(
        row.right_center(),
        Align2::RIGHT_CENTER,
        stamp,
        sans(12.0),
        p.t3,
    );
    let width = painter
        .layout_no_wrap(size.clone(), semibold(24.0), color)
        .size()
        .x;
    let font = semibold(24.0 * ((stamp.left() - row.left() - 6.0) / width).min(1.0));
    let label = painter.text(row.left_center(), Align2::LEFT_CENTER, size, font, color);
    if plan.bytes.is_none() {
        ui.interact(label, Id::unique("clip-variable-size"), Sense::hover())
            .on_hover_text("constant quality uses as many bytes as the footage needs · choose a size limit for a byte budget");
    }
    ui.add_space(6.0);
}

fn status(ui: &mut Ui, look: &Look, name: &str, value: &str) {
    let p = look.p;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let painter = ui.painter();
    let center = row.left_center() + vec2(8.0, 0.0);
    if name == "video" {
        video_icon(painter, center, p.t2);
    } else {
        preview::speaker(painter, center - vec2(1.0, 0.0), p.t2, true);
    }
    painter.text(
        row.left_center() + vec2(22.0, 0.0),
        Align2::LEFT_CENTER,
        name,
        sans(12.0),
        p.t1,
    );
    painter.text(
        row.right_center(),
        Align2::RIGHT_CENTER,
        value,
        semibold(12.0),
        p.t1,
    );
}

fn link(ui: &mut Ui, look: &Look, text: &str, action: &str) -> bool {
    let p = look.p;
    let galley = ui.painter().layout_no_wrap(text.into(), sans(12.0), p.t2);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x, 18.0), Sense::click());
    let hover = anim(ui, response.id.with("hov"), response.hovered(), 0.1);
    let line = mix(p.t3, p.acc, hover);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.t2);
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, line));
    response.widget_info(|| WidgetInfo::labeled(Role::Link, true, action));
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if text != action {
        response.on_hover_text(action).clicked()
    } else {
        response.clicked()
    }
}

/// A reason the picture is made anew, in a few words.
fn why_label(r: Reencode) -> String {
    match r {
        Reencode::Gif => "switch to video".into(),
        Reencode::ExactStart => "allow early start".into(),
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
        Reencode::Gif => "switch to video",
        Reencode::ExactStart => "allow early start",
        Reencode::Fade | Reencode::Unindexed => return None,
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
    if s < 0.1 {
        format!("{s:.2} s")
    } else {
        format!("{s:.1} s")
    }
}

impl ClipApp {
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
            Reencode::Gif => self.set_format(Format::Video),
            Reencode::ExactStart => s.exact_start = false,
            Reencode::Fade | Reencode::Unindexed => {}
        }
    }
}
