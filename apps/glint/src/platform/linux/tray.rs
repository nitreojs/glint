use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use glint_core::icon::{RECORDING_RED, icon_pixels};
use glint_core::log::log;
use glint_core::paths::app_dir;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};

use super::record::{control, control::Phase};
use crate::menu::{self, MenuState};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(3);
const EVENT_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildAction {
    Screenshot,
    Gallery,
    Settings,
    Record,
}

impl ChildAction {
    fn argument(self) -> &'static str {
        match self {
            Self::Screenshot => "--screenshot",
            Self::Gallery => glint_ui::launch::GALLERY_ARG,
            Self::Settings => "--settings",
            Self::Record => "--record",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Gallery => "gallery",
            Self::Settings => "settings",
            Self::Record => "record",
        }
    }
}

#[derive(Clone)]
enum Event {
    Launch(ChildAction),
    CancelRecording(String),
    Toggle {
        id: String,
        pause: bool,
    },
    Toggled(String, Result<&'static str, String>),
    StopRecording(String),
    StopRecordingFinished {
        id: String,
        result: Result<Option<control::Saved>, String>,
    },
    Quit,
}

struct LinuxTray {
    events: Sender<Event>,
    status: Option<String>,
    recording: Option<(String, Phase)>,
    stopping: Option<String>,
}

impl LinuxTray {
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn item(events: Sender<Event>, item: menu::Item, event: Event) -> MenuItem<Self> {
        StandardItem {
            label: item.label.into(),
            enabled: item.enabled,
            activate: Box::new(move |_| {
                let _ = events.send(event.clone());
            }),
            ..Default::default()
        }
        .into()
    }
}

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Selecting => "selecting recording",
        Phase::Starting => "starting recording",
        Phase::Recording => "recording",
        Phase::Paused => "recording paused",
        Phase::Saving => "saving recording",
    }
}

