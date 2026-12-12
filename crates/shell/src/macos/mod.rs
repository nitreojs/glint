use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::marker::PhantomData;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use glint_core::naming::Source;

pub mod clip;
pub mod editor;
pub mod graphics;
pub mod media;
pub use editor::EditOutput;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Action {
    Screenshot,
    Record,
    Monitor,
    AllScreens,
    Pause,
    RecordWindow,
    Settings,
    Folder,
    Log,
    Recent,
    Menu,
    Reload,
    Quit,
    Separator,
    Gallery,
    Trim,
    CancelUpload,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum State {
    Idle,
    Selecting,
    Starting,
    Recording,
    Saving,
    Editing,
    Countdown,
}

#[repr(C)]
struct Key {
    code: u32,
    modifiers: u32,
    label: *const c_char,
}

#[repr(C)]
struct MenuItem {
    action: Action,
    label: *const c_char,
    enabled: bool,
}

#[repr(C)]
struct File {
    label: *const c_char,
    target: *const c_char,
    link: bool,
}

#[repr(C)]
pub struct RecordingOptions {
    pub fps: u32,
    pub countdown: u32,
    pub quality: u32,
    pub cursor: bool,
    pub audio: bool,
    pub mic: bool,
    pub hevc: bool,
    pub frame: bool,
    pub clicks: bool,
    pub keys: u8,
    pub key_position: u8,
}

#[repr(C)]
struct AudioApp {
    id: *const c_char,
    name: *const c_char,
}

#[repr(C)]
struct RecordedWindow {
    id: *const c_char,
    app: *const c_char,
    title: *const c_char,
}

#[derive(Clone, Debug)]
pub struct AudioChoice {
    pub mic: bool,
    pub id: String,
    pub name: String,
}

pub enum RecordingEvent {
    Cancelled,
    Started,
    Countdown(u32),
    Saved(u32, Option<Source>),
    Failed(String),
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PinLocation {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

pub struct Image<'a> {
    raw: NonNull<c_void>,
    selection: *const c_void,
    pin_location: Option<PinLocation>,
    lifetime: PhantomData<&'a ()>,
}

impl Image<'_> {
    pub fn preview(&self) {
        unsafe { glint_mac_preview_image(self.raw.as_ptr()) }
    }

    pub fn pin(&self, handler: unsafe extern "C" fn(*mut c_void, u32)) {
        if let Some(location) = self.pin_location {
            unsafe { glint_mac_pin_image(self.raw.as_ptr(), location, handler) }
        }
    }

    /// # Safety
    /// The caller must pass a live CGImage for the whole callback.
    pub unsafe fn from_callback(raw: *mut c_void) -> Option<Self> {
        NonNull::new(raw).map(|raw| Self { raw, selection: std::ptr::null(), pin_location: None, lifetime: PhantomData })
    }

    pub fn copy(&self) -> bool {
        unsafe { glint_mac_copy_image(self.raw.as_ptr()) }
    }

    pub fn encode(&self, jpg: bool, quality: u32) -> Option<Vec<u8>> {
        unsafe extern "C" fn copy(context: *mut c_void, data: *const u8, size: usize) {
            let bytes = unsafe { std::slice::from_raw_parts(data, size) };
            unsafe { &mut *context.cast::<Vec<u8>>() }.extend_from_slice(bytes);
        }
        let mut bytes = Vec::<u8>::new();
        let success = unsafe {
            glint_mac_encode_image(self.raw.as_ptr(), jpg, quality, copy, (&mut bytes as *mut Vec<u8>).cast())
        };
        success.then_some(bytes)
    }
}

type ActionHandler = fn(Action, Option<&Path>);
type ShotHandler = fn(Result<Option<Image<'_>>, String>);
type RecordingHandler = fn(RecordingEvent);

unsafe extern "C" {
    fn glint_mac_run(callback: unsafe extern "C" fn(*mut c_void, Action, *const c_char), context: *mut c_void);
    fn glint_mac_set_hotkeys(keys: *const Key);
    fn glint_mac_set_icon(rgba: *const u8, recording: bool);
    fn glint_mac_set_state(state: State);
    fn glint_mac_set_menu(items: *const MenuItem, count: usize);
    fn glint_mac_set_recent(items: *const File, count: usize);
    fn glint_mac_finish_quit();
    fn glint_mac_uploads_finished();
    fn glint_mac_message(title: *const c_char, message: *const c_char);
    fn glint_mac_status(message: *const c_char);
    fn glint_mac_shot(action: Action, options: ShotOptions,
        callback: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *const c_char), context: *mut c_void);
    fn glint_mac_record(window: bool, path: *const c_char, options: RecordingOptions, mic: *const c_char,
        apps: *const AudioApp, count: usize,
        callback: unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, *const RecordedWindow), context: *mut c_void);
    fn glint_mac_audio_sources(callback: unsafe extern "C" fn(*mut c_void, bool, *const c_char, *const c_char),
        context: *mut c_void);
    fn glint_mac_stop_recording();
    fn glint_mac_pause_recording(pause: bool);
    fn glint_mac_cancel_recording_start();
    fn glint_mac_cancel_shot();
    fn glint_mac_encode_image(image: *mut c_void, jpg: bool, quality: u32,
        callback: unsafe extern "C" fn(*mut c_void, *const u8, usize), context: *mut c_void) -> bool;
    fn glint_mac_copy_image(image: *mut c_void) -> bool;
    fn glint_mac_preview_image(image: *mut c_void);
    fn glint_mac_pin_image(image: *mut c_void, location: PinLocation, handler: unsafe extern "C" fn(*mut c_void, u32));
    fn glint_mac_animations() -> bool;
    fn glint_mac_activate(pid: u32);
    fn glint_mac_mouse_in_view(view: *mut c_void, x: *mut f64, y: *mut f64) -> bool;
    fn glint_mac_drag_file(view: *mut c_void, path: *const c_char, width: f64, height: f64) -> bool;
    fn glint_mac_pick_files(extension: *const c_char, callback: unsafe extern "C" fn(*mut c_void, *const c_char), context: *mut c_void);
    fn glint_mac_pick_folder(current: *const c_char, callback: unsafe extern "C" fn(*mut c_void, *const c_char), context: *mut c_void);
    fn glint_mac_autostart(enabled: bool, result: unsafe extern "C" fn(*mut c_void, *const c_char), context: *mut c_void);
}

