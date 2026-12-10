use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use glint_core::clip::crop::Crop;
use glint_core::clip::edit::{Speed, gain};
use glint_core::clip::export::{AAC_BYTES_PER_SECOND, Job, Piece, Video, VideoJob};
use glint_core::clip::info::Info;
use glint_core::clip::math::{Range, SECOND};
use glint_core::clip::pcm::{self, Lane};
use glint_core::log::log;
use glint_core::record::Codec;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{GUID, HSTRING};

use super::audio::{AudioSpan, PcmCursor};
use super::burn::{Burner, KeyBurner};
use super::gif;
use super::media::{self, Got, Gpu, attributes, pack};
use super::process::Processor;
use super::smart;
use crate::record::Ctx;

pub struct Progress<'a> {
    pub permille: &'a AtomicU32,
    pub cancel: &'a AtomicBool,
}

impl Progress<'_> {
    pub(super) fn set(&self, done: i64, total: i64) {
        let p = if total > 0 { (done.clamp(0, total) as i128 * 1000 / total as i128) as u32 } else { 0 };
        self.permille.store(p, Ordering::Relaxed);
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

fn target(job: &Job) -> Option<u64> {
    match job {
        Job::Video(v) => v.target,
        Job::Gif(g) => g.target,
    }
}

/// Writes `job` to `out`. When a size target was missed, one more pass runs with the bitrate (or the gif's
/// size) cut by the overshoot.
pub fn export(src: &Path, info: &Info, job: &Job, out: &Path, effort: u32, p: &Progress) -> Result<bool, String> {
    passes(src, info, job, out, effort, p, true)
}

#[cfg(test)]
pub(super) fn export_in_software(src: &Path, info: &Info, job: &Job, out: &Path, p: &Progress) -> Result<bool, String> {
    passes(src, info, job, out, 60, p, false)
}

fn passes(src: &Path, info: &Info, job: &Job, out: &Path, effort: u32, p: &Progress, gpu: bool) -> Result<bool, String> {
    let mut job = job.clone();
    let mut pass = 0;
    loop {
        let res = match &job {
            Job::Video(v) => video(src, info, v, out, effort, p, gpu),
            Job::Gif(g) => gif::export(src, info, g, out, p),
        };
        let (Ok(true), Some(limit)) = (&res, target(&job)) else { return res };
        let size = std::fs::metadata(out).map_or(0, |m| m.len());
        if size <= limit || pass > 0 {
            return res;
        }
        let k = limit as f64 / size as f64 * 0.95;
        log(&format!("clip: {size} bytes missed the {limit} byte target, another pass at {k:.2}×"));
        match &mut job {
            Job::Video(VideoJob { video: Video::Encode { bitrate, .. }, .. }) => {
                *bitrate = ((*bitrate as f64 * k) as u32).max(100_000);
            }
            Job::Gif(g) => {
                let s = k.sqrt();
                g.size = ((((g.size.0 as f64 * s) as u32) & !1).max(64), (((g.size.1 as f64 * s) as u32) & !1).max(64));
            }
            Job::Video(_) => return res,
        }
        pass += 1;
        p.set(0, 1);
    }
}

fn video(src: &Path, info: &Info, job: &VideoJob, out: &Path, effort: u32, p: &Progress, gpu: bool) -> Result<bool, String> {
    let res = if job.video == Video::Copy {
        copy(src, info, job, out, effort, p, gpu)
    } else if !gpu {
        run(src, info, job, out, effort, p, None)
    } else {
        match Gpu::new() {
            Ok(gpu) => match run(src, info, job, out, effort, p, Some(&gpu)) {
                Err(e) if !p.cancelled() => {
                    log(&format!("export on the gpu failed, retrying in software: {e}"));
                    let _ = std::fs::remove_file(out);
                    // software can't always do it (windows has no software hevc encoder): then
                    // the gpu's reason is the one worth showing
                    run(src, info, job, out, effort, p, None).map_err(|soft| {
                        log(&format!("the software export failed too: {soft}"));
                        e
                    })
                }
                r => r,
            },
            Err(e) => {
                log(&format!("no gpu for exporting: {e}"));
                run(src, info, job, out, effort, p, None)
            }
        }
    };
    if !matches!(res, Ok(true)) {
        let _ = std::fs::remove_file(out);
    }
    res
}

/// A copy of the video, cut anew at its pieces' starts where they ask for it (a smart cut); when
/// that can't be done, one whose pieces start on the keyframes before instead.
fn copy(src: &Path, info: &Info, job: &VideoJob, out: &Path, effort: u32, p: &Progress, gpu: bool) -> Result<bool, String> {
    if job.cut_anew() == 0 {
        return run(src, info, job, out, effort, p, None);
    }
    let gpu = gpu.then(Gpu::new).and_then(|g| g.map_err(|e| log(&format!("no gpu for the smart cut: {e}"))).ok());
    match run(src, info, job, out, effort, p, gpu.as_ref()) {
        Err(e) if !p.cancelled() => {
            log(&format!("clip: the smart cut failed, starting on keyframes instead: {e}"));
            let _ = std::fs::remove_file(out);
            let pieces = job.pieces.iter().map(|pc| Piece { lead: pc.start, key: pc.start, ..*pc }).collect();
            run(src, info, &VideoJob { pieces, ..job.clone() }, out, effort, p, None)
        }
        r => r,
    }
}

struct Held {
    ts: i64,
    sample: IMFSample,
}

#[derive(Clone, Copy)]
struct PieceClock {
    source: Range,
    output: Range,
    speed: Speed,
}

impl PieceClock {
    fn output_at(self, source: i64) -> i64 {
        if source >= self.source.end {
            return self.output.end;
        }

        self.output.start + self.speed.output_delta(source.max(self.source.start) - self.source.start)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Encode(u32),
    Remux(u32),
    Copy(u32),
    /// Into input `.1` of mixdown `.0`.
    Mix(usize, usize),
}

struct Input {
    channels: usize,
    lane: Lane,
    gain: f32,
    ranges: std::sync::Arc<[glint_core::clip::edit::GainRange]>,
}

/// One AAC track made from decoded sound. The lanes hold absolute source frames; the writer runs
/// on the edited timeline, with matching sample counts across piece and decoder packet boundaries.
struct Mixdown {
    stream: u32,
    rate: u32,
    channels: usize,
    inputs: Vec<Input>,
    written: i64,
    source: PcmCursor,
    decoded: Vec<f32>,
    scratch: Vec<f32>,
    bytes: Vec<u8>,
}

// the aac encoder only takes 12000, 16000, 20000 or 24000 bytes per second.
const SILENCE_AAC_BYTES_PER_SECOND: u64 = 12_000;

pub(super) unsafe fn aac_stream(writer: &IMFSinkWriter, rate: u32, channels: u32, bytes_per_second: u64) -> Result<u32, String> {
    unsafe {
        let out_t = MFCreateMediaType().ctx("MFCreateMediaType")?;
        out_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ctx("mt")?;
        out_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second as u32).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29).ctx("mt")?;
        let stream = writer.AddStream(&out_t).ctx("IMFSinkWriter::AddStream (audio)")?;
        let in_t = MFCreateMediaType().ctx("MFCreateMediaType")?;
        in_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ctx("mt")?;
        in_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).ctx("mt")?;
        in_t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ctx("mt")?;
        in_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate).ctx("mt")?;
        in_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).ctx("mt")?;
        in_t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2 * channels).ctx("mt")?;
        in_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * 2 * channels).ctx("mt")?;
        writer.SetInputMediaType(stream, &in_t, None).ctx("IMFSinkWriter::SetInputMediaType (audio)")?;
        Ok(stream)
    }
}

