use super::{Crop, encode};
use glint_core::config::{Config, LinuxEncoder};
use glint_core::record::pipeline::VideoConfig;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Route {
    Software,
    Nvenc(u32), // CUDA ordinal, not the DRM card index
    Vaapi(u32), // DRM render node minor
}

impl Route {
    pub(super) fn family(self) -> LinuxEncoder {
        match self {
            Self::Software => LinuxEncoder::Software,
            Self::Nvenc(_) => LinuxEncoder::Nvenc,
            Self::Vaapi(_) => LinuxEncoder::Vaapi,
        }
    }

    pub(super) fn command(self) -> Command {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-nostdin", "-v", "error", "-xerror", "-y"]);
        match self {
            Self::Software => (),
            Self::Nvenc(index) => {
                cmd.args([
                    "-init_hw_device",
                    &format!("cuda=gpu:{index}"),
                    "-filter_hw_device",
                    "gpu",
                ]);
            }
            Self::Vaapi(minor) => {
                cmd.args(["-vaapi_device", &format!("/dev/dri/renderD{minor}")]);
            }
        }
        cmd
    }

    // Both the disposable BGRA probe and the real stream use this exact conversion and encoder.
    pub(super) fn output(self, cmd: &mut Command, video: &VideoConfig) {
        let convert = "scale=out_color_matrix=bt709:out_range=tv,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=limited";
        if self == Self::Software {
            cmd.args(["-vf", convert, "-pix_fmt", "yuv420p"]);
        } else {
            cmd.args(["-vf", &format!("{convert},format=nv12,hwupload")]);
        }
        cmd.args([
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
        ]);
        match self {
            Self::Software => cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
            ]),
            Self::Nvenc(_) => {
                let preset = 1 + video.effort.min(100) * 6 / 100;
                cmd.args([
                    "-c:v",
                    "h264_nvenc",
                    "-preset",
                    &format!("p{preset}"),
                    "-tune",
                    "ll",
                    "-rc",
                    "constqp",
                ])
            }
            Self::Vaapi(_) => cmd.args(["-c:v", "h264_vaapi", "-rc_mode", "CQP"]),
        };
        cmd.args([
            "-qp",
            &video.qp.to_string(),
            "-bf",
            "0",
            "-g",
            &(video.keyframe_secs * video.fps).to_string(),
            "-f",
            "mp4",
        ]);
    }
}

#[derive(Debug)]
pub(super) enum Refusal {
    Unsupported(&'static str),
    // Reserved for cancellation, never for a disposable probe's I/O errors.
    Fatal(String),
}

use Refusal::{Fatal, Unsupported};

pub(super) fn negotiate(
    preference: LinuxEncoder,
    devices: &[Route],
    mut probe: impl FnMut(Route) -> Result<(), Refusal>,
) -> Result<Route, String> {
    let mut reason = None;
    let mut selected = Route::Software;
    for &route in devices {
        if preference != LinuxEncoder::Auto && preference != route.family() {
            continue;
        }
        match probe(route) {
            Ok(()) => {
                selected = route;
                reason = None;
                break;
            }
            Err(Unsupported(why)) => reason = Some(why),
            Err(Fatal(error)) => return Err(error),
        }
    }
    if selected == Route::Software && preference != LinuxEncoder::Software {
        reason.get_or_insert("no render device");
    }
    match reason {
        Some(why) => {
            eprintln!("recording encoder: {selected:?} (requested {preference:?}, fallback: {why})")
        }
        None => eprintln!("recording encoder: {selected:?}"),
    }
    Ok(selected)
}

fn nodes(dir: &str, prefix: &str) -> Vec<u32> {
    let mut ids: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .ok()?
                .file_name()
                .to_str()?
                .strip_prefix(prefix)?
                .parse()
                .ok()
        })
        .collect();
    ids.sort_unstable();
    ids
}

pub(super) fn select(
    crop: Crop,
    cfg: &Config,
    cancelled: impl FnMut() -> bool,
) -> Result<Route, String> {
    select_at_rate(crop, cfg, 0, cancelled)
}

