use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::SystemTime;
use std::sync::mpsc::{self, Receiver, Sender};

use glint_core::config::Config;
use glint_core::history::{self, Entry, Kind};
use glint_core::icon::{RECORDING_RED, icon_pixels, icon_rgba};
use glint_core::log::log;
use glint_core::naming::{Source, Subject};
use glint_core::paths::app_dir;
use glint_core::upload::Payload;
use glint_shell::files;
use glint_shell::macos::{self as shell, Action, EditOutput, Image, RecordingEvent, State as NativeState};
use glint_shell::time::local_time;

use crate::launch::{Launch, SETTINGS_ARG};
use crate::output::{self, Delivered, ShotActions, UploadScreenshot, staged::{self, StagedCapture}};
use crate::upload;
use crate::platform::{RecorderBackend, RecordingSession, ScreenCapture, ScreenshotTarget};
use crate::session::{self, Command as CaptureCommand, Effect, RecordTarget};

use self::backend::{MacCapture, MacClipboard, MacRecorder, MacRecording, MacRecordingRequest};

mod backend;
pub(crate) mod hotkeys;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn run() {
    glint_shell::log::start_fresh();
    log("started macos menu bar app");
    APP.with_borrow_mut(|app| *app = Some(App::new()));
    shell::run(handle_action);
}

pub(crate) fn instance(mode: &Launch) -> io::Result<Option<File>> {
    let mode = match mode {
        Launch::Tray => "glint",
        Launch::Settings => "settings",
        Launch::Diagnostics => "diagnostics",
        Launch::Gallery(_) => "gallery",
        Launch::Clip(_) => return Ok(None),
    };
    let path = app_dir().join(format!("{mode}.lock"));
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Ok(Some(file))
    } else {
        Err(io::Error::last_os_error())
    }
}

fn with_app(f: impl FnOnce(&mut App)) {
    APP.with_borrow_mut(|app| {
        if let Some(app) = app {
            f(app);
        }
    });
}

fn handle_action(action: Action, path: Option<&Path>) {
    with_app(|app| {
        if let Err(error) = app.handle(action, path) {
            show_error(&error);
        }
    });
}

fn handle_shot(result: Result<Option<Image<'_>>, String>) {
    with_app(|app| {
        let State::Selecting(target) = app.state else { return };
        if let Ok(Some(image)) = &result
            && target == ScreenshotTarget::Region
        {
            app.set_state(State::Editing(target));
            let create = |setup| crate::shot::editor::macos::create(setup, &app.cfg.toolbar, app.cfg.toolbar_keys);
            if let Err(error) = image.edit(create, handle_edit) {
                app.set_state(State::Idle);
                show_error(&error);
            }
            return;
        }
        app.set_state(State::Idle);
        if let Err(error) = result.and_then(|image| image.map_or(Ok(()), |image| app.save_shot(image, target, EditOutput::Default))) {
            show_error(&error);
        }
    });
}