impl ksni::Tray for LinuxTray {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "glint".into()
    }

    fn title(&self) -> String {
        "glint".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let size = 32;
        let data = icon_pixels(size, true, RECORDING_RED)
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect();
        vec![ksni::Icon {
            width: size,
            height: size,
            data,
        }]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "glint".into(),
            description: self
                .status
                .clone()
                .or_else(|| {
                    self.recording
                        .as_ref()
                        .map(|(_, phase)| phase_label(*phase).into())
                })
                .unwrap_or_else(|| "click to take a screenshot".into()),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32) {
        self.send(Event::Launch(ChildAction::Screenshot));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        use menu::Command::*;
        let phase = self.recording.as_ref().map(|(_, phase)| *phase);
        let busy = self.stopping.is_some() || phase == Some(Phase::Saving);
        let state = MenuState {
            busy,
            recording: phase.is_some() || busy,
            countdown: false,
            paused: match phase {
                Some(Phase::Recording | Phase::Paused) if !busy => {
                    Some(phase == Some(Phase::Paused))
                }
                _ => None,
            },
            record_window: false,
            copy_text: false,
            scroll: false,
            trim: None,
            gallery: true,
            recent: false,
            update: false,
        };
        let mut items = Vec::new();
        for mut item in menu::items(state) {
            let event = match item.command {
                Record => match &self.recording {
                    _ if busy => {
                        items.push(
                            StandardItem {
                                label: if self.stopping.is_some() {
                                    "stopping recording"
                                } else {
                                    "saving recording"
                                }
                                .into(),
                                enabled: false,
                                ..Default::default()
                            }
                            .into(),
                        );
                        continue;
                    }
                    None => Event::Launch(ChildAction::Record),
                    Some((id, Phase::Selecting | Phase::Starting)) => {
                        item.label = "cancel";
                        Event::CancelRecording(id.clone())
                    }
                    Some((id, _)) => Event::StopRecording(id.clone()),
                },
                Pause => {
                    let Some((id, phase)) = &self.recording else {
                        continue;
                    };
                    Event::Toggle {
                        id: id.clone(),
                        pause: *phase == Phase::Recording,
                    }
                }
                Region => Event::Launch(ChildAction::Screenshot),
                Gallery => Event::Launch(ChildAction::Gallery),
                Settings => Event::Launch(ChildAction::Settings),
                Quit => Event::Quit,
                Separator => {
                    items.push(MenuItem::Separator);
                    continue;
                }
                _ => continue,
            };
            items.push(Self::item(self.events.clone(), item, event));
        }
        if let Some(status) = &self.status {
            items.extend([
                MenuItem::Separator,
                StandardItem {
                    label: status.clone(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ]);
        }
        items
    }
}

struct RunningChild {
    action: ChildAction,
    process: Child,
}

pub(crate) fn run() -> Result<(), String> {
    let _tray_lock = match super::try_lock_at(&app_dir().join("tray.lock")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
        Err(error) => return Err(format!("couldn't acquire tray lock: {error}")),
    };
    let (events_tx, events_rx) = mpsc::channel();
    let tray = LinuxTray {
        events: events_tx.clone(),
        status: None,
        recording: None,
        stopping: None,
    };
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("glint-tray-startup".into())
        .spawn(move || {
            let result = tray.spawn().map_err(|error| error.to_string());
            let _ = ready_tx.send(result);
        })
        .map_err(|error| format!("couldn't start tray service: {error}"))?;
    let handle = ready_rx
        .recv_timeout(STARTUP_TIMEOUT)
        .map_err(|error| match error {
            RecvTimeoutError::Timeout => "timed out connecting to the desktop tray".to_owned(),
            RecvTimeoutError::Disconnected => "tray service stopped during startup".to_owned(),
        })?
        .map_err(|error| format!("couldn't start tray service: {error}"))?;

    let mut children = Vec::new();
    let mut observed = None;
    let mut stopping = None;
    let mut toggling = false;
    loop {
        if handle.is_closed() {
            return Err("tray service disconnected".into());
        }
        refresh_recording(&handle, &mut observed);
        match events_rx.recv_timeout(EVENT_POLL) {
            Ok(Event::Launch(action)) => {
                if action != ChildAction::Record
                    && children
                        .iter()
                        .any(|child: &RunningChild| child.action == action)
                {
                    set_status(
                        &handle,
                        Some(format!("{} is already running", action.label())),
                    );
                    continue;
                }
                match Command::new("/proc/self/exe")
                    .arg(action.argument())
                    .spawn()
                {
                    Ok(process) => children.push(RunningChild { action, process }),
                    Err(error) => set_status(
                        &handle,
                        Some(format!("couldn't start {}: {error}", action.label())),
                    ),
                }
            }
            Ok(Event::CancelRecording(id)) => {
                if let Err(error) = control::cancel(&id) {
                    set_status(&handle, Some(format!("couldn't cancel recording: {error}")));
                }
            }
            Ok(Event::Toggle { id, pause }) => {
                if toggling || stopping.is_some() {
                    continue;
                }
                let events = events_tx.clone();
                match thread::Builder::new()
                    .name("glint-tray-pause".into())
                    .spawn(move || {
                        let result = control::toggle(&id, pause);
                        let _ = events.send(Event::Toggled(id, result));
                    }) {
                    Ok(_) => toggling = true,
                    Err(error) => {
                        set_status(&handle, Some(format!("couldn't toggle recording: {error}")))
                    }
                }
            }
            Ok(Event::Toggled(id, result)) => {
                toggling = false;
                if stopping.is_none()
                    && matches!(&observed, Some((current, Phase::Recording | Phase::Paused)) if current == &id)
                {
                    set_status(&handle, result.err());
                }
            }
            Ok(Event::StopRecording(id)) => {
                if stopping.is_some() {
                    continue;
                }
                let events = events_tx.clone();
                let pending_id = id.clone();
                match thread::Builder::new()
                    .name("glint-tray-stop".into())
                    .spawn(move || {
                        let result = control::stop_outcome(Some(&id));
                        let _ = events.send(Event::StopRecordingFinished { id, result });
                    }) {
                    Ok(_) => set_stopping(&handle, &mut stopping, Some(pending_id)),
                    Err(error) => {
                        set_status(&handle, Some(format!("couldn't stop recording: {error}")));
                    }
                }
            }
            Ok(Event::StopRecordingFinished { id, result }) => {
                if stopping.as_deref() != Some(id.as_str()) {
                    continue;
                }
                set_stopping(&handle, &mut stopping, None);
                let status = match result {
                    Ok(saved) => recording_warning(saved),
                    Err(error) => Some(format!("couldn't stop recording: {error}")),
                };
                set_status(&handle, status);
            }
            Ok(Event::Quit) => {
                handle.shutdown().wait();
                return Ok(());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                handle.shutdown().wait();
                return Err("tray control channel closed".into());
            }
        }
        reap_children(&mut children, &handle);
    }
}

fn recording_warning(saved: Option<control::Saved>) -> Option<String> {
    saved
        .filter(|s| s.audio_lost)
        .map(|_| "recording saved, but some audio may be missing".into())
}

fn refresh_recording(handle: &Handle<LinuxTray>, observed: &mut Option<(String, Phase)>) {
    let current = control::status();
    if same_recording(observed.as_ref(), current.as_ref()) {
        return;
    }
    if let Some((id, _)) = observed.as_ref()
        && current.as_ref().is_none_or(|(next, _)| next != id)
        && let Some(saved) = control::last_save(Some(id))
    {
        set_status(handle, recording_warning(Some(saved)));
    }
    *observed = current.clone();
    let _ = handle.update(move |tray| tray.recording = current);
}

fn same_recording(left: Option<&(String, Phase)>, right: Option<&(String, Phase)>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some((left_id, left_phase)), Some((right_id, right_phase))) => {
            left_id == right_id
                && std::mem::discriminant(left_phase) == std::mem::discriminant(right_phase)
        }
        _ => false,
    }
}

