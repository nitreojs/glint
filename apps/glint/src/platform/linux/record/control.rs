//! One request per connection, delimited by a write shutdown. Final replies
//! double as receipts: 32 ASCII hex digits, one outcome byte, then raw path
//! bytes or a UTF-8 error. Paths need not be UTF-8 or single-line.
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, fs};

use crate::platform::RecordingSession;
use crate::session::{Command, Effect};

type Session = crate::session::State<(), (), (), (), (), ()>;

const SOCKET: &str = "glint-record.sock";
const RECEIPT: &str = "glint-record.result";
const LIMIT: usize = 16384;
const CONTROL: Duration = Duration::from_millis(500);
const FINALIZE: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(30)
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    pub path: PathBuf,
    pub audio_lost: bool,
}

type Outcome = Result<Option<Saved>, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Selecting,
    Starting,
    Recording,
    Paused,
    Saving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Stop,
    Cancel,
}

enum Toggle {
    Indicator,
    Remote(UnixStream),
}

struct State {
    phase: Session,
    request: Option<Request>,
    toggle: Option<Toggle>,
    paused_at: Option<Instant>,
    paused_for: Duration,
    waiters: Vec<UnixStream>,
}

impl State {
    fn status(&self) -> Option<Phase> {
        match self.phase {
            Session::Selecting(()) => Some(Phase::Selecting),
            Session::Starting(()) => Some(Phase::Starting),
            Session::Recording(()) if self.paused_at.is_some() => Some(Phase::Paused),
            Session::Recording(()) => Some(Phase::Recording),
            Session::Saving(()) => Some(Phase::Saving),
            Session::Idle | Session::Editing(()) | Session::Countdown(()) => None,
        }
    }

    fn can_toggle(&self, pause: bool) -> bool {
        self.request.is_none()
            && self.toggle.is_none()
            && self.paused_at.is_none() == pause
            && matches!(
                self.phase.effect(Command::Pause, false),
                Some(Effect::TogglePause)
            )
    }

    fn stop(&mut self) {
        if matches!(self.phase, Session::Idle | Session::Saving(())) || self.request.is_some() {
            return;
        }
        self.toggle = None;
        self.request = Some(if self.phase.is_recording() {
            Request::Stop
        } else {
            Request::Cancel
        });
    }
}

#[derive(Clone)]
pub(crate) struct Handle(Arc<Mutex<State>>);

impl Handle {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn request(&self) -> Option<Request> {
        self.state().request
    }

    pub(super) fn toggle(&self, pause: bool) {
        let mut state = self.state();
        if state.can_toggle(pause) {
            state.toggle = Some(Toggle::Indicator);
        }
    }

    pub(super) fn indicator(&self, start: Instant, now: Instant) -> (Duration, bool, bool) {
        let state = self.state();
        let elapsed = state
            .paused_at
            .unwrap_or(now)
            .saturating_duration_since(start);
        let paused = state.paused_at.is_some();
        (
            elapsed.saturating_sub(state.paused_for),
            paused,
            state.can_toggle(!paused),
        )
    }
}

impl RecordingSession for Handle {
    fn stop(&self) {
        self.state().stop();
    }
}

pub(crate) struct Owner {
    dir: PathBuf,
    id: String,
    handle: Handle,
    worker: Option<JoinHandle<()>>,
}

impl Owner {
    /// The caller must hold screenshot.lock from before bind through drop.
    pub(crate) fn bind() -> Result<Self, String> {
        Self::listen(runtime()?).map_err(|e| format!("couldn't start recording controls: {e}"))
    }

