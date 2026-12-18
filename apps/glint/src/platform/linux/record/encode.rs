use super::{Crop, Frame, audio, hardware};
#[path = "timeline.rs"]
mod timeline;
use glint_core::config::Config;
use glint_core::record::{
    Codec,
    pipeline::{Output, VideoConfig},
};
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use glint_core::record::mix::HNS as SECOND;

struct Setup {
    crop: Crop,
    size: (u32, u32),
    video: VideoConfig,
    channels: u8,
}

type Image = (Option<Arc<Frame>>, i64);

struct Startup {
    route: hardware::Route,
    setup: Setup,
    images: Vec<Image>,
    mandatory: usize,
    through: i64,
    committed: Arc<AtomicBool>,
}

// Keep the receiver alive even on EPIPE: the timeline may concurrently advance
// its sent cursor. Everything it accepted must precede new PCM on retry.
struct AudioExit {
    result: Result<(), String>,
    prefix: Vec<Vec<u8>>,
    remaining: mpsc::Receiver<Vec<u8>>,
}

// Only the writer can block on rawvideo. The owner retains the child so cancellation
// can interrupt even a full pipe, without waiting behind queued frames.
pub(super) struct Encoder {
    child: Child,
    worker: Option<JoinHandle<Result<(), String>>>,
    queue: Option<SyncSender<Image>>,
    pending: VecDeque<(Arc<Frame>, i64, bool)>,
    path: PathBuf,
    timeline: timeline::Timeline,
    pcm: Option<SyncSender<Vec<u8>>>,
    audio_worker: Option<JoinHandle<AudioExit>>,
    startup: Option<Startup>,
    #[cfg(test)]
    fallback: Arc<AtomicBool>,
    fixed_region: Option<(u32, u32)>,
    fps: i64,
    through: i64,
    latest_image: Option<Instant>,
    progress: Arc<AtomicBool>,
    dropped: u64,
}

fn validate(frame: &Frame, fixed_region: Option<(u32, u32)>) -> Result<(), String> {
    let pixels = (frame.width as usize).checked_mul(frame.height as usize);
    if pixels == Some(0) || pixels.and_then(|n| n.checked_mul(4)) != Some(frame.bgra.len()) {
        return Err("invalid recording frame".into());
    }
    if fixed_region.is_some_and(|size| size != (frame.width, frame.height)) {
        return Err("source size changed during region recording".into());
    }
    Ok(())
}

pub(super) fn rate(config: &Config, source: u32) -> u32 {
    match (config.fps, source) {
        (0, 0) => 30,
        (0, rate) | (rate, _) => rate,
    }
}

pub(super) fn video_config(crop: Crop, config: &Config, fps: u32) -> Result<VideoConfig, String> {
    if crop.width == 0 || crop.height == 0 || (crop.width | crop.height) & 1 != 0 {
        return Err("invalid recording crop".into());
    }
    if fps > SECOND as u32 || config.quality > 51 {
        return Err("invalid recording rate or quality".into());
    }
    Ok(VideoConfig {
        codec: Codec::H264,
        width: crop.width,
        height: crop.height,
        fps: fps.into(),
        qp: config.quality,
        effort: config.effort,
        keyframe_secs: 2.0,
        bitrate: None,
    })
}

