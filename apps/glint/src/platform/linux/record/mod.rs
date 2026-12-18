use std::path::PathBuf;
use std::time::{Duration, Instant};

use glint_core::{config::Config, paths::app_dir};

use super::{output::Recording, try_lock_at};
use crate::platform::RecorderBackend;
use control::{Owner, Request};
use source::Source;

#[cfg(test)]
mod acceptance;
pub(crate) mod audio;
#[cfg(test)]
mod bench;
pub(crate) mod control;
mod encode;
mod hardware;
mod source;
#[cfg(test)]
mod tests;
mod ui;

struct Frame {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
    fps: u32,
    at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Crop {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Frame {
    fn full(&self) -> Crop {
        Crop {
            x: 0,
            y: 0,
            width: self.width & !1,
            height: self.height & !1,
        }
    }
}

pub(crate) fn run() -> Result<Option<PathBuf>, String> {
    let _lock = try_lock_at(&app_dir().join("screenshot.lock"))
        .map_err(|e| format!("couldn't acquire capture lock: {e}"))?;
    let owner = Owner::bind()?;
    let outcome = Config::load()
        .map_err(|e| format!("couldn't load settings: {e}"))
        .and_then(|cfg| (&owner).start(cfg));
    owner.finish(&outcome);
    outcome.map(|saved| saved.map(|s| s.path))
}

pub(crate) const PARTIAL_EXIT: i32 = 3;
pub(crate) const PARTIAL: &str = "video capture ended early, partial recording saved";
const POLL: Duration = Duration::from_millis(20);

fn retain_audio_tail(tail: &mut Vec<audio::Packet>, batch: Vec<audio::Packet>) {
    // Match the capture queue limits, keeping whole packets for sample-accurate trimming.
    tail.extend(batch);
    let mut samples = 0;
    let keep = tail
        .iter()
        .rev()
        .take(4096)
        .take_while(|packet| {
            samples += packet.samples.len();
            samples <= 48_000 * 3 * 3
        })
        .count();
    tail.drain(..tail.len() - keep);
}

fn feed_audio(encoder: &mut encode::Encoder, batch: Result<Vec<audio::Packet>, String>) -> bool {
    if let Err(error) =
        batch.and_then(|packets| packets.into_iter().try_for_each(|p| encoder.audio(p)))
    {
        eprintln!("capture ended early: {error}");
        return false;
    }
    true
}

#[test]
fn startup_keeps_recent_packets_intact_across_empty_polls() {
    let start = Instant::now();
    let mut tail = Vec::new();
    for i in 0..100 {
        retain_audio_tail(
            &mut tail,
            vec![audio::Packet {
                at: start + Duration::from_millis(i * 100),
                system: false,
                samples: vec![0.5; 4800],
            }],
        );
    }
    retain_audio_tail(&mut tail, vec![]);
    assert!(tail.len() < 100);
    let last = tail.last().unwrap();
    assert_eq!(last.at, start + Duration::from_millis(9900));
    assert_eq!(last.samples.len(), 4800);
}

fn paused_audio(
    encoder: &mut encode::Encoder,
    tail: &mut Vec<audio::Packet>,
    waiting: bool,
    batch: Result<Vec<audio::Packet>, String>,
) -> bool {
    // Audio may arrive before the video frame that determines the resume cutoff.
    if waiting && let Ok(packets) = batch {
        retain_audio_tail(tail, packets);
        return true;
    }
    if !waiting && !tail.is_empty() && !feed_audio(encoder, Ok(std::mem::take(tail))) {
        return false;
    }
    feed_audio(encoder, batch)
}

#[cfg(test)]
fn fixture_frame(at: Instant) -> Frame {
    Frame {
        width: 48,
        height: 32,
        fps: 30,
        bgra: vec![0; 48 * 32 * 4],
        at,
    }
}

#[cfg(test)]
fn fixture_encoder(path: &std::path::Path, at: Instant) -> encode::Encoder {
    crate::output::staged::create_staged_file(path.to_owned()).unwrap();
    let frame = fixture_frame(at);
    let tracks = audio::Selection {
        system: true,
        mic: None,
    };
    encode::Encoder::new(path, frame.full(), frame, &Config::default(), &tracks).unwrap()
}

#[test]
fn delayed_resume_keeps_only_the_post_frame_pulse() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("resume.mp4");
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut encoder = fixture_encoder(&path, start);
    encoder.pause(at(500)).unwrap();
    let mut tail = Vec::new();
    // The packet arrives before the video frame stamped at 1500 ms.
    let packet = audio::Packet {
        at: at(1400),
        system: true,
        samples: (0..14400)
            .flat_map(|i| {
                let level = if (4800..9600).contains(&i) { 0.0 } else { 0.5 };
                [if i % 48 < 24 { level } else { -level }; 2]
            })
            .collect(),
    };
    assert!(paused_audio(
        &mut encoder,
        &mut tail,
        true,
        Ok(vec![packet])
    ));
    encoder.resume(fixture_frame(at(1500))).unwrap();
    assert!(paused_audio(&mut encoder, &mut tail, false, Ok(vec![])));
    encoder.finish(at(2000)).unwrap();
    let decoded = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-ac", "1", "-f", "f32le", "pipe:1"])
        .output()
        .unwrap();
    assert!(decoded.status.success());
    let peak = |ms: usize| {
        decoded.stdout[ms * 48 * 4..(ms + 50) * 48 * 4]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()).abs())
            .fold(0.0, f32::max)
    };
    assert!(peak(525) < 0.01, "paused pulse leaked");
    assert!(peak(625) > 0.2, "post-frame pulse lost");
}