pub(super) fn select_at_rate(
    crop: Crop,
    cfg: &Config,
    source: u32,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Route, String> {
    use LinuxEncoder::{Auto, Nvenc, Vaapi};
    if cancelled() {
        return Err("recording cancelled".into());
    }
    let video = encode::video_config(crop, cfg, encode::rate(cfg, source))?;
    if cfg.linux_encoder == LinuxEncoder::Software {
        invalidate();
        return Ok(Route::Software);
    }
    let mut devices = Vec::new();
    if matches!(cfg.linux_encoder, Auto | Nvenc) {
        // CUDA_VISIBLE_DEVICES can renumber the visible GPUs into a dense prefix.
        let count = nodes("/dev", "nvidia").len().max(1);
        devices.extend((0..count as u32).map(Route::Nvenc));
    }
    if matches!(cfg.linux_encoder, Auto | Vaapi) {
        devices.extend(nodes("/dev/dri", "renderD").into_iter().map(Route::Vaapi));
    }
    select_cached(cfg.linux_encoder, &devices, &video, |route| {
        probe(route, &video, &mut cancelled)
    })
}

// The tray spawns a new --record process each time. Share a small session file
// so full-screen and region probes can coexist without a permanent size history.
const CACHE_ENTRIES: usize = 4;
const ENTRY_BYTES: usize = 256;

fn cache_path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let meta = dir.symlink_metadata().ok()?;
    // SAFETY: geteuid has no preconditions.
    if !dir.is_absolute()
        || !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o777 != 0o700
    {
        return None;
    }
    let mut session = DefaultHasher::new();
    #[cfg(test)]
    "test".hash(&mut session);
    for name in ["XDG_SESSION_ID", "WAYLAND_DISPLAY", "DISPLAY"] {
        std::env::var_os(name).hash(&mut session);
    }
    Some(dir.join(format!("glint-encoder-{:016x}", session.finish())))
}

/// Clear all session entries after encoder startup or stream failure.
pub(super) fn invalidate() {
    if let Some(path) = cache_path() {
        let _ = fs::remove_file(path);
    }
}

fn select_cached(
    preference: LinuxEncoder,
    devices: &[Route],
    video: &VideoConfig,
    probe: impl FnMut(Route) -> Result<(), Refusal>,
) -> Result<Route, String> {
    let Some(path) = cache_path() else {
        return negotiate(preference, devices, probe);
    };
    let mut key = DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut key);
    devices.hash(&mut key);
    std::env::var_os("CUDA_VISIBLE_DEVICES").hash(&mut key);
    let key = format!(
        "v1 {:016x} {preference:?} {} {} {} {} {} {}",
        key.finish(),
        video.width,
        video.height,
        video.fps,
        video.qp,
        video.effort,
        video.keyframe_secs
    );
    let entry = |route: Route| format!("{key} {route:?}\n");
    let mut saved = String::new();
    let limit = CACHE_ENTRIES * ENTRY_BYTES;
    let saved = if let Ok(file) = fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path)
        && let Ok(meta) = file.metadata()
        && meta.is_file() && meta.mode() & 0o777 == 0o600 && meta.nlink() == 1
        // SAFETY: geteuid has no preconditions.
        && meta.uid() == unsafe { libc::geteuid() }
        && file.take(limit as u64 + 1).read_to_string(&mut saved).is_ok()
        && saved.len() <= limit && saved.ends_with('\n')
        && saved.lines().count() <= CACHE_ENTRIES
        && saved.split_inclusive('\n').all(|line| line.len() <= ENTRY_BYTES)
    {
        saved.as_str()
    } else {
        ""
    };
    let entries = saved.split_inclusive('\n');
    let route = if let Some(&route) = devices.iter().find(|&&route| {
        let candidate = entry(route);
        entries.clone().any(|line| line == candidate)
    }) {
        eprintln!("recording encoder: {route:?} (session cache)");
        route
    } else {
        negotiate(preference, devices, probe)?
    };
    if route == Route::Software {
        return Ok(route);
    }
    let first = entry(route);
    if !saved.starts_with(&first) && first.len() <= ENTRY_BYTES
        && let Some(dir) = path.parent()
        && let Ok(mut file) = tempfile::NamedTempFile::new_in(dir)
    {
        let mut updated = first.clone();
        updated.extend(entries.filter(|&line| line != first).take(CACHE_ENTRIES - 1));
        if file.write_all(updated.as_bytes()).is_ok() {
            let _ = file.persist(path);
        }
    }
    Ok(route)
}

