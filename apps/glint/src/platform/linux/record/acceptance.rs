use super::{Config, Crop, Frame, audio, encode::Encoder, hardware};
use crate::shot::editor::linux::Picker;
use glint_core::config::LinuxEncoder;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const WIDTH: usize = 640;
const HEIGHT: usize = 360;

#[test]
#[ignore = "requires ffmpeg and ffprobe; probes local hardware encoders"]
fn fractional_crop_and_paused_tones_match_software() {
    let x = |p| Picker::pointer_axis(p, 3840., 5120, true) as u32;
    let y = |p| Picker::pointer_axis(p, 1620., 2160, true) as u32;
    let crop = Crop {
        x: x(1920.),
        y: y(810.),
        width: x(2400.) - x(1920.),
        height: y(1080.) - y(810.),
    };
    assert_eq!((crop.x, crop.y, crop.width, crop.height), (2560, 1080, 640, 360));

    let dir = tempfile::tempdir().unwrap();
    let mut software: Option<Decoded> = None;
    for linux_encoder in [LinuxEncoder::Software, LinuxEncoder::Nvenc, LinuxEncoder::Vaapi] {
        let cfg = Config {
            linux_encoder,
            fps: 30,
            quality: 22,
            effort: 50,
            ..Default::default()
        };
        let route = hardware::select(crop, &cfg, || false).unwrap();
        if route.family() != linux_encoder {
            assert_eq!(route.family(), LinuxEncoder::Software);
            eprintln!("skipped {linux_encoder:?}: fell back to {route:?}");
            continue;
        }
        eprintln!("testing {route:?}");
        let path = dir.path().join(format!("{linux_encoder:?}.mp4"));
        crate::output::staged::create_staged_file(path.clone()).unwrap();
        record(&path, crop, &cfg, route);
        let decoded = check_recording(&path);
        if let Some(reference) = &software {
            assert_eq!(decoded.flashes, reference.flashes);
            assert!(
                decoded
                    .crop
                    .iter()
                    .zip(&reference.crop)
                    .all(|(a, b)| a.abs_diff(*b) < 16)
            );
            for (edge, baseline) in decoded.edges.iter().zip(&reference.edges) {
                assert!(
                    edge.abs_diff(*baseline) <= 2400,
                    "{linux_encoder:?}: {edge} vs {baseline}"
                );
            }
        } else {
            software = Some(decoded);
        }
    }
}

fn record(path: &Path, crop: Crop, cfg: &Config, route: hardware::Route) {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    // Independent physical bounds. White outside the selection must never enter a dark frame.
    let frame = |ms, flash: bool| {
        let mut bgra = vec![255; 5120 * 2160 * 4];
        if !flash {
            for y in 1080..1440 {
                let offset = (y * 5120 + 2560) * 4;
                bgra[offset..offset + 320 * 4].fill(if y < 1260 { 32 } else { 96 });
                bgra[offset + 320 * 4..offset + 640 * 4].fill(if y < 1260 { 64 } else { 128 });
            }
        }
        Frame {
            width: 5120,
            height: 2160,
            bgra,
            at: at(ms),
            fps: 30,
        }
    };
    let sources = audio::Selection {
        system: true,
        mic: Some("fixture".into()),
    };
    let mut enc = Encoder::with_route(path, crop, frame(0, false), cfg, &sources, route).unwrap();
    for second in 0..8 {
        let ms = second * 1000;
        if second == 2 {
            enc.pause(at(ms)).unwrap();
        } else if second == 5 {
            enc.resume(frame(ms, false)).unwrap();
        }
        // Offset paused pulses so leaking them cannot look like the resumed signal.
        let paused = (2..5).contains(&second);
        let onset = if paused { 600 } else { 200 };
        for (system, hz, channels) in [(true, 440., 2), (false, 880., 1)] {
            let mut samples = vec![0.; 48000 * channels];
            let first = onset as usize * 48;
            for i in first..first + 9600 {
                let tone = 0.5 * (std::f32::consts::TAU * hz * i as f32 / 48000.).sin();
                samples[i * channels..(i + 1) * channels].fill(tone);
            }
            enc.audio(audio::Packet {
                system,
                at: at(ms),
                samples,
            })
            .unwrap();
        }
        for (time, flash) in [(ms + onset, true), (ms + onset + 200, false)] {
            if paused {
                enc.push(frame(time, flash)).unwrap();
            } else {
                enc.advance_fixture(at(time), || Some(frame(time, flash)));
            }
        }
        enc.advance_fixture(at(ms + 1000), || None);
    }
    assert_eq!(enc.finish(at(8000)).unwrap(), 5000);
}