    fn listen(dir: PathBuf) -> io::Result<Self> {
        let mut bytes = [0; 16];
        fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let id = format!("{:032x}", u128::from_ne_bytes(bytes));
        let path = dir.join(SOCKET);
        if let Ok(meta) = path.symlink_metadata()
            && meta.file_type().is_socket()
            && meta.uid() == uid()
            && connect(&path).is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
        {
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        let mut owner = Self {
            dir,
            id: id.clone(),
            worker: None,
            handle: Handle(Arc::new(Mutex::new(State {
                phase: Session::Selecting(()),
                request: None,
                toggle: None,
                paused_at: None,
                paused_for: Duration::ZERO,
                waiters: Vec::new(),
            }))),
        };
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let handle = owner.handle();
        owner.worker = Some(thread::Builder::new().name("record-control".into()).spawn(
            move || {
                while !matches!(handle.state().phase, Session::Idle) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = serve(stream, &id, &handle);
                        }
                        Err(_) => thread::park_timeout(Duration::from_millis(20)),
                    }
                }
            },
        )?);
        Ok(owner)
    }

    pub(crate) fn handle(&self) -> Handle {
        self.handle.clone()
    }

    pub(crate) fn request(&self) -> Option<Request> {
        self.handle.request()
    }

    /// Remains pending through the fresh-frame wait unless stop/cancel wins.
    pub(crate) fn toggle_requested(&self) -> bool {
        self.handle.state().toggle.is_some()
    }

    pub(crate) fn toggled(
        &self,
        paused: bool,
        at: Instant,
        apply: impl FnOnce() -> Result<(), String>,
    ) -> Result<bool, String> {
        let mut state = self.handle.state();
        let Some(toggle) = state.toggle.take() else {
            return Ok(false);
        };
        apply()?;
        if paused {
            state.paused_at = Some(at);
        } else if let Some(start) = state.paused_at.take() {
            state.paused_for += at.saturating_duration_since(start);
        }
        drop(state);
        if let Toggle::Remote(mut stream) = toggle {
            let _ = stream.write_all(if paused { b"paused" } else { b"recording" });
        }
        Ok(true)
    }

    fn advance(&self, phase: Session) -> bool {
        let mut state = self.handle.state();
        if matches!(state.phase, Session::Idle | Session::Saving(()))
            || state.request == Some(Request::Cancel)
        {
            return false;
        }
        state.toggle = None;
        state.phase = phase;
        true
    }

    pub(crate) fn starting(&self) -> bool {
        self.advance(Session::Starting(()))
    }
    pub(crate) fn recording(&self) -> bool {
        self.advance(Session::Recording(()))
    }
    pub(crate) fn saving(&self) -> bool {
        self.advance(Session::Saving(()))
    }

    pub(crate) fn finish(&self, outcome: &Outcome) {
        let mut state = self.handle.state();
        if matches!(state.phase, Session::Idle) {
            return;
        }
        let reply = encode(&self.id, outcome);
        if let Err(e) = persist(&self.dir, &reply) {
            eprintln!("couldn't save recording receipt: {e}");
        }
        state.phase = Session::Idle;
        state.toggle = None;
        let waiters = std::mem::take(&mut state.waiters);
        drop(state);
        for mut waiter in waiters {
            let _ = waiter.write_all(&reply);
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let mut state = self.handle.state();
        state.phase = Session::Idle;
        state.toggle = None;
        state.waiters.clear();
        drop(state);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
        let _ = fs::remove_file(self.dir.join(SOCKET));
    }
}

fn uid() -> libc::uid_t {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

fn runtime() -> Result<PathBuf, String> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or("missing XDG_RUNTIME_DIR")?;
    let meta = dir
        .symlink_metadata()
        .map_err(|e| format!("invalid XDG_RUNTIME_DIR: {e}"))?;
    if !dir.is_absolute() || !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o777 != 0o700 {
        return Err("expected a private XDG_RUNTIME_DIR".into());
    }
    Ok(dir)
}

fn check_peer(stream: &UnixStream) -> io::Result<()> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the live socket and writable buffer match SO_PEERCRED's ABI.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if rc != 0 || len as usize != size_of::<libc::ucred>() || cred.uid != uid() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    stream.set_write_timeout(Some(CONTROL))
}

// UnixStream::connect can block indefinitely on a full listener backlog.
fn connect(path: &Path) -> io::Result<UnixStream> {
    let mut addr = libc::sockaddr_un {
        sun_family: libc::AF_UNIX as _,
        sun_path: [0; 108],
    };
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= addr.sun_path.len() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (dst, src) in addr.sun_path.iter_mut().zip(bytes) {
        *dst = *src as _;
    }
    // SAFETY: socket returns a fresh descriptor; transfer it exactly once.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a valid, exclusively owned Unix stream socket.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    // SAFETY: addr is initialized and NUL terminated, and fd is still open.
    if unsafe { libc::connect(fd, (&raw const addr).cast(), size_of_val(&addr) as _) } != 0 {
        return Err(io::Error::last_os_error());
    }
    stream.set_nonblocking(false)?;
    check_peer(&stream)?;
    Ok(stream)
}

