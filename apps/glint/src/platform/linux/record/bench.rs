use super::{Crop, Frame, encode::Encoder, hardware};
use crate::output::staged::create_staged_file;
use glint_core::config::{Config, LinuxEncoder};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const BARS: [[u8; 3]; 8] = [
    [255, 255, 255],
    [255, 255, 0],
    [0, 255, 255],
    [0, 255, 0],
    [255, 0, 255],
    [255, 0, 0],
    [0, 0, 255],
    [0, 0, 0],
];

fn image(crop: Crop, fps: u32, n: u32, at: Instant) -> Frame {
    let (w, h) = (crop.width as usize, crop.height as usize);
    let phase = 0x5eed + n as usize * 3;
    let mut row = vec![32; w * 4];
    for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
        if (x + phase) % 64 < 2 {
            pixel.fill(96);
        }
        pixel[3] = 255;
    }
    let mut bgra = row.repeat(h);
    for y in ((phase * 5) % 64..h).step_by(64) {
        bgra[y * w * 4..(y + 1) * w * 4].copy_from_slice(&[96, 96, 96, 255].repeat(w));
    }
    // Move a bitmap GLINT label across the grid.
    let left = phase % (w - 240);
    let top = 48 + phase % (h - 112);
    for (i, glyph) in [0x3e414951, 0x7f404040, 0x417f4100, 0x7f06187f, 0x01017f01]
        .iter()
        .enumerate()
    {
        for x in 0..4 {
            for y in 0..7 {
                if glyph & (1 << ((3 - x) * 8 + y)) != 0 {
                    for line in 0..8 {
                        let start = ((top + y * 8 + line) * w + left + i * 48 + x * 8) * 4;
                        bgra[start..start + 32].fill(255);
                    }
                }
            }
        }
    }
    // One row of 16px tiles: binary frame number, then RGB reference bars.
    for row in bgra.chunks_exact_mut(w * 4).take(16) {
        for (i, tile) in row.chunks_exact_mut(64).take(12).enumerate() {
            let v = if n & (1 << i) == 0 { 0 } else { 255 };
            tile.copy_from_slice(&[v, v, v, 255].repeat(16));
        }
        for (tile, [r, g, b]) in row[12 * 64..].chunks_exact_mut(64).zip(BARS) {
            tile.copy_from_slice(&[b, g, r, 255].repeat(16));
        }
    }
    Frame {
        width: crop.width,
        height: crop.height,
        bgra,
        fps,
        at,
    }
}

