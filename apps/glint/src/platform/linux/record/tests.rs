use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use glint_core::config::LinuxEncoder::{Auto, Nvenc, Software, Vaapi};
use glint_core::history::{self, Kind};
use hardware::{Refusal, Route, negotiate};

#[test]
fn negotiation_respects_preference_and_stops_at_first_success() {
    let devices = [Route::Nvenc(0), Route::Nvenc(1), Route::Vaapi(128), Route::Vaapi(129)];
    for (preference, expected) in [
        (Software, &devices[..0]),
        (Auto, &devices[..3]),
        (Nvenc, &devices[..2]),
        (Vaapi, &devices[2..3]),
    ] {
        let mut tried = Vec::new();
        let route = negotiate(preference, &devices, |route| {
            tried.push(route);
            if route == devices[2] {
                Ok(())
            } else {
                Err(Refusal::Unsupported("denied"))
            }
        })
        .unwrap();
        assert_eq!(tried, expected);
        assert_eq!(
            route.family(),
            if matches!(preference, Auto | Vaapi) {
                Vaapi
            } else {
                Software
            }
        );
    }
    assert_eq!(negotiate(Auto, &devices, |_| Ok(())).unwrap(), devices[0]);
}

#[test]
fn negotiation_never_retries_fatal_errors_or_cancellation() {
    let mut attempts = 0;
    let err = negotiate(Auto, &[Route::Nvenc(0), Route::Vaapi(128)], |_| {
        attempts += 1;
        Err(Refusal::Fatal("no space".into()))
    })
    .unwrap_err();
    assert_eq!(err, "no space");
    assert_eq!(attempts, 1);
    let cfg = Config {
        linux_encoder: Auto,
        ..Default::default()
    };
    assert!(hardware::select(fixture_frame(Instant::now()).full(), &cfg, || true).is_err());
}

#[test]
fn portal_revocation_interrupts_probing_and_blocks_audio_startup() {
    for revoke_at in [2, 3] {
        let mut polls = 0;
        let result = startup_route(
            || false,
            || {
                polls += 1;
                if polls == revoke_at {
                    return Err("screencast session closed".into());
                }
                Ok(())
            },
            |cancelled| {
                assert!(!cancelled());
                if cancelled() {
                    return Err("recording cancelled".into());
                }
                assert_eq!(revoke_at, 3, "probe continued after revocation");
                Ok(Route::Software)
            },
        );
        assert_eq!(result.unwrap_err(), "screencast session closed");
    }
}

#[test]
fn refused_devices_fall_back_to_playable_software() {
    let dir = tempfile::tempdir().unwrap();
    for reason in ["permission denied", "unsupported size", "timeout", "missing driver"] {
        let route = negotiate(Auto, &[Route::Nvenc(0), Route::Vaapi(128)], |_| {
            Err(Refusal::Unsupported(reason))
        })
        .unwrap();
        assert_eq!(route.family(), Software);
        let path = dir.path().join(reason);
        crate::output::staged::create_staged_file(path.clone()).unwrap();
        let start = Instant::now();
        let frame = solid(start, [255, 0, 0, 255]);
        let cfg = Config {
            linux_encoder: Auto,
            fps: 30,
            ..Default::default()
        };
        let encoder =
            encode::Encoder::with_route(&path, frame.full(), frame, &cfg, &Default::default(), route).unwrap();
        assert_eq!(encoder.finish(start + Duration::from_secs(1)).unwrap(), 1000);
        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 48 * 32 * 3 * 30);
        assert!(decoded.stdout[2] > 220);
    }
}

#[test]
fn full_frame_trims_odd_edges() {
    let frame = Frame {
        width: 513,
        height: 217,
        bgra: vec![],
        at: Instant::now(),
        fps: 30,
    };
    assert_eq!(
        frame.full(),
        Crop {
            x: 0,
            y: 0,
            width: 512,
            height: 216
        }
    );
}

