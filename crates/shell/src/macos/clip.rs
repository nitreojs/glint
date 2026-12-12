use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::Arc;

use glint_core::clip::compose::{ComposeJob, Place};
use glint_core::clip::edit::{GainRange, Speed, TimedRange, gain};
use glint_core::clip::export::{GifJob, Video};
use glint_core::clip::info::{Info, Track};
use glint_core::clip::math::{Range, SECOND};
use glint_core::clip::project::{FadePiece, SoundFades};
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
    fn glint_clip_probe(path: *const c_char, sound: bool, info: ReadClip, track: ReadTrack, error: Error, ctx: *mut c_void) -> bool;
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
    fn glint_clip_dialog(path: *const c_char, save: bool, extensions: *const *const c_char, count: usize,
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

pub fn local_file(path: &Path) -> bool {
    let mut components = path.components().peekable();
    if components.next() != Some(Component::RootDir)
        || path.file_name().is_none()
        || path.as_os_str().as_bytes().contains(&0)
        || components.clone().any(|c| c == Component::ParentDir)
    {
        return false;
    }

    let mut full = PathBuf::from("/");
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return false;
        };

        full.push(part);
        match full.symlink_metadata() {
            Ok(meta) if meta.is_dir() && components.peek().is_some() => {}
            Ok(meta) if meta.is_file() && components.peek().is_none() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            _ => return false,
        }

        let Ok(name) = path_string(&full) else {
            return false;
        };
        let mut mount = std::mem::MaybeUninit::uninit();
        if unsafe { libc::statfs(name.as_ptr(), mount.as_mut_ptr()) } != 0
            || unsafe { mount.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0
        {
            return false;
        }
    }

    true
}

pub fn probe_sound(path: &Path) -> Result<Info, String> {
    let mut info = probe_asset(path, true)?;
    if !(1..=7 * 24 * 60 * 60 * SECOND).contains(&info.duration) {
        return Err("invalid sound duration".into());
    }

    let track = info.tracks.first_mut().ok_or("the file has no sound")?;
    track.name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().trim().chars().take(32).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "sound".into());

    Ok(info)
}

pub fn probe(path: &Path) -> Result<Info, String> {
    probe_asset(path, false)
}

