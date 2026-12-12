//! Playing several videos as one, the way an editor plays its timeline: at every moment the
//! picture of the clip on the highest track (fitted onto a canvas the project's shape, black
//! around it and where nothing plays), and the sound of every clip playing then, mixed. Through a
//! crossfade the incoming clip's frame is blended over the outgoing one's, and each one's sound
//! follows its crossfade's level.
//!
//! Each clip near the playhead gets its own decoder and its own sound, the editor's own
//! [`Player`] and [`Audio`]: started a little before the clip comes on, so it's ready on time, and
//! let go once it's over. The project's clock is the wall clock.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Color32, ColorImage};
use glint_core::clip::compose::{Place, fit};
use glint_core::clip::info::Info;
use glint_core::clip::math::{Range, SECOND, frame_len};
use glint_core::clip::project::{Clip, ClipId, Project, fade_level};
use super::backend::Audio;

use super::{Playback, set_track_gains};
use super::player::{AHEAD, Cmd, NO_CLOCK, Player, Shown};

/// How long before a clip comes on its decoder and sound start.
const PREROLL: i64 = SECOND;
/// The canvas is never taller than this: it's a preview.
const MAX_HEIGHT: u32 = 720;

/// A clip's video as the project plays it.
pub(super) struct Media<'a> {
    pub path: &'a PathBuf,
    pub info: &'a Info,
}

/// One clip near the playhead: its decoder, the frames it has sent, and its sound.
struct Voice {
    player: Option<Player>,
    error: Option<String>,
    epoch: u64,
    queue: VecDeque<Shown>,
    /// The frame on view, once the clip plays.
    frame: Option<Shown>,
    place: Place,
    /// Where in the source the clip was last frame, to tell a jump (a cut piece) from playing on.
    last: i64,
    audio: Option<Audio>,
    /// The epoch its sound was prepared under; a seek of the picture doesn't change it.
    audio_epoch: u64,
    audio_on: bool,
    /// Its sound's level through crossfades, as last set.
    level: f32,
}