fn probe(
    route: Route,
    video: &VideoConfig,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), Refusal> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let (w, h, fps) = (video.width, video.height, video.fps);
    if u64::from(w) * u64::from(h) > 4096 * 4096 {
        return Err(Unsupported("frame exceeds hardware probe budget"));
    }
    let file =
        tempfile::NamedTempFile::new().map_err(|_| Unsupported("could not stage encoder probe"))?;
    let mut cmd = route.command();
    cmd.args([
        "-filter_threads",
        "2",
        "-f",
        "lavfi",
        "-i",
        &format!("color=red:s={w}x{h}:r={fps},format=bgra"),
        "-frames:v",
        "2",
    ]);
    route.output(&mut cmd, video);
    let mut execute = |cmd: &mut Command| run(cmd, file.path(), deadline, cancelled);
    execute(cmd.arg(file.path()))?;

    let info = execute(Command::new("ffprobe").args(["-v", "error", "-show_entries",
        "stream=codec_name,width,height,pix_fmt,color_range,color_space,color_transfer,color_primaries,field_order,has_b_frames,avg_frame_rate:packet=flags",
        "-of", "default=nw=1"]).arg(file.path()))?;
    let info = String::from_utf8_lossy(&info);
    let mut packets = info.lines().filter(|s| s.starts_with("flags="));
    if !packets.next().is_some_and(|s| s.starts_with("flags=K")) || packets.count() != 1 {
        return Err(Unsupported("missing keyframe or incomplete flush"));
    }
    for field in [
        "codec_name=h264",
        "pix_fmt=yuv420p",
        "color_range=tv",
        "color_space=bt709",
        "color_transfer=bt709",
        "color_primaries=bt709",
        "field_order=progressive",
        "has_b_frames=0",
        &format!("width={w}"),
        &format!("height={h}"),
        &format!("avg_frame_rate={fps}/1"),
    ] {
        if !info.lines().any(|line| line == field) {
            return Err(Unsupported("unexpected H.264 stream format"));
        }
    }
    let pixels = execute(
        Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-threads", "1", "-i"])
            .arg(file.path())
            .args([
                "-vf", "crop=2:2", "-pix_fmt", "yuv420p", "-f", "rawvideo", "pipe:1",
            ]),
    )?;
    // Limited BT.709 red: Y=63, Cb=102, Cr=240. Check both the IDR and its successor.
    if pixels.len() != 12
        || pixels
            .iter()
            .zip([63, 63, 63, 63, 102, 240].iter().cycle())
            .any(|(&a, &b)| a.abs_diff(b) > 12)
    {
        return Err(Unsupported("incorrect decoded colors"));
    }
    Ok(())
}

fn drain(pipe: &mut impl Read, bytes: &mut Vec<u8>) -> io::Result<bool> {
    // One bounded read per turn, even if a driver never stops logging.
    let mut buf = [0; 8192];
    match pipe.read(&mut buf) {
        Ok(0) => Ok(true),
        Ok(n) => {
            bytes.extend_from_slice(&buf[..n]);
            Ok(false)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

fn storage_failure(errors: &[u8], path: &std::path::Path) -> bool {
    let path = path.to_string_lossy();
    String::from_utf8_lossy(errors).lines().any(|line| {
        let file = line.contains(path.as_ref());
        let line = line.to_ascii_lowercase();
        // FFmpeg also prints a generic "opening output files" summary for encoder failures.
        let output = line.contains("opening output") || line.contains("open output");
        let io = line.contains("input/output error") || line.contains("i/o error");
        // Device initialization can end with an untagged EIO from global option parsing.
        // Require evidence of file I/O, not merely the absence of a device name.
        let file_io = file
            || output
            || line.contains("closing file")
            || line.contains("writing trailer")
            || line.contains("muxing a packet")
            || line.starts_with("[out#");
        line.contains("no space left")
            || line.contains("disk quota")
            || line.contains("read-only file system")
            || line.contains("error writing")
            || ((file || output)
                && [
                    "permission denied",
                    "no such file",
                    "operation not permitted",
                    "is a directory",
                    "file too large",
                ]
                .iter()
                .any(|s| line.contains(s)))
            || (io && file_io)
    })
}

fn run(
    cmd: &mut Command,
    path: &std::path::Path,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Vec<u8>, Refusal> {
    if cancelled() {
        return Err(Fatal("recording cancelled".into()));
    }
    let mut child = cmd
        .env("LC_ALL", "C")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => {
                Unsupported("probe executable unavailable")
            }
            _ => Unsupported("could not start encoder probe"),
        })?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let stop = |child: &mut std::process::Child, failure| {
        // SAFETY: we never reap the private group leader while a descendant holds a pipe.
        unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        let _ = child.wait();
        failure
    };
    for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
        // SAFETY: both descriptors are live, freshly created read ends of anonymous pipes.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
            return Err(stop(
                &mut child,
                Unsupported("could not configure encoder probe pipes"),
            ));
        }
    }
    let status = loop {
        let failure = if cancelled() {
            Fatal("recording cancelled".into())
        } else if Instant::now() >= deadline {
            Unsupported("hardware probe timed out")
        } else {
            let eof = drain(&mut stdout, &mut output)
                .and_then(|out| drain(&mut stderr, &mut errors).map(|err| out && err));
            if storage_failure(&errors, path) {
                return Err(stop(
                    &mut child,
                    Unsupported("could not access encoder probe file"),
                ));
            }
            // Keep enough overlap for diagnostics split across reads.
            errors.drain(..errors.len().saturating_sub(8192));
            output.truncate(4096);
            match eof.and_then(|done| if done { child.try_wait() } else { Ok(None) }) {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    std::thread::sleep(
                        Duration::from_millis(10)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                    continue;
                }
                Err(_) => Unsupported("could not read or wait for encoder probe"),
            }
        };
        return Err(stop(&mut child, failure));
    };
    if status.success() {
        return Ok(output);
    }
    let error = String::from_utf8_lossy(&errors);
    Err(Unsupported(if error.contains("Permission denied") {
        "device access denied"
    } else if error.contains("does not support encoding at size") {
        "unsupported frame size"
    } else {
        "device or encoder failed synthetic encode/decode"
    }))
}

