use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use glint_core::clip::edit::TimedRange;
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

pub(crate) struct Gains(AtomicU32);

impl Gains {
    pub(crate) fn set_volume(&self, volume: f32) {
        self.0.store(volume.to_bits(), Ordering::Relaxed);
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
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
        let gains = Arc::new(Gains(AtomicU32::new(volume.to_bits())));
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
