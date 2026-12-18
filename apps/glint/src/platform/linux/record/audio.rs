use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::time::{Duration, Instant};

use glint_core::config::{
    Config,
    audio::{MAX_TRACKS, SourceKind},
};

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Selection {
    pub(crate) system: bool,
    pub(crate) mic: Option<String>,
}

pub(crate) fn validate(cfg: &Config) -> Result<Selection, String> {
    let mut selected = Selection::default();
    for source in cfg.audio_sources.iter().filter(|s| s.enabled) {
        let label = match source.kind {
            SourceKind::App => return Err("disable app audio sources to record on linux".into()),
            SourceKind::Desktop if !selected.system => {
                selected.system = true;
                "system sound"
            }
            SourceKind::Mic if selected.mic.is_none() => {
                selected.mic = Some(source.device.clone());
                "microphone"
            }
            _ => {
                return Err(format!(
                    "disable duplicate {} sources to record on linux",
                    source.kind.name()
                ));
            }
        };
        if !source.exclude.trim().is_empty() {
            return Err(format!("clear the app exclusion on {label} to record on linux"));
        }
        if source.volume != 100 {
            return Err(format!("reset {label} volume to 100% or disable it to record on linux"));
        }
        if source.tracks.is_empty() || source.tracks.iter().any(|t| !(1..=MAX_TRACKS).contains(t)) {
            return Err(format!(
                "assign {label} to valid tracks (1-{MAX_TRACKS}) or disable it. linux records each source separately"
            ));
        }
    }
    Ok(selected)
}

#[derive(Debug)]
pub(crate) struct Packet {
    pub(crate) system: bool,
    pub(crate) at: Instant,
    pub(crate) samples: Vec<f32>,
}

unsafe extern "C" {
    fn glint_audio_open(system: bool, mic: *const c_char, list: *mut c_void, error: *mut c_char) -> *mut c_void;
    fn glint_audio_close(audio: *mut c_void);
    fn glint_audio_status(audio: *mut c_void) -> *const c_char;
    fn glint_audio_drain(audio: *mut c_void, packets: *mut c_void) -> *const c_char;
    fn glint_audio_now() -> u64;
}

type Devices = Vec<(String, String)>;

// Both callbacks run synchronously with the caller's exclusive borrow. The
// strings and mapped samples are borrowed only for the duration of the call.
#[unsafe(no_mangle)]
unsafe extern "C" fn glint_audio_device(list: *mut Devices, name: *const c_char, label: *const c_char) {
    unsafe {
        if let Ok(id) = CStr::from_ptr(name).to_str() {
            (*list).push((id.into(), CStr::from_ptr(label).to_string_lossy().into_owned()));
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_audio_packet(capture: *mut Capture, system: bool, start: u64, data: *const f32, len: usize) {
    unsafe {
        let capture = &mut *capture;
        let offset = Duration::from_nanos(start.abs_diff(capture.clock));
        let at = if start < capture.clock {
            capture.anchor - offset
        } else {
            capture.anchor + offset
        };
        let samples = std::slice::from_raw_parts(data, len).to_vec();
        capture.packets.push(Packet { system, at, samples });
    }
}

pub(crate) fn devices() -> Result<Devices, String> {
    let mut list = Devices::new();
    drop(connect(false, ptr::null(), ptr::from_mut(&mut list).cast())?);
    list.sort();
    Ok(list)
}

pub(crate) struct Capture {
    audio: *mut c_void,
    // Map the two monotonic clocks once, independently of drain scheduling.
    anchor: Instant,
    clock: u64,
    packets: Vec<Packet>,
}

fn connect(system: bool, mic: *const c_char, list: *mut c_void) -> Result<Capture, String> {
    let mut error = [0; 256];
    let mut audio = ptr::null_mut();
    if system || !mic.is_null() || !list.is_null() {
        audio = unsafe { glint_audio_open(system, mic, list, error.as_mut_ptr()) };
        if audio.is_null() {
            return Err(unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy().into_owned());
        }
    }
    Ok(Capture {
        audio,
        anchor: Instant::now(),
        clock: unsafe { glint_audio_now() },
        packets: Vec::new(),
    })
}

impl Capture {
    pub(crate) fn open(selection: &Selection) -> Result<Self, String> {
        let mic = selection
            .mic
            .as_deref()
            .map(CString::new)
            .transpose()
            .map_err(|_| "invalid microphone name")?;
        connect(
            selection.system,
            mic.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            ptr::null_mut(),
        )
    }

    pub(super) fn status(&self) -> Result<(), String> {
        let error = unsafe { glint_audio_status(self.audio) };
        if error.is_null() {
            return Ok(());
        }
        Err(unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned())
    }

    pub(crate) fn drain(&mut self) -> Result<Vec<Packet>, String> {
        let error = unsafe { glint_audio_drain(self.audio, ptr::from_mut(self).cast()) };
        if !error.is_null() {
            return Err(unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned());
        }
        self.packets.sort_by_key(|p| p.at);
        Ok(std::mem::take(&mut self.packets))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { glint_audio_close(self.audio) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_core::config::audio::AudioSource;

    #[test]
    fn snapshot_only_enabled_sources() {
        let mut cfg = Config::default();
        assert_eq!(validate(&cfg).unwrap(), Selection::default());
        assert!(
            Capture::open(&Selection::default())
                .unwrap()
                .drain()
                .unwrap()
                .is_empty()
        );
        cfg.audio_sources[1].enabled = true;
        assert_eq!(validate(&cfg).unwrap().mic.as_deref(), Some(""));
        cfg.audio_sources[1].device = "usb".into();
        cfg.audio_sources[0].enabled = true;
        let selected = validate(&cfg).unwrap();
        cfg.audio_sources.clear();
        assert_eq!(
            selected,
            Selection {
                system: true,
                mic: Some("usb".into())
            }
        );
    }

    #[test]
    fn reject_unsupported_sources_even_when_they_would_not_record() {
        let mut cfg = Config {
            audio_sources: vec![AudioSource::new(SourceKind::App, 0)],
            ..Config::default()
        };
        assert!(validate(&cfg).unwrap_err().contains("app"));
        cfg.audio_sources[0].app = "player".into();
        cfg.audio_sources[0].tracks.clear();
        assert!(validate(&cfg).unwrap_err().contains("app"));
        cfg.audio_sources[0].enabled = false;
        assert_eq!(validate(&cfg).unwrap(), Selection::default());
        for kind in [SourceKind::Desktop, SourceKind::Mic] {
            let source = AudioSource::new(kind, 0);
            cfg.audio_sources = vec![source.clone(), source.clone()];
            assert!(validate(&cfg).unwrap_err().contains("duplicate"));
            cfg.audio_sources.pop();
            cfg.audio_sources[0].tracks.clear();
            assert!(validate(&cfg).unwrap_err().contains("track"));
            cfg.audio_sources[0] = source;
            cfg.audio_sources[0].volume = 99;
            assert!(validate(&cfg).unwrap_err().contains("100%"));
            cfg.audio_sources[0].volume = 100;
            cfg.audio_sources[0].exclude = "player".into();
            assert!(validate(&cfg).unwrap_err().contains("exclusion"));
        }
    }
}