#[test]
fn encoder_cache_across_processes() {
    use LinuxEncoder::{Auto, Nvenc};
    use std::os::unix::fs::PermissionsExt;
    let Ok(step) = std::env::var("GLINT_TEST_ENCODER_CACHE") else {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        for step in ["seed", "region", "reuse", "private"] {
            if step == "private" {
                fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
            }
            let result = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "platform::linux::record::hardware::encoder_cache_across_processes"])
                .env("GLINT_TEST_ENCODER_CACHE", step)
                .env("XDG_RUNTIME_DIR", dir.path())
                .env("TMPDIR", dir.path().join("missing"))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(
                result.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "{step}: {stdout}{}", String::from_utf8_lossy(&result.stderr)
            );
        }
        return;
    };
    if step == "private" {
        assert!(cache_path().is_none());
        return;
    }
    let path = cache_path().unwrap();
    let devices = [Route::Nvenc(0), Route::Vaapi(128)];
    let crop = super::fixture_frame(Instant::now()).full();
    let cfg = Config {
        linux_encoder: Nvenc,
        ..Default::default()
    };
    let mut video = encode::video_config(crop, &cfg, 30).unwrap();
    if step == "seed" {
        assert_eq!(select(crop, &cfg, || false).unwrap(), Route::Software);
        assert!(!path.exists());
        let route = select_cached(Auto, &devices, &video, |route| {
            if route == devices[0] {
                Err(Unsupported("unavailable"))
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(route, devices[1]);
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        return;
    }
    let mut region = encode::video_config(crop, &cfg, 30).unwrap();
    region.width /= 2;
    if step == "region" {
        let route = select_cached(Auto, &devices, &region, |_| Ok(())).unwrap();
        assert_eq!(route, devices[0]);
        return;
    }
    let saved = fs::read(&path).unwrap();
    let changed = &devices[1..];
    let fallback = select_cached(Auto, changed, &video, |_| Err(Unsupported("busy"))).unwrap();
    assert_eq!(fallback, Route::Software);
    let cancelled = select_cached(Auto, changed, &video, |_| Err(Fatal("cancelled".into())));
    assert_eq!(cancelled.unwrap_err(), "cancelled");
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(
        select_cached(Auto, &devices, &video, |_| panic!("re-probed full screen")).unwrap(),
        devices[1]
    );
    assert_eq!(
        select_cached(Auto, &devices, &region, |_| panic!("re-probed region")).unwrap(),
        devices[0]
    );
    let miss = |preference, video: &VideoConfig| {
        let mut probed = false;
        select_cached(preference, &devices, video, |_| {
            probed = true;
            Ok(())
        })
        .unwrap();
        assert!(probed);
    };
    let full = encode::video_config(crop, &cfg, 30).unwrap();
    let reuse_full = || {
        assert_eq!(
            select_cached(Auto, &devices, &full, |_| panic!("evicted full screen")).unwrap(),
            devices[1]
        );
    };
    reuse_full();
    miss(Nvenc, &video);
    reuse_full();
    video.width += 2;
    miss(Nvenc, &video);
    reuse_full();
    video.height += 2;
    miss(Nvenc, &video);
    assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), CACHE_ENTRIES);
    reuse_full();
    miss(Auto, &region);
    video.fps = 60.0;
    miss(Nvenc, &video);
    video.qp += 1;
    miss(Nvenc, &video);
    video.effort += 1;
    miss(Nvenc, &video);
    invalidate();
    assert!(!path.exists());
    miss(Nvenc, &video);
    let mut oversized = fs::read(&path).unwrap();
    oversized.resize(CACHE_ENTRIES * ENTRY_BYTES + 1, b'\n');
    fs::write(&path, oversized).unwrap();
    miss(Nvenc, &video);
    assert!(path.metadata().unwrap().len() <= ENTRY_BYTES as u64);
    let target = path.with_extension("target");
    fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    miss(Nvenc, &video);
    assert!(target.exists());
}

