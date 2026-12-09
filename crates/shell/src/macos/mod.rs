use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::marker::PhantomData;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Action {
    Screenshot,
    Record,
    Monitor,
    AllScreens,
    RecordWindow,
    Settings,
    Folder,
    Log,
    Recent,
    Menu,
    Reload,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum State {
    Idle,
    Selecting,
    Starting,
    Recording,
    Saving,
}

#[repr(C)]
struct Key {
    code: u32,
    modifiers: u32,
    label: *const c_char,
}

#[repr(C)]
struct File {
    label: *const c_char,
    path: *const c_char,
}

#[repr(C)]
pub struct RecordingOptions {
    pub fps: u32,
    pub cursor: bool,
    pub audio: bool,
    pub mic: bool,
    pub hevc: bool,
}

pub enum RecordingEvent {
    Cancelled,
    Started,
    Saved(u32),
    Failed(String),
}

pub struct Image<'a> {
    raw: NonNull<c_void>,
    lifetime: PhantomData<&'a ()>,
}

impl Image<'_> {
    pub fn preview(&self) {
        unsafe { glint_mac_preview_image(self.raw.as_ptr()) }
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
    fn glint_mac_set_recent(items: *const File, count: usize);
    fn glint_mac_message(title: *const c_char, message: *const c_char);
    fn glint_mac_status(message: *const c_char);
    fn glint_mac_shot(action: Action, cursor: bool, callback: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char), context: *mut c_void);
    fn glint_mac_record(window: bool, path: *const c_char, options: RecordingOptions,
        callback: unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char), context: *mut c_void);
    fn glint_mac_stop_recording();
    fn glint_mac_encode_image(image: *mut c_void, jpg: bool, quality: u32,
        callback: unsafe extern "C" fn(*mut c_void, *const u8, usize), context: *mut c_void) -> bool;
    fn glint_mac_copy_image(image: *mut c_void) -> bool;
    fn glint_mac_preview_image(image: *mut c_void);
    fn glint_mac_animations() -> bool;
    fn glint_mac_activate(pid: u32);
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

pub fn set_hotkeys(keys: &[(u32, u32, String); 4]) {
    let labels = keys.each_ref().map(|(_, _, label)| CString::new(label.as_bytes()).ok());
    let keys: [Key; 4] = std::array::from_fn(|i| Key {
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

pub fn set_recent<'a>(items: impl IntoIterator<Item = (&'a str, &'a Path)>) {
    let owned: Vec<_> = items.into_iter().filter_map(|(label, path)| Some((CString::new(label).ok()?, path_string(path).ok()?))).collect();
    let files: Vec<_> = owned.iter().map(|(label, path)| File { label: label.as_ptr(), path: path.as_ptr() }).collect();
    unsafe { glint_mac_set_recent(files.as_ptr(), files.len()) }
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

pub fn shot(action: Action, cursor: bool, handler: ShotHandler) {
    unsafe extern "C" fn dispatch(context: *mut c_void, image: *mut c_void, error: *const c_char) {
        let handler = unsafe { Box::from_raw(context.cast::<ShotHandler>()) };
        if !error.is_null() {
            handler(Err(unsafe { message_text(error) }));
        } else {
            handler(Ok(NonNull::new(image).map(|raw| Image { raw, lifetime: PhantomData })));
        }
    }
    unsafe { glint_mac_shot(action, cursor, dispatch, Box::into_raw(Box::new(handler)).cast()) }
}

pub fn record(window: bool, path: &Path, options: RecordingOptions, handler: RecordingHandler) -> Result<(), String> {
    unsafe extern "C" fn dispatch(context: *mut c_void, event: u32, duration: u32, error: *const c_char) {
        if event == 1 {
            let handler = unsafe { *context.cast::<RecordingHandler>() };
            handler(RecordingEvent::Started);
        } else {
            let handler = unsafe { Box::from_raw(context.cast::<RecordingHandler>()) };
            handler(match event {
                0 => RecordingEvent::Cancelled,
                2 => RecordingEvent::Saved(duration),
                _ => RecordingEvent::Failed(unsafe { message_text(error) }),
            });
        }
    }
    let path = path_string(path)?;
    unsafe { glint_mac_record(window, path.as_ptr(), options, dispatch, Box::into_raw(Box::new(handler)).cast()) }
    Ok(())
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
