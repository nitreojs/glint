use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use glint_core::clip::edit::{GainRange, TimedRange};
use glint_core::log::log;
use glint_shell::macos::clip::Audio as NativeAudio;

#[derive(Clone, Copy)]
pub(crate) enum Clock {
    Wall,
    Waiting,
    At(i64),
}

enum Command {
    Prepare(Arc<Vec<TimedRange>>, u64),
    Play(u64),
    Stop,
}

type TrackMix = (f32, Arc<[GainRange]>);

pub(crate) struct Gains {
    volume: AtomicU32,
    tracks: Mutex<(u64, Vec<TrackMix>)>,
}

impl Gains {
    pub(crate) fn set_volume(&self, volume: f32) {
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn set_track(&self, index: usize, gain: f32) {
        let (revision, tracks) = &mut *self.tracks.lock().unwrap();
        if let Some(track) = tracks.get_mut(index) && track.0 != gain {
            track.0 = gain;
            *revision = revision.wrapping_add(1);
        }
    }

    pub(crate) fn set_ranges(&self, index: usize, ranges: Arc<[GainRange]>) {
        let (revision, tracks) = &mut *self.tracks.lock().unwrap();
        if let Some(track) = tracks.get_mut(index) && track.1 != ranges {
            track.1 = ranges;
            *revision = revision.wrapping_add(1);
        }
    }

    fn update(&self, player: &NativeAudio, pieces: &[TimedRange], applied: &mut Option<u64>) {
        let (revision, tracks) = &*self.tracks.lock().unwrap();
        if *applied != Some(*revision) {
            player.mix(pieces, tracks);
            *applied = Some(*revision);
        }
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }
}

pub(crate) struct Audio {
    tx: Sender<Command>,
    clock: Arc<Mutex<(u64, Clock)>>,
    pub gains: Arc<Gains>,
}

impl Audio {
    pub(crate) fn start(path: PathBuf, streams: Vec<u32>, volume: f32) -> Self {
        let (tx, rx) = mpsc::channel();
        let clock = Arc::new(Mutex::new((0, Clock::Waiting)));
        let gains = Arc::new(Gains {
            volume: AtomicU32::new(volume.to_bits()),
            tracks: Mutex::new((0, vec![(1.0, Arc::default()); streams.len()])),
        });
        let (shared, gain) = (clock.clone(), gains.clone());
        std::thread::spawn(move || {
            let player = match NativeAudio::new(&path) {
                Ok(player) => player,
                Err(error) => {
                    log(&format!("clip: opening audio: {error}"));
                    *shared.lock().unwrap() = (0, Clock::Wall);
                    return;
                }
            };
            let (mut epoch, mut ready, mut playing, mut length) = (0, false, false, 0);
            let mut last_volume = -1.0;
            let mut prepared = Arc::new(Vec::new());
            let mut applied = None;
            loop {
                let cmd = if playing {
                    rx.recv_timeout(Duration::from_millis(12))
                } else {
                    rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match cmd {
                    Ok(Command::Prepare(pieces, id)) => {
                        player.play(false);
                        playing = false;
                        epoch = id;
                        length = pieces.iter().map(|p| p.len()).sum();
                        let result = player.prepare(&pieces, &streams);
                        ready = result.is_ok();
                        prepared = pieces;
                        applied = None;
                        if ready {
                            gain.update(&player, &prepared, &mut applied);
                        }
                        if let Err(error) = result {
                            log(&format!("clip: preparing audio: {error}"));
                        }
                        *shared.lock().unwrap() = (id, if ready { Clock::Waiting } else { Clock::Wall });
                    }
                    Ok(Command::Play(id)) if id == epoch && ready => {
                        player.volume(gain.volume());
                        player.play(true);
                        playing = true;
                    }
                    Ok(Command::Play(_)) => {}
                    Ok(Command::Stop) => {
                        player.play(false);
                        playing = false;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if playing {
                    gain.update(&player, &prepared, &mut applied);
                    let volume = gain.volume();
                    if volume != last_volume {
                        player.volume(volume);
                        last_volume = volume;
                    }
                    let clock = match player.clock() {
                        -2 => Clock::Wall,
                        at if at < 0 => Clock::Waiting,
                        at if length - at <= 10_000 => Clock::At(length),
                        at => Clock::At(at),
                    };
                    *shared.lock().unwrap() = (epoch, clock);
                }
            }
        });
        Self { tx, clock, gains }
    }

    pub(crate) fn prepare(&self, pieces: Arc<Vec<TimedRange>>, epoch: u64) {
        let _ = self.tx.send(Command::Prepare(pieces, epoch));
    }

    pub(crate) fn play(&self, epoch: u64) {
        let _ = self.tx.send(Command::Play(epoch));
    }

    pub(crate) fn stop(&self) {
        let _ = self.tx.send(Command::Stop);
    }

    pub(crate) fn clock(&self, epoch: u64) -> Clock {
        let Ok(clock) = self.clock.lock() else { return Clock::Wall };
        if clock.0 == epoch || matches!(clock.1, Clock::Wall) { clock.1 } else { Clock::Waiting }
    }
}