#[test]
fn generated_pixels_publish_a_private_collision_safe_recording() {
    const CHILD: &str = "GLINT_RECORDING_ENCODER_TEST_CHILD";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let output = root.join("output");
        let config_home = root.join("config");
        let cfg = glint_core::config::Config {
            output_dir: output.display().to_string(),
            file_name: "capture".into(),
            fps: 30,
            ..Default::default()
        };
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("capture.mp4"), b"original").unwrap();

        let owner = control::Owner::bind().unwrap();
        assert!(owner.starting() && owner.recording());
        let failed = Recording::new(&cfg, true, false).unwrap();
        let start = Instant::now();
        let frame = |i: u64| Frame {
            at: start + Duration::from_millis(i * 34),
            width: 256,
            height: 256,
            fps: 30,
            bgra: (0..256 * 256u32)
                .flat_map(|p| p.wrapping_mul(2_654_435_761 ^ (i as u32 * 7919)).to_le_bytes())
                .collect(),
        };
        let first = frame(0);
        let mut interrupted =
            encode::Encoder::new(failed.path(), first.full(), first, &cfg, &selection(true, false)).unwrap();
        // Require muxed payload, not just an MP4 header or queued input.
        for i in 1..=90 {
            let at = start + Duration::from_millis(i * 34);
            interrupted
                .audio(audio::Packet {
                    system: true,
                    at: at - Duration::from_millis(34),
                    samples: vec![0.0; 34 * 48 * 2],
                })
                .unwrap();
            interrupted.advance_fixture(at, || Some(frame(i)));
            if fs::metadata(failed.path()).unwrap().len() > 4096 {
                break;
            }
        }
        assert!(fs::metadata(failed.path()).unwrap().len() > 4096);
        interrupted.pause(start + Duration::from_secs(4)).unwrap();
        interrupted.check_running().unwrap();
        interrupted.kill_child();
        assert!(interrupted.check_running().is_err());
        assert!(interrupted.finish(start + Duration::from_secs(4)).is_err());
        let staged = failed.path().to_owned();
        drop(failed);
        drop(owner);
        assert!(!staged.exists());
        assert_eq!(control::status(), None);
        assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
        assert_eq!(history::last_recording(), None);

        let owner = control::Owner::bind().unwrap();
        assert!(owner.starting() && owner.recording());
        let recording = Recording::new(&cfg, true, false).unwrap();
        assert_eq!(
            fs::metadata(recording.path()).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let start = Instant::now();
        let width = 48;
        let height = 32;
        let bgra = (0..width * height)
            .flat_map(|pixel| {
                let x = (pixel % width) as u8;
                let y = (pixel / width) as u8;
                [x, y, 255, 255]
            })
            .collect();
        let first = Frame {
            width,
            height,
            bgra,
            fps: 30,
            at: start,
        };
        let crop = Crop {
            x: 0,
            y: 0,
            width,
            height,
        };
        let mut encoder = encode::Encoder::new(recording.path(), crop, first, &cfg, &selection(false, false)).unwrap();
        encoder.pause(start + Duration::from_secs(2)).unwrap();
        encoder.resume(solid(start + Duration::from_secs(5), [0; 4])).unwrap();
        assert!(owner.saving());
        let (id, phase) = control::status().unwrap();
        assert_eq!(phase, control::Phase::Saving);
        assert_eq!(control::toggle(&id, true).unwrap_err(), "recording can't be toggled now");
        assert!(!owner.toggle_requested());
        assert_eq!(control::status(), Some((id, control::Phase::Saving)));
        let duration = encoder.finish(start + Duration::from_secs(8)).unwrap();
        assert_eq!(duration, 5000);

        let published = recording.publish(duration).unwrap();
        assert_eq!(published, output.join("capture_2.mp4"));
        assert_eq!(fs::read(output.join("capture.mp4")).unwrap(), b"original");
        assert_eq!(fs::metadata(&published).unwrap().permissions().mode() & 0o777,
                   fs::metadata(output.join("capture.mp4")).unwrap().permissions().mode() & 0o777);
        assert_eq!(history::last_recording(), Some(published.clone()));

        let entries = history::all_in(&config_home.join("glint/history.jsonl"));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, Kind::Recording);
        assert_eq!(entries[0].duration_ms, Some(5000));
        return;
    }

    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
        .env(CHILD, root.path())
        .env("XDG_RUNTIME_DIR", root.path())
        .env("HOME", root.path().join("home"))
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "child test failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn selection(system: bool, mic: bool) -> audio::Selection {
    audio::Selection {
        system,
        mic: mic.then(|| "fixture".into()),
    }
}

fn solid(at: Instant, color: [u8; 4]) -> Frame {
    Frame {
        width: 48,
        height: 32,
        bgra: color.repeat(48 * 32),
        fps: 30,
        at,
    }
}

fn generated(path: &std::path::Path, start: Instant, sources: &audio::Selection) -> encode::Encoder {
    crate::output::staged::create_staged_file(path.to_owned()).unwrap();
    let first = solid(start, [0; 4]);
    encode::Encoder::new(path, first.full(), first, &Default::default(), sources).unwrap()
}

