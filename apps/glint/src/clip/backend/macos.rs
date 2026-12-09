use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::Ordering;

use eframe::egui::Context;
use glint_core::clip::edit::{Edit, Speed, TimedRange};
use glint_core::clip::export::{Job, Piece, Reencode, Settings, Source, Video, VideoJob};
use glint_core::clip::info::Info;
use glint_core::clip::math::Range;
use glint_shell::macos::clip::Decoder as NativeDecoder;
use raw_window_handle::RawWindowHandle;

use super::{Progress, Rows};

mod audio;
pub(crate) use audio::{Audio, Clock};
pub(crate) use glint_shell::macos::clip::{Decoded, probe};

pub(crate) const ADVANCED: bool = false;

#[derive(Clone, Copy, Default)]
pub(crate) struct Handle(Option<NonNull<c_void>>);

pub(crate) fn handle(raw: RawWindowHandle) -> Option<Handle> {
    match raw {
        RawWindowHandle::AppKit(h) => Some(Handle(Some(h.ns_view))),
        _ => None,
    }
}

pub(crate) fn placement(_: Handle, ctx: &Context) -> Option<[i32; 4]> {
    ctx.input(|i| {
        let v = i.viewport();
        if v.minimized == Some(true) || v.maximized == Some(true) || v.fullscreen == Some(true) {
            return None;
        }
        let r = v.outer_rect?;
        Some([r.min.x as i32, r.min.y as i32, r.width() as i32, r.height() as i32])
    })
}

pub(crate) fn hevc() -> bool {
    false
}

pub(crate) fn plan(edit: &Edit, _: &Settings, src: &Source<'_>) -> (Job, Vec<Reencode>) {
    let (mut job, _) = glint_core::clip::export::plan_why(edit, &Settings::default(), src);
    let Job::Video(video) = &mut job else { unreachable!("default format is MP4") };
    video.pieces = edit.timed().iter().map(|r| Piece {
        lead: r.range.start, start: r.range.start, end: r.range.end, key: r.range.start, speed: r.speed,
    }).collect();
    video.video = Video::Copy;
    let why = if video.pieces.iter().any(|piece| piece.speed != Speed::NORMAL) {
        vec![Reencode::Speed]
    } else {
        Vec::new()
    };
    (job, why)
}

pub(crate) fn can_copy(path: &Path, job: &VideoJob) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
        && job.pieces.iter().all(|piece| piece.speed == Speed::NORMAL)
}

pub(crate) fn export(
    src: &Path, info: &Info, job: &Job, dst: &Path, _: u32, progress: &Progress<'_>,
) -> Result<bool, String> {
    let Job::Video(job) = job else { return Err("select MP4 to export on macOS".into()) };
    let ranges: Vec<_> = job.pieces.iter().map(|p| TimedRange {
        range: Range { start: p.start, end: p.end }, speed: p.speed,
    }).collect();
    let streams: Vec<_> = job.tracks.iter().filter_map(|t| info.tracks.get(t.source?)).map(|t| t.stream).collect();
    glint_shell::macos::clip::export(src, dst, &ranges, &streams, |value| {
        progress.permille.store(value, Ordering::Relaxed);
        !progress.cancel.load(Ordering::Relaxed)
    })
}

pub(crate) fn recycle(_: Handle, path: &Path) -> Result<(), String> {
    glint_shell::files::trash(path)
}

pub(crate) fn copy_text(_: Option<Handle>, text: &str) -> Result<(), String> {
    glint_shell::macos::media::copy_link(text)
}

pub(crate) fn copy_file(_: Option<Handle>, path: &Path) -> Result<(), String> {
    glint_shell::macos::media::copy_file(path, false)
}

pub(crate) struct DragImage {
    pub w: u32,
    pub h: u32,
}

pub(crate) fn drag_file(owner: Option<Handle>, path: &Path, image: Option<&DragImage>) -> Result<(), String> {
    let view = owner.and_then(|h| h.0).ok_or("no AppKit view for file drag")?;
    let size = image.map_or((160.0, 90.0), |i| (i.w as f32, i.h as f32));
    unsafe { glint_shell::macos::drag_file(view, path, size) }
}

pub(crate) struct Decoder(NativeDecoder);

impl Decoder {
    pub(crate) fn new(path: &Path, size: (u32, u32)) -> Result<Self, String> {
        NativeDecoder::new(path, size).map(Self)
    }

    pub(crate) fn seek(&self, at: i64) -> Result<(), String> {
        self.0.seek(at)
    }

    pub(crate) fn next(&self) -> Result<Option<Decoded>, String> {
        self.0.next()
    }

    pub(crate) fn pixels<R>(&self, decoded: &Decoded, f: impl FnOnce(&dyn Rows) -> R) -> Result<R, String> {
        let (bytes, stride) = self.0.pixels(decoded)?;
        Ok(f(&Pixels { bytes, stride }))
    }
}

struct Pixels {
    bytes: Vec<u8>,
    stride: usize,
}

impl Rows for Pixels {
    fn row(&self, y: usize) -> &[u8] {
        let at = y * self.stride;
        &self.bytes[at..at + self.stride]
    }
}

pub(crate) mod window {
    use eframe::egui::{Color32, Context, Modal, Rect, Stroke, StrokeKind, Ui};

    pub(crate) fn quiet() -> bool {
        std::env::var_os("GLINT_QUIET").is_some_and(|v| v == "1")
    }

    pub(crate) fn transparent() -> bool {
        true
    }

    pub(crate) fn radius(ctx: &Context) -> u8 {
        if ctx.input(|i| i.viewport().maximized == Some(true) || i.viewport().fullscreen == Some(true)) { 0 } else { 8 }
    }

    pub(crate) fn border(ui: &Ui, rect: Rect, color: Color32) {
        ui.painter().rect_stroke(rect, radius(ui.ctx()), Stroke::new(1.0, color), StrokeKind::Inside);
    }

    pub(crate) fn backdrop(_: &Context, modal: Modal, color: Color32) -> Modal {
        modal.backdrop_color(color)
    }
}

pub(crate) fn open_dialog(_: Handle, folder: Option<&Path>) -> Option<std::path::PathBuf> {
    glint_shell::macos::clip::dialog(folder, false)
}

pub(crate) fn save_dialog(_: Handle, suggested: &Path, _: &str) -> Option<std::path::PathBuf> {
    glint_shell::macos::clip::dialog(Some(suggested), true)
}

pub(crate) fn drag_preview(path: &Path, size: (u32, u32)) -> Result<(eframe::egui::ColorImage, DragImage), String> {
    let reader = glint_shell::macos::media::VideoReader::new(path, size)?;
    let frame = reader.frame(0, false)?;
    let pixels = frame.bgra.chunks_exact(4).map(|p| eframe::egui::Color32::from_rgb(p[2], p[1], p[0])).collect();
    let image = eframe::egui::ColorImage::new([frame.width as usize, frame.height as usize], pixels);
    Ok((image, DragImage { w: frame.width, h: frame.height }))
}

pub(crate) fn drag_started(dx: f32, dy: f32) -> bool {
    dx.abs().max(dy.abs()) >= 4.0
}