fn probe_asset(path: &Path, sound: bool) -> Result<Info, String> {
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
    let ok = unsafe { glint_clip_probe(path.as_ptr(), sound, info, track, Context::report, ctx.pointer()) };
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
    video_count: usize,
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

fn mix_gains(
    ranges: &[TimedRange],
    gains: &[GainRange],
    base: f32,
    at: i64,
    fades: (i64, i64),
    envelope: &[FadePiece],
) -> Vec<NativeGain> {
    const FADE_STEPS: i128 = 16;
    let len = ranges.iter().map(|piece| piece.len()).sum::<i64>();
    let span = Range { start: at, end: at + len };
    let fades = SoundFades::new((0, 0), fades, len);
    let mut result = Vec::new();
    let mut cursor = at;
    for piece in ranges {
        let mut edges = vec![piece.range.start, piece.range.end];
        let inside = |t: &i64| piece.range.start < *t && *t < piece.range.end;
        edges.extend(gains.iter().flat_map(|g| [g.range.start, g.range.end]).filter(inside));
        edges.extend(envelope.iter().flat_map(|f| [f.piece.range.start, f.piece.range.end]).filter(inside));
        edges.sort_unstable();
        edges.dedup();

        let clock = |t| cursor + piece.speed.output_len(t - piece.range.start);
        for edge in edges.windows(2) {
            let start = clock(edge[0]);
            let end = clock(edge[1]);
            let level = base * gains.iter().find(|g| g.range.start <= edge[0] && edge[0] < g.range.end)
                .map_or(1.0, |g| if g.muted { 0.0 } else { gain(g.volume) });
            let index = envelope.partition_point(|f| f.piece.range.end <= edge[0]);
            let (span, fades) = envelope.get(index)
                .filter(|f| f.piece.range.start <= edge[0])
                .map_or((span, fades), |f| {
                    let offset = f.piece.speed.output_delta(edge[0] - f.piece.range.start);

                    f.envelope_at(start - offset)
                });

            let mut times = vec![start, end];
            let ramps = [(span.start, fades.fade_in), (span.end - fades.fade_out, fades.fade_out)];
            // AVFoundation's ramps are linear. Sample the shared equal-power curve at each step.
            for (origin, length) in ramps {
                if length > 0 && origin < end && origin + length > start {
                    times.extend((0..=FADE_STEPS)
                        .map(|i| origin + (i128::from(length) * i / FADE_STEPS) as i64)
                        .filter(|t| start < *t && *t < end));
                }
            }
            times.sort_unstable();
            times.dedup();
            result.extend(times.windows(2).map(|time| NativeGain {
                start: time[0],
                end: time[1],
                from: level * fades.level(span, time[0]),
                to: level * fades.level(span, time[1]),
            }));
        }
        cursor += piece.len();
    }

    result
}

struct Input {
    source: usize,
    at: i64,
    spans: Vec<Span>,
    crop: [u32; 4],
    place: [u32; 4],
    tracks: Vec<(usize, usize, Vec<NativeGain>)>,
}

fn inputs(job: &ComposeJob) -> Result<Vec<Input>, String> {
    let mut inputs = Vec::with_capacity(job.parts.len() + job.sounds.len());
    for part in &job.parts {
        if part.job.burn.is_some() || part.job.keys.is_some() {
            return Err("macos export doesn't support click or key overlays".into());
        }

        let ranges: Vec<_> = part.job.pieces.iter().map(|piece| TimedRange {
            range: Range { start: piece.start, end: piece.end },
            speed: piece.speed,
        }).collect();

        let crop = match part.job.video {
            Video::Encode { crop: Some(crop), .. } => [crop.x, crop.y, crop.w, crop.h],
            _ => [0; 4],
        };
        let Place { x, y, w, h } = part.place;
        let mut tracks = Vec::new();
        for (index, track) in part.job.tracks.iter().enumerate() {
            let Some(source) = track.source else { continue };
            let output = *part.sounds.get(index).ok_or("missing audio output")?;
            let fades = part.lane_fades.get(index).ok_or("missing audio fades")?;
            let gains = mix_gains(
                &ranges,
                &track.gains,
                gain(track.volume),
                part.at,
                (fades.fade_in, fades.fade_out),
                &track.fades,
            );
            tracks.push((source, output, gains));
        }

        inputs.push(Input {
            source: part.source,
            at: part.at,
            spans: spans(&ranges),
            crop,
            place: [x, y, w, h],
            tracks,
        });
    }

    for sound in &job.sounds {
        let ranges = [TimedRange { range: sound.range, speed: Speed::NORMAL }];
        let source = sound.lane.source.ok_or("missing sound track")?;
        let gains = mix_gains(
            &ranges,
            &sound.lane.gains,
            sound.lane.gain(),
            sound.at,
            (sound.fade_in, sound.fade_out),
            &[],
        );
        inputs.push(Input {
            source: sound.source,
            at: sound.at,
            spans: spans(&ranges),
            crop: [0; 4],
            place: [0; 4],
            tracks: vec![(source, sound.output, gains)],
        });
    }

    Ok(inputs)
}

pub fn export_project(
    paths: &[PathBuf], infos: &[Info], job: &ComposeJob, out: &Path, source_timing: bool,
    mut progress: impl FnMut(u32) -> bool,
) -> Result<bool, String> {
    let paths = paths.iter().map(|p| path_string(p)).collect::<Result<Vec<_>, _>>()?;
    let out_c = path_string(out)?;
    let names = job.tracks.iter().map(|name| CString::new(name.replace('\0', "")).expect("NULs removed")).collect::<Vec<_>>();
    let name_ptrs = names.iter().map(|name| name.as_ptr()).collect::<Vec<_>>();
    let inputs = inputs(job)?;
    let mut sounds = Vec::with_capacity(inputs.len());
    let mut parts = Vec::with_capacity(inputs.len());
    for input in &inputs {
        let path = paths.get(input.source).ok_or("missing project file")?;
        let info = infos.get(input.source).ok_or("missing project media")?;
        let mut tracks = Vec::new();
        for (index, output, gain) in &input.tracks {
            let stream = info.tracks.get(*index).ok_or("missing sound track")?.stream;
            if *output >= names.len() {
                return Err("missing audio output".into());
            }

            tracks.push(NativeSound {
                stream,
                output: *output,
                gain: gain.as_ptr(),
                gain_count: gain.len(),
            });
        }
        parts.push(NativePart {
            path: path.as_ptr(),
            at: input.at,
            spans: input.spans.as_ptr(),
            span_count: input.spans.len(),
            crop: input.crop,
            place: input.place,
            sound: tracks.as_ptr(),
            sound_count: tracks.len(),
        });
        sounds.push(tracks);
    }

    let cuts: Vec<_> = job.cuts.iter().map(|cut| {
        let (fade, fade_start, fade_end) = cut.fade.map_or((-1, 0, 0), |(i, r)| (i as isize, r.start, r.end));
        NativeCut { start: cut.range.start, end: cut.range.end, fade_start, fade_end,
            part: cut.part.map_or(-1, |i| i as isize), fade }
    }).collect();
    let mut native = NativeProject {
        parts: parts.as_ptr(), part_count: parts.len(), video_count: job.parts.len(), cuts: cuts.as_ptr(), cut_count: cuts.len(),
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
    if gif.burn.is_some() || gif.keys.is_some() {
        return Err("macos export doesn't support click or key overlays".into());
    }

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

#[derive(Clone, Default)]
pub struct TrackMix {
    pub volume: f32,
    pub ranges: Arc<[GainRange]>,
    pub fades: Arc<[FadePiece]>,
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

    pub fn mix(&self, ranges: &[TimedRange], tracks: &[TrackMix]) -> Result<(), &'static str> {
        let gains: Vec<_> = tracks.iter().map(|track| {
            mix_gains(ranges, &track.ranges, track.volume, 0, (0, 0), &track.fades)
        }).collect();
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

pub fn dialog(path: Option<&Path>, save: bool, extensions: &[&str]) -> Option<PathBuf> {
    unsafe extern "C" fn selected(ctx: *mut c_void, path: *const c_char) {
        let path = OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        unsafe { *ctx.cast::<Option<PathBuf>>() = Some(path.into()) };
    }
    let extensions: Vec<_> = extensions.iter().map(|ext| CString::new(*ext)).collect::<Result<_, _>>().ok()?;
    let pointers: Vec<_> = extensions.iter().map(|ext| ext.as_ptr()).collect();
    let path = path.and_then(|p| path_string(p).ok());
    let mut result = None;
    unsafe {
        glint_clip_dialog(path.as_ref().map_or(ptr::null(), |p| p.as_ptr()), save, pointers.as_ptr(), pointers.len(), selected,
            ptr::from_mut(&mut result).cast())
    };
    result
}

#[cfg(test)]
mod tests;
