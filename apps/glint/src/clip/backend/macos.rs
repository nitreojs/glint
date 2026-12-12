use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::Ordering;

use eframe::egui::Context;
use glint_core::clip::compose::{ComposeJob, Cut, Part, Place};
use glint_core::clip::edit::{Edit, Speed};
use glint_core::clip::project::ClipId;
use glint_core::clip::export::{self, CompressionMode, Job, Piece, Reencode, Settings, Sound, Source, Video, VideoJob};
use glint_core::clip::info::Info;
use glint_core::clip::math::Range;
use glint_shell::macos::clip::Decoder as NativeDecoder;
use raw_window_handle::RawWindowHandle;

use super::{Progress, Rows};

mod audio;
pub(crate) use audio::{Audio, Clock};
pub(crate) use glint_shell::macos::clip::{Decoded, local_file, probe, probe_sound};


#[derive(Clone, Copy, Default)]
pub(crate) struct Handle(Option<NonNull<c_void>>);

pub(crate) const SAVE_AS_KEY: &str = "cmd+shift+s";
pub(crate) const COPY_KEY: &str = "cmd+c";
pub(crate) const UPLOAD_KEY: &str = "cmd+u";
pub(crate) const OPEN_KEY: &str = "cmd+o";
pub(crate) const UNDO_KEY: &str = "cmd+z";
pub(crate) const UNDO_HINT: &str = "undo (cmd+shift+z redoes)";

pub(crate) fn handle(raw: RawWindowHandle) -> Option<Handle> {
    match raw {
        RawWindowHandle::AppKit(h) => Some(Handle(Some(h.ns_view))),
        _ => None,
    }
}

pub(crate) fn mouse(handle: Handle) -> Option<eframe::egui::Pos2> {
    let (x, y) = unsafe { glint_shell::macos::mouse_in_view(handle.0?) }?;
    Some(eframe::egui::pos2(x, y))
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
    glint_shell::macos::clip::hevc()
}

pub(crate) fn plan(edit: &Edit, settings: &Settings, src: &Source<'_>) -> (Job, Vec<Reencode>) {
    let (mut job, mut why) = export::plan_why_with(edit, settings, src, CompressionMode::Bitrate);
    let Job::Video(video) = &mut job else { return (job, why) };
    video.pieces = edit.timed().iter().map(|r| Piece {
        lead: r.range.start, start: r.range.start, end: r.range.end, key: r.range.start, speed: r.speed,
    }).collect();
    let whole_without_index = settings.target_mb.is_none() && why == [Reencode::Unindexed]
        && matches!(video.pieces.as_slice(), [piece] if piece.start == 0 && piece.end >= src.info.duration);
    let lossless = (video.video == Video::Copy || whole_without_index)
        && !video.combine
        && video.tracks.len() == src.info.tracks.len()
        && video.tracks.iter().enumerate().all(|(i, t)| t.source == Some(i)
            && video.copies(t) && t.name == src.info.tracks[i].name)
        && matches!(video.pieces.as_slice(), [piece] if (piece.start == 0 && piece.end >= src.info.duration)
            || src.index.is_some_and(|index| !index.video.reordered
                && index.video.keys.binary_search(&piece.start).is_ok()
                && (piece.end >= src.info.duration || index.video.keys.binary_search(&piece.end).is_ok())));
    if lossless {
        video.video = Video::Copy;
        why.clear();
        return (job, why);
    }
    if video.video == Video::Copy {
        let codec = settings.codec.resolve(src.info.codec);
        let bitrate = export::default_bitrate(src, src.info.size, None, codec);
        video.video = Video::Encode { crop: None, size: src.info.size, bitrate, fps: None, codec, qp: None };
        why.push(Reencode::Unindexed);
    }
    (job, why)
}

pub(crate) fn copies_audio(video: &VideoJob, track: &Sound) -> bool {
    video.video == Video::Copy && video.copies(track)
}

pub(crate) fn can_copy(path: &Path, job: &VideoJob) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
        && job.pieces.iter().all(|piece| piece.speed == Speed::NORMAL)
}

