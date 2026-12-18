use glint_core::config::Config;

#[cfg(windows)]
pub(crate) mod capture;
#[cfg(windows)]
pub(crate) mod cursor;
#[cfg(windows)]
pub(crate) mod elements;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(windows)]
pub(crate) mod paths;
#[cfg(windows)]
pub(crate) mod rect;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) mod windows_backend;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScreenshotTarget {
    Region,
    Monitor,
    AllScreens,
}

pub(crate) trait ScreenCapture {
    /// The platform’s initial result. Selection may still be in progress.
    type Started;
    type Error;

    fn capture(&self, target: ScreenshotTarget, cfg: &Config) -> Result<Self::Started, Self::Error>;
}

pub(crate) trait Clipboard<Image> {
    fn copy_image(&self, image: &Image) -> Result<(), String>;
}

pub(crate) trait RecorderBackend {
    type Request;
    /// The native start operation, which may still be waiting for selection or initialization.
    type Started;

    fn start(self, request: Self::Request) -> Result<Self::Started, String>;
}

pub(crate) trait RecordingSession {
    fn stop(&self);
}
