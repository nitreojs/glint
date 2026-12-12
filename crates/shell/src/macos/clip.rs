use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use glint_core::clip::compose::{ComposeJob, Place};
use glint_core::clip::edit::{GainRange, TimedRange, gain};
use glint_core::clip::export::{GifJob, Video};
use glint_core::clip::math::Range;
use glint_core::clip::info::{Info, Track};
use glint_core::clip::project::fade_level;
use glint_core::record::Codec;

use super::{message_text, path_string};

#[repr(C)]
struct Span {
    start: i64,
    end: i64,
    length: i64,
}

fn spans(ranges: &[TimedRange]) -> Vec<Span> {
    ranges.iter().map(|r| Span { start: r.range.start, end: r.range.end, length: r.len() }).collect()
}

type Error = unsafe extern "C" fn(*mut c_void, *const c_char);
type ReadClip = unsafe extern "C" fn(*mut c_void, i64, u32, u32, f64, u32);
type ReadTrack = unsafe extern "C" fn(*mut c_void, u32, *const c_char);
type ReadPcm = unsafe extern "C" fn(*mut c_void, i64, u32, u32, *const f32, usize) -> bool;
type Progress = unsafe extern "C" fn(*mut c_void, u32) -> bool;

unsafe extern "C" {
    fn glint_clip_hevc() -> bool;
    fn glint_clip_probe(path: *const c_char, info: ReadClip, track: ReadTrack, error: Error, ctx: *mut c_void) -> bool;
    fn glint_clip_reader(path: *const c_char, w: u32, h: u32, error: Error, ctx: *mut c_void) -> *mut c_void;
    fn glint_clip_seek(reader: *mut c_void, at: i64, error: Error, ctx: *mut c_void) -> bool;
    fn glint_clip_next(reader: *mut c_void, ts: *mut i64, dur: *mut i64, error: Error, ctx: *mut c_void) -> *mut c_void;
    fn glint_clip_pixels(reader: *mut c_void, sample: *mut c_void, out: *mut u8, stride: usize) -> bool;
    fn glint_clip_release(handle: *mut c_void);
    fn glint_clip_copy(path: *const c_char, out: *const c_char, start: i64, end: i64,
        audio: *const u32, audio_count: usize, progress: Progress, error: Error, ctx: *mut c_void) -> u32;
    fn glint_clip_gif(path: *const c_char, out: *const c_char, spans: *const Span, count: usize,
        gif: *const NativeGif, progress: Progress, error: Error, ctx: *mut c_void) -> u32;
    fn glint_clip_project(out: *const c_char, project: *const NativeProject, progress: Progress, error: Error,
        ctx: *mut c_void) -> u32;
    fn glint_clip_audio(path: *const c_char) -> *mut c_void;
    fn glint_clip_prepare_audio(player: *mut c_void, spans: *const Span, count: usize,
        streams: *const u32, audio_count: usize, error: Error, ctx: *mut c_void) -> bool;
    fn glint_clip_audio_mix(player: *mut c_void, tracks: *const NativeSound, count: usize) -> bool;
    fn glint_clip_audio_play(player: *mut c_void, play: bool);
    fn glint_clip_audio_volume(player: *mut c_void, volume: f32);
    fn glint_clip_audio_clock(player: *mut c_void) -> i64;
    fn glint_clip_pcm(path: *const c_char, track: u32, start: i64, end: i64, read: ReadPcm, error: Error, ctx: *mut c_void) -> bool;
    fn glint_clip_dialog(path: *const c_char, save: bool, gif: bool,
        read: unsafe extern "C" fn(*mut c_void, *const c_char), ctx: *mut c_void);
}

struct ResultContext<T> {
    data: T,
    error: Option<String>,
}

impl<T> ResultContext<T> {
    fn new(data: T) -> Self {
        Self { data, error: None }
    }

    fn pointer(&mut self) -> *mut c_void {
        ptr::from_mut(self).cast()
    }

    unsafe extern "C" fn report(ptr: *mut c_void, error: *const c_char) {
        unsafe { (*ptr.cast::<Self>()).error = Some(message_text(error)) };
    }

    fn check(&self, success: bool, fallback: &str) -> Result<(), String> {
        if success { Ok(()) } else { Err(self.error.clone().unwrap_or_else(|| fallback.into())) }
    }
}

pub fn hevc() -> bool {
    unsafe { glint_clip_hevc() }
}