fn decode(path: &std::path::Path, stream: usize, second: u64) -> Vec<u8> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-ss", &second.to_string(), "-i"])
        .arg(path)
        .args(["-map", &format!("0:{stream}"), "-t", "1"]);
    if stream == 0 {
        cmd.args(["-pix_fmt", "rgb24", "-f", "rawvideo"]);
    } else {
        cmd.args(["-ac", "1", "-f", "f32le"]);
    }
    let out = cmd.arg("pipe:1").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn probe(path: &std::path::Path, sources: &audio::Selection, seconds: u64) {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_entries",
            "packet=stream_index,pts",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let streams = info["streams"].as_array().unwrap();
    assert_eq!(
        streams.len(),
        1 + usize::from(sources.system) + usize::from(sources.mic.is_some())
    );
    assert_eq!(streams[0]["codec_name"], "h264");
    let mut last = vec![None; streams.len()];
    for packet in info["packets"].as_array().unwrap() {
        let i = packet["stream_index"].as_u64().unwrap() as usize;
        let pts = packet["pts"].as_i64().unwrap();
        assert!(last[i].replace(pts).is_none_or(|p| p < pts));
    }
    for (i, s) in streams.iter().enumerate() {
        assert!(last[i].is_some());
        assert_eq!(s["index"], i);
        let duration = s["duration"].as_str().unwrap().parse::<f64>().unwrap();
        assert!((duration - seconds as f64).abs() < 1.0 / 30.0);
        if i == 0 {
            continue;
        }
        let system = sources.system && i == 1;
        assert_eq!(s["codec_name"], "aac");
        assert_eq!(s["profile"], "LC");
        assert_eq!(s["sample_rate"], "48000");
        assert_eq!(s["channels"], if system { 2 } else { 1 });
        assert_eq!(
            s["tags"]["handler_name"],
            if system { "system sound" } else { "microphone" }
        );
        assert_eq!(s["disposition"]["default"], u8::from(i == 1));
    }
}

#[test]
fn every_track_selection_cuts_paused_pixels_and_split_or_delayed_pulses() {
    let dir = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for (system, mic) in [(false, false), (true, false), (false, true), (true, true)] {
        let sources = selection(system, mic);
        let path = dir.path().join(format!("{system}-{mic}.mp4"));
        let mut enc = generated(&path, start, &sources);
        enc.pause(at(2000)).unwrap();
        let pulse = |enc: &mut encode::Encoder, ms| {
            for (enabled, system) in [(system, true), (mic, false)] {
                if enabled {
                    let samples = (0..4800)
                        .flat_map(|i| {
                            let t = ms + i / 48;
                            let value = if (2000..5000).contains(&t) {
                                if i % 48 < 24 { 0.8 } else { -0.8 }
                            } else {
                                0.0
                            };
                            std::iter::repeat_n(value, if system { 2 } else { 1 })
                        })
                        .collect();
                    enc.audio(audio::Packet {
                        system,
                        at: at(ms),
                        samples,
                    })
                    .unwrap();
                }
            }
        };
        pulse(&mut enc, 1950);
        enc.push(solid(at(3000), [255, 0, 255, 255])).unwrap();
        enc.resume(solid(at(5000), [255; 4])).unwrap();
        enc.push(solid(at(4000), [255, 0, 255, 255])).unwrap();
        pulse(&mut enc, 3900);
        pulse(&mut enc, 4950);
        assert_eq!(enc.finish(at(8000)).unwrap(), 5000);
        probe(&path, &sources, 5);
        for sec in 0..5 {
            let video = decode(&path, 0, sec);
            assert_eq!(video.len(), 30 * 48 * 32 * 3);
            assert!(video.iter().all(|&x| if sec < 2 { x < 30 } else { x > 220 }));
        }
        for stream in 1..=usize::from(system) + usize::from(mic) {
            for sec in [1, 2] {
                let pcm = decode(&path, stream, sec);
                assert!(pcm.len() >= 47000 * 4);
                assert!(
                    pcm.chunks_exact(4)
                        .all(|x| f32::from_le_bytes(x.try_into().unwrap()).abs() < 0.01)
                );
            }
        }
    }
}

#[test]
fn repeated_pauses_and_stop_while_paused_pad_the_missing_audio_tail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("paused.mp4");
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let sources = selection(false, true);
    let mut enc = generated(&path, start, &sources);
    enc.audio(audio::Packet {
        system: false,
        at: start,
        samples: vec![0.25; 48000],
    })
    .unwrap();
    enc.pause(at(1)).unwrap();
    enc.resume(solid(at(3), [255; 4])).unwrap();
    enc.pause(at(4)).unwrap();
    enc.tick(at(7)).unwrap();
    assert_eq!(enc.finish(at(9)).unwrap(), 2000);
    probe(&path, &sources, 2);
    assert!(decode(&path, 0, 1).iter().all(|&x| x > 220));
}

fn tone_power(samples: &[f32], hz: f32) -> f32 {
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        let (sin, cos) = (std::f32::consts::TAU * hz * (i as f32 / 48000.0)).sin_cos();
        real += sample * cos;
        imaginary += sample * sin;
    }
    real * real + imaginary * imaginary
}

