//! Windows backend of [`glint_core::record::pipeline`].
//!
//! * Capture: Desktop Duplication of every monitor the region overlaps, on its own D3D11
//!   device. Frames arrive at the monitors' refresh rates; the region is cropped (and, across
//!   monitors, composed) on the GPU into a small ring of shared textures. Nothing else
//!   touches this device, so the encoder can never stall capture.
//! * Encoder: a second device on the same adapter, shared with Media Foundation. It copies
//!   frames out of the ring, draws the cursor and feeds the encoder through a sink writer, which
//!   writes the MP4: that GPU's hardware encoder on ARGB32 textures, on NV12 ones the GPU's video
//!   processor converts them to when it only takes those, or Windows' software encoder when no
//!   hardware one takes either ([`glint_core::record::negotiate`]).
//! * Audio: WASAPI loopback, per-app process loopback and microphones, written as AAC streams.

use std::path::PathBuf;

use glint_core::config::audio::AudioSource;
use glint_core::geom::rect::Rect;
use glint_core::record::Codec;

#[cfg(windows)]
mod apps;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod convert;
#[cfg(windows)]
pub(crate) mod cursor;
#[cfg(windows)]
mod encoder;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod packets;
#[cfg(windows)]
mod preview;
#[cfg(all(test, windows))]
mod tests;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod mouse;
#[cfg(windows)]
mod rotate;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use apps::{App, running_apps};
#[cfg(windows)]
pub use audio::{Microphone, microphones};
#[cfg(windows)]
pub use packets::{AacEncoder, MfVideoEncoder, Mp4Sink};

#[derive(Clone, Debug)]
pub struct Params {
    /// Every output the region overlaps, all on one adapter.
    pub sources: Vec<Source>,
    /// Capture region in desktop pixels; width and height must be even. Parts no source
    /// covers stay black.
    pub region: Rect,
    /// Stream frame rate: the fastest source's exact refresh rate, or a lower cap. Captures
    /// that land in the same 1/fps slot are merged, so a cap simply keeps the latest image.
    pub fps: f64,
    pub codec: Codec,
    /// Constant quality on h.264's 0-51 scale: lower = better quality and bigger files.
    pub qp: u32,
    /// Encoder quality-vs-speed knob, 0 (fastest) ..= 100 (best).
    pub effort: u32,
    /// Seconds between keyframes.
    pub keyframe_secs: f64,
    /// An average bitrate (bit/s) instead of the constant `qp`.
    pub bitrate: Option<u32>,
    pub draw_cursor: bool,
    /// Click highlights; `None` = off (no mouse hook).
    pub clicks: Option<ClickHighlights>,
    /// Keystroke overlay; `None` = off (no keyboard hook).
    pub keys: Option<KeyOverlay>,
    pub audio: Vec<AudioSource>,
    pub track_names: Vec<String>,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug)]
pub struct ClickHighlights {
    /// Drawn into the video; otherwise saved in the file for the trimmer.
    pub burn_in: bool,
    pub accent: [u8; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct KeyOverlay {
    /// `Shortcuts` or `All` (`Off` means the whole option is `None`).
    pub level: glint_core::config::Keystrokes,
    /// Drawn into the video; otherwise saved in the file for the trimmer.
    pub burn_in: bool,
    pub pos: glint_core::record::keys::Position,
    pub accent: [u8; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub adapter_idx: u32,
    pub output_idx: u32,
    /// The output's desktop rectangle when the region was picked.
    pub desktop: Rect,
}

#[cfg(windows)]
pub fn start(
    p: Params,
    on_done: impl FnOnce(Result<glint_core::record::pipeline::Outcome, String>) + Send + 'static,
) -> Result<glint_core::record::pipeline::Starting, String> {
    glint_core::record::pipeline::start(win::Windows(p), on_done)
}

/// Records through the packet path: the video encoder ([`MfVideoEncoder`]) and AAC encoders hand
/// their packets to the sink `sink` opens on the encoder thread, an [`Mp4Sink`] or afterglow's
/// replay buffer.
#[cfg(windows)]
pub fn start_packets<S: glint_core::record::pipeline::PacketSink + 'static>(
    p: Params,
    sink: impl FnOnce() -> Result<S, String> + Send + 'static,
    on_done: impl FnOnce(Result<glint_core::record::pipeline::Outcome, String>) + Send + 'static,
) -> Result<glint_core::record::pipeline::Starting, String> {
    let backend = win::Packets { params: p, make: sink, sink: std::marker::PhantomData };
    glint_core::record::pipeline::start(backend, on_done)
}

pub trait Ctx<T> {
    fn ctx(self, what: &str) -> Result<T, String>;
}
impl<T> Ctx<T> for windows::core::Result<T> {
    fn ctx(self, what: &str) -> Result<T, String> {
        self.map_err(|e| format!("{what}: {} (0x{:08X})", e.message(), e.code().0 as u32))
    }
}