pub(super) unsafe fn write_pcm(writer: &IMFSinkWriter, stream: u32, rate: u32, from: i64, to: i64, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let buf = MFCreateMemoryBuffer(bytes.len() as u32).ctx("MFCreateMemoryBuffer")?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None).ctx("IMFMediaBuffer::Lock")?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = buf.Unlock();
        buf.SetCurrentLength(bytes.len() as u32).ctx("SetCurrentLength")?;
        let sample = MFCreateSample().ctx("MFCreateSample")?;
        sample.AddBuffer(&buf).ctx("AddBuffer")?;
        let (t0, t1) = (pcm::hns(from, rate), pcm::hns(to, rate));
        sample.SetSampleTime(t0).ctx("SetSampleTime")?;
        sample.SetSampleDuration(t1 - t0).ctx("SetSampleDuration")?;
        writer.WriteSample(stream, &sample).ctx("WriteSample (audio)")
    }
}

fn aac_rate(rate: u32) -> bool {
    rate == 44_100 || rate == 48_000
}

impl Mixdown {
    unsafe fn new(writer: &IMFSinkWriter, rate: u32, channels: usize) -> Result<Mixdown, String> {
        if !aac_rate(rate) {
            return Err(format!("audio at {rate} Hz can't be mixed or have its volume changed"));
        }

        let stream = unsafe { aac_stream(writer, rate, channels as u32, AAC_BYTES_PER_SECOND)? };
        Ok(Mixdown {
            stream,
            rate,
            channels,
            inputs: Vec::new(),
            written: 0,
            source: PcmCursor::default(),
            decoded: Vec::new(),
            scratch: Vec::new(),
            bytes: Vec::new(),
        })
    }

