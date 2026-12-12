//! Writes a [`ComposeJob`]: each clip exported on its own first (a part, in a temp folder), then
//! the parts put together on the project's clock: at every frame the picture of the part on view
//! fitted onto the canvas (black around it, and black where nothing plays), and every part's sound
//! mixed into its output track. Through a crossfade the incoming part's picture is blended over the
//! outgoing one's, and their sounds fade across.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use glint_core::clip::compose::{ComposeJob, Place, SoundPart};
use glint_core::clip::export::{AAC_BYTES_PER_SECOND, Job, Video};
use glint_core::clip::info::Info;
use glint_core::clip::math::{Range, SECOND};
use glint_core::clip::pcm;
use glint_core::clip::project::{crossfade_gain, fade_k};
use glint_core::log::log;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::HSTRING;

use super::media::{self, Com, Decoded, Got, Gpu, attributes};
use super::trim::{self, Progress};
use crate::record::Ctx;

/// The output's sound runs at this rate; parts at another are resampled.
const RATE: u32 = 48_000;
/// How much of the export's progress bar exporting the parts takes.
const PARTS_SHARE: f64 = 0.5;
/// A part that jumps further ahead than this seeks instead of decoding its way there.
const SEEK_AHEAD: i64 = 3 * SECOND;

/// A folder removed with everything in it when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("glint-compose-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't make a temp folder: {e}"))?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes `job` to `out`, its clips' videos being `srcs` (with `infos`). False when cancelled.
pub fn export(srcs: &[PathBuf], infos: &[Info], job: &ComposeJob, out: &Path, effort: u32, p: &Progress) -> Result<bool, String> {
    let res = run(srcs, infos, job, out, effort, p);
    if !matches!(res, Ok(true)) {
        let _ = std::fs::remove_file(out);
    }
    res
}

fn run(srcs: &[PathBuf], infos: &[Info], job: &ComposeJob, out: &Path, effort: u32, p: &Progress) -> Result<bool, String> {
    let tmp = TempDir::new()?;
    let total: i64 = job.parts.iter().map(|pt| pt.len.max(1)).sum();
    let mut done = 0;
    let mut files = Vec::with_capacity(job.parts.len());
    for (i, part) in job.parts.iter().enumerate() {
        let file = tmp.0.join(format!("part{i}.mp4"));
        let (src, info) = (srcs.get(part.source).ok_or("a clip's video is missing")?, infos.get(part.source).ok_or("a clip's video is missing")?);
        let sub = AtomicU32::new(0);
        let from = done as f64 / total as f64 * PARTS_SHARE;
        let share = part.len.max(1) as f64 / total as f64 * PARTS_SHARE;
        let ok = std::thread::scope(|s| {
            let worker = s.spawn(|| {
                let _com = Com::init();
                let sp = Progress { permille: &sub, cancel: p.cancel };
                trim::export(src, info, &Job::Video(part.job.clone()), &file, effort, &sp)
            });
            while !worker.is_finished() {
                let f = from + share * sub.load(Ordering::Relaxed) as f64 / 1000.0;
                p.permille.store((f * 1000.0) as u32, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(50));
            }
            worker.join().map_err(|_| "exporting a clip crashed".to_string())?
        })?;
        if !ok || p.cancelled() {
            return Ok(false);
        }
        done += part.len.max(1);
        files.push(file);
    }

    let mut parts = files.iter().map(|f| media::probe(f)).collect::<Result<Vec<_>, _>>()?;
    for sound in &job.sounds {
        let path = srcs.get(sound.source).ok_or("a sound file is missing")?;
        let info = infos.get(sound.source).ok_or("a sound track is missing")?;
        files.push(path.clone());
        parts.push(info.clone());
    }

    match put_together(&files, &parts, job, out, effort, p, true) {
        Err(e) if !p.cancelled() => {
            log(&format!("compose: on the gpu failed, retrying in software: {e}"));
            let _ = std::fs::remove_file(out);
            put_together(&files, &parts, job, out, effort, p, false).map_err(|soft| {
                log(&format!("compose: in software failed too: {soft}"));
                e
            })
        }
        r => r,
    }
}

/// A part's picture as the export walks through it.
struct Picture {
    reader: IMFSourceReader,
    best: Option<Decoded>,
    ahead: Option<Decoded>,
    eof: bool,
}

