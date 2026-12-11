use std::cell::LazyCell;
use std::sync::mpsc;
use std::time::Duration;

use glint_core::config::audio::{AudioSource, SourceKind, app_name};
use glint_core::log::log;
use glint_core::record::mix::{Format, HNS, Mix, Placement, RATE, Sample, hns_to_frames};
use glint_core::record::pipeline::AudioInput;
use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_FriendlyName, PKEY_DeviceInterface_FriendlyName};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::{VT_BLOB, VT_LPWSTR};
use windows::core::{HSTRING, Interface, Ref, implement};

use super::Ctx;
use super::apps::{Proc, processes, roots};

const BUFFER: i64 = HNS / 2;
const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(2);
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

struct Client {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    format: Format,
    placement: Placement,
    pid: Option<u32>,
}

enum Target {
    /// The chosen device, or without one the default device of `flow`, followed when it changes.
    Device { flow: EDataFlow, chosen: Option<String>, opened: Option<String> },
    App { exe: String },
    DesktopExcept { exe: String },
}

pub(super) struct Source {
    name: String,
    gain: f32,
    target: Target,
    clients: Vec<Client>,
    mix: Mix,
    scratch: Vec<f32>,
    seen_app: bool,
    failed: Vec<u32>,
    /// Why the device went away, until it's opened again.
    lost: Option<String>,
}

// wasapi objects are free-threaded; after the move only the audio thread touches them.
unsafe impl Send for Source {}

unsafe fn open(cfg: &AudioSource) -> Result<Source, String> {
    unsafe {
        let gain = cfg.volume as f32 / 100.0;
        let source = |name: String, target, clients: Vec<Client>| {
            let seen_app = !clients.is_empty();
            let (mix, scratch, failed) = (Mix::default(), Vec::new(), Vec::new());
            Source { name, gain, target, clients, mix, scratch, seen_app, failed, lost: None }
        };
        match cfg.kind {
            SourceKind::Desktop if !app_name(&cfg.exclude).is_empty() => {
                let exe = app_name(&cfg.exclude);
                let client = match roots(&processes(), &exe).first() {
                    Some(&pid) => process_loopback(pid, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE),
                    None => device(eRender, None).map(|(client, _)| client),
                };
                let client = client.map_err(|e| format!("desktop audio unavailable: {e}"))?;
                Ok(source(cfg.label(None), Target::DesktopExcept { exe }, vec![client]))
            }
            SourceKind::Desktop => {
                let (client, opened) = device(eRender, None).map_err(|e| format!("desktop audio unavailable: {e}"))?;
                let target = Target::Device { flow: eRender, chosen: None, opened };
                Ok(source(cfg.label(None), target, vec![client]))
            }
            SourceKind::Mic => {
                let chosen = (!cfg.device.is_empty()).then(|| cfg.device.clone());
                let (client, opened) = device(eCapture, chosen.as_deref()).map_err(|e| format!("microphone unavailable: {e}"))?;
                let label = microphones().0.into_iter().find(|m| Some(&m.id) == opened.as_ref()).map(|m| m.label);
                let target = Target::Device { flow: eCapture, chosen, opened };
                Ok(source(cfg.label(label.as_deref()), target, vec![client]))
            }
            SourceKind::App => {
                let exe = app_name(&cfg.app);
                let (mut clients, mut failed, mut error) = (Vec::new(), Vec::new(), None);
                for pid in roots(&processes(), &exe) {
                    match process_loopback(pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE) {
                        Ok(c) => clients.push(c),
                        Err(e) => {
                            log(&format!("audio: {exe} (pid {pid}): {e}"));
                            failed.push(pid);
                            error = Some(e);
                        }
                    }
                }
                if let (true, Some(e)) = (clients.is_empty(), error) {
                    return Err(format!("{exe} unavailable: {e}"));
                }
                let mut s = source(exe.clone(), Target::App { exe }, clients);
                s.failed = failed;
                Ok(s)
            }
        }
    }
}

