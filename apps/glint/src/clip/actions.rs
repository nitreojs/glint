use std::path::{Path, PathBuf};

use glint_core::clip::export::Settings;
use glint_core::paths::app_dir;
use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub(super) struct Saved {
    pub rect: Option<[i32; 4]>,
    pub volume: f32,
    pub export: Settings,
    #[serde(skip)]
    pub track_volumes: std::collections::BTreeMap<String, u16>,
    /// The export panel's "more options" are open.
    pub more: bool,
    /// The retired all / unmuted / mix audio choice: muted lanes now decide, and "mix" became `combine`.
    #[serde(rename = "audio", skip_serializing)]
    legacy_audio: Option<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { rect: None, volume: 1.0, export: Settings::default(), track_volumes: Default::default(), more: false, legacy_audio: None }
    }
}

fn saved_path() -> PathBuf {
    app_dir().join("clip.json")
}

impl Saved {
    fn parse(text: &str) -> Saved {
        let mut s: Saved = serde_json::from_str(text).unwrap_or_default();
        if s.legacy_audio.take().as_deref() == Some("mix") {
            s.export.combine = true;
        }
        s.volume = s.volume.clamp(0.0, 1.0);
        s
    }

    pub(super) fn load() -> Saved {
        Saved::parse(&std::fs::read_to_string(saved_path()).unwrap_or_default())
    }

    pub(super) fn store(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(saved_path(), text);
        }
    }
}

pub(super) use super::backend::{open_dialog, save_dialog};

pub(super) fn show_in_folder(path: &Path) {
    let _ = glint_shell::files::reveal(path);
}

pub(super) fn open_url(url: &str) {
    let _ = glint_shell::files::open_url(url);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::export::{CodecChoice, Compress, Format};

    #[test]
    fn saved_state_tolerates_missing_and_old_fields() {
        let s = Saved::parse(r#"{"rect":[10,20,800,600]}"#);
        assert_eq!(s, Saved { rect: Some([10, 20, 800, 600]), ..Saved::default() });
        let s = Saved::parse(r#"{"volume":0.5,"audio":"mix","old":1}"#);
        assert_eq!((s.volume, s.export.combine, s.rect), (0.5, true, None));
        assert_eq!(s.legacy_audio, None);
        assert!(!serde_json::to_string(&s).unwrap().contains("audio"));
        assert!(!Saved::parse(r#"{"audio":"unmuted"}"#).export.combine);
        let s = Saved::parse(r#"{"export":{"format":"gif","target_mb":10,"gif_fps":24}}"#);
        assert_eq!((s.export.format, s.export.target_mb, s.export.gif_fps), (Format::Gif, Some(10), 24));
        assert_eq!(Saved::parse("garbage"), Saved::default());
        let s = Saved::parse(r#"{"more":true,"export":{"fps":30,"kbps":3000,"codec":"hevc"}}"#);
        assert!(s.more && !Saved::default().more);
        assert_eq!((s.export.fps, s.export.kbps, s.export.codec), (Some(30), Some(3000), CodecChoice::Hevc));
        assert_eq!(Saved::parse(r#"{"export":{"compress":"strong"}}"#).export.compress, Some(Compress::Strong));
        assert_eq!(Saved::default().export.compress, None);
    }
}