impl Picture {
    /// The part's frames as NV12 at `place`'s size, as the decoder makes them: no trip through RGB,
    /// so colours and detail come out as a single video's export keeps them.
    fn open(file: &Path, gpu: Option<&Gpu>, place: Place) -> Result<Self, String> {
        let size = (place.w, place.h);
        let on_gpu = gpu.ok_or_else(String::new).and_then(|g| {
            let r = media::open(file, Some(g))?;
            media::video_only(&r, MFVideoFormat_NV12, size)?;
            Ok(r)
        });
        let reader = on_gpu.or_else(|e| {
            if !e.is_empty() {
                log(&format!("compose: decoding in software: {e}"));
            }
            let r = media::open(file, None)?;
            media::video_only(&r, MFVideoFormat_NV12, size)?;
            Ok::<_, String>(r)
        })?;
        Ok(Picture { reader, best: None, ahead: None, eof: false })
    }

    /// The frame shown `t` into the part: the last one starting by `slack` after it (the first
    /// one when `t` comes before any). Recorded frames jitter around their grid, so a frame due a
    /// hair after an output frame's time is still that frame's; without the slack it'd show one
    /// frame late, the one before twice.
    fn at(&mut self, t: i64, slack: i64) -> Result<Option<&Decoded>, String> {
        let t = t + slack;
        let behind = self.best.as_ref().is_some_and(|b| t < b.ts);
        let far = self.ahead.as_ref().or(self.best.as_ref()).is_some_and(|f| t - f.ts > SEEK_AHEAD);
        if behind || far {
            media::seek(&self.reader, t)?;
            (self.best, self.ahead, self.eof) = (None, None, false);
        }
        loop {
            match self.ahead.take() {
                Some(a) if a.ts <= t => self.best = Some(a),
                Some(a) => {
                    self.ahead = Some(a);
                    break;
                }
                None if self.eof => break,
                None => match media::next_video(&self.reader)? {
                    Some(f) => self.ahead = Some(f),
                    None => self.eof = true,
                },
            }
        }
        if self.best.is_none() {
            self.best = self.ahead.take();
        }
        Ok(self.best.as_ref())
    }
}

/// Linear resampling to [`RATE`], stereo, across calls.
struct Resampler {
    step: f64,
    pos: f64,
    input: Vec<f32>,
}

impl Resampler {
    fn new(rate: u32) -> Self {
        Resampler { step: rate as f64 / RATE as f64, pos: 0.0, input: Vec::new() }
    }

    fn push(&mut self, stereo: &[f32], out: &mut VecDeque<f32>) {
        if self.step == 1.0 {
            out.extend(stereo);
            return;
        }
        self.input.extend_from_slice(stereo);
        let frames = self.input.len() / 2;
        while self.pos + 1.0 < frames as f64 {
            let i = self.pos as usize;
            let f = (self.pos - i as f64) as f32;
            for c in 0..2 {
                let (a, b) = (self.input[i * 2 + c], self.input[i * 2 + 2 + c]);
                out.push_back(a + (b - a) * f);
            }
            self.pos += self.step;
        }
        let used = (self.pos as usize).min(frames);
        self.input.drain(..used * 2);
        self.pos -= used as f64;
    }
}

/// One part's sound track going into an output track.
struct Sound<'a> {
    imported: Option<&'a SoundPart>,
    rate: u32,
    shape: pcm::Lane,
    file: usize,
    /// The part's own track.
    track: usize,
    /// Where it starts and ends, in output frames.
    from: i64,
    to: i64,
    reader: Option<IMFSourceReader>,
    stream: u32,
    channels: usize,
    resampler: Option<Resampler>,
    /// How many frames the part's sound has before its clip starts (a copy's early start).
    early: i64,
    /// How many output frames it fades in over at its start, and out over at its end.
    fade_in: i64,
    fade_out: i64,
    /// Decoded stereo frames, the first at `head`.
    queue: VecDeque<f32>,
    head: i64,
    eof: bool,
}

