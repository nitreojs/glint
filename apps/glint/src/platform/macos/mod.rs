use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::SystemTime;

use glint_core::config::Config;
use glint_core::history::{self, Kind};
use glint_core::icon::{RECORDING_RED, icon_pixels, icon_rgba};
use glint_core::log::log;
use glint_core::naming::Subject;
use glint_core::paths::app_dir;
use glint_shell::macos::{self as shell, Action, Image, RecordingEvent, State};
use glint_shell::time::local_time;

use crate::output::{self, Delivered, ShotActions, StagedCapture};
use crate::platform::{RecorderBackend, RecordingSession, ScreenCapture, ScreenshotTarget};

use self::backend::{MacCapture, MacClipboard, MacRecorder, MacRecording, MacRecordingRequest};

mod backend;
mod hotkeys;
mod settings;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn run() {
    let settings = std::env::args_os().any(|arg| arg == "--settings");
    let _instance = match instance(settings) {
        Ok(lock) => lock,
        Err(error) => {
            log(&format!("couldn't start glint: {error}"));
            return;
        }
    };
    if settings {
        settings::run();
        return;
    }
    glint_shell::log::start_fresh();
    log("started macos menu bar app");
    APP.with_borrow_mut(|app| *app = Some(App::new()));
    shell::run(handle_action);
}

fn instance(settings: bool) -> io::Result<File> {
    let path = app_dir().join(if settings { "settings.lock" } else { "glint.lock" });
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Ok(file)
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
        app.set_state(State::Idle);
        let result = result.and_then(|image| image.map_or(Ok(()), |image| app.save_shot(image)));
        if let Err(error) = result {
            show_error(&error);
        }
    });
}

fn handle_recording(event: RecordingEvent) {
    with_app(|app| {
        if matches!(event, RecordingEvent::Started) {
            app.set_state(State::Recording);
            log("recording started");
            return;
        }
        app.set_state(State::Idle);
        let Some((_, pending)) = app.pending.take() else { return };
        let result = match event {
            RecordingEvent::Saved(duration) => pending.publish(None, Some(duration)).map(|(path, _)| {
                app.status(&format!("saved {}", path.file_name().unwrap_or_default().to_string_lossy()));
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

pub(super) fn output_dir(cfg: &Config) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_else(std::env::temp_dir);
    let dir = cfg.output_dir_or(|| home.join("Pictures"));
    let local = dir.strip_prefix("~").unwrap_or(&dir);
    home.join(local)
}

fn open(path: &Path) -> Result<(), String> {
    let result = Command::new("/usr/bin/open").arg(path).output().map_err(|e| e.to_string())?;
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).trim().to_string())
    }
}

struct App {
    cfg: Config,
    modified: Option<SystemTime>,
    state: State,
    shot_target: ScreenshotTarget,
    pending: Option<(MacRecording, StagedCapture)>,
    initialized: bool,
    settings: Option<Child>,
}

impl App {
    fn new() -> Self {
        Self { cfg: Config::default(), modified: None, state: State::Idle, shot_target: ScreenshotTarget::Region, pending: None, initialized: false, settings: None }
    }

    fn reload(&mut self) {
        let modified = fs::metadata(Config::path()).and_then(|file| file.modified()).ok();
        if self.initialized && modified == self.modified {
            return;
        }
        match Config::load() {
            Ok(config) => self.cfg = config,
            Err(error) => show_error(&error),
        }
        self.initialized = true;
        self.modified = fs::metadata(Config::path()).and_then(|file| file.modified()).ok();
        shell::set_hotkeys(&hotkeys::bindings(&self.cfg));
        self.set_state(self.state);
    }

    fn set_state(&mut self, state: State) {
        self.state = state;
        shell::set_state(state);
        let recording = matches!(state, State::Recording | State::Saving);
        let icon = if recording {
            icon_pixels(32, false, RECORDING_RED).into_iter().flat_map(|p| {
                [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]
            }).collect()
        } else {
            icon_rgba(32, self.cfg.accent_rgb())
        };
        shell::set_icon(&icon, recording);
        let status = match state {
            State::Idle => "glint",
            State::Selecting => "picking a region",
            State::Starting => "starting…",
            State::Recording => "recording",
            State::Saving => "saving…",
        };
        shell::status(status);
    }

    fn handle(&mut self, action: Action, path: Option<&Path>) -> Result<(), String> {
        match action {
            Action::Menu => {
                self.reload();
                let recent: Vec<_> = history::recent(10).into_iter().filter_map(|entry| {
                    let when = entry.when(local_time);
                    let path = entry.path?;
                    let name = path.file_name()?.to_string_lossy();
                    Some((format!("{when} · {name}"), path))
                }).collect();
                shell::set_recent(recent.iter().map(|(label, path)| (label.as_str(), path.as_path())));
            }
            Action::Reload => {
                self.reload();
                if let Some(settings) = &mut self.settings
                    && settings.try_wait().is_ok_and(|status| status.is_some())
                {
                    self.settings = None;
                }
            }
            Action::Settings => {
                if let Some(settings) = &self.settings {
                    shell::activate(settings.id());
                } else {
                    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                    self.settings = Some(Command::new(exe).arg("--settings").spawn().map_err(|e| e.to_string())?);
                }
            }
            Action::Folder => {
                let dir = output_dir(&self.cfg);
                fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                open(&dir)?;
            }
            Action::Log => open(&glint_shell::log::path())?,
            Action::Recent => {
                if let Some(path) = path {
                    open(path)?;
                }
            }
            Action::Record if self.state == State::Recording => {
                if let Some((session, _)) = &self.pending {
                    session.stop();
                    self.set_state(State::Saving);
                }
            }
            Action::Record | Action::RecordWindow if self.state == State::Idle => self.record(action)?,
            Action::Screenshot | Action::Monitor | Action::AllScreens if self.state == State::Idle => {
                self.shot_target = match action {
                    Action::Screenshot => ScreenshotTarget::Region,
                    Action::Monitor => ScreenshotTarget::Monitor,
                    _ => ScreenshotTarget::AllScreens,
                };
                self.set_state(State::Selecting);
                let Ok(()) = MacCapture(handle_shot).capture(self.shot_target, &self.cfg);
            }
            _ => {}
        }
        Ok(())
    }

    fn record(&mut self, action: Action) -> Result<(), String> {
        let name = output::capture_name(&self.cfg, Kind::Recording, Subject::Region, "mp4");
        let pending = StagedCapture::new(output_dir(&self.cfg).join(name), Kind::Recording)?;
        let recorder = MacRecorder { config: &self.cfg, on_event: handle_recording };
        let session = recorder.start(MacRecordingRequest { window: action == Action::RecordWindow, path: pending.staged() })?;
        self.pending = Some((session, pending));
        self.set_state(State::Starting);
        Ok(())
    }

    fn save_shot(&self, image: Image<'_>) -> Result<(), String> {
        let subject = if self.shot_target == ScreenshotTarget::Region { Subject::Region } else { Subject::Screen };
        let actions = ShotActions::from_settings(&self.cfg, false);
        let Delivered { copied, saved } = output::deliver(&image, &MacClipboard, &self.cfg, &output_dir(&self.cfg),
            subject, actions, None)?;
        if self.shot_target == ScreenshotTarget::AllScreens {
            image.preview();
        }
        self.status(match (copied, saved.is_some()) {
            (true, true) => "screenshot copied and saved",
            (true, false) => "screenshot copied",
            _ => "screenshot saved",
        });
        Ok(())
    }

    fn status(&self, text: &str) {
        log(text);
        if self.cfg.notify_success {
            shell::status(text);
        }
    }
}