    fn begin(&mut self, clock: PieceClock) -> AudioSpan {
        let span = AudioSpan::new(clock.source, clock.output, clock.speed, self.rate);
        self.source.reset(span.source.start);
        for i in &mut self.inputs {
            i.lane.reset(span.source.start);
        }

        span
    }

    fn push(&mut self, input: usize, sample: &IMFSample, at: i64, span: AudioSpan) -> Result<(), String> {
        let track = &mut self.inputs[input];
        media::floats(sample, &mut self.decoded)?;
        let first = pcm::frames(at, self.rate);
        let lo = first.max(track.lane.end());
        let hi = (first + (self.decoded.len() / track.channels) as i64).min(span.source.end);
        if lo < hi {
            let src = &self.decoded[(lo - first) as usize * track.channels..(hi - first) as usize * track.channels];
            let stereo = if track.channels == 2 {
                src
            } else {
                pcm::to_stereo(src, track.channels, &mut self.scratch);
                &self.scratch
            };
            track.lane.pad_to(lo);
            track.lane.push(lo, stereo);
        }

        Ok(())
    }

    unsafe fn flush(&mut self, writer: &IMFSinkWriter, span: AudioSpan, ready: i64) -> Result<(), String> {
        let upto = span.available(ready);
        while self.written < upto {
            let to = upto.min(self.written + i64::from(self.rate / 10));
            let window = span.window(self.written, to);
            let first = self.source.mix(window, &mut self.scratch, |_, fresh| {
                fresh.fill(0.0);
                for i in &mut self.inputs {
                    let mut level = i.gain;
                    i.lane.take_shaped(fresh, &mut level, i.gain, 0.0, &i.ranges, self.rate);
                }

                Ok(())
            })?;

            self.bytes.clear();
            for frame in span.samples(&self.scratch, first, self.written, to) {
                for &s in &frame[..self.channels] {
                    let sample = (pcm::soft_clip(s) * 32767.0).round() as i16;
                    self.bytes.extend_from_slice(&sample.to_le_bytes());
                }
            }
            unsafe { write_pcm(writer, self.stream, self.rate, self.written, to, &self.bytes)? };
            self.written = to;
        }

        Ok(())
    }
}

struct Silence {
    stream: u32,
    rate: u32,
    written: i64,
    zeros: Vec<u8>,
}

impl Silence {
    unsafe fn new(writer: &IMFSinkWriter, rate: u32, channels: u32) -> Result<Silence, String> {
        let stream = unsafe { aac_stream(writer, rate, channels, SILENCE_AAC_BYTES_PER_SECOND)? };
        Ok(Silence { stream, rate, written: 0, zeros: vec![0; (rate / 10 * 2 * channels) as usize] })
    }

    unsafe fn fill(&mut self, writer: &IMFSinkWriter, upto: i64) -> Result<(), String> {
        let upto = pcm::frames(upto, self.rate);
        let chunk = self.rate as i64 / 10;
        while self.written < upto {
            let to = upto.min(self.written + chunk);
            let bytes = self.zeros.len() * (to - self.written) as usize / chunk as usize;
            unsafe { write_pcm(writer, self.stream, self.rate, self.written, to, &self.zeros[..bytes])? };
            self.written = to;
        }
        Ok(())
    }
}

fn silence_format(reader: &IMFSourceReader, info: &Info, job: &VideoJob) -> (u32, u32) {
    let first = job.tracks.iter().find_map(|t| t.source).or((!info.tracks.is_empty()).then_some(0));
    let native = first.and_then(|k| info.tracks.get(k)).and_then(|t| unsafe { reader.GetNativeMediaType(t.stream, 0).ok() });
    let Some(native) = native else { return (48_000, 2) };
    let rate = unsafe { native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000) };
    let channels = unsafe { native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2) };
    (if aac_rate(rate) { rate } else { 48_000 }, if channels == 1 && !job.combine { 1 } else { 2 })
}