fn receive(mut stream: &UnixStream, max: usize, timeout: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut data = Vec::new();
    let mut buf = [0; 1024];
    while data.len() <= max {
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(io::ErrorKind::TimedOut)?;
        stream.set_read_timeout(Some(left))?;
        let count = stream.read(&mut buf)?;
        if count == 0 {
            return Ok(data);
        }
        data.extend_from_slice(&buf[..count]);
    }
    Err(io::ErrorKind::InvalidData.into())
}

fn serve(mut stream: UnixStream, id: &str, handle: &Handle) -> io::Result<()> {
    check_peer(&stream)?;
    let command = receive(&stream, 33, CONTROL)?;
    let mut state = handle.state();
    let Some(phase) = state.status() else {
        return Ok(());
    };
    let reply = match command.as_slice() {
        b"?" => format!("{id}{phase:?}"),
        [kind @ (b'P' | b'U'), target @ ..]
            if target == id.as_bytes() && state.can_toggle(*kind == b'P') =>
        {
            state.toggle = Some(Toggle::Remote(stream));
            return Ok(());
        }
        [kind @ (b'S' | b'R'), target @ ..] if target == id.as_bytes() => {
            if *kind == b'S' && phase == Phase::Saving {
                drop(state);
                return stream.write_all(b"saving");
            }
            if state.waiters.len() >= 64 {
                return Ok(());
            }
            state.stop();
            state.waiters.push(stream);
            return Ok(());
        }
        [b'C', target @ ..]
            if target == id.as_bytes()
                && phase != Phase::Saving
                && state.request != Some(Request::Stop) =>
        {
            state.toggle = None;
            state.request = Some(Request::Cancel);
            "ok".into()
        }
        _ => "rejected".into(),
    };
    drop(state);
    stream.write_all(reply.as_bytes())
}

fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn exchange(dir: &Path, command: &str, timeout: Duration) -> io::Result<Vec<u8>> {
    let mut stream = connect(&dir.join(SOCKET))?;
    stream.write_all(command.as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    receive(&stream, LIMIT, timeout)
}

pub(crate) fn status() -> Option<(String, Phase)> {
    let reply = exchange(&runtime().ok()?, "?", CONTROL).ok()?;
    let (id, phase) = str::from_utf8(&reply).ok()?.split_at_checked(32)?;
    let phase = match phase {
        "Selecting" => Phase::Selecting,
        "Starting" => Phase::Starting,
        "Recording" => Phase::Recording,
        "Paused" => Phase::Paused,
        "Saving" => Phase::Saving,
        _ => return None,
    };
    valid(id).then(|| (id.to_owned(), phase))
}

pub(crate) fn toggle_current() -> Result<&'static str, String> {
    let (id, phase) = status().ok_or("no recording in progress")?;
    match phase {
        Phase::Recording | Phase::Paused => toggle(&id, phase == Phase::Recording),
        _ => Err("recording isn't active".into()),
    }
}

pub(crate) fn toggle(id: &str, pause: bool) -> Result<&'static str, String> {
    let kind = if pause { 'P' } else { 'U' };
    match exchange(&runtime()?, &format!("{kind}{id}"), FINALIZE).as_deref() {
        Ok(b"paused") if pause => Ok("paused"),
        Ok(b"recording") if !pause => Ok("recording"),
        Ok(b"rejected") => Err("recording can't be toggled now".into()),
        _ => Err("pause state unknown; check the recording indicator".into()),
    }
}

pub(crate) fn cancel(id: &str) -> Result<(), String> {
    if valid(id) && exchange(&runtime()?, &format!("C{id}"), CONTROL).is_ok_and(|r| r == b"ok") {
        Ok(())
    } else {
        Err("recording can't be cancelled".into())
    }
}

pub(crate) fn stop(id: Option<&str>) -> Result<Option<PathBuf>, String> {
    stop_outcome(id).map(|saved| saved.map(|s| s.path))
}

pub(crate) fn stop_outcome(id: Option<&str>) -> Outcome {
    let dir = runtime()?;
    let live = status();
    let current = live.as_ref().map(|(id, _)| id.as_str());
    let target = id.or(current).ok_or("no recording in progress")?;
    if !valid(target) {
        return Err("invalid recording session id".into());
    }
    if current != Some(target) {
        return receipt(&dir, target).unwrap_or_else(|| Err("recording outcome unknown".into()));
    }
    let kind = if id.is_some() { 'R' } else { 'S' };
    let reply = exchange(&dir, &format!("{kind}{target}"), FINALIZE);
    if matches!(reply.as_deref(), Ok(b"saving")) {
        return Err("recording is already saving".into());
    }
    reply
        .ok()
        .and_then(|bytes| decode(target, &bytes))
        .or_else(|| receipt(&dir, target))
        .unwrap_or_else(|| {
            Err(format!(
                "outcome unknown; retry: glint --stop-recording {target}"
            ))
        })
}