fn handle_edit(result: Result<Option<(Image<'_>, EditOutput)>, String>) {
    with_app(|app| {
        let State::Editing(target) = app.state else { return };
        app.set_state(State::Idle);
        if let Err(error) = result.and_then(|image| image.map_or(Ok(()), |(image, output)| app.save_shot(image, target, output))) {
            show_error(&error);
        }
    });
}

unsafe extern "C" fn handle_pin(raw: *mut std::ffi::c_void, action: u32) {
    let Some(image) = (unsafe { Image::from_callback(raw) }) else { return };
    let output = if action == 0 { EditOutput::Copy } else { EditOutput::Save };
    with_app(|app| {
        if let Err(error) = app.save_shot(image, ScreenshotTarget::Region, output) {
            show_error(&error);
        }
    });
}

fn handle_recording(event: RecordingEvent) {
    with_app(|app| {
        if let RecordingEvent::Countdown(left) = event {
            match &mut app.state {
                State::Countdown((seconds, _)) => *seconds = left,
                State::Starting(_) => {
                    let State::Starting(recording) = std::mem::replace(&mut app.state, State::Idle) else { unreachable!() };
                    app.state = State::Countdown((left, recording));
                }
                _ => return,
            }
            app.update_status();
            return;
        }
        let active = matches!(app.state, State::Starting(_) | State::Countdown(_) | State::Recording(_) | State::Saving(_));
        if !active {
            return;
        }
        if matches!(event, RecordingEvent::Started) {
            if matches!(app.state, State::Starting(_) | State::Countdown(_)) {
                let recording = match std::mem::replace(&mut app.state, State::Idle) {
                    State::Starting(recording) | State::Countdown((_, recording)) => recording,
                    _ => unreachable!(),
                };
                app.set_state(State::Recording(recording));
                log("recording started");
            }
            return;
        }
        let file = match std::mem::replace(&mut app.state, State::Idle) {
            State::Starting(recording) | State::Countdown((_, recording)) | State::Recording(recording) => recording.file,
            State::Saving(file) => file,
            _ => return,
        };
        app.update_status();
        let result = match event {
            RecordingEvent::Saved(duration, source) => file.publish(duration, source.as_ref()).and_then(|(path, _)| {
                app.status(&format!("saved {}", path.file_name().unwrap_or_default().to_string_lossy()));
                if app.cfg.open_trimmer
                    && let Err(error) = crate::clip::spawn(&path)
                {
                    show_error(&format!("couldn't open the trimmer: {error}"));
                }
                if app.cfg.recording_upload {
                    let payload = Payload::file(&path)?;
                    app.start_upload(Kind::Recording, Some(path), payload)?;
                }
                Ok(())
            }),
            RecordingEvent::Failed(error) => Err(error),
            _ => Ok(()),
        };
        if let Err(error) = result {
            show_error(&error);
        }
    });
}

fn show_error(error: &str) {
    log(error);
    shell::message("glint", error);
}

pub(crate) fn output_dir(cfg: &Config) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_else(std::env::temp_dir);
    let dir = cfg.output_dir_or(|| home.join("Pictures"));
    let local = dir.strip_prefix("~").unwrap_or(&dir);
    home.join(local)
}

struct Recording {
    session: MacRecording,
    file: RecordingFile,
    paused: bool,
}

struct RecordingFile {
    capture: StagedCapture,
    window_name: Option<(PathBuf, String)>,
}

impl RecordingFile {
    fn publish(self, duration: u32, source: Option<&Source>) -> Result<(PathBuf, u64), String> {
        let dest = self.window_name.map(|(folder, pattern)| {
            let subject = source.map_or(Subject::Region, Subject::Window);
            folder.join(staged::capture_name(&pattern, Kind::Recording, subject, "mp4"))
        });
        self.capture.publish_as(dest, source, Some(duration))
    }
}

type State = session::State<ScreenshotTarget, ScreenshotTarget, (u32, Recording), Recording, Recording, RecordingFile>;

struct App {
    cfg: Config,
    modified: Option<SystemTime>,
    state: State,
    initialized: bool,
    pause_hotkey: bool,
    quitting: bool,
    settings: Option<Child>,
    diagnostics: Option<Child>,
    gallery: Option<Child>,
    upload_send: Sender<upload::Event>,
    upload_events: Receiver<upload::Event>,
}

impl App {
    fn new() -> Self {
        let (upload_send, upload_events) = mpsc::channel();
        Self { cfg: Config::default(), modified: None, state: State::Idle, initialized: false, pause_hotkey: false, quitting: false,
            settings: None, diagnostics: None, gallery: None,
            upload_send, upload_events }
    }