pub fn probe(path: &Path) -> Result<Info, String> {
    type Context = ResultContext<Option<Info>>;
    unsafe extern "C" fn info(ctx: *mut c_void, duration: i64, w: u32, h: u32, fps: f64, fourcc: u32) {
        let codec = match &fourcc.to_be_bytes() {
            b"avc1" | b"avc3" => Some(Codec::H264),
            b"hvc1" | b"hev1" => Some(Codec::Hevc),
            _ => None,
        };
        unsafe { (*ctx.cast::<Context>()).data = Some(Info {
            size: (w, h), duration, fps, codec, tracks: Vec::new(), clicks: None, keys: None, snap: None,
        }) };
    }
    unsafe extern "C" fn track(ctx: *mut c_void, stream: u32, name: *const c_char) {
        if let Some(info) = &mut unsafe { &mut *ctx.cast::<Context>() }.data {
            info.tracks.push(Track { stream, name: unsafe { message_text(name) } });
        }
    }

    let path = path_string(path)?;
    let mut ctx = Context::new(None);
    let ok = unsafe { glint_clip_probe(path.as_ptr(), info, track, Context::report, ctx.pointer()) };
    ctx.check(ok, "couldn't read video")?;
    ctx.data.ok_or_else(|| "couldn't read video info".into())
}

struct Handle(NonNull<c_void>);

impl Handle {
    fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { glint_clip_release(self.0.as_ptr()) };
    }
}

pub struct Decoded {
    raw: Handle,
    pub ts: i64,
    pub dur: i64,
}

pub struct Decoder {
    raw: Handle,
    size: (u32, u32),
}

impl Decoder {
    pub fn new(path: &Path, size: (u32, u32)) -> Result<Self, String> {
        let path = path_string(path)?;
        let mut ctx = ResultContext::new(());
        let raw = unsafe { glint_clip_reader(path.as_ptr(), size.0, size.1, ResultContext::<()>::report, ctx.pointer()) };
        let raw = NonNull::new(raw).ok_or_else(|| ctx.error.unwrap_or_else(|| "couldn't open video decoder".into()))?;
        Ok(Self { raw: Handle(raw), size })
    }

    pub fn seek(&self, t: i64) -> Result<(), String> {
        let mut ctx = ResultContext::new(());
        let ok = unsafe { glint_clip_seek(self.raw.as_ptr(), t, ResultContext::<()>::report, ctx.pointer()) };
        ctx.check(ok, "couldn't seek in the video")
    }

    pub fn next(&self) -> Result<Option<Decoded>, String> {
        let mut ctx = ResultContext::new(());
        let (mut ts, mut dur) = (0, 0);
        let sample = unsafe { glint_clip_next(self.raw.as_ptr(), &mut ts, &mut dur, ResultContext::<()>::report, ctx.pointer()) };
        if let Some(error) = ctx.error {
            return Err(error);
        }
        Ok(NonNull::new(sample).map(|raw| Decoded { raw: Handle(raw), ts, dur }))
    }

    pub fn pixels(&self, sample: &Decoded) -> Result<(Vec<u8>, usize), String> {
        let stride = self.size.0 as usize * 4;
        let len = stride.checked_mul(self.size.1 as usize).ok_or("video frame is too large")?;
        let mut pixels = vec![0; len];
        let ok = unsafe { glint_clip_pixels(self.raw.as_ptr(), sample.raw.as_ptr(), pixels.as_mut_ptr(), stride) };
        if ok { Ok((pixels, stride)) } else { Err("couldn't convert video frame".into()) }
    }
}

pub fn copy(path: &Path, out: &Path, range: Range, audio: &[u32], mut progress: impl FnMut(u32) -> bool) -> Result<bool, String> {
    let path = path_string(path)?;
    let out = path_string(out)?;
    let mut ctx = ResultContext::new(&mut progress as &mut dyn FnMut(u32) -> bool);
    let result = unsafe {
        glint_clip_copy(path.as_ptr(), out.as_ptr(), range.start, range.end, audio.as_ptr(), audio.len(),
            export_progress, ExportContext::report, ctx.pointer())
    };
    match result {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(ctx.error.unwrap_or_else(|| "couldn't copy the video".into())),
    }
}

type ExportContext<'a> = ResultContext<&'a mut dyn FnMut(u32) -> bool>;

