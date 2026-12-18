use super::{SECOND, audio};
use glint_core::record::{
    mix::{RATE, frames_to_hns, hns_to_frames},
    timeline::{AudioPlacer, Pauses},
};
use std::collections::VecDeque;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::Instant;

#[derive(Default)]
struct Track {
    position: AudioPlacer,
    pending: VecDeque<[i16; 2]>,
}

pub(super) struct Timeline {
    start: Instant,
    pauses: Pauses,
    boundary: i64,
    tracks: [Option<Track>; 2],
    sent: i64,
}

impl Timeline {
    pub fn new(start: Instant, selection: &audio::Selection) -> Self {
        Self {
            start,
            pauses: Pauses::default(),
            boundary: 0,
            tracks: [
                selection.system.then(Track::default),
                selection.mic.is_some().then(Track::default),
            ],
            sent: 0,
        }
    }

    fn wall(&self, at: Instant) -> i64 {
        if at >= self.start {
            ((at - self.start).as_nanos() / 100) as i64
        } else {
            -(((self.start - at).as_nanos() / 100) as i64)
        }
    }

    pub fn elapsed(&self, at: Instant) -> i64 {
        self.pauses.active_clamped(self.wall(at).max(0))
    }

    pub fn video(&self, at: Instant) -> Option<i64> {
        let t = self.wall(at);
        (t >= self.boundary)
            .then(|| self.pauses.active(t))
            .flatten()
    }

    pub fn pause(&mut self, at: Instant) -> Result<(), String> {
        let t = self.wall(at);
        if t < self.boundary || self.pauses.paused() {
            return Err("invalid recording pause".into());
        }
        self.boundary = t;
        self.pauses.pause(t);
        let end = hns_to_frames(self.elapsed(at));
        for track in self.tracks.iter_mut().flatten() {
            track.pending.truncate((end - self.sent).max(0) as usize);
            track.position.next = track.position.next.min(end).max(self.sent);
        }
        Ok(())
    }

    pub fn resume(&mut self, at: Instant) -> Result<(), String> {
        let t = self.wall(at);
        if t < self.boundary || !self.pauses.paused() {
            return Err("invalid recording resume frame".into());
        }
        self.boundary = t;
        self.pauses.resume(t);
        Ok(())
    }

    pub fn audio(&mut self, packet: audio::Packet) -> Result<(), String> {
        let start = self.wall(packet.at);
        let channels = if packet.system { 2 } else { 1 };
        let track = self.tracks[usize::from(!packet.system)]
            .as_mut()
            .ok_or("unexpected recording audio source")?;
        if !packet.samples.len().is_multiple_of(channels)
            || packet.samples.len() > channels * RATE as usize * 2
        {
            return Err("invalid recording audio packet".into());
        }
        // Check each capture timestamp before caching: a delayed buffer may cross
        // either edge of a pause. Anchor each packet to wall time, not device count.
        for (i, samples) in packet.samples.chunks_exact(channels).enumerate() {
            let Some(time) = self.pauses.active(start + frames_to_hns(i as i64)) else {
                continue;
            };
            if time < 0 {
                continue;
            }
            // Round to the nearest sample to undo truncation to 100 ns ticks.
            let time = time + SECOND / (2 * i64::from(RATE));
            let target = hns_to_frames(time);
            if target < track.position.next {
                continue;
            }
            if target - self.sent >= 8 * i64::from(RATE) {
                return Err("recording audio timestamp too far ahead".into());
            }
            if target > track.position.next {
                let gap = track.position.pad(time);
                track.pending.resize(track.pending.len() + gap, [0; 2]);
            }
            let pcm = |v: f32| (v * 32767.0) as i16;
            track
                .pending
                .push_back([pcm(samples[0]), pcm(samples[channels - 1])]);
            track.position.next += 1;
        }
        Ok(())
    }

    pub fn drain(
        &mut self,
        tx: &SyncSender<Vec<u8>>,
        time: i64,
        finish: bool,
    ) -> Result<bool, String> {
        // FFmpeg needs PCM to start reading video. Wait only for missing samples,
        // and never send the part of a packet beyond the active video boundary.
        let end = if finish {
            hns_to_frames(time).max(1)
        } else {
            let mut ready = hns_to_frames(time);
            for track in self.tracks.iter().flatten() {
                ready = ready.min(track.position.next);
            }
            ready.max(hns_to_frames(time - SECOND / 4))
        };
        const BLOCK: i64 = RATE as i64 / 10;
        while self.sent < end {
            let count = (end - self.sent).min(BLOCK) as usize;
            if !finish && count < RATE as usize / 100 {
                break;
            }
            let mut bytes = Vec::with_capacity(count * 6);
            for i in 0..count {
                for (idx, track) in self.tracks.iter().enumerate() {
                    if let Some(track) = track {
                        let frame = track.pending.get(i).copied().unwrap_or_default();
                        for sample in &frame[..2 - idx] {
                            bytes.extend(sample.to_le_bytes());
                        }
                    }
                }
            }
            match tx.try_send(bytes) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => return Ok(false),
                Err(TrySendError::Disconnected(_)) => {
                    return Err("ffmpeg audio writer failed".into());
                }
            }
            self.sent += count as i64;
            for track in self.tracks.iter_mut().flatten() {
                track.pending.drain(..count.min(track.pending.len()));
                track.position.next = track.position.next.max(self.sent);
            }
        }
        Ok(true)
    }
}