    fn reload(&mut self) {
        let modified = fs::metadata(Config::path()).and_then(|file| file.modified()).ok();
        if self.initialized && modified == self.modified {
            return;
        }
        let was_enabled = self.cfg.launch_at_startup;
        match Config::load() {
            Ok(config) => self.cfg = config,
            Err(error) => show_error(&error),
        }
        if was_enabled != self.cfg.launch_at_startup
            && let Err(error) = shell::autostart(self.cfg.launch_at_startup)
        {
            show_error(&error);
        }
        self.initialized = true;
        self.modified = fs::metadata(Config::path()).and_then(|file| file.modified()).ok();
        self.pause_hotkey = self.state.is_recording();
        shell::set_hotkeys(&hotkeys::bindings(&self.cfg, self.pause_hotkey));
        self.update_status();
    }

    fn set_state(&mut self, state: State) {
        self.state = state;
        self.update_status();
    }

    fn update_status(&mut self) {
        let recording = self.state.is_recording();
        if recording != self.pause_hotkey {
            self.pause_hotkey = recording;
            shell::set_hotkeys(&hotkeys::bindings(&self.cfg, recording));
        }
        let (state, status) = match &self.state {
            State::Idle if upload::active() => (NativeState::Idle, "uploading…".into()),
            State::Idle => (NativeState::Idle, "glint".into()),
            State::Selecting(_) => (NativeState::Selecting, "picking a region".into()),
            State::Starting(_) => (NativeState::Starting, "starting…".into()),
            State::Recording(recording) => (NativeState::Recording, if recording.paused { "paused".into() } else { "recording".into() }),
            State::Saving(_) => (NativeState::Saving, "saving…".into()),
            State::Editing(_) => (NativeState::Editing, "editing a screenshot".into()),
            State::Countdown((seconds, _)) => (NativeState::Countdown, format!("starting in {seconds}")),
        };
        shell::set_state(state);
        let recording = matches!(state, NativeState::Recording | NativeState::Saving | NativeState::Countdown);
        let icon = if recording {
            icon_pixels(32, false, RECORDING_RED).into_iter().flat_map(|p| {
                [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]
            }).collect()
        } else {
            icon_rgba(32, self.cfg.accent_rgb())
        };
        shell::set_icon(&icon, recording);
        shell::status(&status);
    }