fn output(cmd: &mut Command) -> Vec<u8> {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

struct Decoded {
    crop: Vec<u8>,
    flashes: Vec<usize>,
    edges: Vec<usize>,
}

fn check_recording(path: &Path) -> Decoded {
    let info = output(
        Command::new("ffprobe")
            .args(["-v", "error", "-show_streams", "-of", "json"])
            .arg(path),
    );
    let info: serde_json::Value = serde_json::from_slice(&info).unwrap();
    let streams = info["streams"].as_array().unwrap();
    assert_eq!(streams.len(), 3);
    for stream in streams {
        let seconds = |key: &str| stream[key].as_str().unwrap().parse::<f64>().unwrap();
        assert!((seconds("duration") - 5.).abs() <= 1. / 30., "{stream}");
        assert!(seconds("start_time").abs() < 0.001, "{stream}");
    }
    assert_eq!(streams[0]["width"], WIDTH);
    assert_eq!(streams[0]["height"], HEIGHT);
    assert_eq!(streams[0]["avg_frame_rate"], "30/1");
    let decode = |stream: usize, args: &[&str]| {
        output(
            Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(path)
                .args(["-map", &format!("0:{stream}")])
                .args(args)
                .arg("pipe:1"),
        )
    };
    let video = decode(0, &["-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo"]);
    assert_eq!(video.len(), 150 * WIDTH * HEIGHT);
    let mut flashes = Vec::new();
    for (i, pixels) in video.chunks_exact(WIDTH * HEIGHT).enumerate() {
        if pixels[0] > 200 {
            assert!(pixels.iter().all(|&p| p > 200), "partial flash {i}");
            flashes.push(i);
        } else {
            for (y, row) in pixels.chunks_exact(WIDTH).enumerate() {
                let left = if y < HEIGHT / 2 { 32 } else { 96 };
                for (half, expected) in row.chunks_exact(WIDTH / 2).zip([left, left + 32]) {
                    assert!(
                        half.iter().all(|p| p.abs_diff(expected) < 16),
                        "crop frame {i}, row {y}"
                    );
                }
            }
        }
    }
    assert_eq!(
        flashes,
        (0..150).filter(|i| (6..12).contains(&(i % 30))).collect::<Vec<_>>()
    );
    let mut edges = Vec::new();
    for (track, name, hz) in [(1, "system sound", 440), (2, "microphone", 880)] {
        assert_eq!(streams[track]["tags"]["handler_name"], name);
        assert_eq!(streams[track]["sample_rate"], "48000");
        let pcm: Vec<_> = decode(track, &["-ac", "1", "-f", "f32le"])
            .chunks_exact(4)
            .map(|s| f32::from_le_bytes(s.try_into().unwrap()))
            .collect();
        assert!(pcm.len().abs_diff(240000) <= 1600);
        for (second, flash) in flashes.chunks_exact(6).enumerate() {
            let base = second * 48000;
            let samples = &pcm[base..pcm.len().min(base + 48000)];
            let audible = |v: &f32| v.abs() > 0.1;
            let onset = samples.iter().position(audible).unwrap();
            let end = samples.iter().rposition(audible).unwrap();
            edges.extend([base + onset, base + end]);
            assert!(
                (base + onset).abs_diff(flash[0] * 1600) <= 2400,
                "{name} onset {second}: {onset}"
            );
            assert!(
                (base + end).abs_diff((flash[5] + 1) * 1600) <= 2400,
                "{name} end {second}: {end}"
            );
            // Count positive crossings in the middle 100 ms of the flash.
            let cycles = samples[12000..16800]
                .windows(2)
                .filter(|s| s[0] <= 0. && s[1] > 0.)
                .count();
            assert!(cycles.abs_diff(hz / 10) <= 1, "{name}: {cycles} cycles");
        }
    }
    Decoded {
        crop: video[..WIDTH * HEIGHT].to_vec(),
        flashes,
        edges,
    }
}