impl Encoder {
    #[cfg(test)]
    pub(super) fn kill_child(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    #[cfg(test)]
    pub(super) fn new(
        path: &Path,
        crop: Crop,
        first: Frame,
        config: &Config,
        selection: &audio::Selection,
    ) -> Result<Self, String> {
        let route = hardware::select_at_rate(crop, config, first.fps, || false)?;
        Self::with_route(path, crop, first, config, selection, route)
    }

    pub(super) fn with_route(
        path: &Path,
        crop: Crop,
        first: Frame,
        config: &Config,
        selection: &audio::Selection,
        route: hardware::Route,
    ) -> Result<Self, String> {
        let size = (first.width, first.height);
        validate(&first, None)?;
        if crop.width > first.width.saturating_sub(crop.x)
            || crop.height > first.height.saturating_sub(crop.y)
        {
            return Err("invalid recording crop".into());
        }
        let fps = rate(config, first.fps);
        let video = video_config(crop, config, fps)?;
        let setup = Setup {
            crop,
            size,
            video,
            channels: 2 * u8::from(selection.system) + u8::from(selection.mic.is_some()),
        };
        #[cfg(test)]
        let fallback = Arc::new(AtomicBool::new(false));
        let (child, writer, startup) = match setup.spawn(path, route) {
            Ok((child, writer)) => (
                child,
                writer,
                (route != hardware::Route::Software).then(|| Startup {
                    route,
                    setup,
                    images: Vec::new(),
                    mandatory: 1,
                    through: 0,
                    committed: Arc::default(),
                }),
            ),
            Err(error) if route != hardware::Route::Software => {
                eprintln!("recording encoder: {route:?} failed ({error}), retrying software");
                hardware::invalidate();
                #[cfg(test)]
                fallback.store(true, Ordering::Relaxed);
                let (child, writer) = setup.spawn(path, hardware::Route::Software)?;
                (child, writer, None)
            }
            Err(error) => return Err(error),
        };
        let mut encoder = Self {
            child,
            startup,
            #[cfg(test)]
            fallback,
            worker: None,
            queue: None,
            pending: VecDeque::new(),
            path: path.to_owned(),
            timeline: timeline::Timeline::new(first.at, selection),
            pcm: None,
            audio_worker: None,
            fixed_region: (crop != first.full()).then_some(size),
            fps: fps.into(),
            through: 0,
            latest_image: None,
            progress: Arc::default(),
            dropped: 0,
        };
        encoder.writers(crop, size, writer, Vec::new(), Vec::new())?;
        encoder.push(first)?;
        Ok(encoder)
    }
}

impl Setup {
    fn spawn(
        &self,
        path: &Path,
        route: hardware::Route,
    ) -> Result<(Child, Option<std::io::PipeWriter>), String> {
        let video = &self.video;
        let channels = self.channels;
        // Recording owns this private placeholder through cancellation, publication and recovery.
        let mut cmd = route.command();
        cmd.args([
            "-f",
            "rawvideo",
            "-pixel_format",
            "bgra",
            "-video_size",
            &format!("{}x{}", video.width, video.height),
            "-framerate",
            &video.fps.to_string(),
            "-i",
            "pipe:0",
        ]);
        let writer = if channels > 0 {
            // MP4 goes directly to the staging file. Use the otherwise idle fd 1
            // as a second anonymous input pipe; stderr remains diagnostic only.
            let (read, write) = std::io::pipe().map_err(|e| e.to_string())?;
            cmd.stdout(read).args([
                "-probesize",
                "32",
                "-f",
                "s16le",
                "-ar",
                "48000",
                "-ac",
                &channels.to_string(),
                "-i",
                "pipe:1",
            ]);
            Some(write)
        } else {
            None
        };
        cmd.args(["-map", "0:v"]);
        if channels > 0 {
            if channels == 3 {
                cmd.args([
                    "-filter_complex",
                    "[1:a]pan=stereo|c0=c0|c1=c1[system];[1:a]pan=mono|c0=c2[mic]",
                    "-map",
                    "[system]",
                    "-map",
                    "[mic]",
                    "-metadata:s:a:1",
                    "handler_name=microphone",
                    "-disposition:a:1",
                    "0",
                ]);
            } else {
                cmd.args(["-map", "1:a"]);
            }
            cmd.args([
                "-c:a",
                "aac",
                "-profile:a",
                "aac_low",
                "-metadata:s:a:0",
                if channels >= 2 {
                    "handler_name=system sound"
                } else {
                    "handler_name=microphone"
                },
                "-disposition:a:0",
                "default",
            ]);
        }
        route.output(&mut cmd, video);
        let child = cmd
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("starting ffmpeg: {e}"))?;
        Ok((child, writer))
    }
}

