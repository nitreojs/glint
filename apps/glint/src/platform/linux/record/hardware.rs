use super::{Crop, encode};
use glint_core::config::{Config, LinuxEncoder};
use glint_core::record::pipeline::VideoConfig;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    let mut devices = Vec::new();
    if matches!(cfg.linux_encoder, Auto | Nvenc) {
        // CUDA_VISIBLE_DEVICES can renumber the visible GPUs into a dense prefix.
        let count = nodes("/dev", "nvidia").len().max(1);
        devices.extend((0..count as u32).map(Route::Nvenc));
    }
    if matches!(cfg.linux_encoder, Auto | Vaapi) {
        devices.extend(nodes("/dev/dri", "renderD").into_iter().map(Route::Vaapi));
    }
    negotiate(cfg.linux_encoder, &devices, |route| {
        probe(route, &video, &mut cancelled)
    })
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
        tempfile::NamedTempFile::new().map_err(|e| Fatal(format!("staging encoder probe: {e}")))?;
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
            _ => Fatal(format!("starting encoder probe: {e}")),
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
                Fatal(io::Error::last_os_error().to_string()),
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
                    Fatal("could not access encoder probe file".into()),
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
                Err(e) => Fatal(format!("waiting for encoder probe: {e}")),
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
fn noisy_probe_cannot_hide_a_storage_error() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "echo 'Error opening output files: Permission denied' >&2; head -c 32768 /dev/zero >&2; exit 1"]);
    assert!(matches!(
        run(
            &mut cmd,
            "/tmp/probe".as_ref(),
            Instant::now() + Duration::from_secs(2),
            &mut || false
        ),
        Err(Fatal(_))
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
fn probe_storage_failures_do_not_fall_back_like_device_refusals() {
    for (message, fatal) in [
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
        assert_eq!(matches!(refusal, Fatal(_)), fatal, "{message}: {refusal:?}");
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