/// The chosen device, or the default one of `flow`. The mic uses the console role: opening the
/// communications device makes windows duck other sounds.
unsafe fn find(flow: EDataFlow, chosen: Option<&str>) -> Result<IMMDevice, String> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ctx("MMDeviceEnumerator")?;
        match chosen {
            Some(id) => en.GetDevice(&HSTRING::from(id)).ctx("the chosen microphone isn't connected"),
            None if flow == eCapture => en.GetDefaultAudioEndpoint(eCapture, eConsole).ctx("no default microphone"),
            None => en.GetDefaultAudioEndpoint(flow, eConsole).ctx("no default playback device"),
        }
    }
}

/// Opens [`find`]'s device: its client and its id.
unsafe fn device(flow: EDataFlow, chosen: Option<&str>) -> Result<(Client, Option<String>), String> {
    unsafe {
        let dev = find(flow, chosen)?;
        Ok((endpoint(flow, &dev)?, device_id(&dev)))
    }
}

unsafe fn endpoint(flow: EDataFlow, dev: &IMMDevice) -> Result<Client, String> {
    unsafe {
        let flags = if flow == eRender { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ctx("IMMDevice::Activate")?;
        let mix = client.GetMixFormat().ctx("IAudioClient::GetMixFormat")?;
        let format = format_of(mix);
        let init = format.is_ok().then(|| client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, mix, None));
        CoTaskMemFree(Some(mix as _));
        let format = format?;
        if let Some(r) = init {
            r.ctx("IAudioClient::Initialize")?;
        }
        let capture: IAudioCaptureClient = client.GetService().ctx("IAudioClient::GetService")?;
        let placement = Placement::new(format.rate);
        Ok(Client { client, capture, format, placement, pid: None })
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(mpsc::SyncSender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

// process loopback has no mix format (GetMixFormat fails); it delivers the format Initialize asks for.
unsafe fn process_loopback(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<Client, String> {
    unsafe {
        let params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: mode,
                },
            },
        };
        // the windows crate drops PROPVARIANT with PropVariantClear, which would CoTaskMemFree the stack blob.
        let mut pv = std::mem::ManuallyDrop::new(PROPVARIANT::default());
        let v = &mut pv.Anonymous.Anonymous;
        v.vt = VT_BLOB;
        v.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: &params as *const _ as *mut u8,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*pv), &handler)
            .ctx("ActivateAudioInterfaceAsync")?;
        rx.recv_timeout(ACTIVATE_TIMEOUT).map_err(|_| "process loopback activation timed out".to_string())?;
        let mut hr = windows::core::HRESULT(0);
        let mut iface = None;
        op.GetActivateResult(&mut hr, &mut iface).ctx("GetActivateResult")?;
        hr.ok().ctx("process loopback activation")?;
        let client: IAudioClient = iface.ok_or("process loopback activation returned nothing")?.cast().ctx("IAudioClient")?;
        let wf = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, BUFFER, 0, &wf, None)
            .ctx("IAudioClient::Initialize (process loopback)")?;
        let capture: IAudioCaptureClient = client.GetService().ctx("IAudioClient::GetService")?;
        let format = Format::new(RATE, Sample::F32, 2, 0)?;
        let placement = Placement::new(RATE);
        Ok(Client { client, capture, format, placement, pid: Some(pid) })
    }
}

unsafe fn format_of(wf: *const WAVEFORMATEX) -> Result<Format, String> {
    unsafe {
        let w = std::ptr::read_unaligned(wf);
        let (tag, mask) = if w.wFormatTag == WAVE_FORMAT_EXTENSIBLE && w.cbSize >= 22 {
            let x = std::ptr::read_unaligned(wf as *const WAVEFORMATEXTENSIBLE);
            (x.SubFormat.data1 as u16, x.dwChannelMask)
        } else {
            (w.wFormatTag, 0)
        };
        let (bits, rate, channels, block) = (w.wBitsPerSample, w.nSamplesPerSec, w.nChannels, w.nBlockAlign);
        let sample = match (tag, bits) {
            (WAVE_FORMAT_IEEE_FLOAT, 32) => Sample::F32,
            (WAVE_FORMAT_PCM, 16) => Sample::I16,
            (WAVE_FORMAT_PCM, 24) => Sample::I24,
            (WAVE_FORMAT_PCM, 32) => Sample::I32,
            _ => return Err(format!("unsupported mix format (tag {tag:#x}, {bits} bits)")),
        };
        let format = Format::new(rate, sample, channels as usize, mask)?;
        if format.block != block as usize {
            return Err(format!("unexpected block size {block} for {channels} channels of {bits} bits"));
        }
        Ok(format)
    }
}

