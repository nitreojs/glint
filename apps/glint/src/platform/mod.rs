use glint_core::config::Config;

pub(crate) mod capture;
pub(crate) mod cursor;
pub(crate) mod elements;
pub(crate) mod paths;
pub(crate) mod rect;
pub(crate) mod windows;
pub(crate) mod windows_backend;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScreenshotTarget {
    Region,
    Monitor,
    AllScreens,
}

pub(crate) trait ScreenCapture {
    type Started;
    type Error;

    fn capture(&self, target: ScreenshotTarget, cfg: &Config) -> Result<Self::Started, Self::Error>;
}

pub(crate) trait Clipboard<Image> {
    fn copy_image(&self, image: &Image) -> Result<(), String>;
}

pub(crate) trait RecorderBackend {
    type Request;
    type Started;

    fn start(self, request: Self::Request) -> Result<Self::Started, String>;
}

pub(crate) trait RecordingSession {
    fn stop(&self);
}