    fn handle(&mut self, action: Action, path: Option<&Path>) -> Result<(), String> {
        if self.quitting {
            if matches!(action, Action::Reload) && !upload::active() {
                self.poll_uploads();
                shell::finish_quit();
            }
            return Ok(());
        }
        match action {
            Action::Menu => {
                self.reload();
                let recent: Vec<_> = history::recent(10).into_iter().filter_map(|entry| {
                    let when = entry.when(local_time);
                    match (entry.path, entry.url) {
                        (Some(path), url) => {
                            let name = path.file_name()?.to_string_lossy();
                            Some((format!("{when} · {name}"), Some(path), url))
                        }
                        (None, Some(url)) => Some((format!("{when} · uploaded screenshot"), None, Some(url))),
                        (None, None) => None,
                    }
                }).collect();
                let recording = self.state.is_recording();
                let busy = self.state.is_busy();
                let items = crate::menu::items(crate::menu::MenuState {
                    busy,
                    recording,
                    countdown: matches!(self.state, State::Countdown(_)),
                    paused: match &self.state { State::Recording(recording) => Some(recording.paused), _ => None },
                    record_window: true,
                    copy_text: false,
                    trim: Some(history::last_recording().is_some()),
                    scroll: false,
                    gallery: true,
                    recent: !recent.is_empty(),
                    update: false,
                });
                let cancel_upload = upload::active().then_some((Action::CancelUpload, "cancel upload", true));
                shell::set_menu(items.into_iter().filter_map(|item| {
                    use crate::menu::Command::*;
                    let action = match item.command {
                        Record => Action::Record,
                        RecordWindow => Action::RecordWindow,
                        Region => Action::Screenshot,
                        AllScreens => Action::AllScreens,
                        Monitor => Action::Monitor,
                        Recent => Action::Recent,
                        Folder => Action::Folder,
                        Gallery => Action::Gallery,
                        Settings => Action::Settings,
                        Diagnostics => Action::Log,
                        Quit => Action::Quit,
                        Separator => Action::Separator,
                        Pause => Action::Pause,
                        Trim => Action::Trim,
                        Update | CopyText | Scroll => return None,
                    };
                    Some((action, item.label, item.enabled))
                }).chain(cancel_upload));
                shell::set_recent(recent.iter().map(|(label, path, url)| {
                    let target = match (path, url) {
                        (Some(path), _) => shell::Recent::File(path),
                        (_, Some(url)) => shell::Recent::Link(url),
                        _ => unreachable!("a recent item has a file or a link"),
                    };
                    (label.as_str(), target)
                }));
            }
            Action::Reload => {
                self.reload();
                self.poll_uploads();
                for child in [&mut self.settings, &mut self.diagnostics, &mut self.gallery] {
                    if child.as_mut().is_some_and(|process| process.try_wait().is_ok_and(|status| status.is_some())) {
                        *child = None;
                    }
                }
            }
            Action::Settings => Self::open_window(&mut self.settings, SETTINGS_ARG)?,
            Action::Quit => {
                self.quitting = true;
                upload::cancel(None);
                if upload::active() {
                    shell::status("cancelling uploads…");
                } else {
                    self.poll_uploads();
                    shell::finish_quit();
                }
            }
            Action::CancelUpload => upload::cancel(None),
            Action::Trim => {
                if let Some(path) = history::last_recording() {
                    crate::clip::spawn(&path).map_err(|e| format!("couldn't open the trimmer: {e}"))?;
                }
            }
            Action::Gallery => Self::open_window(&mut self.gallery, glint_ui::gallery::GALLERY_ARG)?,
            Action::Log => Self::open_window(&mut self.diagnostics, glint_ui::diagnostics::ARG)?,
            Action::Folder => {
                let dir = output_dir(&self.cfg);
                fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                files::open_path(&dir)?;
            }
            Action::Recent => {
                if let Some(path) = path {
                    files::open_path(path)?;
                }
            }
            Action::Pause => self.capture_command(CaptureCommand::Pause)?,
            Action::Record => self.capture_command(CaptureCommand::Record(RecordTarget::Region))?,
            Action::RecordWindow => self.capture_command(CaptureCommand::Record(RecordTarget::Window))?,
            Action::Screenshot => self.capture_command(CaptureCommand::Screenshot(ScreenshotTarget::Region))?,
            Action::Monitor => self.capture_command(CaptureCommand::Screenshot(ScreenshotTarget::Monitor))?,
            Action::AllScreens => self.capture_command(CaptureCommand::Screenshot(ScreenshotTarget::AllScreens))?,
            _ => {}
        }
        Ok(())
    }

    fn open_window(child: &mut Option<Child>, argument: &str) -> Result<(), String> {
        if let Some(process) = child
            && process.try_wait().map_err(|error| error.to_string())?.is_none()
        {
            shell::activate(process.id());
            return Ok(());
        }
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        *child = Some(Command::new(exe).arg(argument).spawn().map_err(|error| error.to_string())?);
        Ok(())
    }

    fn capture_command(&mut self, command: CaptureCommand) -> Result<(), String> {
        match self.state.effect(command, true) {
            Some(Effect::Capture(target)) => {
                self.set_state(State::Selecting(target));
                let Ok(()) = MacCapture(handle_shot).capture(target, &self.cfg);
            }
            Some(Effect::SelectRecording(target)) => self.record(target)?,
            Some(Effect::StopRecording) => {
                if let State::Recording(recording) = std::mem::replace(&mut self.state, State::Idle) {
                    recording.session.stop();
                    self.set_state(State::Saving(recording.file));
                }
            }
            Some(Effect::TogglePause) => {
                if let State::Recording(recording) = &mut self.state {
                    recording.paused = !recording.paused;
                    shell::pause_recording(recording.paused);
                    self.update_status();
                }
            }
            Some(Effect::CancelPicker) => shell::cancel_shot(),
            Some(Effect::CancelCountdown | Effect::CancelStarting) => shell::cancel_recording_start(),
            None => {}
        }
        Ok(())
    }