impl Client {
    unsafe fn read(&mut self, origin: i64, mix: &mut Mix, scratch: &mut Vec<f32>) -> windows::core::Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                scratch.clear();
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    scratch.resize(frames as usize * 2, 0.0);
                } else {
                    let bytes = std::slice::from_raw_parts(data, frames as usize * self.format.block);
                    self.format.decode(bytes, scratch);
                }
                self.capture.ReleaseBuffer(frames)?;
                // u64QPCPosition is the capture time in 100 ns units of the performance counter
                let at = (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && at != 0)
                    .then(|| hns_to_frames(at as i64 - origin));
                let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                self.placement.push(at, scratch, gap, mix);
            }
            Ok(())
        }
    }
}

impl Source {
    unsafe fn drain(&mut self, origin: i64) {
        let mut i = 0;
        while i < self.clients.len() {
            let c = &mut self.clients[i];
            let Err(e) = (unsafe { c.read(origin, &mut self.mix, &mut self.scratch) }) else {
                i += 1;
                continue;
            };
            log(&format!("audio: {} stopped: {} (0x{:08X})", self.name, e.message(), e.code().0 as u32));
            let gone = self.clients.remove(i);
            self.failed.extend(gone.pid);
            if !matches!(self.target, Target::App { .. }) {
                self.lost = Some(e.message().to_string());
            }
        }
    }

    /// Stops the clients after taking what they still hold, and records from `client` instead.
    unsafe fn replace(&mut self, client: Client, origin: i64) {
        for mut old in std::mem::take(&mut self.clients) {
            unsafe {
                let _ = old.read(origin, &mut self.mix, &mut self.scratch);
                let _ = old.client.Stop();
            }
        }
        self.clients.push(client);
    }

    /// Reopens a lost device, and moves a source following the default device to the new default.
    unsafe fn reopen(&mut self, origin: i64) {
        let Target::Device { flow, chosen, opened } = &self.target else { return };
        let flow = *flow;
        let chosen = chosen.clone();
        let default = match chosen {
            None => unsafe { find(flow, None) }.ok().and_then(|d| unsafe { device_id(&d) }),
            Some(_) => None,
        };
        let moved = opened.is_some() && default.is_some() && default != *opened;
        if !self.clients.is_empty() && !moved {
            return;
        }
        let Ok((client, id)) = (unsafe { device(flow, chosen.as_deref()) }) else { return };
        if unsafe { client.client.Start() }.is_err() {
            return;
        }
        match self.lost.take() {
            Some(_) => log(&format!("audio: {} is back", self.name)),
            None => log(&format!("audio: {} moved to the new default device", self.name)),
        }
        unsafe { self.replace(client, origin) };
        if let Target::Device { opened, .. } = &mut self.target {
            *opened = id;
        }
    }

    unsafe fn follow(&mut self, procs: &LazyCell<Vec<Proc>>, origin: i64) {
        unsafe {
            match &self.target {
                Target::Device { .. } => self.reopen(origin),
                Target::App { exe } => {
                    for pid in roots(procs, exe) {
                        if self.clients.iter().any(|c| c.pid == Some(pid)) || self.failed.contains(&pid) {
                            continue;
                        }
                        match process_loopback(pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE) {
                            Ok(c) if c.client.Start().is_ok() => {
                                log(&format!("audio: {exe} started (pid {pid}), recording it"));
                                self.seen_app = true;
                                self.clients.push(c);
                            }
                            Ok(_) => {
                                log(&format!("audio: {exe} (pid {pid}) failed to start"));
                                self.failed.push(pid);
                            }
                            Err(e) => {
                                log(&format!("audio: {exe} (pid {pid}): {e}"));
                                self.failed.push(pid);
                            }
                        }
                    }
                }
                Target::DesktopExcept { exe } => {
                    let exe = exe.clone();
                    let pid = roots(procs, &exe).first().copied().filter(|pid| !self.failed.contains(pid));
                    let Some(pid) = pid else {
                        if self.clients.is_empty()
                            && let Ok((client, _)) = device(eRender, None)
                            && client.client.Start().is_ok()
                        {
                            log(&format!("audio: {} is back", self.name));
                            self.lost = None;
                            self.clients.push(client);
                        }
                        return;
                    };
                    if self.clients.iter().any(|c| c.pid == Some(pid)) {
                        return;
                    }
                    match process_loopback(pid, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE) {
                        Ok(c) if c.client.Start().is_ok() => {
                            log(&format!("audio: {exe} started (pid {pid}), leaving it out of desktop audio"));
                            self.lost = None;
                            self.replace(c, origin);
                        }
                        Ok(_) => {
                            log(&format!("audio: desktop without {exe} failed to start"));
                            self.failed.push(pid);
                        }
                        Err(e) => {
                            log(&format!("audio: desktop without {exe}: {e}"));
                            self.failed.push(pid);
                        }
                    }
                }
            }
        }
    }
}