fn encode(id: &str, outcome: &Outcome) -> Vec<u8> {
    let mut bytes = id.as_bytes().to_vec();
    match outcome {
        Ok(None) => bytes.push(b'C'),
        Ok(Some(saved)) => {
            bytes.push(if saved.audio_lost { b'W' } else { b'P' });
            bytes.extend_from_slice(saved.path.as_os_str().as_bytes());
        }
        Err(error) => {
            bytes.push(b'E');
            bytes.extend_from_slice(error.as_bytes());
        }
    }
    if bytes.len() > LIMIT {
        return format!("{id}Erecording result too large").into_bytes();
    }
    bytes
}

fn decode(id: &str, bytes: &[u8]) -> Option<Outcome> {
    if bytes.len() > LIMIT {
        return None;
    }
    match bytes.strip_prefix(id.as_bytes())? {
        b"C" => Some(Ok(None)),
        [tag @ (b'P' | b'W'), path @ ..] if !path.is_empty() && !path.contains(&0) => {
            Some(Ok(Some(Saved {
                path: std::ffi::OsStr::from_bytes(path).into(),
                audio_lost: *tag == b'W',
            })))
        }
        [b'E', error @ ..] => Some(Err(str::from_utf8(error).ok()?.to_owned())),
        _ => None,
    }
}

fn persist(dir: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.persist(dir.join(RECEIPT))?;
    Ok(())
}

fn receipt(dir: &Path, id: &str) -> Option<Outcome> {
    decode(id, &read_receipt(dir)?)
}

pub(crate) fn last_save(id: Option<&str>) -> Option<Saved> {
    let bytes = read_receipt(&runtime().ok()?)?;
    let session = str::from_utf8(bytes.get(..32)?).ok()?;
    if !valid(session) || id.is_some_and(|id| id != session) {
        return None;
    }
    decode(session, &bytes)?.ok()?
}