    fn record(&mut self, target: RecordTarget) -> Result<(), String> {
        let window = target == RecordTarget::Window;
        let folder = output_dir(&self.cfg);
        let name = if window { PathBuf::from("capture.mp4") }
            else { staged::capture_name(&self.cfg.file_name, Kind::Recording, Subject::Region, "mp4") };
        let capture = StagedCapture::new(folder.join(name), Kind::Recording)?;
        let recorder = MacRecorder { config: &self.cfg, on_event: handle_recording };
        let session = recorder.start(MacRecordingRequest { window, path: capture.staged() })?;
        let file = RecordingFile { capture, window_name: window.then(|| (folder, self.cfg.file_name.clone())) };
        self.set_state(State::Starting(Recording { session, file, paused: false }));
        Ok(())
    }

    fn save_shot(&self, image: Image<'_>, target: ScreenshotTarget, mode: EditOutput) -> Result<(), String> {
        let subject = if target == ScreenshotTarget::Region { Subject::Region } else { Subject::Screen };
        if matches!(mode, EditOutput::Pin) {
            image.pin(handle_pin);
            return Ok(());
        }
        if matches!(mode, EditOutput::Text) {
            return Err("copying text isn't available on macos yet".into());
        }
        let uploading = matches!(mode, EditOutput::Upload) || matches!(mode, EditOutput::Default) && self.cfg.screenshot_upload;
        let actions = match mode {
            EditOutput::Default => ShotActions::from_settings(&self.cfg, uploading),
            EditOutput::Copy => ShotActions { copy: true, save: false },
            EditOutput::Save => ShotActions { copy: false, save: true },
            EditOutput::Upload => ShotActions { copy: false, save: false },
            EditOutput::Pin | EditOutput::Text | EditOutput::Scroll => unreachable!(),
        };
        let upload = |path, name, bytes| self.start_upload(Kind::Shot, path, Payload::bytes(name, bytes));
        let save = |bytes: &[u8], ext: &str| staged::save_shot(bytes, &self.cfg, output_dir(&self.cfg), subject, ext);
        let Delivered { copied, saved } = output::deliver(&image, &MacClipboard, &self.cfg, save,
            subject, actions, uploading.then_some(&upload as UploadScreenshot<'_>))?;
        if target == ScreenshotTarget::AllScreens {
            image.preview();
        }
        self.status(match (copied, saved.is_some()) {
            (true, true) => "screenshot copied and saved",
            (true, false) => "screenshot copied",
            (false, false) if uploading => "uploading screenshot…",
            _ => "screenshot saved",
        });
        Ok(())
    }

    fn start_upload(&self, kind: Kind, path: Option<PathBuf>, payload: Payload) -> Result<(), String> {
        let tx = self.upload_send.clone();
        upload::spawn(&self.cfg, kind, path, payload, move |event| {
            let _ = tx.send(event);
        })
    }

    fn poll_uploads(&self) {
        while let Ok(event) = self.upload_events.try_recv() {
            match event {
                upload::Event::Progress(percent) => {
                    if self.cfg.notify_success {
                        shell::status(&format!("uploading · {percent}%"));
                    }
                }
                upload::Event::Finished(upload::Done { kind, path, size, host, result }) => match result {
                    Ok(url) => {
                        history::add(Entry::new(kind, path.as_deref(), size).with_url(&url));
                        let copied = self.cfg.upload_copy_link && glint_shell::macos::media::copy_link(&url).is_ok();
                        if copied {
                            self.status(&format!("uploaded to {host}, link copied"));
                        } else {
                            self.status(&format!("uploaded to {host}"));
                        }
                    }
                    Err(error) if error == upload::CANCELLED => self.status(&error),
                    Err(error) => show_error(&format!("couldn't upload to {host}: {error}")),
                }
            }
        }
    }

    fn status(&self, text: &str) {
        log(text);
        if self.cfg.notify_success {
            shell::status(text);
        }
    }
}