impl AudioInput for Source {
    fn open(config: &AudioSource) -> Result<Self, String> {
        unsafe { open(config) }
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn gain(&self) -> f32 {
        self.gain
    }

    fn start(&mut self, issues: &mut Vec<String>) {
        let name = &self.name;
        self.clients.retain(|c| match unsafe { c.client.Start() } {
            Ok(()) => true,
            Err(e) => {
                issues.push(format!("{name} failed to start: {}", e.message()));
                false
            }
        });
    }

    fn read(&mut self, origin: i64) {
        unsafe { self.drain(origin) }
    }

    fn rescan(sources: &mut [Self], origin: i64) {
        let procs: LazyCell<Vec<Proc>> = LazyCell::new(processes);
        for s in sources {
            unsafe { s.follow(&procs, origin) };
        }
    }

    fn take(&mut self, upto: i64) -> Vec<f32> {
        self.mix.take(upto)
    }

    fn finish(&mut self, issues: &mut Vec<String>, notes: &mut Vec<String>) {
        for c in &self.clients {
            let _ = unsafe { c.client.Stop() };
        }
        if let Some(reason) = &self.lost {
            issues.push(format!("{} stopped: {reason}", self.name));
        }
        if !self.seen_app {
            notes.push(format!("{} wasn't running, its track is silent", self.name));
        }
    }
}

unsafe fn property(dev: &IMMDevice, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let mut v = store.GetValue(key).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let name = (inner.vt == VT_LPWSTR).then(|| inner.Anonymous.pwszVal.to_string().ok()).flatten();
        let _ = PropVariantClear(&mut v);
        name.filter(|n| !n.is_empty())
    }
}

unsafe fn device_id(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let pid = dev.GetId().ok()?;
        let id = pid.to_string().ok();
        CoTaskMemFree(Some(pid.0 as _));
        id
    }
}

pub struct Microphone {
    pub id: String,
    pub name: String,
    pub label: String,
}

// the friendly name is "<endpoint> (<device>)", e.g. "Microphone (Shure MV7)".
pub fn microphones() -> (Vec<Microphone>, Option<String>) {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let found = capture_devices();
    if com {
        unsafe { CoUninitialize() };
    }
    found
}

fn capture_devices() -> (Vec<Microphone>, Option<String>) {
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return (Vec::new(), None);
        };
        let mut mics = Vec::new();
        if let Ok(all) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
            for i in 0..all.GetCount().unwrap_or(0) {
                let Ok(dev) = all.Item(i) else { continue };
                let Some(id) = device_id(&dev) else { continue };
                let name = property(&dev, &PKEY_Device_FriendlyName).unwrap_or_else(|| id.clone());
                let label = property(&dev, &PKEY_DeviceInterface_FriendlyName).unwrap_or_else(|| name.clone());
                mics.push(Microphone { id, name, label });
            }
        }
        let shared: Vec<String> =
            mics.iter().filter(|m| mics.iter().filter(|o| o.label == m.label).count() > 1).map(|m| m.id.clone()).collect();
        for m in mics.iter_mut().filter(|m| shared.contains(&m.id)) {
            m.label = m.name.clone();
        }
        let default = en.GetDefaultAudioEndpoint(eCapture, eConsole).ok().and_then(|d| device_id(&d));
        (mics, default)
    }
}
