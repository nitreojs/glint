mod summary;

use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Id, Layout, Margin, Rect, Response, RichText, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use glint_core::clip::clicks::{ClickColor, ClickSize};
use glint_core::clip::keys::KeySize;
use glint_core::clip::export::{self, CodecChoice, Compress, Format, TARGETS_MB};
use glint_core::clip::math::GIF_FPS;
use glint_core::record::Codec;
use glint_core::record::keys::Position;
use glint_ui::widgets::{self, Look, anim, ease, glide, mix, sans, semibold};

use super::{ClipApp, Note, PAD};

const ROW_GAP: f32 = 14.0;
const SAVE_H: f32 = 44.0;
const MORE_W: f32 = 40.0;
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

fn video_icon(painter: &egui::Painter, c: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.35, color);
    painter.rect_stroke(Rect::from_center_size(c, vec2(14.0, 11.0)), 2, stroke, StrokeKind::Inside);
    painter.add(Shape::closed_line(vec![c + vec2(-2.0, -3.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 3.0)], stroke));
}

#[derive(Default)]
pub(super) struct SizeOptions {
    height: Option<u32>,
    target_mb: Option<u32>,
    kbps: Option<u32>,
    compress: Option<Compress>,
    custom_mb: String,
    custom_mbps: String,
}