impl Encoder {
    fn writers(
        &mut self,
        crop: Crop,
        size: (u32, u32),
        writer: Option<std::io::PipeWriter>,
        images: Vec<Image>,
        pcm: Vec<Vec<u8>>,
    ) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(3);
        self.queue = Some(tx);
        let progress = self.progress.clone();
        let fps = self.fps;
        if let Some(mut writer) = writer {
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(32);
            self.pcm = Some(tx);
            let progress = progress.clone();
            let committed = self.startup.as_ref().map(|s| s.committed.clone());
            self.audio_worker = Some(
                thread::Builder::new()
                    .name("record-audio".into())
                    .spawn(move || {
                        let mut prefix = Vec::new();
                        let mut result = Ok(());
                        for block in pcm.into_iter().chain(&rx) {
                            result = writer
                                .write_all(&block)
                                .map_err(|e| format!("writing audio to ffmpeg: {e}"));
                            if committed
                                .as_ref()
                                .is_some_and(|c| !c.load(Ordering::Relaxed))
                            {
                                prefix.push(block);
                                if prefix.len() >= 1024 {
                                    result = Err("ffmpeg audio startup backlog".into());
                                }
                            } else {
                                prefix.clear();
                            }
                            if result.is_err() {
                                break;
                            }
                            progress.store(true, Ordering::Relaxed);
                        }
                        AudioExit {
                            result,
                            prefix,
                            remaining: rx,
                        }
                    })
                    .map_err(|e| format!("starting audio writer: {e}"))?,
            );
        }
        let input = self.child.stdin.take().ok_or("missing ffmpeg pipe")?;
        self.worker = Some(
            thread::Builder::new()
                .name("record-video".into())
                .spawn(move || {
                    let mut output = RawVideo {
                        input,
                        crop,
                        size,
                        pixels: Vec::new(),
                        full: None,
                        fps,
                        written: 0,
                        progress,
                    };
                    for (frame, time) in images.into_iter().chain(rx) {
                        output.video(frame, time, SECOND / fps)?;
                    }
                    output.finish()
                })
                .map_err(|e| format!("starting video writer: {e}"))?,
        );
        Ok(())
    }

    pub(super) fn push(&mut self, frame: Frame) -> Result<(), String> {
        let Some(time) = self.timeline.video(frame.at) else {
            return Ok(());
        };
        validate(&frame, self.fixed_region)?;
        self.enqueue(time, Some(frame), false)
    }

    pub(super) fn audio(&mut self, packet: audio::Packet) -> Result<(), String> {
        self.timeline.audio(packet)
    }

    pub(super) fn pause(&mut self, at: Instant) -> Result<(), String> {
        self.timeline.pause(at)
    }

    pub(super) fn resume(&mut self, frame: Frame) -> Result<(), String> {
        const MAX_PENDING_RESUMES: usize = 4;
        if self.pending.iter().filter(|entry| entry.2).count() >= MAX_PENDING_RESUMES {
            return Err("video writer is too far behind to resume".into());
        }
        validate(&frame, self.fixed_region)?;
        self.timeline.resume(frame.at)?;
        self.enqueue(self.timeline.elapsed(frame.at), Some(frame), true)
    }

    pub(super) fn tick(&mut self, now: Instant) -> Result<(), String> {
        self.enqueue(self.timeline.elapsed(now), None, false)
    }

    // Synthetic input runs faster than real time. Apply backpressure only in tests.
    #[cfg(test)]
    pub(super) fn advance_fixture(&mut self, now: Instant, frame: impl Fn() -> Option<Frame>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let time = self.timeline.elapsed(now);
        loop {
            self.enqueue(time, frame(), false).unwrap();
            if self.through >= slot(time, self.fps)
                && self
                    .timeline
                    .drain(self.pcm.as_ref().unwrap(), time, false)
                    .unwrap()
            {
                return;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn check_running(&mut self) -> Result<(), String> {
        if self.startup.is_some()
            && self.path.metadata().map_err(|e| e.to_string())?.len() > 0
            && let Some(startup) = self.startup.take()
        {
            startup.committed.store(true, Ordering::Relaxed);
        }
        if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
            return self.retry(format!("ffmpeg stopped unexpectedly: {status}"));
        }
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished)
            || (self.pcm.is_some()
                && self
                    .audio_worker
                    .as_ref()
                    .is_some_and(JoinHandle::is_finished))
        {
            return self.retry("ffmpeg writer stopped unexpectedly".into());
        }
        Ok(())
    }

    #[cfg(test)]
    fn fallback_flag(&self) -> Arc<AtomicBool> {
        self.fallback.clone()
    }

    fn retry(&mut self, error: String) -> Result<(), String> {
        let Some(mut startup) = self.startup.take() else {
            return Err(error);
        };
        self.queue.take();
        self.pcm.take();
        let _ = self.child.kill();
        self.child.wait().map_err(|e| e.to_string())?;
        // Check *after* reaping: even an EPIPE can race the first MP4 write.
        if self.path.metadata().map_err(|e| e.to_string())?.len() != 0 {
            return Err(error);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join().map_err(|_| "video writer panicked")?;
        }
        let mut pcm = Vec::new();
        if let Some(worker) = self.audio_worker.take() {
            let exit = worker.join().map_err(|_| "audio writer panicked")?;
            pcm = exit.prefix;
            pcm.extend(exit.remaining);
        }
        hardware::invalidate();
        #[cfg(test)]
        self.fallback.store(true, Ordering::Relaxed);
        eprintln!(
            "recording encoder: {:?} failed ({error}), retrying software",
            startup.route
        );
        let (child, writer) = startup.setup.spawn(&self.path, hardware::Route::Software)?;
        self.child = child;
        startup.images.push((None, startup.through));
        self.writers(
            startup.setup.crop,
            startup.setup.size,
            writer,
            startup.images,
            pcm,
        )
    }

    fn enqueue(&mut self, time: i64, frame: Option<Frame>, resume: bool) -> Result<(), String> {
        self.check_running()?;
        if let Some(tx) = &self.pcm {
            self.timeline.drain(tx, time, false)?;
        }
        // FFmpeg may be waiting for audio. Never block its producer or let a
        // later video tick extend the pre-pause image past the resume boundary.
        let tick = frame.is_none();
        if let Some(frame) = frame
            && (resume || self.latest_image.is_none_or(|last| frame.at > last))
        {
            // Keep only the newest damage between mandatory resume images.
            if !resume && matches!(self.pending.back(), Some((_, _, false))) {
                self.pending.pop_back();
                self.dropped += 1;
            }
            self.latest_image = Some(frame.at);
            self.pending.push_back((Arc::new(frame), time, resume));
        }
        while let Some((pending, at, boundary)) = self.pending.pop_front() {
            let queue = self.queue.as_ref().ok_or("video writer closed")?;
            match queue.try_send((Some(pending.clone()), at)) {
                Ok(()) => {
                    if let Some(s) = &mut self.startup {
                        // Bound startup memory like pending damage: preserve the first
                        // frame and each resume, then coalesce ordinary updates.
                        if !boundary && s.images.len() >= s.mandatory + 2 {
                            s.images.pop();
                        }
                        s.through = s.through.max(at);
                        s.images.push((Some(pending), s.through));
                        if boundary {
                            s.mandatory = s.images.len();
                        }
                    }
                    self.through = self.through.max(slot(at, self.fps));
                }
                Err(TrySendError::Full((Some(pending), _))) => {
                    self.pending.push_front((pending, at, boundary));
                    return Ok(());
                }
                Err(_) => {
                    self.pending.push_front((pending, at, boundary));
                    self.retry("ffmpeg video writer failed".into())?;
                }
            }
        }
        // An idle tick can overtake damage. RawVideo only repeats forward, so a
        // newer image can still replace the cache for the first unwritten slot.
        let end = slot(time, self.fps);
        if !tick || end <= self.through {
            return Ok(());
        }
        let queue = self.queue.as_ref().ok_or("video writer closed")?;
        match queue.try_send((None, time)) {
            Ok(()) => {
                self.through = end;
                if let Some(s) = &mut self.startup {
                    s.through = time;
                }
            }
            Err(TrySendError::Full(_)) => (),
            Err(TrySendError::Disconnected(_)) => {
                self.retry("ffmpeg video writer failed".into())?;
                return self.enqueue(time, None, false);
            }
        }
        Ok(())
    }

    pub(super) fn finish(mut self, now: Instant) -> Result<u64, String> {
        match self.drain(now) {
            Err(error) if self.startup.is_some() => {
                self.retry(error)?;
                self.drain(now)
            }
            result => result,
        }
    }

    fn drain(&mut self, now: Instant) -> Result<u64, String> {
        let mut last_progress = Instant::now();
        let mut bytes = 0;
        let elapsed = self.timeline.elapsed(now);
        let target = slot(elapsed, self.fps);
        let status = loop {
            if self.through < target || !self.pending.is_empty() {
                self.tick(now)?;
            }
            if self.through >= target && self.pending.is_empty() {
                self.queue.take();
            }
            if let Some(tx) = &self.pcm
                && self.timeline.drain(tx, elapsed, true)?
            {
                self.pcm.take();
            }
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            let size = self.path.metadata().map_err(|e| e.to_string())?.len();
            if size > 0
                && let Some(startup) = self.startup.take()
            {
                startup.committed.store(true, Ordering::Relaxed);
            }
            if stalled(
                &mut last_progress,
                Instant::now(),
                self.progress.swap(false, Ordering::Relaxed) || size > bytes,
            ) {
                return Err("ffmpeg timed out".into());
            }
            bytes = size;
            thread::sleep(Duration::from_millis(5));
        };
        if !status.success() || self.queue.is_some() || self.pcm.is_some() {
            return Err(format!("ffmpeg failed or stopped early: {status}"));
        }
        if self.path.metadata().map_err(|e| e.to_string())?.len() == 0 {
            return Err("empty recording".into());
        }
        if let Some(worker) = self.audio_worker.take() {
            worker.join().map_err(|_| "audio writer panicked")?.result?;
        }
        self.worker
            .take()
            .ok_or("missing video writer")?
            .join()
            .map_err(|_| "video writer panicked")??;
        if self.dropped != 0 {
            eprintln!("recording dropped {} frames", self.dropped);
        }
        Ok((elapsed as u64 / 10_000).max(1))
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.queue.take();
        self.pcm.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(worker) = self.audio_worker.take() {
            let _ = worker.join();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn slot(time: i64, fps: i64) -> i64 {
    time / SECOND * fps + (time % SECOND * fps + SECOND / 2) / SECOND
}

fn stalled(last: &mut Instant, now: Instant, progressed: bool) -> bool {
    if progressed {
        *last = now;
    }
    now.duration_since(*last) >= Duration::from_secs(30)
}

struct RawVideo {
    input: ChildStdin,
    crop: Crop,
    size: (u32, u32),
    pixels: Vec<u8>,
    full: Option<Arc<Frame>>,
    fps: i64,
    written: i64,
    progress: Arc<AtomicBool>,
}

impl RawVideo {
    fn repeat_until(&mut self, end: i64) -> Result<(), String> {
        while self.written < end {
            self.input
                .write_all(self.full.as_ref().map_or(&self.pixels, |frame| &frame.bgra))
                .map_err(|e| format!("writing to ffmpeg: {e}"))?;
            self.written += 1;
            self.progress.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

impl Output for RawVideo {
    type Frame = Option<Arc<Frame>>;

    fn video(&mut self, frame: Option<Arc<Frame>>, time: i64, _: i64) -> Result<(), String> {
        self.repeat_until(slot(time, self.fps))?;
        if let Some(frame) = frame {
            let c = self.crop;
            self.full = None;
            if c.width == frame.width && c.height == frame.height {
                self.full = Some(frame);
            } else if (frame.width, frame.height) != self.size {
                let (w, h) = (c.width as usize, c.height as usize);
                let (sw, sh) = (frame.width as usize, frame.height as usize);
                let scale = (w as f64 / sw as f64).min(h as f64 / sh as f64);
                let dw = ((sw as f64 * scale).round() as usize).clamp(1, w);
                let dh = ((sh as f64 * scale).round() as usize).clamp(1, h);
                self.pixels.resize(w * h * 4, 0);
                self.pixels.fill(0);
                for y in 0..dh {
                    let src = (y * sh / dh) * sw;
                    let dst = ((h - dh) / 2 + y) * w + (w - dw) / 2;
                    for x in 0..dw {
                        let from = (src + x * sw / dw) * 4;
                        let to = (dst + x) * 4;
                        self.pixels[to..to + 4].copy_from_slice(&frame.bgra[from..from + 4]);
                    }
                }
            } else {
                self.pixels.clear();
                let stride = frame.width as usize * 4;
                let left = c.x as usize * 4;
                for row in frame
                    .bgra
                    .chunks_exact(stride)
                    .skip(c.y as usize)
                    .take(c.height as usize)
                {
                    self.pixels
                        .extend_from_slice(&row[left..left + c.width as usize * 4]);
                }
            }
        }
        Ok(())
    }

    fn audio(&mut self, _: usize, _: i64, _: &[i16]) -> Result<(), String> {
        Err("video-only recording".into())
    }

    fn finish(&mut self) -> Result<(), String> {
        self.repeat_until(1)?;
        self.input.flush().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::staged::create_staged_file;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const REGION: Crop = Crop {
        x: 8,
        y: 4,
        width: 32,
        height: 24,
    };

    fn image(at: Instant, color: [u8; 4]) -> Frame {
        let mut bgra = [0, 255, 0, 255].repeat(48 * 32);
        for row in bgra.chunks_exact_mut(48 * 4).skip(4).take(24) {
            row[32..160].copy_from_slice(&color.repeat(32));
        }
        Frame {
            width: 48,
            height: 32,
            bgra,
            fps: 60,
            at,
        }
    }

    #[test]
    fn hardware_startup_failure_replays_video_and_pcm_at_finish() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("retry.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut encoder = Encoder::with_route(
            &path,
            REGION,
            image(start, [0, 0, 255, 255]),
            &Config::default(),
            &audio::Selection {
                system: true,
                mic: None,
            },
            hardware::Route::Nvenc(u32::MAX),
        )
        .unwrap();
        encoder
            .audio(audio::Packet {
                system: true,
                at: start,
                samples: vec![0.5; 9600],
            })
            .unwrap();
        encoder.pause(at(100)).unwrap();
        encoder.resume(image(at(300), [255, 0, 0, 255])).unwrap();
        let fallback = encoder.fallback_flag();
        assert_eq!(encoder.finish(at(400)).unwrap(), 200);
        assert!(fallback.load(Ordering::Relaxed));
        let decode = |args: &[&str]| {
            let result = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(args)
                .arg("pipe:1")
                .output()
                .unwrap();
            assert!(result.status.success());
            result.stdout
        };
        let video = decode(&["-pix_fmt", "rgb24", "-f", "rawvideo"]);
        assert_eq!(video.len(), 12 * 32 * 24 * 3);
        for (i, frame) in video.chunks_exact(32 * 24 * 3).enumerate() {
            assert!(frame[if i < 6 { 0 } else { 2 }] > 220);
        }
        let pcm = decode(&["-f", "s16le"]);
        assert!(
            pcm[..9600]
                .chunks_exact(2)
                .any(|s| i16::from_le_bytes([s[0], s[1]]) > 8000)
        );
    }

    #[test]
    fn polling_retries_failed_hardware_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("retry.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let mut encoder = Encoder::with_route(
            &path,
            REGION,
            image(start, [255; 4]),
            &Config::default(),
            &Default::default(),
            hardware::Route::Vaapi(u32::MAX),
        )
        .unwrap();
        let fallback = encoder.fallback_flag();
        if !fallback.load(Ordering::Relaxed) {
            encoder.kill_child();
            encoder.check_running().unwrap();
        }
        assert!(fallback.load(Ordering::Relaxed));
        encoder.kill_child();
        assert!(encoder.check_running().is_err());
        assert!(encoder.finish(start).is_err());
    }

    #[test]
    fn output_before_next_poll_forbids_finish_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("started.mp4");
        let mut staged = create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let cfg = Config::default();
        let mut encoder = Encoder::with_route(
            &path,
            REGION,
            image(start, [255; 4]),
            &cfg,
            &Default::default(),
            hardware::Route::Software,
        )
        .unwrap();
        // Model a hardware child that wrote its header and exited between polls.
        encoder.startup = Some(Startup {
            route: hardware::Route::Nvenc(0),
            setup: Setup {
                crop: REGION,
                size: (48, 32),
                video: video_config(REGION, &cfg, 60).unwrap(),
                channels: 0,
            },
            images: Vec::new(),
            mandatory: 1,
            through: 0,
            committed: Arc::default(),
        });
        let fallback = encoder.fallback_flag();
        encoder.kill_child();
        staged.write_all(b"header").unwrap();
        assert!(encoder.finish(start).is_err());
        assert!(!fallback.load(Ordering::Relaxed));
        assert_eq!(std::fs::read(path).unwrap(), b"header");
    }

    #[test]
    fn newest_resized_damage_survives_a_full_queue_until_finish() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resize.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let first = image(start, [0; 4]);
        let mut encoder = Encoder::new(
            &path,
            first.full(),
            first,
            &Config::default(),
            &Default::default(),
        )
        .unwrap();
        let (blocked, _rx) = mpsc::sync_channel(0);
        let writer = encoder.queue.replace(blocked);
        encoder.push(image(at(50), [0; 4])).unwrap();
        encoder
            .push(Frame {
                width: 16,
                height: 16,
                bgra: vec![255; 16 * 16 * 4],
                ..image(at(100), [0; 4])
            })
            .unwrap();
        encoder.tick(at(150)).unwrap();
        encoder.queue = writer;
        assert_eq!(encoder.finish(at(200)).unwrap(), 200);
        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 12 * 48 * 32 * 3);
        for (i, frame) in decoded.stdout.chunks_exact(48 * 32 * 3).enumerate() {
            let red = |x: usize| frame[(16 * 48 + x) * 3];
            assert!(if i < 6 {
                red(24) < 30
            } else {
                red(24) > 220 && red(3) < 30 && red(44) < 30
            });
        }
    }

    #[test]
    fn fifth_pending_resume_is_rejected_and_finish_stays_paused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paused.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let audio = audio::Selection {
            system: true,
            mic: None,
        };
        let mut encoder = Encoder::new(
            &path,
            REGION,
            image(start, [0; 4]),
            &Config::default(),
            &audio,
        )
        .unwrap();
        let (blocked, _rx) = mpsc::sync_channel(0);
        let writer = encoder.queue.replace(blocked);
        for ms in [100, 300, 500, 700] {
            encoder.pause(at(ms)).unwrap();
            encoder.resume(image(at(ms + 100), [255; 4])).unwrap();
        }
        encoder.pause(at(900)).unwrap();
        assert!(encoder.resume(image(at(1000), [0; 4])).is_err());
        encoder.queue = writer;
        assert_eq!(encoder.finish(at(2000)).unwrap(), 500);
    }

    #[test]
    fn early_audio_resumes_drain_in_order_after_a_full_video_queue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let audio = audio::Selection {
            system: true,
            mic: None,
        };
        let mut encoder = Encoder::new(
            &path,
            REGION,
            image(start, [0; 4]),
            &Config::default(),
            &audio,
        )
        .unwrap();
        encoder.pause(at(100)).unwrap();

        // Hold the writer unavailable until finish, before the first audio drain.
        let (blocked, _rx) = mpsc::sync_channel(0);
        let writer = encoder.queue.replace(blocked);
        encoder.resume(image(at(500), [255; 4])).unwrap();
        encoder.tick(at(550)).unwrap();
        encoder.pause(at(600)).unwrap();
        encoder.resume(image(at(900), [0; 4])).unwrap();
        encoder.queue = writer;
        assert_eq!(encoder.finish(at(1000)).unwrap(), 300);

        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 18 * 32 * 24 * 3);
        for (i, frame) in decoded.stdout.chunks_exact(32 * 24 * 3).enumerate() {
            assert!(
                if (6..12).contains(&i) {
                    frame[0] > 220
                } else {
                    frame[0] < 30
                },
                "frame {i}"
            );
        }
    }

    #[test]
    fn five_seconds_of_cropped_video_with_static_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.mp4");
        let staged = create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let config = Config {
            fps: 30,
            ..Config::default()
        };
        let mut encoder = Encoder::new(
            &path,
            REGION,
            image(start, [0, 0, 255, 255]),
            &config,
            &Default::default(),
        )
        .unwrap();
        encoder.tick(start + Duration::from_secs(1)).unwrap();
        encoder
            .push(image(start + Duration::from_secs(2), [255, 0, 0, 255]))
            .unwrap();
        assert_eq!(
            encoder.finish(start + Duration::from_secs(5)).unwrap(),
            5000
        );
        assert!(staged.metadata().unwrap().len() > 0);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);

        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_streams",
                "-show_entries",
                "packet=pts_time,flags",
                "-of",
                "compact=p=0",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let info = String::from_utf8(probe.stdout).unwrap();
        assert_eq!(info.matches("codec_type=").count(), 1);
        for field in [
            "index=0",
            "codec_name=h264",
            "width=32",
            "height=24",
            "pix_fmt=yuv420p",
            "color_range=tv",
            "color_space=bt709",
            "color_transfer=bt709",
            "color_primaries=bt709",
            "field_order=progressive",
            "has_b_frames=0",
            "duration=5.000000",
        ] {
            assert!(
                info.contains(field),
                "missing {field}: {:?}",
                info.lines().last()
            );
        }
        let packets: Vec<_> = info
            .lines()
            .filter(|s| s.starts_with("pts_time="))
            .collect();
        assert_eq!(packets.len(), 150);
        let mut last_key = None;
        for (i, packet) in packets.iter().enumerate() {
            assert!(packet.starts_with(&format!("pts_time={:.6}|", i as f64 / 30.0)));
            if packet.contains("flags=K") {
                last_key = Some(i);
            }
            assert!(i - last_key.unwrap() < 60);
        }
        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 150 * 32 * 24 * 3);
        for (i, frame) in decoded.stdout.chunks_exact(32 * 24 * 3).enumerate() {
            for rgb in frame.chunks_exact(3) {
                assert!(rgb[if i < 60 { 0 } else { 2 }] > 220 && rgb[1] < 30);
            }
        }
    }

    #[test]
    fn drain_times_out_only_after_thirty_seconds_without_progress() {
        let start = Instant::now();
        let mut last = start;
        for seconds in [20, 40, 60] {
            assert!(!stalled(
                &mut last,
                start + Duration::from_secs(seconds),
                true
            ));
        }
        assert!(!stalled(&mut last, start + Duration::from_secs(89), false));
        assert!(stalled(&mut last, start + Duration::from_secs(90), false));
    }

    #[test]
    fn last_update_does_not_extend_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let config = Config {
            fps: 30,
            ..Config::default()
        };
        let mut encoder = Encoder::new(
            &path,
            REGION,
            image(start, [0; 4]),
            &config,
            &Default::default(),
        )
        .unwrap();
        encoder
            .push(image(start + Duration::from_millis(4990), [255; 4]))
            .unwrap();
        assert_eq!(
            encoder.finish(start + Duration::from_secs(5)).unwrap(),
            5000
        );
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=nb_frames",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        assert_eq!(String::from_utf8(probe.stdout).unwrap().trim(), "150");
    }

    #[test]
    fn static_recording_uses_negotiated_rate_or_thirty() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        for (rate, expected) in [(0, 30), (24, 24)] {
            let path = dir.path().join(format!("{rate}.mp4"));
            create_staged_file(path.clone()).unwrap();
            let mut first = image(start, [0; 4]);
            first.fps = rate;
            let encoder = Encoder::new(
                &path,
                REGION,
                first,
                &Config::default(),
                &Default::default(),
            )
            .unwrap();
            assert_eq!(
                encoder.finish(start + Duration::from_secs(1)).unwrap(),
                1000
            );
            let probe = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=nb_frames",
                    "-of",
                    "csv=p=0",
                ])
                .arg(path)
                .output()
                .unwrap();
            assert!(probe.status.success());
            assert_eq!(
                String::from_utf8(probe.stdout).unwrap().trim(),
                expected.to_string()
            );
        }
    }

    #[test]
    fn encoder_failure_leaves_only_the_owned_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let mut encoder = Encoder::new(
            &path,
            REGION,
            image(start, [0; 4]),
            &Config::default(),
            &audio::Selection {
                system: true,
                mic: None,
            },
        )
        .unwrap();
        encoder.child.kill().unwrap();
        assert!(encoder.finish(start).is_err());
        assert!(path.is_file());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn invalid_frames_and_cancellation_leave_only_the_owned_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.mp4");
        create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let config = Config::default();
        let bad = Crop {
            x: u32::MAX,
            ..REGION
        };
        assert!(
            Encoder::new(
                &path,
                bad,
                image(start, [0; 4]),
                &config,
                &Default::default()
            )
            .is_err()
        );
        let mut encoder = Encoder::new(
            &path,
            REGION,
            image(start, [0; 4]),
            &config,
            &audio::Selection {
                system: true,
                mic: Some(String::new()),
            },
        )
        .unwrap();
        let mut short = image(start, [0; 4]);
        short.bgra.pop();
        assert!(encoder.push(short).is_err());
        drop(encoder);
        assert!(path.is_file());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