fn set_status(handle: &Handle<LinuxTray>, status: Option<String>) {
    if let Some(message) = &status {
        log(&format!("glint tray: {message}"));
    }
    let _ = handle.update(|tray| tray.status = status);
}

fn set_stopping(handle: &Handle<LinuxTray>, stopping: &mut Option<String>, id: Option<String>) {
    *stopping = id.clone();
    let _ = handle.update(move |tray| tray.stopping = id);
}

fn reap_children(children: &mut Vec<RunningChild>, handle: &Handle<LinuxTray>) {
    let mut index = 0;
    while index < children.len() {
        match children[index].process.try_wait() {
            Ok(Some(status)) => {
                let child = children.swap_remove(index);
                if status.success() && child.action == ChildAction::Record {
                    set_status(handle, recording_warning(control::last_save(None)));
                } else if status.success() {
                    set_status(handle, None);
                } else {
                    set_status(handle, Some(failure(child.action, status)));
                }
            }
            Ok(None) => index += 1,
            Err(error) => {
                let action = children[index].action;
                set_status(
                    handle,
                    Some(format!("couldn't reap {}: {error}", action.label())),
                );
                index += 1;
            }
        }
    }
}

fn failure(action: ChildAction, status: ExitStatus) -> String {
    if action == ChildAction::Record && status.code() == Some(super::record::PARTIAL_EXIT) {
        return super::record::PARTIAL.into();
    }
    format!("{} failed ({status})", action.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_recording_exits_nonzero_and_warns_in_tray() {
        const CHILD: &str = "GLINT_TEST_PARTIAL_EXIT";
        if std::env::var_os(CHILD).is_some() {
            crate::finish_recording(Err(format!(
                "{} at clip.mp4: no fresh video after resume",
                super::super::record::PARTIAL
            )));
            return;
        }
        let output = Command::new("/proc/self/exe")
            .args([
                "partial_recording_exits_nonzero_and_warns_in_tray",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("clip.mp4: no fresh video after resume")
        );
        assert!(failure(ChildAction::Record, output.status).contains("partial recording saved"));
    }

    #[test]
    fn saved_audio_loss_is_visible_in_the_tray() {
        use ksni::Tray;
        let mut saved = control::Saved {
            path: "video.mp4".into(),
            audio_lost: false,
        };
        assert_eq!(recording_warning(Some(saved.clone())), None);
        saved.audio_lost = true;
        let tray = LinuxTray {
            events: mpsc::channel().0,
            status: recording_warning(Some(saved)),
            recording: None,
            stopping: None,
        };
        let warning = tray.status.as_deref().unwrap();
        assert!(warning.contains("audio"));
        assert_eq!(tray.tool_tip().description, warning);
        assert!(
            tray.menu()
                .iter()
                .any(|item| matches!(item, MenuItem::Standard(item) if item.label == warning))
        );
    }

    #[test]
    fn pause_and_resume_only_appear_during_recording() {
        use ksni::Tray;
        let (events, rx) = mpsc::channel();
        let mut tray = LinuxTray {
            events,
            status: None,
            recording: None,
            stopping: None,
        };
        let menu = tray.menu();
        let labels: Vec<_> = menu
            .iter()
            .map(|item| match item {
                MenuItem::Standard(item) => item.label.as_str(),
                MenuItem::Separator => "|",
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            labels,
            [
                "record region",
                "screenshot",
                "|",
                "gallery",
                "settings",
                "|",
                "quit"
            ]
        );
        for (phase, expected) in [
            (Phase::Selecting, "screenshot"),
            (Phase::Starting, "screenshot"),
            (Phase::Recording, "pause"),
            (Phase::Paused, "resume"),
            (Phase::Saving, "screenshot"),
        ] {
            tray.recording = Some(("owner".into(), phase));
            let MenuItem::Standard(item) = tray.menu().remove(1) else {
                panic!()
            };
            assert_eq!(item.label, expected);
            if matches!(phase, Phase::Recording | Phase::Paused) {
                (item.activate)(&mut tray);
                assert!(
                    matches!(rx.try_recv(), Ok(Event::Toggle { id, pause }) if id == "owner" && pause == (phase == Phase::Recording))
                );
            }
        }
    }

    #[test]
    fn gallery_launches_a_child_during_recording() {
        use ksni::Tray;
        let (events, rx) = mpsc::channel();
        let mut tray = LinuxTray {
            events,
            status: None,
            recording: Some(("owner".into(), Phase::Recording)),
            stopping: None,
        };
        let gallery = tray
            .menu()
            .into_iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "gallery" => Some(item),
                _ => None,
            })
            .expect("gallery menu item");
        assert!(gallery.enabled);
        (gallery.activate)(&mut tray);
        let Event::Launch(action) = rx.try_recv().unwrap() else {
            panic!("expected a child launch");
        };
        assert_eq!(action.argument(), "--gallery");
    }

    #[test]
    fn recording_controls_address_the_observed_owner() {
        let owner = (
            "0123456789abcdef0123456789abcdef".to_owned(),
            Phase::Recording,
        );
        use ksni::Tray;
        let (events, rx) = mpsc::channel();
        let mut tray = LinuxTray {
            events,
            status: None,
            recording: Some(owner.clone()),
            stopping: None,
        };
        let MenuItem::Standard(item) = tray.menu().remove(0) else {
            panic!()
        };
        (item.activate)(&mut tray);
        let Event::StopRecording(id) = rx.try_recv().unwrap() else {
            panic!("recording should offer a stop action");
        };
        assert_eq!(item.label, "stop recording");
        assert_eq!(id, owner.0);

        let owner = (owner.0, Phase::Selecting);
        tray.recording = Some(owner.clone());
        let MenuItem::Standard(item) = tray.menu().remove(0) else {
            panic!()
        };
        (item.activate)(&mut tray);
        let Event::CancelRecording(id) = rx.try_recv().unwrap() else {
            panic!("selection should offer a cancel action");
        };
        assert_eq!(item.label, "cancel");
        assert_eq!(id, owner.0);
    }
}