#[test]
fn noisy_probe_storage_error_is_unsupported() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "echo 'Error opening output files: Permission denied' >&2; head -c 32768 /dev/zero >&2; exit 1"]);
    assert!(matches!(
        run(
            &mut cmd,
            "/tmp/probe".as_ref(),
            Instant::now() + Duration::from_secs(2),
            &mut || false
        ),
        Err(Unsupported(_))
    ));
}

#[test]
fn inherited_probe_pipes_still_observe_timeout_and_cancel() {
    for cancel in [false, true] {
        let start = Instant::now();
        let mut cmd = Command::new("sh");
        let pid = tempfile::NamedTempFile::new().unwrap();
        cmd.args([
            "-c",
            "sleep 2 & echo $! > \"$2\"; exit \"$1\"",
            "probe",
            if cancel { "1" } else { "0" },
        ])
        .arg(pid.path());
        let result = run(
            &mut cmd,
            "/tmp/probe".as_ref(),
            start + Duration::from_millis(500),
            &mut || cancel && start.elapsed() >= Duration::from_millis(100),
        );
        if cancel {
            assert!(matches!(result, Err(Fatal(ref why)) if why == "recording cancelled"));
        } else {
            assert!(matches!(
                result,
                Err(Unsupported("hardware probe timed out"))
            ));
        }
        assert!(start.elapsed() < Duration::from_secs(1));
        let id = std::fs::read_to_string(pid.path())
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        // An orphan may remain a zombie until the system reaper collects it.
        while let Ok(stat) = std::fs::read_to_string(format!("/proc/{id}/stat")) {
            if stat.contains(") Z ") {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "probe descendant still running"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn probe_storage_and_device_failures_are_both_unsupported() {
    for (message, storage) in [
        ("/tmp/probe: Read-only file system", true),
        ("/tmp/probe: Input/output error", true),
        (
            "Error opening output file /tmp/probe: Permission denied",
            true,
        ),
        ("/tmp/probe: Permission denied", true),
        ("No space left on device", true),
        ("Disk quota exceeded", true),
        ("/dev/dri/renderD128: Permission denied", false),
        (
            "[h264_nvenc] Error while opening encoder: Input/output error",
            false,
        ),
        ("Error opening output files: Invalid argument", false),
        (
            "Unknown encoder 'h264_nvenc'\n\
             Error selecting an encoder\n\
             Error opening output file /tmp/probe.\n\
             Error opening output files: Encoder not found",
            false,
        ),
        ("Error closing file: Input/output error", true),
        (
            "[h264_nvenc] Provided device doesn't support required NVENC features\n\
             [out#0/mp4] Nothing was written into output file, because at least one of its streams received no packets.",
            false,
        ),
        (
            "[h264_vaapi] Hardware does not support encoding at size 5120x2160 (constraints: width 128-4096 height 128-4096).",
            false,
        ),
        (
            "Device creation failed: -5.\n\
             Failed to set value '/dev/dri/renderD128' for option 'vaapi_device': Input/output error\n\
             Error parsing global options: Input/output error",
            false,
        ),
    ] {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo \"$0\" >&2; exit 1", message, "/tmp/probe"]);
        let refusal = run(
            &mut cmd,
            "/tmp/probe".as_ref(),
            Instant::now() + Duration::from_secs(2),
            &mut || false,
        )
        .unwrap_err();
        assert!(matches!(refusal, Unsupported(_)), "{message}: {refusal:?}");
        assert_eq!(
            matches!(refusal, Unsupported("could not access encoder probe file")),
            storage,
            "{message}"
        );
    }
}

#[test]
fn stalled_probe_is_reaped_on_timeout_or_cancel() {
    let start = Instant::now();
    let mut sleep = Command::new("sleep");
    sleep.arg("30");
    assert!(matches!(
        run(
            &mut sleep,
            "/tmp/probe".as_ref(),
            start + Duration::from_millis(20),
            &mut || false
        ),
        Err(Unsupported("hardware probe timed out"))
    ));
    let mut calls = 0;
    assert!(matches!(
        run(
            &mut sleep,
            "/tmp/probe".as_ref(),
            start + Duration::from_secs(5),
            &mut || {
                calls += 1;
                calls > 1
            }
        ),
        Err(Fatal(_))
    ));
    assert!(start.elapsed() < Duration::from_secs(5));
}