impl Voice {
    fn poll(&mut self) {
        let Some(player) = &self.player else { return };
        while self.queue.len() < AHEAD
            && let Some(result) = player.poll()
        {
            match result {
                Ok(frame) if frame.epoch == self.epoch => self.queue.push_back(frame),
                Ok(_) => {}
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn seek(&mut self, src: i64, epoch: u64, play: bool) {
        let Some(player) = &self.player else { return };
        self.epoch = epoch;
        self.queue.clear();
        player.send(Cmd::Seek {
            t: src,
            epoch,
            play,
            clock: if play { src } else { NO_CLOCK },
        });
    }

    fn still(&mut self, src: i64, epoch: &mut u64) {
        if self.last != src {
            *epoch += 1;
            self.seek(src, *epoch, false);
            self.frame = None;
            self.last = src;
        }
        self.poll();
        if let Some(frame) = self.queue.pop_front() {
            self.frame = Some(frame);
        }
    }
}

pub(super) struct Engine {
    canvas: (u32, u32),
    from: i64,
    started: Instant,
    voices: HashMap<u32, Voice>,
    epoch: u64,
    image: Arc<ColorImage>,
    /// What the canvas shows: the clip and frame, and through a crossfade the clip coming in, its
    /// frame and how much of it shows (out of 255).
    shown: Option<Drawn>,
    /// The canvas has something to show: a frame, or black for a gap. Until then the preview keeps
    /// the frame it had, so starting doesn't flash black while the first decoder warms up.
    drawn: bool,
    volume: f32,
    pub(super) error: Option<String>,
}

/// The canvas for a project whose picture is `size`: its shape, at most [`MAX_HEIGHT`] tall.
pub(super) fn canvas(size: (u32, u32)) -> (u32, u32) {
    let k = (MAX_HEIGHT as f64 / size.1.max(1) as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) & !1).max(2);
    (even(size.0 as f64 * k), even(size.1 as f64 * k))
}

type Drawn = (u32, i64, Option<(u32, i64, u8)>);

fn black(size: (u32, u32)) -> Arc<ColorImage> {
    Arc::new(ColorImage::new([size.0 as usize, size.1 as usize], vec![Color32::BLACK; size.0 as usize * size.1 as usize]))
}

fn still_clips(project: &Project, t: i64, step: i64) -> Vec<(Option<ClipId>, &Clip)> {
    let mut near = Vec::with_capacity(6);
    for at in [t, t - step, t + step] {
        let Some(view) = project.view_at(at) else { continue };

        for id in std::iter::once(view.frame.id).chain(view.into.map(|(frame, _)| frame.id)) {
            if !near.iter().any(|(seen, _)| *seen == Some(id))
                && let Some(clip) = project.clip(id)
            {
                near.push((Some(id), clip));
            }
        }
    }

    near
}

impl Engine {
    /// Starts playing `project` from project time `from` onto a canvas of `canvas` pixels.
    pub(super) fn start(from: i64, canvas: (u32, u32), volume: f32) -> Self {
        Engine {
            canvas,
            from,
            started: Instant::now(),
            voices: HashMap::new(),
            epoch: 0,
            image: black(canvas),
            shown: None,
            drawn: false,
            volume,
            error: None,
        }
    }

    pub(super) fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
        for voice in self.voices.values() {
            if let Some(audio) = &voice.audio {
                audio.gains.set_volume(volume * voice.level);
            }
        }
    }

    /// Where the playhead is on the project's clock.
    pub(super) fn time(&self) -> i64 {
        self.from + (self.started.elapsed().as_nanos() / 100) as i64
    }

    pub(super) fn canvas_size(&self) -> (u32, u32) {
        self.canvas
    }

    pub(super) fn image(&self) -> &Arc<ColorImage> {
        &self.image
    }

    pub(super) fn drawn(&self) -> bool {
        self.drawn
    }

    /// The clips whose sound is playing.
    #[cfg(all(test, windows))]
    fn sounding(&self) -> Vec<u32> {
        let mut keys: Vec<u32> = self.voices.iter().filter(|(_, v)| v.audio_on && v.audio.is_some()).map(|(k, _)| *k).collect();
        keys.sort_unstable();
        keys
    }

    /// Lets every decoder and sound go, on a thread of their own so the window doesn't wait.
    pub(super) fn retire(self) {
        let voices: Vec<Voice> = self.voices.into_values().collect();
        std::thread::spawn(move || drop(voices));
    }

    pub(super) fn still(
        &mut self,
        project: &Project,
        media: &[Media],
        t: i64,
        ctx: &egui::Context,
    ) {
        let step = frame_len(media[0].info.fps);
        let near = still_clips(project, t, step);
        self.prepare(project, &near, media, t, false, ctx);
        for (_, c) in near {
            if let Some(v) = self.voices.get_mut(&c.key)
                && let Some(src) = c.source_at(t.clamp(c.at, c.end() - 1))
            {
                v.still(src, &mut self.epoch);
            }
        }
        self.draw(project, t);
    }

    fn prepare(
        &mut self,
        project: &Project,
        near: &[(Option<ClipId>, &Clip)],
        media: &[Media],
        t: i64,
        play: bool,
        ctx: &egui::Context,
    ) {
        let keep: Vec<u32> = near.iter().map(|(_, c)| c.key).collect();
        let gone: Vec<u32> = self.voices.keys().copied().filter(|k| !keep.contains(k)).collect();
        let gone: Vec<Voice> = gone.into_iter().filter_map(|k| self.voices.remove(&k)).collect();
        if !gone.is_empty() {
            std::thread::spawn(move || drop(gone));
        }
        for (id, c) in near {
            if !self.voices.contains_key(&c.key)
                && let Some(m) = media.get(c.source)
            {
                self.epoch += 1;
                let voice = self.voice(c, m, t, play, ctx, id.map_or((0, 0), |id| project.fades(id)));
                self.voices.insert(c.key, voice);
            }
        }
    }

    /// One frame of playing: decoders started for clips coming on and let go of past ones, every
    /// playing clip's sound on, and the canvas showing the top clip's frame. The project's time,
    /// and whether it has played to its end.
    pub(super) fn tick(&mut self, project: &Project, media: &[Media], ctx: &egui::Context) -> (i64, bool) {
        let t = self.time();
        let end = project.duration();
        if t >= end {
            return (end, true);
        }

        // the clips near the playhead, and the ones gone past
        let near: Vec<_> = project
            .clips()
            .map(|(id, clip)| (Some(id), clip))
            .chain(project.sounds.iter().map(|clip| (None, clip)))
            .filter(|(_, c)| c.at - PREROLL <= t && t < c.end())
            .collect();
        self.prepare(project, &near, media, t, true, ctx);

        // each playing clip at its own source time; its sound on once it comes on
        for (id, c) in &near {
            let Some(v) = self.voices.get_mut(&c.key) else { continue };
            // its crossfades' level, set before its sound comes on silent
            let level = if let Some(id) = id {
                project.level_at(*id, t.max(c.at))
            } else {
                let fades = c.sound_fades_among(&project.sounds, end, |i| &media[i].info.tracks);
                let span = Range {
                    start: c.at,
                    end: c.end().min(end),
                };

                fade_level(span, t.max(c.at), fades.fade_in, fades.fade_out)
            };
            if let Some(a) = &v.audio {
                if v.level != level {
                    v.level = level;
                    a.gains.set_volume(self.volume * level);
                }

                if let Some(m) = media.get(c.source) {
                    set_track_gains(a, &c.edit, m.info.tracks.len(), id.map_or((0, 0), |id| project.fades(id)));
                }

                if t >= c.at && !v.audio_on {
                    v.audio_on = true;
                    a.play(v.audio_epoch);
                }
            }

            if v.player.is_none() {
                continue;
            }
            if t >= c.at {
                let Some(src) = c.source_at(t) else { continue };
                // past a cut piece the picture jumps: seek there
                if src < v.last - SECOND / 10 || src > v.last + SECOND / 2 {
                    self.epoch += 1;
                    v.seek(src, self.epoch, true);
                }
                v.last = src;
                if let Some(player) = &v.player {
                    player.set_clock(src);
                }
                v.poll();
                while v.queue.front().is_some_and(|s| s.ts <= src) {
                    v.frame = v.queue.pop_front();
                }
                if v.frame.is_none() {
                    v.frame = v.queue.pop_front();
                }
            } else {
                // coming on: fill up, the first frame ready
                v.poll();
            }
        }

        self.draw(project, t);
        ctx.request_repaint();

        (t, false)
    }

    fn draw(&mut self, project: &Project, t: i64) {
        // the picture: the top clip's frame on the canvas, the next one's blended over it through a
        // crossfade, or black
        let view = project.view_at(t);
        let key = |id: ClipId| project.clip(id).map(|c| c.key);
        let on = view.and_then(|v| key(v.frame.id));
        self.error = on
            .into_iter()
            .chain(view.and_then(|v| key(v.into?.0.id)))
            .find_map(|k| self.voices.get(&k)?.error.clone());
        let frame_of = |k: u32| self.voices.get(&k).and_then(|v| v.frame.as_ref().map(|f| (k, f.ts, f.image.clone(), v.place)));
        let frame = on.and_then(frame_of);
        let into = view.and_then(|v| v.into).and_then(|(f, k)| Some((frame_of(key(f.id)?)?, k)));
        if view.is_some_and(|v| v.into.is_some()) && into.is_none() {
            return;
        }

        let drawn = frame.as_ref().map(|(k, ts, ..)| (*k, *ts, into.as_ref().map(|((k, ts, ..), o)| (*k, *ts, (o * 255.0).round() as u8))));
        match frame {
            Some((_, _, image, place)) if self.shown != drawn => {
                self.shown = drawn;
                self.image = if into.is_none() && image.size == [self.canvas.0 as usize, self.canvas.1 as usize] {
                    image
                } else {
                    let mut canvas = composite(self.canvas, &image, place);
                    if let Some(((_, _, over, place), k)) = &into {
                        blend(&mut canvas, &composite(self.canvas, over, *place), *k);
                    }

                    Arc::new(canvas)
                };
                self.drawn = true;
            }
            None if on.is_none() => {
                if self.shown.is_some() {
                    self.shown = None;
                    self.image = black(self.canvas);
                }
                self.drawn = true;
            }
            _ => {}
        }
    }

    /// A decoder and the sound for clip `c`, started at where the clip is at `t` (its start, when
    /// it hasn't come on yet).
    fn voice(&self, c: &Clip, m: &Media, t: i64, play: bool, ctx: &egui::Context, cross: (i64, i64)) -> Voice {
        let place = fit(m.info.size, self.canvas);
        let playing = t >= c.at;
        let src = if playing { c.source_at(t.min(c.end() - 1)) } else { None }
            .or_else(|| c.edit.timed().first().map(|p| p.range.start))
            .unwrap_or(0);
        let player = (!m.info.is_audio_only()).then(|| {
            let player = Player::start(m.path.clone(), (place.w, place.h), ctx.clone());
            player.send(Cmd::Seek {
                t: src,
                epoch: self.epoch,
                play,
                clock: if play && playing { src } else { NO_CLOCK },
            });

            player
        });
        let audio = (play && !m.info.tracks.is_empty()).then(|| {
            let streams = m.info.tracks.iter().map(|t| t.stream).collect();
            let a = Audio::start(m.path.clone(), streams, self.volume);
            set_track_gains(&a, &c.edit, m.info.tracks.len(), cross);
            let pieces = Playback::from_source(c.edit.timed(), src);
            a.prepare(Arc::new(pieces), self.epoch);
            a
        });
        Voice {
            player,
            error: None,
            epoch: self.epoch,
            queue: VecDeque::new(),
            frame: None,
            place,
            last: src,
            audio,
            audio_epoch: self.epoch,
            audio_on: false,
            level: 1.0,
        }
    }
}

/// `frame` (`place`'s size) on a black canvas of `size` at `place`.
fn composite(size: (u32, u32), frame: &ColorImage, place: Place) -> ColorImage {
    let (cw, ch) = (size.0 as usize, size.1 as usize);
    if frame.size == [cw, ch] {
        return frame.clone();
    }
    let mut px = vec![Color32::BLACK; cw * ch];
    let (fw, fh) = (frame.size[0].min(cw), frame.size[1].min(ch));
    let (x, y) = (place.x as usize, place.y as usize);
    for row in 0..fh.min(ch.saturating_sub(y)) {
        let at = (y + row) * cw + x;
        let w = fw.min(cw - x);
        px[at..at + w].copy_from_slice(&frame.pixels[row * frame.size[0]..row * frame.size[0] + w]);
    }
    ColorImage::new([cw, ch], px)
}

/// `over` (the same size) blended onto `canvas` at opacity `k`.
fn blend(canvas: &mut ColorImage, over: &ColorImage, k: f32) {
    let w = (k.clamp(0.0, 1.0) * 256.0).round() as u32;
    let mix = |a: u8, b: u8| ((u32::from(a) * (256 - w) + u32::from(b) * w + 128) >> 8) as u8;
    for (a, b) in canvas.pixels.iter_mut().zip(&over.pixels) {
        *a = Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()));
    }
}