impl Sound<'_> {
    fn new(file: usize, track: usize, span: Range) -> Self {
        Self {
            imported: None,
            rate: RATE,
            shape: pcm::Lane::new(0),
            file,
            track,
            from: pcm::frames(span.start, RATE),
            to: pcm::frames(span.end, RATE),
            reader: None,
            stream: 0,
            channels: 2,
            resampler: None,
            early: 0,
            fade_in: 0,
            fade_out: 0,
            queue: VecDeque::new(),
            head: 0,
            eof: false,
        }
    }

    fn open(&mut self, file: &Path, info: &Info) -> Result<(), String> {
        let t = info.tracks.get(self.track).ok_or("a clip lost a sound track")?;
        let reader = media::open(file, None)?;
        unsafe {
            reader.SetStreamSelection(media::ALL, false).ctx("SetStreamSelection")?;
            reader.SetStreamSelection(t.stream, true).ctx("SetStreamSelection")?;
        }
        let (rate, channels) = media::float_native(&reader, t.stream)?;
        (self.stream, self.channels) = (t.stream, channels);
        if let Some(part) = self.imported
            && part.range.start > 0
        {
            media::seek(&reader, part.range.start)?;
        }
        self.rate = rate;
        self.resampler = Some(Resampler::new(rate));
        self.reader = Some(reader);
        // the early frames come first and are let go of unheard
        self.head = self.from - self.early;
        Ok(())
    }

    /// Decodes until the queue reaches output frame `upto` or the sound ends.
    fn fill(&mut self, upto: i64, decoded: &mut Vec<f32>, stereo: &mut Vec<f32>) -> Result<(), String> {
        let Some(reader) = &self.reader else { return Ok(()) };
        while !self.eof && self.head + ((self.queue.len() / 2) as i64) < upto {
            match media::read(reader, self.stream)? {
                Got::Sample { ts, sample, .. } => {
                    media::floats(&sample, decoded)?;
                    pcm::to_stereo(decoded, self.channels, stereo);
                    let mut skip = 0;
                    if let Some(part) = self.imported {
                        let at = pcm::frames(ts, self.rate);
                        let start = pcm::frames(part.range.start, self.rate);
                        skip = start.saturating_sub(at).clamp(0, (stereo.len() / 2) as i64) as usize * 2;
                        if !part.lane.gains.is_empty() {
                            self.shape.reset(at);
                            self.shape.push(at, stereo);
                            stereo.fill(0.0);
                            let mut gain = 1.0;
                            self.shape.take_shaped(stereo, &mut gain, 1.0, 0.0, &part.lane.gains, self.rate);
                        }
                    }
                    if let Some(r) = &mut self.resampler {
                        r.push(&stereo[skip..], &mut self.queue);
                    }
                }
                Got::End(_) => self.eof = true,
            }
        }
        Ok(())
    }

    /// How loud output frame `f` plays, through its crossfades.
    fn level(&self, f: i64) -> f32 {
        let mut level = self.imported.map_or(1.0, |part| part.lane.gain());
        if f < self.from + self.fade_in {
            level *= crossfade_gain(fade_k(Range { start: self.from, end: self.from + self.fade_in }, f));
        }
        if f >= self.to - self.fade_out {
            level *= crossfade_gain(1.0 - fade_k(Range { start: self.to - self.fade_out, end: self.to }, f));
        }
        level
    }

    /// Adds frames `[a, b)` of the output into `mix` (stereo, starting at `a`) and lets go of them.
    fn mix_into(&mut self, a: i64, b: i64, mix: &mut [f32]) {
        let (lo, hi) = (a.max(self.from).max(self.head), b.min(self.to));
        for f in lo..hi {
            let q = ((f - self.head) * 2) as usize;
            if q + 1 >= self.queue.len() {
                break;
            }
            let m = ((f - a) * 2) as usize;
            let level = self.level(f);
            mix[m] += self.queue[q] * level;
            mix[m + 1] += self.queue[q + 1] * level;
        }
        let drop = (b.min(self.to) - self.head).clamp(0, (self.queue.len() / 2) as i64);
        self.queue.drain(..(drop * 2) as usize);
        self.head += drop;
    }
}