/// Where a copied piece really starts: the keyframe media foundation lands on when seeking to `start`.
fn keyframe(reader: &IMFSourceReader, video: u32, start: i64) -> Result<Option<i64>, String> {
    unsafe {
        reader.SetStreamSelection(media::ALL, false).ctx("SetStreamSelection")?;
        reader.SetStreamSelection(video, true).ctx("SetStreamSelection")?;
    }
    media::seek(reader, start)?;
    match media::read(reader, video)? {
        Got::Sample { ts, .. } => Ok(Some(ts)),
        Got::End(_) => Ok(None),
    }
}

fn run(
    src: &Path,
    info: &Info,
    job: &VideoJob,
    out: &Path,
    effort: u32,
    p: &Progress,
    gpu: Option<&Gpu>,
) -> Result<bool, String> {
    // a copy reads and writes packets; its gpu only encodes the starts of a smart cut
    let (cut_gpu, gpu) = if job.video == Video::Copy { (gpu, None) } else { (None, gpu) };
    unsafe {
        let reader = media::open(src, gpu)?;
        let streams = media::streams(&reader);
        let attrs = attributes(2)?;
        if let Some(g) = gpu {
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).ctx("attr")?;
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &g.mgr).ctx("attr")?;
        }
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_os_str()), None, &attrs)
            .ctx("MFCreateSinkWriterFromURL")?;

        let mut targets: Vec<Option<Target>> = vec![None; streams.len()];
        reader.SetStreamSelection(media::ALL, false).ctx("SetStreamSelection")?;
        let Some(&(video, ..)) = streams.iter().find(|s| s.1 == MFMediaType_Video) else {
            return Err("the file has no video".into());
        };
        reader.SetStreamSelection(video, true).ctx("SetStreamSelection")?;
        let mut processor = None;
        let mut burner = None;
        let mut key_burner = None;
        let mut ticks = 0;
        // the recording as a smart cut matches it, when one cuts anew
        let recorded = match job.video {
            Video::Copy if job.cut_anew() > 0 => Some(smart::Recorded::of(&reader, video, &streams[video as usize].2)?),
            _ => None,
        };
        targets[video as usize] = Some(match job.video {
            Video::Copy => {
                let native = smart::copy_type(&reader, video, &streams[video as usize].2)?;
                let w = writer.AddStream(&native).ctx("can't copy the video")?;
                writer.SetInputMediaType(w, &native, None).ctx("can't copy the video")?;
                Target::Remux(w)
            }
            Video::Encode { crop, size, bitrate, fps, codec, qp } => {
                let subtype = if job.burn.is_some() || job.keys.is_some() { MFVideoFormat_RGB32 } else { MFVideoFormat_NV12 };
                media::set_video_output(&reader, subtype, info.size)?;
                let rate = fps.map_or(info.fps, f64::from);
                let area = crop.unwrap_or(Crop::full(info.size));
                if crop.is_some() || size != info.size || job.burn.is_some() || job.keys.is_some() {
                    processor = Some(Processor::new(gpu, subtype, info.size, area, size, rate)?);
                }
                burner = job.burn.as_ref().map(|b| Burner::new(b, area, size));
                key_burner = job.keys.as_ref().map(|k| KeyBurner::new(k, size));
                let enc = encoder_settings(bitrate, qp, effort, rate, codec)?;
                ticks = milli(rate);
                Target::Encode(video_stream(&writer, codec, subtype, size, ticks, bitrate, &enc)?)
            }
        });
        let (silent_rate, silent_channels) = silence_format(&reader, info, job);
        let mut mixes: Vec<Mixdown> = Vec::new();
        let mut combined: Option<usize> = None;
        let mut silences = Vec::new();
        let mut names = Vec::with_capacity(job.tracks.len());
        for t in &job.tracks {
            let Some(source) = t.source.and_then(|k| info.tracks.get(k)) else {
                silences.push(Silence::new(&writer, silent_rate, silent_channels)?);
                names.push(t.name.clone());
                continue;
            };
            let (i, native) = (source.stream, &streams[source.stream as usize].2);
            reader.SetStreamSelection(i, true).ctx("SetStreamSelection")?;
            targets[i as usize] = Some(if job.copies(t) {
                reader.SetCurrentMediaType(i, None, native).ctx("audio type")?;
                let w = writer.AddStream(native).ctx("can't copy the audio")?;
                writer.SetInputMediaType(w, native, None).ctx("can't copy the audio")?;
                names.push(t.name.clone());
                Target::Copy(w)
            } else {
                let (m, channels) = match combined {
                    Some(m) => (m, media::float_output(&reader, i, mixes[m].rate)?),
                    None => {
                        let name = if job.combine {
                            let sources = job.tracks.iter().filter(|t| t.source.is_some());
                            sources.map(|t| t.name.as_str()).collect::<Vec<_>>().join(" + ")
                        } else {
                            t.name.clone()
                        };
                        names.push(name);
                        let (rate, channels) = media::float_native(&reader, i)?;
                        let output_channels = if job.combine { 2 } else { channels.min(2) };
                        let m = mixes.len();
                        mixes.push(Mixdown::new(&writer, rate, output_channels)?);
                        combined = job.combine.then_some(m);
                        (m, channels)
                    }
                };
                let mix = &mut mixes[m];
                mix.inputs.push(Input { channels, lane: Lane::new(0), gain: gain(t.volume), ranges: t.gains.clone() });
                Target::Mix(m, mix.inputs.len() - 1)
            });
        }
        writer.BeginWriting().ctx("IMFSinkWriter::BeginWriting")?;

        let write = |stream: u32, sample: &IMFSample, ts: i64, dur: Option<i64>| -> Result<(), String> {
            sample.SetSampleTime(ts).ctx("SetSampleTime")?;
            if let Some(d) = dur {
                sample.SetSampleDuration(d).ctx("SetSampleDuration")?;
            }
            writer.WriteSample(stream, sample).ctx("WriteSample")
        };
        let encode = |stream: u32, sample: &IMFSample, start: i64, end: i64| -> Result<bool, String> {
            let (start, end) = (up_to_tick(start, ticks), up_to_tick(end, ticks));
            if end <= start {
                return Ok(false);
            }

            write(stream, sample, start, Some(end - start))?;
            Ok(true)
        };
        let frame = |s: &IMFSample, t: i64| -> Result<IMFSample, String> {
            let out = match &processor {
                Some(proc) => proc.run(s)?,
                None => s.clone(),
            };
            if let Some(b) = &burner {
                b.draw(&out, t)?;
            }
            if let Some(k) = &key_burner {
                k.draw(&out, t)?;
            }
            Ok(out)
        };
        let overlay_moving = |t: i64| {
            burner.as_ref().is_some_and(|b| b.moving(t)) || key_burner.as_ref().is_some_and(|k| k.moving(t))
        };
        let frame_step = SECOND * 1000 / i64::from(ticks.max(1));
        let grid = match job.video {
            Video::Encode { fps, .. } => fps,
            Video::Copy => None,
        };
        let total: i64 = job.pieces.iter().map(|pc| pc.len()).sum();
        let mut copied_to = vec![0i64; streams.len()];
        let mut any_video = false;
        let mut base = 0;
        let codec = recorded.as_ref().map(|r| r.codec);
        // a plain copy of an av1 recording keeps its samples, so its temporal delimiters go here
        let clean_av1 = codec.is_none() && info.codec == Some(Codec::Av1);
        // copied video samples so far, and those carrying hidden parameter sets
        let mut remuxed = 0u32;
        let mut hidden_in = Vec::new();
        // the parameter sets a decoder of the copy holds by now: the recording's, or a new start's
        let own_sets = recorded.as_ref().map_or_else(Vec::new, |r| r.sets.clone());
        let mut sets = own_sets.clone();
        for piece in &job.pieces {
            // a smart-cut piece: its start, encoded anew, and where its packets start being copied
            let mut head = Vec::new();
            let mut head_sets = Vec::new();
            let mut copy_from = None;
            let lead = match job.video {
                Video::Copy if piece.key > piece.lead => {
                    let rec = recorded.as_ref().ok_or("no recording to match")?;
                    let (key, bps) = smart::next_key(&reader, video, piece.lead, piece.end)?;
                    if key > piece.lead {
                        (head, head_sets) = smart::head(src, rec, info, (piece.lead, key), bps, cut_gpu, p)?;
                    }
                    copy_from = Some(key);
                    piece.lead
                }
                Video::Copy => match keyframe(&reader, video, piece.start)? {
                    Some(k) if k < piece.end => k,
                    _ => continue,
                },
                Video::Encode { .. } => piece.start,
            };
            let seg = Range { start: lead, end: piece.end };
            let len = if lead == piece.lead { piece.len() } else { seg.len() };
            let clock = PieceClock { source: seg, output: Range { start: base, end: base + len }, speed: piece.speed };
            let audio: Vec<_> = mixes.iter_mut().map(|m| m.begin(clock)).collect();
            let mut active: Vec<(u32, i64)> = (0..streams.len() as u32)
                .filter(|&i| targets[i as usize].is_some())
                .map(|i| (i, i64::MIN))
                .collect();
            for &(i, _) in &active {
                reader.SetStreamSelection(i, true).ctx("SetStreamSelection")?;
            }
            media::seek(&reader, lead)?;
            let mut open: Vec<Vec<bool>> = mixes.iter().map(|m| vec![true; m.inputs.len()]).collect();
            let mut held: Option<Held> = None;
            let mut started = false;
            let mut encoded = false;
            let mut tick = grid.map_or(0, |fps| {
                (base as i128 * i128::from(fps) + i128::from(SECOND) - 1).div_euclid(i128::from(SECOND)) as i64
            });
            let out_ts = |ts: i64| clock.output_at(ts);
            let source_at = |t: i64| seg.start + piece.speed.source_delta(t - base);
            let mut advance = |w: u32, ts: i64, next: Option<IMFSample>| -> Result<(), String> {
                let stop = ts.min(seg.end);
                if let Some(h) = &held
                    && stop > seg.start
                {
                    if let Some(fps) = grid {
                        let at = |k| (i128::from(k) * i128::from(SECOND) / i128::from(fps)) as i64;
                        let eligible = |t| {
                            t < clock.output.end
                                && (stop == seg.end || piece.speed.source_delta(t - base) < stop - seg.start)
                        };
                        let mut t = at(tick);
                        if eligible(t) {
                            let mut drawn_at = source_at(t);
                            let mut rendered = frame(&h.sample, drawn_at)?;
                            loop {
                                tick += 1;
                                let next_t = at(tick);
                                let end = next_t.min(total);
                                if !eligible(next_t) {
                                    encoded |= encode(w, &rendered, t, end)?;
                                    break;
                                }
                                let next_at = source_at(next_t);
                                let next = if overlay_moving(drawn_at) || overlay_moving(next_at) {
                                    drawn_at = next_at;
                                    frame(&h.sample, next_at)?
                                } else {
                                    copy_of(&rendered)?
                                };
                                encoded |= encode(w, &std::mem::replace(&mut rendered, next), t, end)?;
                                t = next_t;
                            }
                        }
                    } else {
                        let mut from = if encoded { out_ts(h.ts) } else { base };
                        let end = out_ts(stop);
                        if end > from {
                            let mut drawn_at = h.ts;
                            let mut rendered = frame(&h.sample, drawn_at)?;
                            let mut t = from + frame_step;
                            while t < end {
                                let next_at = source_at(t);
                                if overlay_moving(drawn_at) || overlay_moving(next_at) {
                                    encoded |= encode(w, &rendered, from, t)?;
                                    (from, drawn_at) = (t, next_at);
                                    rendered = frame(&h.sample, next_at)?;
                                }
                                t += frame_step;
                            }
                            encoded |= encode(w, &rendered, from, end)?;
                        }
                    }
                }
                held = next.map(|sample| Held { ts, sample });
                p.set(out_ts(stop), total);

                Ok(())
            };
            if let (Some(Target::Remux(w)), Some(codec)) = (targets[video as usize], codec) {
                for (k, f) in head.iter().enumerate() {
                    let sample = if k == 0 && head_sets != sets {
                        sets = head_sets.clone();
                        if codec == Codec::Av1 {
                            smart::av1_sample(&f.sample, &sets)?
                        } else {
                            hidden_in.push(remuxed);
                            smart::with_sets(codec, &f.sample, &sets)?
                        }
                    } else if codec == Codec::Av1 {
                        smart::av1_sample(&f.sample, &[])?
                    } else {
                        f.sample.clone()
                    };
                    write(w, &sample, out_ts(f.ts), Some(f.dur))?;
                    remuxed += 1;
                    started = true;
                }
                p.set(out_ts(copy_from.unwrap_or(lead)), total);
            }
            let copy_from = copy_from.unwrap_or(seg.start);
            let mut after_head = !head.is_empty();
            // Deselecting a finished stream mid-read can make MF fail the next track's ReadSample.
            while let Some((slot, &(stream, last_ts))) = active.iter().enumerate().min_by_key(|(_, (_, ts))| *ts) {
                if p.cancelled() {
                    return Ok(false);
                }
                let got = media::read(&reader, stream).map_err(|e| {
                    let at = last_ts.max(lead) as f64 / SECOND as f64;
                    format!("reading stream {stream} near {at:.3}s: {e}")
                })?;
                let (i, ts, sample) = match got {
                    Got::Sample { stream, ts, sample } => (stream, ts, sample),
                    Got::End(i) => {
                        match targets.get(i as usize).copied().flatten() {
                            Some(Target::Encode(w)) => advance(w, seg.end, None)?,
                            Some(Target::Mix(m, l)) => open[m][l] = false,
                            _ => {}
                        }
                        active.swap_remove(slot);
                        continue;
                    }
                };
                active[slot].1 = ts;
                let Some(target) = targets.get(i as usize).copied().flatten() else { continue };
                for s in &mut silences {
                    s.fill(&writer, out_ts(ts))?;
                }
                let done = ts >= seg.end;
                match target {
                    Target::Copy(w) if !done && ts >= seg.start => {
                        let at = out_ts(ts).max(copied_to[i as usize]);
                        write(w, &sample, at, None)?;
                        copied_to[i as usize] = at + media::duration(&sample);
                    }
                    Target::Copy(_) => {}
                    Target::Mix(m, l) => {
                        let mix = &mut mixes[m];
                        let span = audio[m];
                        if done {
                            open[m][l] = false;
                        } else {
                            mix.push(l, &sample, ts, span)?;
                        }
                        let ready = (mix.inputs.iter().zip(&open[m]))
                            .filter(|(_, o)| **o)
                            .map(|(i, _)| i.lane.end())
                            .min()
                            .unwrap_or(span.source.end);
                        mix.flush(&writer, span, ready)?;
                    }
                    Target::Remux(w) => {
                        if !done && ts >= copy_from {
                            let sample = match codec {
                                Some(codec) if after_head || sets != own_sets => {
                                    after_head = false;
                                    if !smart::starts_anew(codec, &sample)? {
                                        return Err("the frame after the cut isn't a keyframe".into());
                                    }
                                    if sets == own_sets {
                                        if codec == Codec::Av1 { smart::av1_sample(&sample, &[])? } else { sample }
                                    } else {
                                        sets = own_sets.clone();
                                        if codec == Codec::Av1 {
                                            smart::av1_sample(&sample, &sets)?
                                        } else {
                                            hidden_in.push(remuxed);
                                            smart::with_sets(codec, &sample, &sets)?
                                        }
                                    }
                                }
                                Some(Codec::Av1) => smart::av1_sample(&sample, &[])?,
                                _ if clean_av1 => smart::av1_sample(&sample, &[])?,
                                _ => sample,
                            };
                            if let Ok(dts) = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp) {
                                let shifted = dts as i64 - seg.start + base;
                                sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, shifted as u64).ctx("dts")?;
                            }
                            write(w, &sample, out_ts(ts), None)?;
                            remuxed += 1;
                            started = true;
                            p.set(out_ts(ts), total);
                        }
                    }
                    Target::Encode(w) => advance(w, ts, (!done).then_some(sample))?,
                }
                if done {
                    active.swap_remove(slot);
                }
            }
            any_video |= started || encoded;
            base = clock.output.end;
            for s in &mut silences {
                s.fill(&writer, base)?;
            }
            for (mix, span) in mixes.iter_mut().zip(audio) {
                mix.flush(&writer, span, span.source.end)?;
            }
            p.set(base, total);
        }
        if !any_video {
            return Err("the selection has no frames".into());
        }
        writer.Finalize().ctx("IMFSinkWriter::Finalize")?;
        if let (false, Some(codec)) = (hidden_in.is_empty(), codec) {
            glint_core::clip::index::reveal_sets(out, codec, &hidden_in)?;
        }
        drop(processor);
        if !names.is_empty()
            && let Err(e) = glint_core::record::mp4::name_tracks(out, &names)
        {
            log(&format!("clip: naming the exported audio tracks: {e}"));
        }
        p.set(1, 1);
        Ok(true)
    }
}