#[cfg(test)]
mod preview_tests;

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_crossfade_blends_the_incoming_frame_over_the_outgoing_one() {
        let mut canvas = ColorImage::new([2, 1], vec![Color32::RED; 2]);
        blend(&mut canvas, &ColorImage::new([2, 1], vec![Color32::BLUE; 2]), 0.5);
        assert_eq!(canvas.pixels[0], Color32::from_rgb(128, 0, 128));
        blend(&mut canvas, &ColorImage::new([2, 1], vec![Color32::BLUE; 2]), 1.0);
        assert_eq!(canvas.pixels[1], Color32::BLUE);
    }

    #[test]
    fn the_canvas_keeps_the_projects_shape_at_preview_size() {
        assert_eq!(canvas((2560, 1440)), (1280, 720));
        assert_eq!(canvas((1280, 720)), (1280, 720));
        assert_eq!(canvas((640, 360)), (640, 360));
        assert_eq!(canvas((3440, 1440)), (1720, 720));
    }

    /// `secs` of one flat colour with a tone, from ffmpeg.
    fn solid(name: &str, color: &str, size: &str, secs: u32) -> PathBuf {
        let path = std::env::temp_dir().join(format!("glint-play-{name}-{}.mp4", std::process::id()));
        let (v, a) = (format!("color=c={color}:size={size}:rate=30:duration={secs}"), format!("sine=frequency=440:sample_rate=48000:duration={secs}"));
        let p = path.to_string_lossy().into_owned();
        let args = ["-y", "-v", "error", "-threads", "4", "-f", "lavfi", "-i", &v, "-f", "lavfi", "-i", &a, "-c:v", "libx264", "-bf", "0", "-g", "30", "-pix_fmt", "yuv420p", "-c:a", "aac", &p];
        let out = std::process::Command::new("ffmpeg").args(args).output().expect("ffmpeg on PATH");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        path
    }

    #[test]
    #[ignore = "needs ffmpeg on PATH and a sound device; plays for about 4 s in real time"]
    fn two_real_videos_play_one_into_the_other_letterboxed_and_end() {
        use glint_core::clip::edit::Edit;
        let (red, blue) = (solid("red", "red", "640x360", 2), solid("blue", "blue", "480x360", 2));
        let _com = glint_media::clip::media::Com::init();
        let infos = [glint_media::clip::media::probe(&red).unwrap(), glint_media::clip::media::probe(&blue).unwrap()];
        let mut project = Project::single(Edit::new(infos[0].duration, 1));
        project.add_track(1, Edit::new(infos[1].duration, 1));
        let paths = [red.clone(), blue.clone()];
        let media: Vec<Media> = (0..2).map(|i| Media { path: &paths[i], info: &infos[i] }).collect();
        let ctx = egui::Context::default();
        let mut engine = Engine::start(0, canvas((640, 360)), 0.0);
        let mut seen: Vec<(i64, Color32, Color32)> = Vec::new();
        let began = Instant::now();
        let ended = loop {
            let (t, ended) = engine.tick(&project, &media, &ctx);
            if ended || began.elapsed().as_secs() > 8 {
                break ended;
            }
            // what the preview takes: nothing until there's something to show
            if !engine.drawn() {
                std::thread::sleep(std::time::Duration::from_millis(15));
                continue;
            }
            let img = engine.image();
            let at = |x: usize, y: usize| img.pixels[y * img.size[0] + x];
            seen.push((t, at(320, 180), at(20, 180)));
            std::thread::sleep(std::time::Duration::from_millis(15));
        };
        engine.retire();
        for f in [&red, &blue] {
            let _ = std::fs::remove_file(f);
        }
        let is = |c: Color32, r: u8, g: u8, b: u8| [c.r(), c.g(), c.b()].iter().zip([r, g, b]).all(|(a, b)| (*a as i32 - b as i32).abs() < 60);
        let during = |from: f64, to: f64| seen.iter().filter(move |(t, ..)| (from * SECOND as f64) as i64 <= *t && *t < (to * SECOND as f64) as i64);
        assert!(ended, "it played to the end");
        assert!(is(seen[0].1, 255, 0, 0), "the first picture handed over is the clip, not black: {:?}", seen[0].1);
        let reds = during(0.4, 1.8).filter(|(_, c, _)| is(*c, 255, 0, 0)).count();
        let blues = during(2.4, 3.8).filter(|(_, c, e)| is(*c, 0, 0, 255) && is(*e, 0, 0, 0)).count();
        let (a, b) = (during(0.4, 1.8).count(), during(2.4, 3.8).count());
        assert!(a > 20 && reds * 10 >= a * 9, "the red video first: {reds} of {a}");
        assert!(b > 20 && blues * 10 >= b * 9, "then the blue one, black beside it: {blues} of {b}");
        // the handover: the second video was started ahead, so it's there the moment it's due
        let first_blue = seen.iter().find(|(_, c, _)| is(*c, 0, 0, 255)).map(|(t, ..)| *t).unwrap();
        assert!(first_blue < 2 * SECOND + SECOND / 10, "blue showed {} ms after its start", (first_blue - 2 * SECOND) / 10_000);
        let after = during(2.0, 2.35).filter(|(_, c, _)| !is(*c, 0, 0, 255)).count();
        assert_eq!(after, 0, "no black or stale frame after the cut");
    }

    #[test]
    #[ignore = "needs ffmpeg on PATH and a sound device; plays for about 6 s in real time"]
    fn a_higher_track_covers_the_lower_one_and_gaps_play_black() {
        use glint_core::clip::edit::Edit;
        let (red, blue, green) =
            (solid("red2", "red", "640x360", 4), solid("blue2", "blue", "640x360", 1), solid("green2", "lime", "640x360", 1));
        let _com = glint_media::clip::media::Com::init();
        let paths = [red.clone(), blue.clone(), green.clone()];
        let infos: Vec<Info> = paths.iter().map(|p| glint_media::clip::media::probe(p).unwrap()).collect();
        // red 0–4 s below; blue 1–2 s on top of it; nothing 4–5 s; green 5–6 s
        let mut project = Project::single(Edit::new(infos[0].duration, 1));
        let b = project.add_track(1, Edit::new(infos[1].duration, 1));
        let b = project.move_clip(b, 1, SECOND).unwrap();
        assert!(project.move_track(b.track, 0));
        let g = project.add_track(2, Edit::new(infos[2].duration, 1));
        let red_track = project.clips().find(|(_, c)| c.source == 0).map(|(id, _)| id.track).unwrap();
        project.move_clip(g, red_track, 5 * SECOND).unwrap();
        assert_eq!(project.duration(), 6 * SECOND);
        let media: Vec<Media> = (0..3).map(|i| Media { path: &paths[i], info: &infos[i] }).collect();
        let ctx = egui::Context::default();
        let mut engine = Engine::start(0, canvas((640, 360)), 0.0);
        let mut seen: Vec<(i64, Color32)> = Vec::new();
        let mut heard_both = false;
        let began = Instant::now();
        let ended = loop {
            let (t, ended) = engine.tick(&project, &media, &ctx);
            if ended || began.elapsed().as_secs() > 10 {
                break ended;
            }
            // under blue, red is still heard
            if (SECOND + SECOND / 5..2 * SECOND - SECOND / 5).contains(&t) {
                heard_both |= engine.sounding().len() == 2;
            }
            let img = engine.image();
            seen.push((t, img.pixels[180 * img.size[0] + 320]));
            std::thread::sleep(std::time::Duration::from_millis(15));
        };
        engine.retire();
        for f in &paths {
            let _ = std::fs::remove_file(f);
        }
        assert!(ended);
        assert!(heard_both, "both clips' sound plays where they overlap");
        let is = |c: Color32, r: u8, g: u8, b: u8| [c.r(), c.g(), c.b()].iter().zip([r, g, b]).all(|(a, b)| (*a as i32 - b as i32).abs() < 60);
        let share = |from: f64, to: f64, want: (u8, u8, u8)| {
            let span: Vec<_> = seen.iter().filter(|(t, _)| (from * SECOND as f64) as i64 <= *t && *t < (to * SECOND as f64) as i64).collect();
            let hits = span.iter().filter(|(_, c)| is(*c, want.0, want.1, want.2)).count();
            (hits, span.len())
        };
        for (from, to, want, what) in [
            (0.3, 0.9, (255, 0, 0), "red before blue comes on"),
            (1.15, 1.85, (0, 0, 255), "blue, on the higher track, covers red"),
            (2.15, 3.85, (255, 0, 0), "red again once blue is over, where it should be by then"),
            (4.15, 4.85, (0, 0, 0), "black through the gap, not skipped"),
            (5.15, 5.85, (0, 255, 0), "green after the gap"),
        ] {
            let (hits, of) = share(from, to, want);
            assert!(of > 15 && hits * 10 >= of * 9, "{what}: {hits} of {of}");
        }
    }

    #[test]
    #[ignore = "needs ffmpeg on PATH and a sound device; plays for about 3 s in real time"]
    fn a_crossfade_blends_red_into_blue_and_fades_the_sound_across() {
        use glint_core::clip::edit::Edit;
        let (red, blue) = (solid("xred", "red", "640x360", 2), solid("xblue", "blue", "640x360", 2));
        let _com = glint_media::clip::media::Com::init();
        let paths = [red.clone(), blue.clone()];
        let infos: Vec<Info> = paths.iter().map(|p| glint_media::clip::media::probe(p).unwrap()).collect();
        // blue over red's last second, on its track
        let mut project = Project::single(Edit::new(infos[0].duration, 1));
        let b = project.add_track(1, Edit::new(infos[1].duration, 1));
        project.move_clip(b, 0, SECOND).unwrap();
        let media: Vec<Media> = (0..2).map(|i| Media { path: &paths[i], info: &infos[i] }).collect();
        let ctx = egui::Context::default();
        let mut engine = Engine::start(0, canvas((640, 360)), 0.0);
        let mut seen: Vec<(i64, Color32)> = Vec::new();
        let mut levels: Vec<(i64, Vec<f32>)> = Vec::new();
        let began = Instant::now();
        let ended = loop {
            let (t, ended) = engine.tick(&project, &media, &ctx);
            if ended || began.elapsed().as_secs() > 8 {
                break ended;
            }
            if engine.drawn() {
                let img = engine.image();
                seen.push((t, img.pixels[180 * img.size[0] + 320]));
            }
            let mut l: Vec<(u32, f32)> = engine.voices.iter().map(|(k, v)| (*k, v.level)).collect();
            l.sort_by_key(|(k, _)| *k);
            levels.push((t, l.into_iter().map(|(_, l)| l).collect()));
            std::thread::sleep(std::time::Duration::from_millis(15));
        };
        engine.retire();
        for f in &paths {
            let _ = std::fs::remove_file(f);
        }
        assert!(ended);
        let s = SECOND as f64;
        let during = |from: f64, to: f64| seen.iter().filter(move |(t, _)| (from * s) as i64 <= *t && *t < (to * s) as i64);
        let purple = during(1.35, 1.65).filter(|(_, c)| c.r() > 70 && c.b() > 70 && c.r() < 190 && c.b() < 190).count();
        let of = during(1.35, 1.65).count();
        assert!(of > 5 && purple * 10 >= of * 8, "a mix halfway through: {purple} of {of}");
        assert!(during(0.3, 0.8).all(|(_, c)| c.r() > 200 && c.b() < 60), "red alone first");
        assert!(during(2.3, 2.8).all(|(_, c)| c.b() > 200 && c.r() < 60), "blue alone after");
        // the sounds cross: both partway through the middle
        let mid: Vec<_> = levels.iter().filter(|(t, l)| (1.4 * s) as i64 <= *t && *t < (1.6 * s) as i64 && l.len() == 2).collect();
        assert!(!mid.is_empty() && mid.iter().all(|(_, l)| l.iter().all(|&v| v > 0.5 && v < 0.9)), "{mid:?}");
    }

    #[test]
    fn a_narrower_frame_sits_in_the_middle_with_black_beside_it() {
        let frame = ColorImage::new([2, 2], vec![Color32::RED; 4]);
        let out = composite((6, 2), &frame, Place { x: 2, y: 0, w: 2, h: 2 });
        let row: Vec<Color32> = out.pixels[..6].to_vec();
        assert_eq!(row, [Color32::BLACK, Color32::BLACK, Color32::RED, Color32::RED, Color32::BLACK, Color32::BLACK]);
    }
}