fn put_together(
    files: &[PathBuf],
    infos: &[Info],
    job: &ComposeJob,
    out: &Path,
    effort: u32,
    p: &Progress,
    gpu: bool,
) -> Result<bool, String> {
    // A copied part starts on the keyframe media foundation seeks to, which can come before the
    // clip's start (measured: 0.5 s on a game recording, with nothing in the job saying so); it's
    // longer by that much, all of it at the front. Encoded parts start on their frame.
    // A difference under a few frames is the last frame's length rounding, not an early start
    // (measured 7 and 14 ms): taken for one, it moves the whole part by about half a frame, where
    // the recording's jittery frame times fall either side of the output's and frames repeat.
    let noise = 3 * SECOND / job.fps.max(1.0) as i64;
    let early: Vec<i64> = (job.parts.iter().zip(infos))
        .map(|(pt, info)| match info.duration - pt.len {
            e if pt.job.video == Video::Copy && e > noise => e.min(10 * SECOND),
            _ => 0,
        })
        .collect();
    for (i, e) in early.iter().enumerate().filter(|(_, e)| **e > 0) {
        log(&format!("compose: part {i} starts {:.3} s early, skipping that", *e as f64 / SECOND as f64));
    }
    let gpu = gpu.then(Gpu::new).and_then(|g| g.map_err(|e| log(&format!("compose: no gpu: {e}"))).ok());
    unsafe {
        let attrs = attributes(2)?;
        if gpu.is_some() {
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).ctx("attr")?;
        }
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_os_str()), None, &attrs).ctx("MFCreateSinkWriterFromURL")?;
        let ticks = trim::milli(job.fps);
        let enc = trim::encoder_settings(job.bitrate, job.qp, effort, job.fps)?;
        let video = trim::video_stream(&writer, job.codec, MFVideoFormat_NV12, job.size, ticks, job.bitrate, &enc)?;
        let audio = job
            .tracks
            .iter()
            .map(|_| trim::aac_stream(&writer, RATE, 2, AAC_BYTES_PER_SECOND))
            .collect::<Result<Vec<_>, _>>()?;
        writer.BeginWriting().ctx("IMFSinkWriter::BeginWriting")?;

        // every part's sound tracks, by output track
        let mut sounds: Vec<Vec<Sound>> = job.tracks.iter().map(|_| Vec::new()).collect();
        for (i, part) in job.parts.iter().enumerate() {
            for (k, &o) in part.sounds.iter().enumerate() {
                let span = part.span();
                sounds[o].push(Sound {
                    early: pcm::frames(early[i], RATE),
                    fade_in: pcm::frames(part.fade_in, RATE),
                    fade_out: pcm::frames(part.fade_out, RATE),
                    ..Sound::new(i, k, span)
                });
            }
        }
        for (i, part) in job.sounds.iter().enumerate() {
            let span = Range { start: part.at, end: part.at + part.range.len() };
            sounds[part.output].push(Sound {
                imported: Some(part),
                ..Sound::new(job.parts.len() + i, 0, span)
            });
        }
        let (mut decoded, mut stereo, mut mix, mut bytes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut written = 0i64;
        let end_frames = pcm::frames(job.len, RATE);
        let mut audio_to = |upto: i64, sounds: &mut Vec<Vec<Sound>>, written: &mut i64| -> Result<(), String> {
            let upto = pcm::frames(upto, RATE).min(end_frames);
            while *written < upto {
                let to = upto.min(*written + i64::from(RATE / 10));
                for (o, track) in sounds.iter_mut().enumerate() {
                    mix.clear();
                    mix.resize(((to - *written) * 2) as usize, 0.0);
                    for s in track.iter_mut() {
                        if s.to <= *written || s.from >= to {
                            continue;
                        }
                        if s.reader.is_none() {
                            s.open(&files[s.file], &infos[s.file])?;
                        }
                        s.fill(to.min(s.to), &mut decoded, &mut stereo)?;
                        s.mix_into(*written, to, &mut mix);
                        if s.to <= to {
                            s.reader = None;
                            s.queue = VecDeque::new();
                        }
                    }
                    bytes.clear();
                    for &v in &mix {
                        bytes.extend_from_slice(&((pcm::soft_clip(v) * 32767.0).round() as i16).to_le_bytes());
                    }
                    trim::write_pcm(&writer, audio[o], RATE, *written, to, &bytes)?;
                }
                *written = to;
            }
            Ok(())
        };

        let (w, h) = job.size;
        let mut canvas = black(job.size);
        let mut over = black(job.size);
        let mut pictures: Vec<Option<Picture>> = job.parts.iter().map(|_| None).collect();
        let mut last: Option<(Shows, IMFSample)> = None;
        let mut cut = 0;
        // half an output frame
        let slack = (SECOND as i128 * 1000 / i128::from(ticks.max(1)) / 2) as i64;
        let frame_t = |k: i64| (i128::from(k) * i128::from(SECOND) * 1000 / i128::from(ticks)) as i64;
        let mut k = 0i64;
        loop {
            let t = frame_t(k);
            if t >= job.len {
                break;
            }
            if p.cancelled() {
                return Ok(false);
            }
            while cut + 1 < job.cuts.len() && job.cuts[cut].range.end <= t {
                cut += 1;
            }
            let now = job.cuts.get(cut).filter(|c| c.range.start <= t);
            let part = now.and_then(|c| c.part);
            let fade = now.and_then(|c| c.fade);
            let mut frame_of = |i: usize| -> Result<Option<(i64, IMFSample, Place)>, String> {
                let pt = &job.parts[i];
                if pictures[i].is_none() {
                    pictures[i] = Some(Picture::open(&files[i], gpu.as_ref(), pt.place)?);
                }
                let pic = pictures[i].as_mut().unwrap();
                Ok(pic.at(t - pt.at + early[i], slack)?.map(|d| (d.ts, d.sample.clone(), pt.place)))
            };
            let main = match part {
                Some(i) => frame_of(i)?,
                None => None,
            };
            let into = match fade {
                Some((i, range)) => frame_of(i)?.map(|f| (i, f, fade_k(range, t))),
                None => None,
            };
            // the source frames on view, to reuse the last sample when they haven't changed
            let shows: Shows =
                (part, main.as_ref().map(|f| f.0), into.as_ref().map(|(i, f, k)| (*i, f.0, k.to_bits())));
            let (start, end) = (trim::up_to_tick(t, ticks), trim::up_to_tick(frame_t(k + 1).min(job.len), ticks));
            let sample = match &last {
                Some((was, s)) if *was == shows && (shows.1.is_some() || part.is_none()) => trim::copy_of(s)?,
                _ => {
                    match &main {
                        Some((_, s, place)) => draw(&mut canvas, (w, h), s, *place)?,
                        None => canvas = black(job.size),
                    }
                    if let Some((_, (_, s, place), k)) = &into {
                        draw(&mut over, (w, h), s, *place)?;
                        blend(&mut canvas, &over, *k);
                    }
                    sample_of(&canvas)?
                }
            };
            if end > start {
                sample.SetSampleTime(start).ctx("SetSampleTime")?;
                sample.SetSampleDuration(end - start).ctx("SetSampleDuration")?;
                writer.WriteSample(video, &sample).ctx("WriteSample")?;
            }
            last = Some((shows, sample));
            // parts left behind let go of their decoders
            for (i, pic) in pictures.iter_mut().enumerate() {
                if pic.is_some() && job.parts[i].span().end <= t {
                    *pic = None;
                }
            }
            audio_to(end, &mut sounds, &mut written)?;
            p.permille.store(((PARTS_SHARE + (1.0 - PARTS_SHARE) * t as f64 / job.len.max(1) as f64) * 1000.0) as u32, Ordering::Relaxed);
            k += 1;
        }
        audio_to(job.len, &mut sounds, &mut written)?;
        writer.Finalize().ctx("IMFSinkWriter::Finalize")?;
        // the parts are glint's BT.709 limited range throughout; say so, as recordings do
        if let Err(e) = glint_core::record::mp4::tag_colours(out, glint_core::record::negotiate::Matrix::Bt709) {
            log(&format!("compose: tagging the colours: {e}"));
        }
        if !job.tracks.is_empty()
            && let Err(e) = glint_core::record::mp4::name_tracks(out, &job.tracks)
        {
            log(&format!("compose: naming the audio tracks: {e}"));
        }
        p.permille.store(1000, Ordering::Relaxed);
        Ok(true)
    }
}