pub(crate) fn export(
    src: &Path, info: &Info, job: &Job, dst: &Path, _: u32, progress: &Progress<'_>,
) -> Result<bool, String> {
    let keep_going = |value| {
        progress.permille.store(value, Ordering::Relaxed);
        !progress.cancel.load(Ordering::Relaxed)
    };
    let job = match job {
        Job::Video(job) => job,
        Job::Gif(gif) => return glint_shell::macos::clip::export_gif(src, dst, gif, keep_going),
    };
    if job.video == Video::Copy {
        let [piece] = job.pieces.as_slice() else { return Err("select one range to copy".into()) };
        let audio: Vec<_> = info.tracks.iter().map(|track| track.stream).collect();
        let saved = glint_shell::macos::clip::copy(src, dst, Range { start: piece.start, end: piece.end }, &audio, keep_going)?;
        if saved && let Some(limit) = job.target
            && std::fs::metadata(dst).map_err(|error| error.to_string())?.len() > limit
        {
            return Err("the lossless copy exceeded the size limit; use compression".into());
        }
        return Ok(saved);
    }
    let Video::Encode { size, fps, codec, bitrate, qp, .. } = job.video else { unreachable!() };
    let len = job.pieces.iter().map(Piece::len).sum();
    let (sounds, tracks) = sound_outputs(&job.tracks, job.combine);
    let project = ComposeJob {
        sounds: Vec::new(),
        parts: vec![Part { id: ClipId { track: 0, clip: 0 }, source: 0, at: 0, len, job: job.clone(),
            place: Place { x: 0, y: 0, w: size.0, h: size.1 }, sounds,
            lane_fades: vec![Default::default(); job.tracks.len()], fade_in: 0, fade_out: 0 }],
        cuts: vec![Cut { range: Range { start: 0, end: len }, part: Some(0), fade: None }],
        size, fps: fps.map_or(info.fps, f64::from), codec, bitrate, qp, target: job.target, tracks, len,
    };
    write_project(&[src.to_path_buf()], std::slice::from_ref(info), &project, dst, fps.is_none(), progress)
}

fn sound_outputs(tracks: &[Sound], combine: bool) -> (Vec<usize>, Vec<String>) {
    if !combine {
        return ((0..tracks.len()).collect(), tracks.iter().map(|track| track.name.clone()).collect());
    }
    let mixed = tracks.iter().filter(|track| track.source.is_some()).map(|track| track.name.as_str()).collect::<Vec<_>>();
    if mixed.is_empty() {
        return sound_outputs(tracks, false);
    }
    let mut names = vec![mixed.join(" + ")];
    let outputs = tracks.iter().map(|track| {
        if track.source.is_some() {
            0
        } else {
            names.push(track.name.clone());
            names.len() - 1
        }
    }).collect();
    (outputs, names)
}

pub(crate) fn export_project(
    paths: &[PathBuf], infos: &[Info], job: &ComposeJob, dst: &Path, _: u32, progress: &Progress<'_>,
) -> Result<bool, String> {
    write_project(paths, infos, job, dst, false, progress)
}

fn write_project(
    paths: &[PathBuf], infos: &[Info], job: &ComposeJob, dst: &Path, source_timing: bool, progress: &Progress<'_>,
) -> Result<bool, String> {
    glint_shell::macos::clip::export_project(paths, infos, job, dst, source_timing, |value| {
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
    glint_shell::macos::clip::dialog(folder, false, &super::super::VIDEO_EXTS)
}

pub(crate) fn open_sound_dialog(_: Handle, folder: Option<&Path>) -> Option<PathBuf> {
    glint_shell::macos::clip::dialog(folder, false, &super::super::SOUND_EXTS)
}

pub(crate) fn open_file_dialog(_: Handle, folder: Option<&Path>) -> Option<PathBuf> {
    let mut extensions = super::super::VIDEO_EXTS.to_vec();
    extensions.push("glint");

    glint_shell::macos::clip::dialog(folder, false, &extensions)
}

pub(crate) fn save_dialog(_: Handle, suggested: &Path, ext: &str) -> Option<std::path::PathBuf> {
    glint_shell::macos::clip::dialog(Some(suggested), true, &[ext])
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_keeps_each_empty_lane_in_its_own_output() {
        let sound = |source, name: &str| Sound { source, name: name.into(), volume: 100, gains: Default::default(), fades: Default::default() };
        let tracks = [sound(Some(0), "mic"), sound(None, "empty"), sound(Some(1), "desktop"), sound(None, "spare")];
        assert_eq!(sound_outputs(&tracks, true), (vec![0, 1, 0, 2],
            vec!["mic + desktop".into(), "empty".into(), "spare".into()]));
        assert_eq!(sound_outputs(&tracks, false), (vec![0, 1, 2, 3],
            vec!["mic".into(), "empty".into(), "desktop".into(), "spare".into()]));
    }
}
