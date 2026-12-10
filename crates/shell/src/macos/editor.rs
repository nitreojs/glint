use std::ffi::{CString, c_char, c_void};
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use glint_core::geom::{rect::Rect, snap};
use glint_core::markup::selection;

use super::graphics::{self, Area, Canvas};
use super::{Image, PinLocation, ShotOptions};

pub use glint_core::markup::Output as EditOutput;

type EditorHandler = fn(Result<Option<(Image<'_>, EditOutput)>, String>);

pub struct Setup {
    pub image: graphics::Image,
    pub selection: Rect,
    pub pointer: (i32, i32),
    pub draw_first: bool,
    pub scale: f32,
    pub monitors: Vec<Rect>,
    pub windows: Vec<Rect>,
    pub elements: Elements,
}

pub struct Elements {
    desktop: PinLocation,
    size: (u32, u32),
    mode: u8,
}

impl Elements {
    pub fn hit(&self, point: (i32, i32), mods: Mods) -> Option<Rect> {
        if mods.option || self.mode == 0 || (self.mode == 1 && !mods.shift) {
            return None;
        }
        let mut result = MaybeUninit::uninit();
        unsafe {
            glint_mac_editor_element(self.desktop, self.size.0, self.size.1, point.into(), result.as_mut_ptr())
                .then(|| result.assume_init().into())
        }
    }
}

pub struct Crop {
    pub pixels: Vec<u32>,
    pub rect: Rect,
    pub alpha: bool,
    pub output: EditOutput,
}

#[derive(Default)]
pub struct Update {
    pub redraw: bool,
    pub dirty: Option<Rect>,
    pub close: bool,
    pub text: bool,
    pub cursor: u32,
    pub tick_millis: u32,
    pub guide: Option<Guide>,
}

pub struct Guide {
    pub at: (i32, i32),
    pub clear: Rect,
    pub toward: (bool, bool),
}

pub struct Control {
    pub rect: Rect,
    pub name: String,
    pub enabled: bool,
}

#[derive(Clone, Copy)]
pub enum Pointer {
    Move,
    Down,
    Up,
    Right,
}

#[derive(Clone, Copy)]
pub enum Input {
    Pointer(Pointer, (i32, i32), Mods),
    Key { code: u32, pressed: bool, mods: Mods },
    Text(u16),
    Scroll(i32, Mods),
    Tick,
}

#[derive(Clone, Copy)]
pub struct Mods {
    pub control: bool,
    pub command: bool,
    pub option: bool,
    pub shift: bool,
}

pub trait Editor {
    fn send(&mut self, input: Input) -> Update;
    fn paint(&mut self, canvas: &Canvas, dirty: Rect) -> Result<(), String>;
    fn controls(&self) -> Vec<Control>;
    fn finish(&mut self) -> Result<Option<Crop>, String>;
}

#[repr(C)]
struct Pixel {
    x: i32,
    y: i32,
}

impl From<(i32, i32)> for Pixel {
    fn from((x, y): (i32, i32)) -> Self {
        Self { x, y }
    }
}

#[repr(C)]
struct Geometry {
    region: Area,
    desktop: PinLocation,
    pointer: Pixel,
    options: ShotOptions,
}

#[repr(C)]
struct NativeInput {
    kind: u32,
    value: u32,
    point: Pixel,
    mods: u32,
    delta: i32,
}

impl NativeInput {
    fn into_input(self) -> Input {
        let mods = Mods {
            control: self.mods & 1 != 0,
            command: self.mods & 2 != 0,
            option: self.mods & 4 != 0,
            shift: self.mods & 8 != 0,
        };
        let point = (self.point.x, self.point.y);
        match self.kind {
            0 => Input::Pointer(Pointer::Move, point, mods),
            1 => Input::Pointer(Pointer::Down, point, mods),
            2 => Input::Pointer(Pointer::Up, point, mods),
            3 => Input::Pointer(Pointer::Right, point, mods),
            4 | 5 => Input::Key { code: self.value, pressed: self.kind == 4, mods },
            6 => Input::Text(self.value as u16),
            7 => Input::Scroll(self.delta, mods),
            _ => Input::Tick,
        }
    }
}

#[repr(C)]
struct NativeUpdate {
    redraw: bool,
    close: bool,
    text: bool,
    cursor: u32,
    tick_millis: u32,
    guide: bool,
    left: bool,
    top: bool,
    aim: Pixel,
    clear: Area,
    dirty: Area,
}

impl From<Update> for NativeUpdate {
    fn from(update: Update) -> Self {
        let guide = update.guide.is_some();
        let data = update.guide.unwrap_or(Guide { at: (0, 0), clear: Rect::default(), toward: (false, false) });
        Self {
            redraw: update.redraw, close: update.close, text: update.text, cursor: update.cursor,
            tick_millis: update.tick_millis, guide, left: data.toward.0, top: data.toward.1, aim: data.at.into(),
            clear: data.clear.into(), dirty: update.dirty.unwrap_or_default().into(),
        }
    }
}

type ReadTarget = unsafe extern "C" fn(*mut c_void, bool, Area);
type ReadControl = unsafe extern "C" fn(*mut c_void, Area, *const c_char, bool);

#[repr(C)]
struct Callbacks {
    send: unsafe extern "C" fn(*mut c_void, NativeInput) -> NativeUpdate,
    paint: unsafe extern "C" fn(*mut c_void, *mut c_void, Area) -> bool,
    controls: unsafe extern "C" fn(*mut c_void, ReadControl, *mut c_void),
    closed: unsafe extern "C" fn(*mut c_void),
}

unsafe extern "C" {
    fn glint_mac_editor_element(desktop: PinLocation, width: u32, height: u32, at: Pixel, out: *mut Area) -> bool;
    fn glint_mac_editor_geometry(
        shot: *const c_void, width: u32, height: u32, out: *mut Geometry, read: ReadTarget, context: *mut c_void,
    ) -> bool;
    fn glint_mac_open_editor(
        image: *mut c_void, shot: *const c_void, callbacks: Callbacks, context: *mut c_void,
    ) -> bool;
    fn glint_cg_finished_image(pixels: *const u32, width: usize, height: usize, opaque: bool) -> *mut c_void;
    fn glint_cgimage_release(image: *mut c_void);
}

struct Session {
    editor: Box<dyn Editor>,
    geometry: Geometry,
    dimensions: (u32, u32),
    handler: EditorHandler,
    error: Option<String>,
}

impl Image<'_> {
    pub fn edit(&self, create: impl FnOnce(Setup) -> Result<Box<dyn Editor>, String>, handler: EditorHandler) -> Result<(), String> {
        unsafe extern "C" fn collect(user: *mut c_void, screen: bool, area: Area) {
            let (monitors, windows) = unsafe { &mut *user.cast::<(Vec<Rect>, Vec<Rect>)>() };
            if screen { monitors } else { windows }.push(area.into());
        }

        let image = unsafe { graphics::Image::from_cgimage(self.raw) }.ok_or("couldn't read the screenshot")?;
        let mut geometry = MaybeUninit::uninit();
        let mut targets: (Vec<Rect>, Vec<Rect>) = (Vec::new(), Vec::new());
        if !unsafe {
            glint_mac_editor_geometry(self.selection, image.w, image.h, geometry.as_mut_ptr(), collect,
                (&mut targets as *mut (Vec<Rect>, Vec<Rect>)).cast())
        } {
            return Err("couldn't find the screenshot editor window".into());
        }
        let geometry = unsafe { geometry.assume_init() };
        let dimensions = (image.w, image.h);
        let full = Rect { x: 0, y: 0, w: image.w as i32, h: image.h as i32 };
        let selection = full.intersect(&geometry.region.into()).ok_or("the selection is empty")?;
        let (monitors, windows) = targets;
        let editor = create(Setup {
            scale: image.w as f32 / geometry.desktop.w as f32,
            image,
            selection,
            pointer: (geometry.pointer.x, geometry.pointer.y),
            draw_first: geometry.options.draw_first,
            monitors,
            windows,
            elements: Elements { desktop: geometry.desktop, size: dimensions, mode: geometry.options.elements },
        })?;
        let session = Box::into_raw(Box::new(Session { editor, dimensions, geometry, handler, error: None }));
        if !unsafe { glint_mac_open_editor(self.raw.as_ptr(), self.selection, Callbacks { send, paint, controls, closed }, session.cast()) } {
            drop(unsafe { Box::from_raw(session) });
            return Err("couldn't open the screenshot editor".into());
        }
        Ok(())
    }
}

unsafe extern "C" fn send(user: *mut c_void, event: NativeInput) -> NativeUpdate {
    let session = unsafe { &mut *user.cast::<Session>() };
    session.editor.send(event.into_input()).into()
}

unsafe extern "C" fn paint(user: *mut c_void, context: *mut c_void, dirty: Area) -> bool {
    let session = unsafe { &mut *user.cast::<Session>() };
    let Some(context) = NonNull::new(context) else { return true };
    let canvas = unsafe { Canvas::from_context(context) };
    if let Err(error) = session.editor.paint(&canvas, dirty.into()) {
        session.error = Some(error);
        false
    } else {
        true
    }
}

unsafe extern "C" fn controls(user: *mut c_void, read: ReadControl, context: *mut c_void) {
    let session = unsafe { &*user.cast::<Session>() };
    for control in session.editor.controls() {
        if let Ok(name) = CString::new(control.name) {
            unsafe { read(context, control.rect.into(), name.as_ptr(), control.enabled) };
        }
    }
}

unsafe extern "C" fn closed(user: *mut c_void) {
    let mut session = unsafe { Box::from_raw(user.cast::<Session>()) };
    let result = session.error.take().map_or_else(|| session.editor.finish(), Err);
    let crop = match result {
        Ok(Some(crop)) => crop,
        Ok(None) => return (session.handler)(Ok(None)),
        Err(error) => return (session.handler)(Err(error)),
    };
    let Rect { x, y, w, h } = crop.rect;
    let raw = unsafe { glint_cg_finished_image(crop.pixels.as_ptr(), w as usize, h as usize, !crop.alpha) };
    let Some(raw) = NonNull::new(raw) else { return (session.handler)(Err("couldn't build the edited image".into())) };
    let frame = session.geometry.desktop;
    let (sx, sy) = (frame.w / f64::from(session.dimensions.0), frame.h / f64::from(session.dimensions.1));
    let pin = PinLocation {
        x: frame.x + f64::from(x) * sx,
        y: frame.y + frame.h - f64::from(y + h) * sy,
        w: f64::from(w) * sx,
        h: f64::from(h) * sy,
    };
    (session.handler)(Ok(Some((Image {
        raw, selection: std::ptr::null(), pin_location: Some(pin), lifetime: PhantomData,
    }, crop.output))));
    unsafe { glint_cgimage_release(raw.as_ptr()) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_snap_new(
    windows: *const Area, window_count: usize, screens: *const Area, screen_count: usize,
) -> *mut c_void {
    fn rects(ptr: *const Area, count: usize) -> Vec<Rect> {
        if count == 0 { return Vec::new(); }
        unsafe { std::slice::from_raw_parts(ptr, count) }.iter().copied().map(Rect::from).collect()
    }
    let edges = snap::visible(&rects(windows, window_count), &[], &rects(screens, screen_count));
    Box::into_raw(Box::new(edges)).cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_snap_free(targets: *mut c_void) {
    drop(unsafe { Box::from_raw(targets.cast::<snap::Edges>()) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_loupe_layout(at: Pixel, screen: Area, left: bool, top: bool, cells: *mut i32) -> Area {
    let monitor = Rect::from(screen);
    let w = selection::LOUPE_CELLS * 10 + 4;
    let h = w + 4 + 26;
    unsafe { *cells = selection::LOUPE_CELLS };
    Area {
        x: selection::beside(at.x, w, 16, left, (monitor.x, monitor.right())),
        y: selection::beside(at.y, h, 16, top, (monitor.y, monitor.bottom())),
        w, h,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_snap_point(at: Pixel, targets: *const c_void, scale: f32, enabled: bool) -> Pixel {
    let Some(to) = (unsafe { targets.cast::<snap::Edges>().as_ref() }).filter(|_| enabled) else { return at };
    selection::snap_point((at.x, at.y), to, snap::threshold(scale)).into()
}