fn section(ui: &mut Ui, look: &Look, section: Section) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let painter = ui.painter();
    let c = r.left_center() + vec2(8.0, 1.0);
    let stroke = Stroke::new(1.35, look.p.t2);
    let label = match section {
        Section::Output => {
            video_icon(painter, c, look.p.t2);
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

impl ClipApp {
    pub(super) fn panel(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        let p = look.p;
        ui.painter().vline(rect.left() + 0.5, rect.y_range(), Stroke::new(1.0, p.line));
        let inner = rect.shrink(PAD);
        if self.info().is_none() {
            ui.painter().text(inner.left_top(), Align2::LEFT_TOP, "export", semibold(15.0), p.t1);

            return;
        }

        let save = Rect::from_min_max(pos2(inner.left(), inner.bottom() - SAVE_H), inner.max);
        let height = Id::unique("clip-summary-height");
        let reserved = ui.data(|d| d.get_temp::<f32>(height)).unwrap_or(112.0);
        let end = save.top() - 13.0;
        let summary = Rect::from_min_max(pos2(inner.left(), end - reserved), pos2(inner.right(), end));
        let top = Rect::from_min_max(inner.min, pos2(inner.right(), summary.top() - 22.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(top).layout(Layout::top_down(Align::Min)));
        let plan = egui::ScrollArea::vertical()
            .id_salt("clip-panel-rows")
            .animated(widgets::motion())
            .auto_shrink([false, false])
            .max_height(top.height())
            .show(&mut child, |ui| {
                self.rows(ui, look);
                let composed = self.composed();
                if self.saved.export.format == Format::Video {
                    self.sound_options(ui, look, composed);
                    gap(ui);
                    section_divider(ui, look);
                }

                let plan = self.export_summary(composed);
                let settings = self.saved.export;
                if settings.format == Format::Video {
                    self.more_options(ui, look, plan.as_ref().ok().and_then(|plan| plan.bitrate));
                    if self.saved.export != settings {
                        return self.export_summary(composed);
                    }
                }

                plan
            }).inner;

        ui.painter().hline(summary.x_range(), summary.top() - 12.0, Stroke::new(1.0, p.line2));
        let mut footer = ui.new_child(UiBuilder::new().max_rect(summary).layout(Layout::top_down(Align::Max)));
        footer.shrink_clip_rect(summary);
        footer.spacing_mut().item_spacing = vec2(5.0, 2.0);
        self.draw_summary(&mut footer, look, plan);
        let measured = footer.min_rect().height();
        if (measured - reserved).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(height, measured));
            ui.ctx().request_discard("export summary changed height");
            if !ui.ctx().will_discard() {
                ui.ctx().request_repaint();
            }
        }

        self.save_button(ui, look, save, self.saved.export.format == Format::Gif);
    }

    fn set_format(&mut self, format: Format) {
        let s = &mut self.saved.export;
        if s.format == format {
            return;
        }

        let other = &mut self.other_size;
        std::mem::swap(&mut s.height, &mut other.height);
        std::mem::swap(&mut s.target_mb, &mut other.target_mb);
        std::mem::swap(&mut s.compress, &mut other.compress);
        std::mem::swap(&mut s.kbps, &mut other.kbps);
        std::mem::swap(&mut self.custom_mb, &mut other.custom_mb);
        std::mem::swap(&mut self.custom_mbps, &mut other.custom_mbps);
        s.format = format;
    }

    fn size_goal(&mut self, ui: &mut Ui, look: &Look) {
        let width = ui.available_width();
        let s = &mut self.saved.export;
        let video = s.format == Format::Video;
        if video && let Some(kbps) = s.kbps {
            let rate = f64::from(kbps) / 1000.0;
            label(ui, look, &format!("size goal · manual · {rate} Mbps"));
        } else {
            label(ui, look, "size goal");
        }

        let (custom, custom_mbps) = (&mut self.custom_mb, &mut self.custom_mbps);
        let compressing = video && s.compress.is_some();
        let limited = s.target_mb.is_some() || !custom.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let default = if video { "prefer source" } else { "auto" };
            if pill_padded(ui, look, default, !limited && !compressing && (!video || s.kbps.is_none()), 16.0).clicked() {
                s.set_target(None);
                s.set_compress(None);
                custom.clear();
                s.set_kbps(None);
                custom_mbps.clear();
            }
            if video
                && pill_padded(ui, look, "compress", compressing, 16.0)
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
            if pill_padded(ui, look, "size limit", limited, 16.0).clicked() && !limited {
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
                let warn = !custom.is_empty() && s.target_mb.is_none();
                let resp = pill_field(ui, look, custom, "… MB", "size limit in MB", 48.0, warn)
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
        if video && let Some(level) = &mut s.compress {
            gap(ui);
            label(ui, look, "compression");
            let levels = [(Compress::Light, "light"), (Compress::Medium, "medium"), (Compress::Strong, "strong")];
            widgets::segmented(ui, look, level, &levels, Some(width))
                .on_hover_text("stronger is smaller and loses a little more detail in busy scenes");
        }
    }

    fn rows(&mut self, ui: &mut Ui, look: &Look) {
        let p = look.p;
        let width = ui.available_width();
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.label(RichText::new("export").font(semibold(15.0)).color(p.t1));
        section(ui, look, Section::Output);
        let mut format = self.saved.export.format;
        let formats = [(Format::Video, "video"), (Format::Gif, "gif")];
        widgets::segmented(ui, look, &mut format, &formats, Some(width));
        self.set_format(format);
        ui.add_space(2.0);
        self.size_goal(ui, look);
        gap(ui);
        section_divider(ui, look);
        section(ui, look, Section::Picture);

        let Some(info) = self.info() else { return };
        let project = self.project.as_ref().filter(|_| self.multi());
        let (info, crop) = project.map_or((info, self.edit.crop), |state| state.output_picture(&self.edit));
        let (size, src_fps) = (info.size, info.fps);
        let s = &mut self.saved.export;
        let crop = crop.filter(|c| !c.is_full(size)).map(|c| c.even(size));
        let base = export::base_size(size, crop);
        let labels = |h: Option<u32>| {
            let (w, h) = export::scaled(base, h);
            if crop.is_some() { format!("{w}×{h}") } else { format!("{h}p") }
        };
        let heights = export::heights(base);
        let chosen = s.height.filter(|h| heights.contains(h));
        let mut items = vec![format!("{} (source)", labels(None))];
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
                let original = format!("{} (source)", fps_label(src_fps));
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
    }

    fn sound_options(&mut self, ui: &mut Ui, look: &Look, composed: bool) {
        let Some(info) = self.info() else { return };
        let (names, empty) = if let Some(state) = self.project.as_ref().filter(|_| composed) {
            (state.output_sound_choices(&self.edit), 0)
        } else {
            let lanes = self.edit.lanes.iter().filter(|lane| !lane.muted);
            let empty = lanes.clone().filter(|lane| lane.source.is_none()).count();
            let names = lanes.filter(|lane| lane.source.is_some()).map(|lane| lane.name(&info.tracks)).collect();

            (names, empty)
        };

        if names.is_empty() && empty == 0 {
            return;
        }

        gap(ui);
        section_divider(ui, look);
        section(ui, look, Section::Sound);
        let mut combine = self.saved.export.combine;
        if names.len() > 1 {
            let modes = [(false, "separate"), (true, "mix down")];
            let width = ui.available_width();
            widgets::segmented(ui, look, &mut combine, &modes, Some(width))
                .on_hover_text("mix down puts the sound in one track, for players that only play the first one");
        }
        let count = if combine && names.len() > 1 { 1 } else { names.len() } + empty;
        let mut summary = names.join(" + ");
        if empty > 0 {
            if !summary.is_empty() {
                summary.push_str(" + ");
            }
            summary.push_str(&format!("{empty} empty"));
        }
        let tracks = if count == 1 { "track" } else { "tracks" };
        ui.horizontal(|ui| {
            let count = format!("· {count} {tracks}");
            let count = ui.painter().layout_no_wrap(count, sans(12.0), look.p.t3);
            let space = ui.available_width() - count.size().x - ui.spacing().item_spacing.x;
            ui.allocate_ui(vec2(space, 18.0), |ui| {
                let names = RichText::new(summary).font(sans(12.0)).color(look.p.t3);
                ui.add(egui::Label::new(names).truncate());
            });
            ui.label(count);
        });
        self.saved.export.combine = combine;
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
        if !open && t <= 0.0 {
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
        let measured = body.min_rect();
        ui.data_mut(|d| d.insert_temp(height_id, measured.height()));
        ui.advance_cursor_after_rect(if open { measured } else { shown });
        if open && resp.clicked() {
            ui.scroll_to_rect(measured, None);
        }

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
