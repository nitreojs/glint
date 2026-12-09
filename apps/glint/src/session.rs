use crate::platform::ScreenshotTarget;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordTarget {
    Region,
    #[cfg(target_os = "macos")]
    Window,
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Screenshot(ScreenshotTarget),
    Record(RecordTarget),
    Pause,
}

pub(crate) enum Effect {
    Capture(ScreenshotTarget),
    SelectRecording(RecordTarget),
    CancelPicker,
    CancelCountdown,
    #[cfg(target_os = "macos")]
    CancelStarting,
    StopRecording,
    TogglePause,
}

pub(crate) enum State<Picker, Editor, Countdown, Starting, Recording, Saving> {
    Idle,
    Selecting(Picker),
    #[cfg_attr(windows, expect(dead_code, reason = "the Windows picker owns the editor"))]
    Editing(Editor),
    Countdown(Countdown),
    #[cfg_attr(windows, expect(dead_code, reason = "Windows waits for the recorder before returning to the message loop"))]
    Starting(Starting),
    Recording(Recording),
    Saving(Saving),
}

impl<P, E, C, S, R, F> State<P, E, C, S, R, F> {
    pub fn effect(&self, command: Command, can_cancel_picker: bool) -> Option<Effect> {
        match (self, command) {
            (Self::Idle, Command::Screenshot(target)) => Some(Effect::Capture(target)),
            (Self::Idle, Command::Record(target)) => Some(Effect::SelectRecording(target)),
            (Self::Selecting(_), Command::Screenshot(ScreenshotTarget::Region) | Command::Record(RecordTarget::Region))
                if can_cancel_picker =>
            {
                Some(Effect::CancelPicker)
            }
            (Self::Countdown(_), Command::Record(RecordTarget::Region)) => Some(Effect::CancelCountdown),
            #[cfg(target_os = "macos")]
            (Self::Starting(_), Command::Record(_)) => Some(Effect::CancelStarting),
            (Self::Recording(_), Command::Record(RecordTarget::Region)) => Some(Effect::StopRecording),
            (Self::Recording(_), Command::Pause) => Some(Effect::TogglePause),
            _ => None,
        }
    }

    pub fn is_recording(&self) -> bool {
        matches!(self, Self::Recording(_))
    }

    pub fn is_busy(&self) -> bool {
        !matches!(self, Self::Idle | Self::Countdown(_) | Self::Recording(_))
    }
}