fn path_string(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| format!("invalid path {}", path.display()))
}

unsafe fn message_text(error: *const c_char) -> String {
    if error.is_null() {
        "capture failed".into()
    } else {
        unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned()
    }
}

pub fn run(mut handler: ActionHandler) {
    unsafe extern "C" fn dispatch(context: *mut c_void, action: Action, path: *const c_char) {
        let handler = unsafe { *context.cast::<ActionHandler>() };
        let path = (!path.is_null()).then(|| Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes())));
        handler(action, path);
    }
    unsafe { glint_mac_run(dispatch, (&mut handler as *mut ActionHandler).cast()) }
}

pub fn set_hotkeys(keys: &[(u32, u32, String); 5]) {
    let labels = keys.each_ref().map(|(_, _, label)| CString::new(label.as_bytes()).ok());
    let keys: [Key; 5] = std::array::from_fn(|i| Key {
        code: keys[i].0,
        modifiers: keys[i].1,
        label: labels[i].as_ref().filter(|label| !label.is_empty()).map_or(std::ptr::null(), |label| label.as_ptr()),
    });
    unsafe { glint_mac_set_hotkeys(keys.as_ptr()) }
}

pub fn set_icon(rgba: &[u8], recording: bool) {
    if rgba.len() == 32 * 32 * 4 {
        unsafe { glint_mac_set_icon(rgba.as_ptr(), recording) }
    }
}

pub fn set_state(state: State) {
    unsafe { glint_mac_set_state(state) }
}

