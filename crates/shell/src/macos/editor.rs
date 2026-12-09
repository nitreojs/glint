use std::ffi::{CString, c_char, c_void};
use std::marker::PhantomData;
use std::os::unix::ffi::OsStrExt;
use std::ptr::NonNull;

use glint_core::config::toolbar::{self, Slot, ToolKeys};
use glint_core::geom::{rect::Rect, snap};
use glint_core::markup;
use glint_core::markup::toolbar::{self as bar, Color, Item, Point};

use super::{Image, PinLocation, message_text};

#[derive(Clone, Copy)]
pub enum EditOutput {
    Default,
    Copy,
    Save,
    Pin,
    Upload,
}

type EditorHandler = fn(Result<Option<(Image<'_>, EditOutput)>, String>);

#[repr(C)]
struct Tool {
    index: u32,
    label: *const c_char,
    size_label: *const c_char,
    digit: u8,
    letter: u8,
    size: f32,
    presets: [f32; 3],
    min: f32,
    max: f32,
    step: f32,
}

#[repr(C)]
struct Area {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[repr(C)]
struct ToolbarCell {
    id: u32,
    rect: Area,
}

#[repr(C)]
struct Options {
    tools: *const Tool,
    count: usize,
    palette: *const u8,
    recent_shots: *const *const c_char,
    recent_count: usize,
    cells: *const ToolbarCell,
    cell_count: usize,
    dividers: *const [i32; 2],
    divider_count: usize,
    toolbar_size: [i32; 2],
    highlight_alpha: f32,
    arrow_head: extern "C" fn(f32, f32) -> f32,
    effect: unsafe extern "C" fn(*mut u32, usize, usize, Area, bool, u32),
    brush: unsafe extern "C" fn(*mut u32, usize, usize, Area, *const [f32; 2], usize, bool, f32),
}

unsafe extern "C" {
    fn glint_mac_toolbar_polyline(context: *mut c_void, points: *const [f32; 2], count: usize, width: f32, color: Color);
    fn glint_mac_toolbar_round_rect(context: *mut c_void, x: f32, y: f32, width: f32, height: f32, radius: f32, stroke: f32, color: Color);
    fn glint_mac_toolbar_circle(context: *mut c_void, x: f32, y: f32, radius: f32, stroke: f32, color: Color);
    fn glint_mac_toolbar_label(context: *mut c_void, label: *const c_char, x: f32, y: f32, size: f32, color: Color);
    fn glint_mac_selection_width(selection: *const c_void) -> i32;
    fn glint_mac_draw_first(selection: *const c_void) -> bool;
    fn glint_mac_edit_image(
        image: *mut c_void,
        selection: *const c_void,
        options: *const Options,
        callback: unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *const PinLocation, *const c_char),
        context: *mut c_void,
    );
}

extern "C" fn arrow_head(width: f32, length: f32) -> f32 {
    markup::arrow_head(width, length)
}

unsafe extern "C" fn effect(pixels: *mut u32, width: usize, height: usize, area: Area, blur: bool, strength: u32) {
    let Some(count) = width.checked_mul(height) else { return };
    if pixels.is_null()
        || count > isize::MAX as usize / size_of::<u32>()
        || area.x < 0
        || area.y < 0
        || area.w <= 0
        || area.h <= 0
        || area.x as usize + area.w as usize > width
        || area.y as usize + area.h as usize > height
    {
        return;
    }
    let pixels = unsafe { std::slice::from_raw_parts_mut(pixels, count) };
    let rect = Rect {
        x: area.x,
        y: area.y,
        w: area.w,
        h: area.h,
    };
    if blur {
        markup::box_blur(pixels, width, rect, strength.clamp(1, 120) as usize);
    } else {
        markup::pixelate(pixels, width, rect, strength.clamp(2, 240) as i32);
    }
}

unsafe extern "C" fn brush(
    pixels: *mut u32, stride: usize, height: usize, area: Area, points: *const [f32; 2], points_count: usize,
    blur: bool, strength: f32,
) {
    let Some(count) = stride.checked_mul(height) else { return };
    let bounds = Rect::from(area);
    if pixels.is_null() || points.is_null() || points_count == 0
        || count > isize::MAX as usize / size_of::<u32>()
        || points_count > isize::MAX as usize / size_of::<[f32; 2]>()
        || bounds.x < 0 || bounds.y < 0 || bounds.w <= 0 || bounds.h <= 0
        || bounds.right() as usize > stride || bounds.bottom() as usize > height
    {
        return;
    }
    let pixels = unsafe { std::slice::from_raw_parts_mut(pixels, count) };
    let points = unsafe { std::slice::from_raw_parts(points, points_count) };
    let points: Vec<_> = points.iter().map(|&[x, y]| (x, y)).collect();
    let canvas = Rect { x: 0, y: 0, w: stride as i32, h: height as i32 };
    markup::paint_brush(pixels, canvas, stride, bounds, &points, markup::Brush { blur, strength, scale: 1.0 });
}

#[unsafe(no_mangle)]
extern "C" fn glint_brush_radius(blur: bool, strength: f32) -> f32 {
    markup::brush_radius(blur, strength, 1.0)
}

impl Image<'_> {
    pub fn edit(&self, slots: &[Slot], keys: ToolKeys, handler: EditorHandler) {
        unsafe extern "C" fn finish(context: *mut c_void, action: u32, image: *mut c_void, pin: *const PinLocation, error: *const c_char) {
            let handler = unsafe { Box::from_raw(context.cast::<EditorHandler>()) };
            if !error.is_null() {
                handler(Err(unsafe { message_text(error) }));
                return;
            }
            let output = match action {
                1 => EditOutput::Default,
                2 => EditOutput::Copy,
                3 => EditOutput::Save,
                4 => EditOutput::Pin,
                5 => EditOutput::Upload,
                _ => return handler(Ok(None)),
            };
            handler(Ok(NonNull::new(image).map(|raw| {
                (
                    Image {
                        raw,
                        selection: std::ptr::null(),
                        pin_location: unsafe { pin.as_ref().copied() },
                        lifetime: PhantomData,
                    },
                    output,
                )
            })));
        }
        let labels: Vec<_> = (0..toolbar::TOOLS.len())
            .map(|index| {
                let label = if toolbar::TOOLS[index] == "eraser" {
                    "smart eraser"
                } else {
                    toolbar::TOOLS[index]
                };
                let name = markup::strength(index)
                    .map(|strength| strength.name)
                    .unwrap_or_default();
                (
                    CString::new(label).unwrap_or_default(),
                    CString::new(name).unwrap_or_default(),
                )
            })
            .collect();
        let tools: Vec<_> = slots
            .iter()
            .filter_map(|slot| {
                let Slot::Tool(index) = *slot else { return None };
                let (label, size_label) = labels.get(index)?;
                let strength = markup::strength(index);
                let key = keys.0[index];
                Some(Tool {
                    index: index as u32,
                    label: label.as_ptr(),
                    size_label: size_label.as_ptr(),
                    digit: key.digit.unwrap_or_default(),
                    letter: key.letter.unwrap_or_default(),
                    size: strength.map_or(0.0, |strength| strength.presets[1]),
                    presets: strength.map_or([0.0; 3], |strength| strength.presets),
                    min: strength.map_or(0.0, |strength| strength.min),
                    max: strength.map_or(0.0, |strength| strength.max),
                    step: strength.map_or(0.0, |strength| strength.step),
                })
            })
            .collect();
        let width = unsafe { glint_mac_selection_width(self.selection) };
        let draw_first = unsafe { glint_mac_draw_first(self.selection) };
        let layout = bar::layout(&bar::groups(draw_first, 0, slots, &[Item::Upload, Item::Pin]), 1.0, width - 20);
        let cells: Vec<_> = layout.cells.into_iter().map(|(item, rect)| ToolbarCell { id: action_id(item), rect: rect.into() }).collect();
        let dividers: Vec<_> = layout.dividers.into_iter().map(|(x, y)| [x, y]).collect();
        let recent: Vec<_> = glint_core::history::recent_shots()
            .filter_map(|path| CString::new(path.as_os_str().as_bytes()).ok())
            .collect();
        let paths: Vec<_> = recent.iter().map(|path| path.as_ptr()).collect();
        let options = Options {
            tools: tools.as_ptr(),
            count: tools.len(),
            palette: markup::PALETTE.as_ptr().cast(),
            recent_shots: paths.as_ptr(),
            recent_count: paths.len(),
            cells: cells.as_ptr(),
            cell_count: cells.len(),
            dividers: dividers.as_ptr(),
            divider_count: dividers.len(),
            toolbar_size: [layout.size.0, layout.size.1],
            highlight_alpha: markup::HIGHLIGHTER_ALPHA,
            arrow_head,
            effect,
            brush,
        };
        unsafe {
            glint_mac_edit_image(
                self.raw.as_ptr(),
                self.selection,
                &options,
                finish,
                Box::into_raw(Box::new(handler)).cast(),
            )
        }
    }
}

impl From<Rect> for Area {
    fn from(Rect { x, y, w, h }: Rect) -> Self {
        Self { x, y, w, h }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_strip_layout(
    count: usize, clipboard: bool, bar_rect: Area, screen: Area, below: bool, cells: *mut Area, shown: *mut usize,
) -> Area {
    let (size, layout) = bar::strip_layout((0..count).map(|index| !clipboard || index != 0), 1.0, screen.w);
    unsafe {
        *shown = layout.len();
        for (index, rect) in layout.into_iter().enumerate() {
            cells.add(index).write(rect.into());
        }
    }
    bar::place_panel(bar_rect.into(), screen.into(), below, size, 6).into()
}

fn action_id(item: Item) -> u32 {
    match item {
        Item::Tool(tool) => tool as u32,
        Item::Color(index) => 16 + index as u32,
        Item::Picker => 21,
        Item::Size(index) => 22 + index as u32,
        Item::Undo => 25,
        Item::Redo => 26,
        Item::Copy => 27,
        Item::Save => 28,
        Item::Done => 29,
        Item::Close => 30,
        Item::Pin => 31,
        Item::Region => 32,
        Item::Upload => 33,
        _ => unreachable!("unsupported macos toolbar action"),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_toolbar_placement(
    selection: Area, screens: *const Area, count: usize, width: i32, height: i32,
    selected: bool, mouse_x: i32, mouse_y: i32,
) -> Area {
    if screens.is_null() || count == 0 {
        return Area { x: 10, y: 10, w: width, h: height };
    }
    let screens: Vec<_> = unsafe { std::slice::from_raw_parts(screens, count) }.iter().map(|area| {
        let Area { x, y, w, h } = *area;
        Rect { x, y, w, h }
    }).collect();
    if selected {
        return bar::place(selection.into(), (width, height), 10, &screens).0.into();
    }
    let monitor = bar::nearest(&screens, (mouse_x, mouse_y));
    Area { x: monitor.x + ((monitor.w - width) / 2).max(0), y: monitor.y + 10, w: width, h: height }
}

#[unsafe(no_mangle)]
extern "C" fn glint_toolbar_icon(context: *mut c_void, id: u32, enabled: bool, rgb: u32) {
    let item = match id {
        0..=11 => Item::Tool(bar::TOOLS[id as usize]),
        16..=20 => Item::Color((id - 16) as usize),
        21 => Item::Picker,
        22..=24 => Item::Size((id - 22) as usize),
        25 => Item::Undo,
        26 => Item::Redo,
        27 => Item::Copy,
        28 => Item::Save,
        29 => Item::Done,
        30 => Item::Close,
        31 => Item::Pin,
        32 => Item::Region,
        33 => Item::Upload,
        _ => return,
    };
    let [_, r, g, b] = rgb.to_be_bytes();
    let ink = if enabled { bar::WHITE } else { Color::rgb([255; 3], 0.3) };
    bar::draw_icon(&IconCanvas(context), item, (16.0, 16.0), 1.0, ink, ([r, g, b], &[]));
}

struct IconCanvas(*mut c_void);

impl bar::Painter for IconCanvas {
    fn polyline(&self, points: &[Point], width: f32, color: Color) {
        let points: Vec<_> = points.iter().map(|&(x, y)| [x, y]).collect();
        unsafe { glint_mac_toolbar_polyline(self.0, points.as_ptr(), points.len(), width, color) };
    }
    fn polygon(&self, points: &[Point], color: Color) {
        self.polyline(points, 0.0, color);
    }
    fn round_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
        self.round_rect_outline([x, y, w, h], radius, 0.0, color);
    }
    fn round_rect_outline(&self, [x, y, w, h]: [f32; 4], radius: f32, width: f32, color: Color) {
        unsafe { glint_mac_toolbar_round_rect(self.0, x, y, w, h, radius, width, color) };
    }
    fn circle(&self, centre: Point, radius: f32, color: Color) {
        self.ring(centre, radius, 0.0, color);
    }
    fn ring(&self, (x, y): Point, radius: f32, width: f32, color: Color) {
        unsafe { glint_mac_toolbar_circle(self.0, x, y, radius, width, color) };
    }
    fn label(&self, label: &str, size: f32, (x, y): Point, color: Color) {
        if let Ok(label) = CString::new(label) {
            unsafe { glint_mac_toolbar_label(self.0, label.as_ptr(), x, y, size, color) };
        }
    }
}

#[repr(C)]
struct PaletteLayout {
    rect: Area,
    square: Area,
    strip: Area,
    swatch: Area,
    hex: Area,
}

#[unsafe(no_mangle)]
extern "C" fn glint_palette_layout(anchor: Area, bar: Area, screen: Area, below: bool) -> PaletteLayout {
    let rect = |Area { x, y, w, h }| Rect { x, y, w, h };
    let layout = markup::palette::layout(rect(anchor), rect(bar), None, rect(screen), below, 1.0);
    let local = |r: Rect| Area::from(r.offset(-layout.rect.x, -layout.rect.y));
    PaletteLayout {
        rect: layout.rect.into(), square: local(layout.square), strip: local(layout.strip),
        swatch: local(layout.swatch), hex: local(layout.hex),
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Hsv {
    hue: f32,
    sat: f32,
    val: f32,
}

#[unsafe(no_mangle)]
extern "C" fn glint_palette_hsv(rgb: u32) -> Hsv {
    let [_, r, g, b] = rgb.to_be_bytes();
    let [hue, sat, val] = glint_core::config::color::rgb_to_hsv([r, g, b]);
    Hsv { hue, sat, val }
}

#[unsafe(no_mangle)]
extern "C" fn glint_palette_rgb(Hsv { hue, sat, val }: Hsv) -> u32 {
    let [r, g, b] = glint_core::config::color::hsv_to_rgb([hue, sat, val]);
    u32::from_be_bytes([255, r, g, b])
}

#[unsafe(no_mangle)]
extern "C" fn glint_palette_gradient(context: *mut c_void, rect: Area, hue: f32, strip: bool) {
    let w = rect.w.clamp(1, 210) as u32;
    let h = rect.h.clamp(1, 140) as u32;
    let pixels = if strip { markup::palette::hue_pixels(w, h) } else { markup::palette::sv_pixels(hue, w, h) };
    unsafe extern "C" {
        fn glint_mac_palette_bitmap(context: *mut c_void, rect: Area, pixels: *const u32, width: u32, height: u32);
    }
    unsafe { glint_mac_palette_bitmap(context, rect, pixels.as_ptr(), w, h) };
}

#[unsafe(no_mangle)]
extern "C" fn glint_selection_edges(selection: Area, x: i32, y: i32, radius: i32) -> u32 {
    let Some(edges) = markup::selection::edges_at(selection.into(), (x, y), radius) else {
        return 0;
    };
    u32::from(edges.l) | u32::from(edges.r) << 1 | u32::from(edges.t) << 2 | u32::from(edges.b) << 3
}

impl From<Area> for Rect {
    fn from(Area { x, y, w, h }: Area) -> Self {
        Self { x, y, w, h }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_snap_new(
    windows: *const Area, window_count: usize, screens: *const Area, screen_count: usize,
) -> *mut c_void {
    fn rects(ptr: *const Area, count: usize) -> Vec<Rect> {
        if count == 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(ptr, count) }.iter().map(|area| {
            let Area { x, y, w, h } = *area;
            Rect { x, y, w, h }
        }).collect()
    }
    let edges = snap::visible(&rects(windows, window_count), &[], &rects(screens, screen_count));
    Box::into_raw(Box::new(edges)).cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_snap_free(targets: *mut c_void) {
    drop(unsafe { Box::from_raw(targets.cast::<snap::Edges>()) });
}

#[repr(C)]
struct Pixel {
    x: i32,
    y: i32,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_loupe_layout(at: Pixel, screen: Area, left: bool, top: bool, cells: *mut i32) -> Area {
    use markup::selection::{LOUPE_CELLS, beside};
    let monitor = Rect::from(screen);
    let w = LOUPE_CELLS * 10 + 4;
    let h = w + 4 + 26;
    unsafe { *cells = LOUPE_CELLS };
    Area {
        x: beside(at.x, w, 16, left, (monitor.x, monitor.right())),
        y: beside(at.y, h, 16, top, (monitor.y, monitor.bottom())),
        w,
        h,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_snap_point(point: Pixel, targets: *const c_void, scale: f32, enabled: bool) -> Pixel {
    let Some(to) = (unsafe { targets.cast::<snap::Edges>().as_ref() }).filter(|_| enabled) else { return point };
    let (x, y) = markup::selection::snap_point((point.x, point.y), to, snap::threshold(scale));
    Pixel { x, y }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_selection_drag(
    selection: Area, bounds: Area, start: Pixel, point: Pixel, drag: u32,
    targets: *const c_void, scale: f32, enabled: bool,
) -> Area {
    use markup::selection::{Edges, resize, shift_within, snap_moved, snap_resized};

    let (selection, bounds) = (Rect::from(selection), Rect::from(bounds));
    let delta = (point.x - start.x, point.y - start.y);
    let targets = unsafe { targets.cast::<snap::Edges>().as_ref() }.filter(|_| enabled);
    let threshold = snap::threshold(scale);
    if drag == 1 << 4 {
        let moved = selection.offset(delta.0, delta.1);
        let moved = targets.map_or(moved, |to| snap_moved(moved, to, threshold));
        let (dx, dy) = shift_within(selection, (moved.x - selection.x, moved.y - selection.y), bounds);
        return selection.offset(dx, dy).into();
    }
    let edges = Edges { l: drag & 1 != 0, r: drag & 2 != 0, t: drag & 4 != 0, b: drag & 8 != 0 };
    let resized = resize(selection, edges, delta, bounds, 1);
    targets.map_or(resized, |to| snap_resized(resized, edges, (point.x, point.y), to, threshold))
        .intersect(&bounds).unwrap_or(resized).into()
}

struct Snapshot(NonNull<c_void>);

impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe extern "C" {
            fn glint_mac_editor_release(snapshot: *mut c_void);
        }
        unsafe { glint_mac_editor_release(self.0.as_ptr()) };
    }
}

type History = glint_core::edit_history::Undo<Snapshot>;

#[unsafe(no_mangle)]
extern "C" fn glint_editor_history_new() -> *mut c_void {
    Box::into_raw(Box::new(History::unlimited())).cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_history_free(history: *mut c_void) {
    drop(unsafe { Box::from_raw(history.cast::<History>()) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_history_flags(history: *const c_void) -> u32 {
    let (past, future) = unsafe { &*history.cast::<History>() }.depth();
    u32::from(past != 0) | (u32::from(future != 0) << 1)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_history_record(history: *mut c_void, previous: *mut c_void) {
    if let Some(previous) = NonNull::new(previous) {
        unsafe { &mut *history.cast::<History>() }.push(Snapshot(previous));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glint_editor_history_travel(history: *mut c_void, current: *mut c_void, back: bool) -> *mut c_void {
    let Some(current) = NonNull::new(current) else { return std::ptr::null_mut() };
    match unsafe { &mut *history.cast::<History>() }.travel(Snapshot(current), back) {
        Ok(snapshot) => std::mem::ManuallyDrop::new(snapshot).0.as_ptr(),
        Err(_) => std::ptr::null_mut(),
    }
}