#[test]
fn late_damage_after_an_idle_tick_changes_only_unwritten_frames() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("damage.mp4");
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut enc = generated(&path, start, &selection(false, false));
    enc.tick(at(100)).unwrap();
    enc.push(solid(at(60), [255; 4])).unwrap();
    enc.push(solid(at(40), [0; 4])).unwrap();
    assert_eq!(enc.finish(at(300)).unwrap(), 300);
    let video = decode(&path, 0, 0);
    assert_eq!(video.len(), 9 * 48 * 32 * 3);
    for (i, frame) in video.chunks_exact(48 * 32 * 3).enumerate() {
        assert!(if i < 3 { frame[0] < 30 } else { frame[0] > 220 }, "frame {i}");
    }
}

#[test]
fn continuous_sixty_fps_keeps_the_early_flash_in_sync_with_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("startup.mp4");
    crate::output::staged::create_staged_file(path.clone()).unwrap();
    let start = Instant::now();
    let at = |i: u32| start + Duration::from_secs(1) * i / 60;
    let frame = |i: u32| Frame {
        width: 320,
        height: 180,
        bgra: vec![if (12..15).contains(&i) { 255 } else { 0 }; 320 * 180 * 4],
        fps: 60,
        at: at(i),
    };
    let first = frame(0);
    let mut enc = encode::Encoder::new(&path, first.full(), first, &Default::default(), &selection(false, true)).unwrap();
    for i in 0..30 {
        let samples = (0..800).map(|j| {
            if (12..15).contains(&i) {
                0.5 * (std::f32::consts::TAU * j as f32 / 48.0).sin()
            } else {
                0.0
            }
        }).collect();
        enc.audio(audio::Packet { system: false, at: at(i), samples }).unwrap();
        // Hold both clocks here until accepted. Delayed PCM startup would stall
        // the writer before the flash and hit the fixture's bounded timeout.
        enc.advance_fixture(at(i + 1), || Some(frame(i + 1)));
    }
    assert_eq!(enc.finish(start + Duration::from_millis(500)).unwrap(), 500);
    let video = decode(&path, 0, 0);
    let flash = video.chunks_exact(320 * 180 * 3).position(|f| f[0] > 220);
    assert_eq!(flash, Some(12));
    let audio = decode(&path, 1, 0);
    let onset = audio.chunks_exact(4).position(|s| f32::from_le_bytes(s.try_into().unwrap()).abs() > 0.1).unwrap();
    assert!(onset.abs_diff(12 * 800) < 800);
}

#[test]
fn isolated_tones_follow_flashes_despite_opposite_device_drift_over_ten_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drift.mp4");
    let start = Instant::now();
    let mut enc = generated(&path, start, &selection(true, true));
    for second in 0..=600 {
        let at = start + Duration::from_secs(second);
        let flash = second == 0 || second == 600;
        // +/-500 ppm: raw sample counting would miss the second flash by 300 ms.
        for (system, hz, frames) in [(true, 440.0, 48024), (false, 880.0, 47976)] {
            let channels = if system { 2 } else { 1 };
            let mut samples = vec![0.0; channels * frames];
            if flash {
                for i in 9600..24000 {
                    samples[i * channels..(i + 1) * channels]
                        .fill(0.5 * (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin());
                }
            }
            enc.audio(audio::Packet { system, at, samples }).unwrap();
        }
        if flash {
            for (ms, color) in [(200, [255; 4]), (500, [0; 4])] {
                let time = at + Duration::from_millis(ms);
                enc.advance_fixture(time, || Some(solid(time, color)));
            }
        }
        enc.advance_fixture(at + Duration::from_secs(1), || None);
    }
    assert_eq!(enc.finish(start + Duration::from_secs(601)).unwrap(), 601000);
    for second in [0, 600] {
        let video = decode(&path, 0, second);
        let flash = video.chunks_exact(48 * 32 * 3).position(|f| f[0] > 220).unwrap();
        assert_eq!(flash, 6);
        for (track, wanted, other) in [(1, 440.0, 880.0), (2, 880.0, 440.0)] {
            let pcm: Vec<_> = decode(&path, track, second)
                .chunks_exact(4)
                .map(|x| f32::from_le_bytes(x.try_into().unwrap()))
                .collect();
            let onset = pcm.iter().position(|v| v.abs() > 0.1).unwrap();
            assert!(onset.abs_diff(flash * 1600) < 2400, "track {track} onset {onset}");
            let tone = &pcm[12000..21600];
            assert!(tone_power(tone, wanted) > 1000.0 * tone_power(tone, other));
        }
    }
}