#[test]
fn capture_drain_loss_still_finalizes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loss.mp4");
    let at = Instant::now();
    let mut encoder = fixture_encoder(&path, at);
    encoder.pause(at + Duration::from_millis(500)).unwrap();
    assert!(!paused_audio(
        &mut encoder,
        &mut Vec::new(),
        true,
        Err("capture lost".into())
    ));
    encoder.finish(at + Duration::from_secs(1)).unwrap();
    assert!(path.metadata().unwrap().len() > 0);
}

#[test]
fn audio_backlog_stops_capture_but_allows_finalization() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("backlog.mp4");
    let at = Instant::now();
    let mut encoder = fixture_encoder(&path, at);
    let packet = |at| audio::Packet {
        system: true,
        at,
        samples: vec![0.5; 9600],
    };
    let packets = vec![
        packet(at - Duration::from_millis(50)),
        packet(at + Duration::from_secs(9)),
    ];
    assert!(!feed_audio(&mut encoder, Ok(packets)));
    encoder.finish(at + Duration::from_secs(1)).unwrap();
    assert!(path.metadata().unwrap().len() > 0);
}

fn first(
    source: &mut Source,
    owner: &Owner,
    mut sound: Option<&mut audio::Capture>,
) -> Result<Option<(Frame, Vec<audio::Packet>)>, String> {
    let mut tail = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while owner.request().is_none() {
        if let Some(frame) = source.next(POLL)? {
            return Ok(Some((frame, tail)));
        }
        if let Some(capture) = sound.as_mut() {
            retain_audio_tail(&mut tail, capture.drain()?);
        }
        if Instant::now() >= deadline {
            return Err("no video frames from pipewire".into());
        }
    }
    Ok(None)
}

fn startup_route(
    requested: impl Fn() -> bool,
    mut connected: impl FnMut() -> Result<(), String>,
    select: impl FnOnce(&mut dyn FnMut() -> bool) -> Result<hardware::Route, String>,
) -> Result<Option<hardware::Route>, String> {
    // The probe only accepts a boolean, but portal closure is not a user cancellation.
    let mut session = Ok(());
    let result = select(&mut || {
        session = connected();
        session.is_err() || requested()
    });
    if requested() {
        return Ok(None);
    }
    session?;
    let route = result?;
    connected()?;
    Ok(Some(route))
}

impl RecorderBackend for &Owner {
    type Request = Config;
    type Started = Option<control::Saved>;