/// A new sample over the same pixels, so one decoded frame can sit on several ticks with its own time.
pub(super) fn copy_of(s: &IMFSample) -> Result<IMFSample, String> {
    unsafe {
        let out = MFCreateSample().ctx("MFCreateSample")?;
        out.AddBuffer(&s.GetBufferByIndex(0).ctx("GetBufferByIndex")?).ctx("AddBuffer")?;
        Ok(out)
    }
}

/// The encoder's rate control: `qp` (on h.264's 0-51 scale) held at the best quality for the time
/// (compressing), or `bitrate` with short peaks allowed at `effort`. No b-frames: windows' software
/// h.264 encoder would add them, and the mp4 then shows every frame at the next one's time (one frame
/// late, and off its own time when the frames come unevenly).
pub(super) unsafe fn encoder_settings(bitrate: u32, qp: Option<u32>, effort: u32, fps: f64, codec: Codec) -> Result<IMFAttributes, String> {
    unsafe {
        let enc = attributes(6)?;
        if let Some(qp) = qp {
            let mode = eAVEncCommonRateControlMode_Quality.0 as u32;
            enc.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, mode).ctx("enc")?;
            enc.SetUINT64(&CODECAPI_AVEncVideoEncodeQP, codec.qp(qp) as u64).ctx("enc")?;
            enc.SetUINT32(&CODECAPI_AVEncCommonQualityVsSpeed, 100).ctx("enc")?;
        } else {
            let mode = eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32;
            enc.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, mode).ctx("enc")?;
            enc.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, bitrate).ctx("enc")?;
            enc.SetUINT32(&CODECAPI_AVEncCommonMaxBitRate, bitrate.saturating_mul(6) / 5).ctx("enc")?;
            enc.SetUINT32(&CODECAPI_AVEncCommonQualityVsSpeed, effort.min(100)).ctx("enc")?;
        }
        enc.SetUINT32(&CODECAPI_AVEncMPVGOPSize, (fps * 2.0).round() as u32).ctx("enc")?;
        enc.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0).ctx("enc")?;
        Ok(enc)
    }
}