pub fn set_menu(items: impl IntoIterator<Item = (Action, &'static str, bool)>) {
    let owned: Vec<_> = items.into_iter().filter_map(|(action, label, enabled)| Some((action, CString::new(label).ok()?, enabled))).collect();
    let items: Vec<_> = owned.iter().map(|(action, label, enabled)| MenuItem { action: *action, label: label.as_ptr(), enabled: *enabled }).collect();
    unsafe { glint_mac_set_menu(items.as_ptr(), items.len()) }
}

pub enum Recent<'a> {
    File(&'a Path),
    Link(&'a str),
}

pub fn set_recent<'a>(items: impl IntoIterator<Item = (&'a str, Recent<'a>)>) {
    let owned: Vec<_> = items.into_iter().filter_map(|(label, item)| {
        let label = CString::new(label).ok()?;
        match item {
            Recent::File(path) => Some((label, path_string(path).ok()?, false)),
            Recent::Link(url) => Some((label, CString::new(url).ok()?, true)),
        }
    }).collect();
    let files: Vec<_> = owned.iter().map(|(label, target, link)| File { label: label.as_ptr(), target: target.as_ptr(), link: *link }).collect();
    unsafe { glint_mac_set_recent(files.as_ptr(), files.len()) }
}

pub fn finish_quit() {
    unsafe { glint_mac_finish_quit() }
}

pub fn uploads_finished() {
    unsafe { glint_mac_uploads_finished() }
}

pub fn message(title: &str, message: &str) {
    if let (Ok(title), Ok(message)) = (CString::new(title), CString::new(message)) {
        unsafe { glint_mac_message(title.as_ptr(), message.as_ptr()) }
    }
}

pub fn status(message: &str) {
    if let Ok(message) = CString::new(message) {
        unsafe { glint_mac_status(message.as_ptr()) }
    }
}

#[repr(C)]
pub struct ShotOptions {
    pub cursor: bool,
    pub draw_first: bool,
    pub crosshair: bool,
    pub magnifier: bool,
    pub live: bool,
    pub elements: u8,
}

pub fn shot(action: Action, options: ShotOptions, handler: ShotHandler) {
    unsafe extern "C" fn dispatch(context: *mut c_void, image: *mut c_void, selection: *const c_void, error: *const c_char) {
        let handler = unsafe { Box::from_raw(context.cast::<ShotHandler>()) };
        if !error.is_null() {
            handler(Err(unsafe { message_text(error) }));
        } else {
            handler(Ok(NonNull::new(image).map(|raw| Image { raw, selection, pin_location: None, lifetime: PhantomData })));
        }
    }
    unsafe { glint_mac_shot(action, options, dispatch, Box::into_raw(Box::new(handler)).cast()) }
}

pub fn record(window: bool, path: &Path, options: RecordingOptions, mic: &str,
    apps: &[(String, String)], handler: RecordingHandler) -> Result<(), String> {
    unsafe extern "C" fn dispatch(context: *mut c_void, event: u32, duration: u32, error: *const c_char, window: *const RecordedWindow) {
        if event == 1 || event == 4 {
            let handler = unsafe { *context.cast::<RecordingHandler>() };
            handler(if event == 1 { RecordingEvent::Started } else { RecordingEvent::Countdown(duration) });
        } else {
            let handler = unsafe { Box::from_raw(context.cast::<RecordingHandler>()) };
            handler(match event {
                0 => RecordingEvent::Cancelled,
                2 => RecordingEvent::Saved(duration, unsafe { window.as_ref() }.map(|window| {
                    let text = |value: *const c_char| {
                        if value.is_null() { String::new() } else { unsafe { message_text(value) } }
                    };
                    Source { exe: text(window.id), app: text(window.app), title: text(window.title), path: String::new() }
                })),
                _ => RecordingEvent::Failed(unsafe { message_text(error) }),
            });
        }
    }
    let path = path_string(path)?;
    let mic = CString::new(mic).map_err(|error| error.to_string())?;
    let apps = apps.iter().map(|(id, name)| Ok((CString::new(id.as_str())?, CString::new(name.as_str())?)))
        .collect::<Result<Vec<_>, std::ffi::NulError>>().map_err(|error| error.to_string())?;
    let native: Vec<_> = apps.iter().map(|(id, name)| AudioApp { id: id.as_ptr(), name: name.as_ptr() }).collect();
    unsafe {
        glint_mac_record(window, path.as_ptr(), options, mic.as_ptr(), native.as_ptr(), native.len(),
            dispatch, Box::into_raw(Box::new(handler)).cast())
    }
    Ok(())
}

pub fn audio_sources() -> Vec<AudioChoice> {
    unsafe extern "C" fn read(ctx: *mut c_void, mic: bool, id: *const c_char, name: *const c_char) {
        unsafe { &mut *ctx.cast::<Vec<AudioChoice>>() }.push(AudioChoice {
            mic, id: unsafe { message_text(id) }, name: unsafe { message_text(name) },
        });
    }
    let mut list = Vec::new();
    unsafe { glint_mac_audio_sources(read, (&mut list as *mut Vec<AudioChoice>).cast()) };
    list
}

pub fn cancel_recording_start() {
    unsafe { glint_mac_cancel_recording_start() }
}

pub fn cancel_shot() {
    unsafe { glint_mac_cancel_shot() }
}

pub fn pause_recording(pause: bool) {
    unsafe { glint_mac_pause_recording(pause) }
}

pub fn stop_recording() {
    unsafe { glint_mac_stop_recording() }
}

pub fn activate(pid: u32) {
    unsafe { glint_mac_activate(pid) }
}

pub fn animations() -> bool {
    unsafe { glint_mac_animations() }
}

unsafe extern "C" fn collect_path(context: *mut c_void, path: *const c_char) {
    if path.is_null() {
        return;
    }
    let path = OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
    unsafe { &mut *context.cast::<Vec<PathBuf>>() }.push(PathBuf::from(path));
}

pub fn pick_files(extension: &str) -> Vec<PathBuf> {
    let Ok(extension) = CString::new(extension) else { return Vec::new() };
    let mut paths = Vec::new();
    unsafe { glint_mac_pick_files(extension.as_ptr(), collect_path, (&mut paths as *mut Vec<PathBuf>).cast()) };
    paths
}

pub fn pick_folder(current: &Path) -> Option<PathBuf> {
    let current = path_string(current).ok()?;
    let mut paths = Vec::new();
    unsafe { glint_mac_pick_folder(current.as_ptr(), collect_path, (&mut paths as *mut Vec<PathBuf>).cast()) };
    paths.pop()
}

pub fn autostart(enabled: bool) -> Result<(), String> {
    unsafe extern "C" fn finished(context: *mut c_void, error: *const c_char) {
        if !error.is_null() {
            unsafe { *context.cast::<Option<String>>() = Some(message_text(error)) };
        }
    }
    let mut error = None;
    unsafe { glint_mac_autostart(enabled, finished, (&mut error as *mut Option<String>).cast()) };
    error.map_or(Ok(()), Err)
}

/// # Safety
/// `view` must be a live AppKit view on the main thread.
pub unsafe fn mouse_in_view(view: NonNull<c_void>) -> Option<(f32, f32)> {
    let (mut x, mut y) = (0.0, 0.0);
    unsafe { glint_mac_mouse_in_view(view.as_ptr(), &mut x, &mut y) }.then_some((x as f32, y as f32))
}

/// # Safety
/// `view` must be a live AppKit view on the main thread.
pub unsafe fn drag_file(view: NonNull<c_void>, path: &Path, (width, height): (f32, f32)) -> Result<(), String> {
    let path = path_string(path)?;
    unsafe { glint_mac_drag_file(view.as_ptr(), path.as_ptr(), f64::from(width), f64::from(height)) }
        .then_some(()).ok_or_else(|| "couldn't start the native file drag".into())
}