/// What a frame of the output shows: the part on view and its frame's time, and through a
/// crossfade the part coming in, its frame's time and how much of it shows (as bits).
type Shows = (Option<usize>, Option<i64>, Option<(usize, i64, u32)>);

/// `over` blended onto `canvas` at opacity `k`, both NV12 of the same size: luma and chroma alike,
/// so black bars blend with black and colours mix the way the encoder would see them.
fn blend(canvas: &mut [u8], over: &[u8], k: f32) {
    let w = (k.clamp(0.0, 1.0) * 256.0).round() as u32;
    for (a, &b) in canvas.iter_mut().zip(over) {
        *a = ((u32::from(*a) * (256 - w) + u32::from(b) * w + 128) >> 8) as u8;
    }
}

/// A black NV12 picture of `size`: luma 16, chroma 128 (limited range).
fn black(size: (u32, u32)) -> Vec<u8> {
    let luma = size.0 as usize * size.1 as usize;
    let mut v = vec![16u8; luma + luma / 2];
    v[luma..].fill(128);
    v
}

/// Puts `frame` (NV12, `place`'s size) onto the canvas (NV12, `size`) at `place`, black around it.
fn draw(canvas: &mut Vec<u8>, size: (u32, u32), frame: &IMFSample, place: Place) -> Result<(), String> {
    if place.w != size.0 || place.h != size.1 {
        *canvas = black(size);
    }
    let (cw, ch) = (size.0 as usize, size.1 as usize);
    let (fw, fh) = (place.w as usize, place.h as usize);
    let (x, y) = (place.x as usize, place.y as usize);
    media::with_planes(frame, place.h, |luma, chroma, pitch| {
        for row in 0..fh {
            let at = (y + row) * cw + x;
            canvas[at..at + fw].copy_from_slice(&luma[row * pitch..row * pitch + fw]);
        }
        let base = cw * ch;
        for row in 0..fh / 2 {
            let at = base + (y / 2 + row) * cw + x;
            canvas[at..at + fw].copy_from_slice(&chroma[row * pitch..row * pitch + fw]);
        }
    })
}