/// The frame rate in thousandths, as the media types carry it. The mp4 sink also counts the track's time in that many
/// ticks per second (measured).
pub(super) fn milli(fps: f64) -> u32 {
    (fps * 1000.0).round() as u32
}

/// `t` moved up onto the next of `per_second` ticks. Off a tick the sink can round a frame up to a tick early (seen
/// on the gpu: 27.774 ms for a frame at 27.778), and a frame a hair early stands in for the one before it to anything
/// matching frames by time.
pub(super) fn up_to_tick(t: i64, per_second: u32) -> i64 {
    let (s, n) = (SECOND as i128, per_second.max(1) as i128);
    let k = (t as i128 * n + s - 1).div_euclid(s);
    (k * s + n - 1).div_euclid(n) as i64
}

pub(super) unsafe fn video_stream(
    writer: &IMFSinkWriter,
    codec: Codec,
    input: GUID,
    size: (u32, u32),
    fps_milli: u32,
    bitrate: u32,
    enc: &IMFAttributes,
) -> Result<u32, String> {
    unsafe {
        let (w, h) = size;
        let (subtype, profile) = match codec {
            Codec::H264 => (MFVideoFormat_H264, eAVEncH264VProfile_High.0 as u32),
            Codec::Hevc => (MFVideoFormat_HEVC, eAVEncH265VProfile_Main_420_8.0 as u32),
            Codec::Av1 => (MFVideoFormat_AV1, eAVEncAV1VProfile_Main_420_8.0 as u32),
        };
        let out_t = MFCreateMediaType().ctx("MFCreateMediaType")?;
        out_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ctx("mt")?;
        out_t.SetGUID(&MF_MT_SUBTYPE, &subtype).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_AVG_BITRATE, bitrate).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).ctx("mt")?;
        out_t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h)).ctx("mt")?;
        out_t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_milli, 1000)).ctx("mt")?;
        out_t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)).ctx("mt")?;
        out_t.SetUINT32(&MF_MT_MPEG2_PROFILE, profile).ctx("mt")?;
        let stream = writer.AddStream(&out_t).ctx("IMFSinkWriter::AddStream")?;

        let in_t = MFCreateMediaType().ctx("MFCreateMediaType")?;
        in_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ctx("mt")?;
        in_t.SetGUID(&MF_MT_SUBTYPE, &input).ctx("mt")?;
        if input == MFVideoFormat_RGB32 {
            in_t.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4).ctx("mt")?;
        }
        in_t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).ctx("mt")?;
        in_t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h)).ctx("mt")?;
        in_t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_milli, 1000)).ctx("mt")?;
        in_t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)).ctx("mt")?;

        writer.SetInputMediaType(stream, &in_t, enc).ctx("IMFSinkWriter::SetInputMediaType")?;
        media::keep_written_frame_times(writer, stream);

        Ok(stream)
    }
}