unsafe extern "C" fn export_progress(ctx: *mut c_void, value: u32) -> bool {
    (unsafe { &mut *ctx.cast::<ExportContext<'_>>() }.data)(value)
}

#[repr(C)]
struct NativeGain {
    start: i64,
    end: i64,
    from: f32,
    to: f32,
}

#[repr(C)]
struct NativeSound {
    stream: u32,
    output: usize,
    gain: *const NativeGain,
    gain_count: usize,
}

#[repr(C)]
struct NativePart {
    path: *const c_char,
    at: i64,
    spans: *const Span,
    span_count: usize,
    crop: [u32; 4],
    place: [u32; 4],
    sound: *const NativeSound,
    sound_count: usize,
}

#[repr(C)]
struct NativeCut {
    start: i64,
    end: i64,
    fade_start: i64,
    fade_end: i64,
    part: isize,
    fade: isize,
}

#[repr(C)]
struct NativeProject {
    parts: *const NativePart,
    part_count: usize,
    cuts: *const NativeCut,
    cut_count: usize,
    names: *const *const c_char,
    name_count: usize,
    width: u32,
    height: u32,
    bitrate: u32,
    fps: f64,
    duration: i64,
    hevc: bool,
    source_timing: bool,
}

fn mix_gains(ranges: &[TimedRange], gains: &[GainRange], base: f32, at: i64, fades: (i64, i64)) -> Vec<NativeGain> {
    const FADE_STEPS: i128 = 16;
    let end = at + ranges.iter().map(|piece| piece.len()).sum::<i64>();
    let fade = |t| fade_level(Range { start: at, end }, fades, t);
    let fade_points: Vec<_> = [(at, fades.0), (end - fades.1, fades.1)].into_iter().filter(|&(_, len)| len > 0)
        // AVFoundation's ramps are linear. Sample the shared equal-power curve at each step.
        .flat_map(|(start, len)| (0..=FADE_STEPS).map(move |i| start + (i128::from(len) * i / FADE_STEPS) as i64))
        .collect();
    let mut result = Vec::new();
    let mut cursor = at;
    for piece in ranges {
        let mut edges = vec![piece.range.start, piece.range.end];
        edges.extend(gains.iter().flat_map(|g| [g.range.start, g.range.end])
            .filter(|t| piece.range.start < *t && *t < piece.range.end));
        edges.sort_unstable();
        edges.dedup();
        let clock = |t| cursor + piece.speed.output_len(t - piece.range.start);
        for edge in edges.windows(2) {
            let start = clock(edge[0]);
            let end = clock(edge[1]);
            let level = base * gains.iter().find(|g| g.range.start <= edge[0] && edge[0] < g.range.end)
                .map_or(1.0, |g| if g.muted { 0.0 } else { gain(g.volume) });
            let mut times = vec![start, end];
            times.extend(fade_points.iter().copied().filter(|t| start < *t && *t < end));
            times.sort_unstable();
            times.dedup();
            result.extend(times.windows(2).map(|time| NativeGain {
                start: time[0], end: time[1], from: level * fade(time[0]), to: level * fade(time[1]),
            }));
        }
        cursor += piece.len();
    }
    result
}

pub fn export_project(
    paths: &[PathBuf], infos: &[Info], job: &ComposeJob, out: &Path, source_timing: bool,
    mut progress: impl FnMut(u32) -> bool,
) -> Result<bool, String> {
    let paths = paths.iter().map(|p| path_string(p)).collect::<Result<Vec<_>, _>>()?;
    let out_c = path_string(out)?;
    let names = job.tracks.iter().map(|name| CString::new(name.replace('\0', "")).expect("NULs removed")).collect::<Vec<_>>();
    let name_ptrs = names.iter().map(|name| name.as_ptr()).collect::<Vec<_>>();
    let ranges: Vec<Vec<_>> = job.parts.iter().map(|part| part.job.pieces.iter().map(|piece| TimedRange {
        range: Range { start: piece.start, end: piece.end }, speed: piece.speed,
    }).collect()).collect();
    let spans: Vec<_> = ranges.iter().map(|r| spans(r)).collect();
    let gains: Vec<Vec<_>> = job.parts.iter().zip(&ranges).map(|(part, ranges)| {
        part.job.tracks.iter().map(|track| mix_gains(ranges, &track.gains, gain(track.volume), part.at, (part.fade_in, part.fade_out))).collect()
    }).collect();
    let sounds: Vec<Vec<_>> = job.parts.iter().zip(&gains).map(|(part, gains)| {
        part.job.tracks.iter().zip(&part.sounds).zip(gains).filter_map(|((track, &output), gain)| {
            let stream = infos.get(part.source)?.tracks.get(track.source?)?.stream;
            Some(NativeSound { stream, output, gain: gain.as_ptr(), gain_count: gain.len() })
        }).collect()
    }).collect();
    let parts: Vec<_> = job.parts.iter().zip(&spans).zip(&sounds).map(|((part, spans), sound)| {
        let crop = match part.job.video {
            Video::Encode { crop: Some(crop), .. } => [crop.x, crop.y, crop.w, crop.h],
            _ => [0; 4],
        };
        let Place { x, y, w, h } = part.place;
        NativePart { path: paths[part.source].as_ptr(), at: part.at, spans: spans.as_ptr(), span_count: spans.len(),
            crop, place: [x, y, w, h], sound: sound.as_ptr(), sound_count: sound.len() }
    }).collect();
    let cuts: Vec<_> = job.cuts.iter().map(|cut| {
        let (fade, fade_start, fade_end) = cut.fade.map_or((-1, 0, 0), |(i, r)| (i as isize, r.start, r.end));
        NativeCut { start: cut.range.start, end: cut.range.end, fade_start, fade_end,
            part: cut.part.map_or(-1, |i| i as isize), fade }
    }).collect();
    let mut native = NativeProject {
        parts: parts.as_ptr(), part_count: parts.len(), cuts: cuts.as_ptr(), cut_count: cuts.len(),
        names: name_ptrs.as_ptr(), name_count: name_ptrs.len(), width: job.size.0, height: job.size.1,
        bitrate: job.bitrate, fps: job.fps, duration: job.len, hevc: job.codec == Codec::Hevc, source_timing,
    };
    let mut ctx = ResultContext::new(&mut progress as &mut dyn FnMut(u32) -> bool);
    loop {
        let result = unsafe { glint_clip_project(out_c.as_ptr(), &native, export_progress, ExportContext::report, ctx.pointer()) };
        match result {
            0 => return Ok(false),
            1 => {}
            _ => return Err(ctx.error.unwrap_or_else(|| "couldn't export the project".into())),
        }
        let Some(target) = job.target else { return Ok(true) };
        let size = std::fs::metadata(out).map_err(|e| e.to_string())?.len();
        if size <= target {
            return Ok(true);
        }
        let reduced = (f64::from(native.bitrate) * (target as f64 / size as f64) * 0.85) as u32;
        if reduced < 80_000 {
            return Err("the video and its sound won't fit this size limit".into());
        }
        native.bitrate = reduced;
        std::fs::remove_file(out).map_err(|e| e.to_string())?;
    }
}

#[repr(C)]
struct NativeGif {
    width: u32,
    height: u32,
    fps: u32,
    crop: [u32; 4],
    duration: i64,
}

pub fn export_gif(path: &Path, out: &Path, gif: &GifJob, mut progress: impl FnMut(u32) -> bool) -> Result<bool, String> {
    let path = path_string(path)?;
    let dest = path_string(out)?;
    let spans = spans(&gif.kept);
    let mut native = NativeGif { width: gif.size.0, height: gif.size.1, fps: gif.fps,
        crop: gif.crop.map_or([0; 4], |crop| [crop.x, crop.y, crop.w, crop.h]), duration: gif.len() };
    let mut ctx = ResultContext::new(&mut progress as &mut dyn FnMut(u32) -> bool);
    loop {
        let result = unsafe { glint_clip_gif(path.as_ptr(), dest.as_ptr(), spans.as_ptr(), spans.len(), &native,
            export_progress, ExportContext::report, ctx.pointer()) };
        match result {
            0 => return Ok(false),
            1 => {}
            _ => return Err(ctx.error.unwrap_or_else(|| "couldn't export the gif".into())),
        }
        let Some(target) = gif.target else { return Ok(true) };
        let size = std::fs::metadata(out).map_err(|error| error.to_string())?.len();
        if size <= target { return Ok(true) }
        let scale = (0.85 * target as f64 / size as f64).sqrt();
        let (w, h) = ((native.width as f64 * scale) as u32, (native.height as f64 * scale) as u32);
        if w < 32 || h < 32 {
            return Err("the gif won't fit this size limit".into());
        }
        native.width = w;
        native.height = h;
        std::fs::remove_file(out).map_err(|error| error.to_string())?;
    }
}

pub struct Audio(Handle);

impl Audio {
    pub fn new(path: &Path) -> Result<Self, String> {
        let path = path_string(path)?;
        let raw = unsafe { glint_clip_audio(path.as_ptr()) };
        NonNull::new(raw).map(|p| Self(Handle(p))).ok_or_else(|| "couldn't open audio player".into())
    }

    pub fn prepare(&self, ranges: &[TimedRange], streams: &[u32]) -> Result<(), String> {
        let ranges = spans(ranges);
        let mut ctx = ResultContext::new(());
        let ok = unsafe {
            glint_clip_prepare_audio(self.0.as_ptr(), ranges.as_ptr(), ranges.len(), streams.as_ptr(), streams.len(),
                ResultContext::<()>::report, ctx.pointer())
        };
        ctx.check(ok, "couldn't prepare audio")
    }

    pub fn mix(&self, ranges: &[TimedRange], tracks: &[(f32, std::sync::Arc<[GainRange]>)]) -> Result<(), &'static str> {
        let gains: Vec<_> = tracks.iter().map(|(volume, gains)| mix_gains(ranges, gains, *volume, 0, (0, 0))).collect();
        let sounds: Vec<_> = gains.iter().map(|gain| NativeSound {
            stream: 0, output: 0, gain: gain.as_ptr(), gain_count: gain.len(),
        }).collect();
        unsafe { glint_clip_audio_mix(self.0.as_ptr(), sounds.as_ptr(), sounds.len()) }
            .then_some(()).ok_or("couldn't configure audio gain for preview")
    }

    pub fn play(&self, play: bool) {
        unsafe { glint_clip_audio_play(self.0.as_ptr(), play) };
    }

    pub fn volume(&self, volume: f32) {
        unsafe { glint_clip_audio_volume(self.0.as_ptr(), volume) };
    }

    pub fn clock(&self) -> i64 {
        unsafe { glint_clip_audio_clock(self.0.as_ptr()) }
    }
}

pub fn read_pcm<F: FnMut(i64, u32, usize, &[f32]) -> bool>(
    path: &Path, track: u32, range: std::ops::Range<i64>, read: F,
) -> Result<(), String> {
    unsafe extern "C" fn samples<F: FnMut(i64, u32, usize, &[f32]) -> bool>(
        ctx: *mut c_void, ts: i64, rate: u32, channels: u32, ptr: *const f32, len: usize,
    ) -> bool {
        let samples = unsafe { std::slice::from_raw_parts(ptr, len) };
        (unsafe { &mut *ctx.cast::<ResultContext<F>>() }.data)(ts, rate, channels as usize, samples)
    }
    let path = path_string(path)?;
    let mut ctx = ResultContext::new(read);
    let ok = unsafe {
        glint_clip_pcm(path.as_ptr(), track, range.start, range.end, samples::<F>, ResultContext::<F>::report, ctx.pointer())
    };
    ctx.check(ok, "couldn't decode audio")
}

pub fn dialog(path: Option<&Path>, save: bool, gif: bool) -> Option<PathBuf> {
    unsafe extern "C" fn selected(ctx: *mut c_void, path: *const c_char) {
        let path = OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        unsafe { *ctx.cast::<Option<PathBuf>>() = Some(path.into()) };
    }
    let path = path.and_then(|p| path_string(p).ok());
    let mut result = None;
    unsafe {
        glint_clip_dialog(path.as_ref().map_or(ptr::null(), |p| p.as_ptr()), save, gif, selected,
            ptr::from_mut(&mut result).cast())
    };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_core::clip::edit::Speed;
    use glint_core::clip::math::SECOND;

    #[test]
    fn equal_power_export_ramps_keep_two_tones_at_the_same_level() {
        let piece = TimedRange { range: Range { start: 0, end: 2 * SECOND }, speed: Speed::NORMAL };
        let outgoing = mix_gains(&[piece], &[], 1.0, 0, (0, SECOND));
        let incoming = mix_gains(&[piece], &[], 1.0, SECOND, (SECOND, 0));
        let at = |ramps: &[NativeGain], t: i64| {
            let ramp = ramps.iter().find(|ramp| ramp.start <= t && t < ramp.end).unwrap();
            let fraction = (t - ramp.start) as f32 / (ramp.end - ramp.start) as f32;
            ramp.from + (ramp.to - ramp.from) * fraction
        };
        let power = (21_600..26_400).map(|sample| {
            let seconds = f64::from(sample) / 48_000.0;
            let time = SECOND + (seconds * SECOND as f64) as i64;
            let sine = |frequency: f64| (seconds * frequency * std::f64::consts::TAU).sin();
            let signal = sine(440.0) * f64::from(at(&outgoing, time)) + sine(880.0) * f64::from(at(&incoming, time));
            signal * signal
        }).sum::<f64>() / 4_800.0;
        assert!((power - 0.5).abs() < 0.01, "crossfade power was {power}");
    }
}