    fn start(self, mut cfg: Config) -> Result<Self::Started, String> {
        let tracks = audio::validate(&cfg)?;
        let Some(mut source) = source::open(cfg.draw_cursor, || self.request().is_some())? else {
            return Ok(None);
        };
        let selection = if source.monitor {
            let Some((frame, _)) = first(&mut source, self, None)? else {
                return Ok(None);
            };
            let handle = self.handle();
            let Some(crop) = ui::pick(
                &frame,
                move || handle.request().is_some(),
                || source.next(Duration::ZERO),
            )?
            else {
                return Ok(None);
            };
            Some((crop, frame.width, frame.height, frame.fps))
        } else {
            None
        };
        if !self.starting() {
            return Ok(None);
        }
        let indicator = ui::Indicator::show(self.handle())?;
        // Resolve automatic fps from the granted stream. Never count probing time or
        // feed pre-probe audio/video into the new recording.
        let probe = if cfg.linux_encoder != glint_core::config::LinuxEncoder::Software {
            let (crop, fps) = match selection {
                Some((crop, _, _, fps)) => (crop, fps),
                None => {
                    let Some((frame, _)) = first(&mut source, self, None)? else {
                        return Ok(None);
                    };
                    (frame.full(), frame.fps)
                }
            };
            cfg.fps = encode::rate(&cfg, fps);
            Some(crop)
        } else {
            None
        };
        let Some(route) = startup_route(
            || self.request().is_some(),
            || source.connected(),
            |cancelled| match probe {
                Some(crop) => hardware::select(crop, &cfg, cancelled),
                None => {
                    hardware::invalidate();
                    eprintln!("recording encoder: Software");
                    Ok(hardware::Route::Software)
                }
            },
        )? else {
            return Ok(None);
        };
        let mut sound = audio::Capture::open(&tracks)?;
        if selection.is_some() || probe.is_some() || tracks.system || tracks.mic.is_some() {
            source.refresh()?;
        }
        let Some((frame, startup)) = first(&mut source, self, Some(&mut sound))? else {
            return Ok(None);
        };
        let full = frame.full();
        let crop = match selection {
            Some((_, w, h, ..)) if (w, h) != (frame.width, frame.height) => {
                return Err("source size changed during selection".into());
            }
            Some((crop, ..)) => crop,
            None => full,
        };
        let file = Recording::new(&cfg, source.monitor, crop != full)?;
        let at = frame.at;
        let mut encoder = encode::Encoder::with_route(file.path(), crop, frame, &cfg, &tracks, route)
            .inspect_err(|_| hardware::invalidate())?;
        let fallback = encoder.fallback_flag();
        if !self.recording() {
            return Ok(None);
        }
        indicator.started(at);
        let mut paused = false;
        let mut resume_deadline = None;
        let mut resume_tail = Vec::new();
        let mut audio_ok = feed_audio(&mut encoder, Ok(startup));
        let mut video_error = None;
        while audio_ok && self.request().is_none() {
            if self.toggle_requested() && resume_deadline.is_none() {
                let now = Instant::now();
                if paused {
                    if let Err(error) = source.refresh() {
                        video_error = Some(error);
                        break;
                    }
                    resume_deadline = Some(now + Duration::from_secs(10));
                } else {
                    if !self.toggled(true, now, || encoder.pause(now))? {
                        break;
                    }
                    paused = true;
                }
            }
            if resume_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                video_error = Some("no fresh video after resume".into());
                break;
            }
            let frame = match source.next(POLL) {
                Ok(frame) => frame,
                Err(error) => {
                    video_error = Some(error);
                    break;
                }
            };
            let now = Instant::now();
            if paused {
                encoder.check_running().inspect_err(|_| hardware::invalidate())?;
                // Establish the fresh video boundary before filtering a split audio packet.
                if let Some(frame) = frame.filter(|_| resume_deadline.is_some()) {
                    match self.toggled(false, frame.at, || encoder.resume(frame)) {
                        Ok(true) => {
                            resume_deadline = None;
                            paused = false;
                        }
                        Ok(false) => break,
                        Err(error) => {
                            video_error = Some(error);
                            break;
                        }
                    }
                }
                audio_ok = paused_audio(
                    &mut encoder,
                    &mut resume_tail,
                    resume_deadline.is_some(),
                    sound.drain(),
                );
                continue;
            }
            // A blocking video poll can outlast the encoder's silence holdback.
            audio_ok = feed_audio(&mut encoder, sound.drain());
            if !audio_ok {
                break;
            }
            let result = match frame {
                Some(frame) => encoder.push(frame),
                None => encoder.tick(now),
            };
            if let Err(error) = result {
                video_error = Some(error);
                break;
            }
        }
        let end = Instant::now();
        if self.request() == Some(Request::Cancel) || !self.saving() {
            return Ok(None);
        }
        if audio_ok {
            audio_ok = feed_audio(&mut encoder, sound.drain());
        }
        // A nonempty final batch defers a capture error until the next poll.
        if audio_ok && let Err(error) = sound.status() {
            eprintln!("capture ended early: {error}");
            audio_ok = false;
        }
        drop(sound);
        drop(source);
        drop(indicator);
        let duration = encoder.finish(end);
        if duration.is_err() || fallback.load(std::sync::atomic::Ordering::Relaxed) {
            hardware::invalidate();
        }
        let path = file.publish(duration?)?;
        if let Some(error) = video_error {
            return Err(format!("{PARTIAL} at {}: {error}", path.display()));
        }
        Ok(Some(control::Saved {
            path,
            audio_lost: !audio_ok,
        }))
    }
}