fn sample_of(pixels: &[u8]) -> Result<IMFSample, String> {
    unsafe {
        let buf = MFCreateMemoryBuffer(pixels.len() as u32).ctx("MFCreateMemoryBuffer")?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None).ctx("IMFMediaBuffer::Lock")?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), ptr, pixels.len());
        let _ = buf.Unlock();
        buf.SetCurrentLength(pixels.len() as u32).ctx("SetCurrentLength")?;
        let sample = MFCreateSample().ctx("MFCreateSample")?;
        sample.AddBuffer(&buf).ctx("AddBuffer")?;
        Ok(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blending_mixes_every_plane_by_the_opacity() {
        let (red, blue) = ([82u8, 82, 90, 240], [41u8, 41, 240, 110]);
        let mut c = red;
        blend(&mut c, &blue, 0.0);
        assert_eq!(c, red);
        blend(&mut c, &blue, 0.5);
        assert_eq!(c, [62, 62, 165, 175]);
        let mut c = red;
        blend(&mut c, &blue, 1.0);
        assert_eq!(c, blue);
    }

    #[test]
    fn a_crossfading_sound_fades_in_and_out_at_equal_power() {
        let mut s = Sound {
            from: 100,
            to: 300,
            fade_in: 100,
            fade_out: 50,
            ..Sound::new(0, 0, Range { start: 0, end: 0 })
        };
        assert_eq!((s.level(100), s.level(200), s.level(249)), (0.0, 1.0, 1.0));
        assert!((s.level(150) - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        assert!(s.level(299) < 0.05 && s.level(275) > 0.6 && s.level(275) < 0.8);
        // into the mix: silent at its first frame, full past its fade in
        s.head = 100;
        s.queue = (0..200).flat_map(|_| [1.0, 1.0]).collect();
        let mut mix = vec![0.0; 400];
        s.mix_into(100, 300, &mut mix);
        assert_eq!((mix[0], mix[200], mix[201]), (0.0, 1.0, 1.0));
    }

    #[test]
    fn resampling_keeps_the_length_and_passes_48k_through() {
        let mut same = Resampler::new(48_000);
        let mut out = VecDeque::new();
        same.push(&[0.1, 0.2, 0.3, 0.4], &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);

        let mut r = Resampler::new(44_100);
        let mut out = VecDeque::new();
        let input: Vec<f32> = (0..44_100).flat_map(|i| [i as f32, -(i as f32)]).collect();
        for chunk in input.chunks(2 * 1024) {
            r.push(chunk, &mut out);
        }
        let frames = out.len() as i64 / 2;
        assert!((frames - 48_000).abs() <= 2, "{frames}");
        // a ramp stays a ramp: each output frame steps by 44.1/48 of an input frame
        assert!((out[2 * 480] - 480.0 * 44_100.0 / 48_000.0).abs() < 0.01);
        assert_eq!(out[2 * 480 + 1], -out[2 * 480]);
    }
}