fn run(cmd: &mut Command) -> Vec<u8> {
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn decode(path: &Path, seek: Option<u32>, count: usize) -> Vec<u32> {
    let mut cmd = Command::new("timeout");
    cmd.args(["180", "ffmpeg", "-nostdin", "-v", "error", "-xerror"]);
    if let Some(second) = seek {
        cmd.args(["-ss", &second.to_string()]);
    }
    // Sample tile centers, not the lossy edges. Keep even a 5K trial small.
    let pixels = run(cmd.arg("-i").arg(path).args([
        "-vf",
        "crop=320:16:0:0,format=rgb24,scale=20:1:flags=neighbor",
        "-fps_mode",
        "passthrough",
        "-frames:v",
        &count.to_string(),
        "-pix_fmt",
        "rgb24",
        "-f",
        "rawvideo",
        "pipe:1",
    ]));
    assert_eq!(pixels.len(), count * 60);
    pixels
        .chunks_exact(60)
        .map(|row| {
            for (&actual, expected) in row[36..].iter().zip(BARS.into_iter().flatten()) {
                assert!(actual.abs_diff(expected) <= 35, "bad color bars: {:?}", &row[36..]);
            }
            let mut id = 0;
            for (i, tile) in row[..36].chunks_exact(3).enumerate() {
                let white = tile[0] > 128;
                assert!(tile.iter().all(|&v| v.abs_diff(if white { 255 } else { 0 }) < 40));
                id |= u32::from(white) << i;
            }
            id
        })
        .collect()
}

fn verify(path: &Path, crop: Crop, fps: u32, seconds: u32) -> u32 {
    let count = (fps * seconds) as usize;
    let probe = run(Command::new("timeout")
        .args([
            "60",
            "ffprobe",
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name,width,height,duration:packet=pts_time,flags",
            "-of",
            "json",
        ])
        .arg(path));
    let info: serde_json::Value = serde_json::from_slice(&probe).unwrap();
    let stream = &info["streams"][0];
    assert_eq!(stream["codec_name"], "h264");
    assert_eq!(stream["width"], crop.width);
    assert_eq!(stream["height"], crop.height);
    let duration: f64 = stream["duration"].as_str().unwrap().parse().unwrap();
    assert!((duration - seconds as f64).abs() <= 1.0 / fps as f64);
    let packets = info["packets"].as_array().unwrap();
    assert_eq!(packets.len(), count);
    let mut key = None;
    for (i, packet) in packets.iter().enumerate() {
        let pts: f64 = packet["pts_time"].as_str().unwrap().parse().unwrap();
        assert!((pts - i as f64 / fps as f64).abs() < 0.000001);
        if packet["flags"].as_str().unwrap().contains('K') {
            key = Some(i);
        }
        assert!(i - key.unwrap() < 2 * fps as usize);
    }
    let ids = decode(path, None, count);
    assert_eq!(ids[0], 0);
    let mut unique = 1;
    for (i, pair) in ids.windows(2).enumerate() {
        // Backpressure can only repeat the last image, never shift an update.
        if pair[1] != pair[0] {
            assert_eq!(pair[1] as usize, i + 1);
            unique += 1;
        }
    }
    for second in [seconds / 2, seconds - 1] {
        let start = (second * fps) as usize;
        assert_eq!(decode(path, Some(second), 2), ids[start..start + 2]);
    }
    unique
}

fn cpu_seconds() -> f64 {
    let mut total = 0.0;
    for who in [libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN] {
        let mut usage = std::mem::MaybeUninit::uninit();
        // SAFETY: getrusage initializes the supplied struct on success.
        let usage = unsafe {
            assert_eq!(libc::getrusage(who, usage.as_mut_ptr()), 0);
            usage.assume_init()
        };
        for time in [usage.ru_utime, usage.ru_stime] {
            total += time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
        }
    }
    total
}

fn field(path: &str, name: &str) -> u64 {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(name))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn trial(crop: Crop, cfg: &Config, route: hardware::Route, seconds: u32) -> (f64, bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trial.mp4");
    let staged = create_staged_file(path.clone()).unwrap();
    let fps = cfg.fps;
    let count = fps * seconds;
    let frame_bytes = u64::from(crop.width) * u64::from(crop.height) * 4;
    let cpu = cpu_seconds();
    let mut first = image(crop, fps, 0, Instant::now());
    let start = Instant::now();
    first.at = start;
    let mut enc = Encoder::with_route(&path, crop, first, cfg, &Default::default(), route).unwrap();
    let pid = fs::read_to_string("/proc/thread-self/children").unwrap();
    let pid: u32 = pid.trim().parse().unwrap();
    let io = format!("/proc/{pid}/io");
    let status = format!("/proc/{pid}/status");
    let mut peak = 0;
    let mut lag = Vec::new();
    let mut latency = Vec::new();
    let deadline = |n| start + Duration::from_secs_f64(n as f64 / fps as f64);
    for n in 1..=count {
        let at = deadline(n);
        let next = (n < count).then(|| image(crop, fps, n, at));
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        // RawVideo holds the latest image until the next timestamp. Sample
        // before pushing, so n-1 pictures are due at the pipe reader.
        let read = field(&io, "rchar:") / frame_bytes;
        let due = (start.elapsed().as_secs_f64() * fps as f64) as u64;
        lag.push(due.saturating_sub(1 + read));
        while latency.len() < read.min(count as u64) as usize {
            latency.push(deadline(latency.len() as u32).elapsed());
        }
        peak = peak.max(field(&status, "VmRSS:") + field("/proc/self/status", "VmRSS:"));
        if let Some(frame) = next {
            enc.push(frame).unwrap();
        }
    }
    let finish = Instant::now();
    assert_eq!(enc.finish(deadline(count)).unwrap(), u64::from(seconds) * 1000);
    let finalize = finish.elapsed();
    let cpu_pct = (cpu_seconds() - cpu) * 100.0 / start.elapsed().as_secs_f64();
    while latency.len() < count as usize {
        latency.push(deadline(latency.len() as u32).elapsed());
    }
    latency.sort_unstable();
    let p95 = latency[(latency.len() * 95).div_ceil(100) - 1];
    let window = lag.len() / 4;
    let median = |values: &mut [u64]| *values.select_nth_unstable(window / 2).1;
    let early = median(&mut lag[window..2 * window]);
    let late = median(&mut lag[3 * window..4 * window]);
    let unique = verify(&path, crop, fps, seconds);
    let drops = count - unique;
    let rate = unique as f64 / seconds as f64;
    let paced = finish.duration_since(deadline(count)) < Duration::from_secs_f64(1.0 / fps as f64);
    let realtime = drops * 100 < count && late <= early && paced;
    let bytes = staged.metadata().unwrap().len();
    eprintln!(
        "unique_fps={rate:.2} drops={drops} duplicates={drops} lag_frames={early}->{late} p95_ms={:.2} cpu_pct={cpu_pct:.1} peak_rss_kib={peak} bytes={bytes} finalize_ms={:.2} realtime={realtime}",
        p95.as_secs_f64() * 1000.,
        finalize.as_secs_f64() * 1000.
    );
    (rate, realtime)
}

// Ask CUDA in FFmpeg's environment: CUDA_VISIBLE_DEVICES can reorder ordinals.
fn cuda_pci_id(ordinal: u32) -> Option<String> {
    let ordinal = i32::try_from(ordinal).ok()?;
    let mut pci = [0u8; 32];
    // SAFETY: use the CUDA driver ABI only for resolved symbols while libcuda is open.
    let ok = unsafe {
        let lib = libc::dlopen(c"libcuda.so.1".as_ptr(), libc::RTLD_LAZY);
        if lib.is_null() {
            return None;
        }
        let init = libc::dlsym(lib, c"cuInit".as_ptr());
        let get = libc::dlsym(lib, c"cuDeviceGet".as_ptr());
        let bus = libc::dlsym(lib, c"cuDeviceGetPCIBusId".as_ptr());
        let ok = if init.is_null() || get.is_null() || bus.is_null() {
            false
        } else {
            let init: unsafe extern "C" fn(u32) -> i32 = std::mem::transmute(init);
            let get: unsafe extern "C" fn(*mut i32, i32) -> i32 = std::mem::transmute(get);
            let bus: unsafe extern "C" fn(*mut libc::c_char, i32, i32) -> i32 = std::mem::transmute(bus);
            let mut device = 0;
            init(0) == 0
                && get(&mut device, ordinal) == 0
                && bus(pci.as_mut_ptr().cast(), pci.len() as i32, device) == 0
        };
        libc::dlclose(lib);
        ok
    };
    ok.then_some(())?;
    let id = std::ffi::CStr::from_bytes_until_nul(&pci).ok()?.to_str().ok()?;
    Some(id.to_owned())
}

#[test]
#[ignore = "paced Linux recording matrix; see README"]
fn encoder_matrix() {
    let smoke = std::env::var("GLINT_BENCH_SMOKE").as_deref() == Ok("1");
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    assert!(smoke || build == "release", "run the full benchmark with --release");
    let revision = run(Command::new("git").args(["describe", "--always", "--dirty"]));
    let version = run(Command::new("ffmpeg").arg("-version"));
    eprintln!(
        "revision={} build={build} smoke={smoke} {}",
        String::from_utf8_lossy(&revision).trim(),
        String::from_utf8_lossy(&version).lines().next().unwrap()
    );
    if let Ok(version) = fs::read_to_string("/proc/sys/kernel/osrelease") {
        eprintln!("kernel={}", version.trim());
    }
    if let Ok(version) = fs::read_to_string("/sys/module/nvidia/version") {
        eprintln!("nvidia_driver={}", version.trim());
    }
    for entry in fs::read_dir("/sys/class/drm").into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with("renderD") {
            let device = entry.path().join("device");
            let driver = fs::canonicalize(device.join("driver")).unwrap_or_default();
            let version = fs::read_to_string(device.join("driver/module/version")).unwrap_or_default();
            eprintln!(
                "adapter={:?} pci={:?} driver={} version={}",
                entry.file_name(),
                fs::canonicalize(device).ok(),
                driver.display(),
                version.trim()
            );
        }
    }
    let sizes: &[_] = if smoke {
        &[(640, 360)]
    } else {
        &[(1920, 1080), (3840, 2160), (5120, 2160)]
    };
    let rates: &[_] = if smoke { &[30] } else { &[30, 60] };
    let (warmup, seconds, trials) = if smoke { (1, 3, 1) } else { (5, 30, 3) };
    for &(width, height) in sizes {
        let crop = Crop {
            x: 0,
            y: 0,
            width,
            height,
        };
        for &fps in rates {
            for requested in [LinuxEncoder::Software, LinuxEncoder::Nvenc, LinuxEncoder::Vaapi] {
                let cfg = Config {
                    linux_encoder: requested,
                    fps,
                    quality: 22,
                    effort: 50,
                    ..Config::default()
                };
                let route = hardware::select(crop, &cfg, || false).unwrap();
                eprintln!("{width}x{height} fps={fps} quality=22 effort=50 requested={requested:?} actual={route:?}");
                if route.family() != requested {
                    assert_eq!(route.family(), LinuxEncoder::Software);
                    eprintln!("skipped: unavailable");
                    continue;
                }
                if let hardware::Route::Nvenc(ordinal) = route {
                    let pci = cuda_pci_id(ordinal);
                    eprintln!("cuda_ordinal={ordinal} pci={}", pci.as_deref().unwrap_or("unknown"));
                }
                eprint!("warmup_s={warmup} ");
                trial(crop, &cfg, route, warmup);
                let mut results = Vec::new();
                for i in 1..=trials {
                    eprint!("trial={i} seconds={seconds} ");
                    results.push(trial(crop, &cfg, route, seconds));
                }
                results.sort_by(|a, b| a.0.total_cmp(&b.0));
                eprintln!(
                    "median_unique_fps={:.2} realtime={}",
                    results[trials / 2].0,
                    results.iter().all(|r| r.1)
                );
            }
        }
    }
}