fn read_receipt(dir: &Path) -> Option<Vec<u8>> {
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(RECEIPT))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o077 != 0 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn audio_warning_is_a_successful_save() {
        let id = "a".repeat(32);
        let reply = format!("{id}Wvideo.mp4");
        let saved = Ok(Some(Saved {
            path: "video.mp4".into(),
            audio_lost: true,
        }));
        assert_eq!(encode(&id, &saved), reply.as_bytes());
        assert_eq!(decode(&id, reply.as_bytes()), Some(saved));
    }

    #[test]
    fn receipt_preserves_raw_paths_and_rejects_public_or_superseded_results() {
        let dir = tempfile::tempdir().unwrap();
        let id = "a".repeat(32);
        let path = std::ffi::OsStr::from_bytes(b"video\n\xff.mp4");
        let saved = Ok(Some(Saved {
            path: PathBuf::from(path),
            audio_lost: false,
        }));
        persist(dir.path(), &encode(&id, &saved)).unwrap();
        assert_eq!(receipt(dir.path(), &id), Some(saved));
        let file = dir.path().join(RECEIPT);
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(receipt(dir.path(), &id), None);
        let failure = Err("couldn't publish\nkept staging file".to_owned());
        let other = "b".repeat(32);
        persist(dir.path(), &encode(&other, &failure)).unwrap();
        assert_eq!(receipt(dir.path(), &id), None);
        assert_eq!(receipt(dir.path(), &other), Some(failure));
    }

    #[test]
    fn indicator_stop_cancels_before_recording_and_cannot_mutate_saving() {
        let dir = tempfile::tempdir().unwrap();
        for starting in [false, true] {
            let owner = Owner::listen(dir.path().into()).unwrap();
            if starting {
                assert!(owner.starting());
            }
            let indicator = owner.handle().clone();
            indicator.stop();
            assert_eq!(owner.request(), Some(Request::Cancel));
            assert!(!owner.starting() && !owner.recording() && !owner.saving());
        }
        let owner = Owner::listen(dir.path().into()).unwrap();
        assert!(owner.starting() && owner.recording() && owner.saving());
        owner.handle().stop();
        assert_eq!(owner.request(), None);
    }

    #[test]
    fn recording_control_process() {
        const ROLE: &str = "GLINT_TEST_CONTROL_ROLE";
        let child = |role: &str| {
            let mut cmd = Command::new(env::current_exe().unwrap());
            cmd.args(["--exact", thread::current().name().unwrap(), "--nocapture"])
                .env(ROLE, role);
            cmd
        };
        match env::var(ROLE).as_deref() {
            Ok("owner") => (),
            Ok(arg) => {
                match stop((arg != "bare").then_some(arg)) {
                    Ok(Some(path)) => println!("saved {}", path.display()),
                    Ok(None) => println!("cancelled"),
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            Err(_) => {
                let dir = tempfile::tempdir().unwrap();
                fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
                assert!(
                    child("owner")
                        .env("XDG_RUNTIME_DIR", dir.path())
                        .status()
                        .unwrap()
                        .success()
                );
                return;
            }
        }

        assert!(stop(None).is_err());
        let socket = runtime().unwrap().join(SOCKET);
        drop(UnixListener::bind(&socket).unwrap());
        let a = Owner::bind().unwrap();
        assert!(Owner::bind().is_err());
        let (id, phase) = status().unwrap();
        assert_eq!(phase, Phase::Selecting);
        let pause = format!("P{id}");
        let send = || exchange(&runtime().unwrap(), &pause, CONTROL).unwrap();
        assert_eq!(send(), b"rejected");
        assert!(a.starting());
        assert_eq!(send(), b"rejected");
        assert!(a.recording());
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let request_toggle = || {
            let pending = thread::spawn(toggle_current);
            let deadline = Instant::now() + CONTROL;
            while !a.toggle_requested() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(a.toggle_requested() && !pending.is_finished());
            assert_eq!(a.request(), None);
            pending
        };
        let pending = request_toggle();
        assert_eq!(send(), b"rejected");
        a.toggled(true, at(2), || Ok(())).unwrap();
        assert_eq!(pending.join().unwrap().unwrap(), "paused");
        assert_eq!(send(), b"rejected");
        let pending = request_toggle();
        assert_eq!(status().unwrap().1, Phase::Paused);
        assert_eq!(
            a.handle.indicator(start, at(6)),
            (Duration::from_secs(2), true, false)
        );
        a.toggled(false, at(7), || Ok(())).unwrap();
        assert_eq!(pending.join().unwrap().unwrap(), "recording");
        a.handle.toggle(true);
        assert!(a.toggle_requested());
        a.toggled(true, at(9), || Ok(())).unwrap();
        assert_eq!(
            a.handle.indicator(start, at(10)),
            (Duration::from_secs(4), true, true)
        );
        let resume = request_toggle();
        let first = child("bare").output().unwrap();
        assert!(resume.join().unwrap().is_err());
        assert!(!a.toggle_requested());
        assert_eq!(status().unwrap().1, Phase::Paused);
        assert_eq!(first.status.code(), Some(1));
        let msg = String::from_utf8(first.stderr).unwrap();
        let retry = msg
            .trim()
            .strip_prefix("outcome unknown; retry: glint --stop-recording ")
            .unwrap();
        assert_eq!(retry, id);
        assert_eq!(a.request(), Some(Request::Stop));
        assert!(cancel(&id).is_err());
        assert_eq!(a.request(), Some(Request::Stop));
        assert!(a.saving());
        assert_eq!(send(), b"rejected");
        assert!(!a.toggle_requested());
        assert_eq!(stop(None).unwrap_err(), "recording is already saving");
        assert!(cancel(&id).is_err());
        let joining = child(retry)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while a.handle.state().waiters.len() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let joined = a.handle.state().waiters.len() == 2;
        a.finish(&Ok(Some(Saved {
            path: "final.mp4".into(),
            audio_lost: true,
        })));
        let result = joining.wait_with_output().unwrap();
        assert!(joined && result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("saved final.mp4"));
        drop(a);

        let b = Owner::bind().unwrap();
        assert!(b.starting() && b.recording());
        let result = child(retry).output().unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("saved final.mp4"));
        assert_eq!(b.request(), None);
        let (other, phase) = status().unwrap();
        assert_ne!(other, id);
        assert_eq!(phase, Phase::Recording);
        cancel(&other).unwrap();
        assert!(!b.saving());
        b.finish(&Ok(None));
        drop(b);
        assert!(!socket.exists());
        assert!(stop(Some(&id)).is_err());
        assert_eq!(stop(Some(&other)), Ok(None));
        assert!(stop(None).is_err());
    }
}
