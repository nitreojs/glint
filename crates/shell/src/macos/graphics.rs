use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::time::Duration;

use glint_core::geom::rect::Rect;

pub use glint_core::markup::toolbar::Color as PaintColor;

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> PaintColor {
    PaintColor::rgb([r, g, b], a)
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl From<Rect> for Area {
    fn from(Rect { x, y, w, h }: Rect) -> Self {
        Self { x, y, w, h }
    }
}

impl From<Area> for Rect {
    fn from(Area { x, y, w, h }: Area) -> Self {
        Self { x, y, w, h }
    }
}

pub struct Surface {
    pub w: i32,
    pub h: i32,
    pixels: Vec<u32>,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Result<Self, String> {
        let size = usize::try_from(w).ok().zip(usize::try_from(h).ok())
            .and_then(|(w, h)| w.checked_mul(h)).filter(|&n| n > 0).ok_or("invalid surface dimensions")?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(size).map_err(|error| error.to_string())?;
        pixels.resize(size, 0);
        Ok(Self { w, h, pixels })
    }

    pub fn from_image(image: Image) -> Result<Self, String> {
        let (w, h) = (image.w as i32, image.h as i32);
        if w <= 0 || h <= 0 || image.px.len() != w as usize * h as usize {
            return Err("invalid screenshot dimensions".into());
        }
        Ok(Self { w, h, pixels: image.px })
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.pixels
    }

    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        (x >= 0 && x < self.w && y >= 0 && y < self.h).then(|| self.pixels[(y * self.w + x) as usize])
    }
}

pub fn copy_area(out: &mut Surface, src: &Surface, at: (i32, i32), from: Rect) {
    for row in 0..from.h {
        let start = ((from.y + row) * src.w + from.x) as usize;
        let dest = ((at.1 + row) * out.w + at.0) as usize;
        out.pixels[dest..dest + from.w as usize].copy_from_slice(&src.pixels[start..start + from.w as usize]);
    }
}

pub struct UiFont(pub f32);
pub struct Painter;

impl Painter {
    pub fn measure(&self, text: &str, font: &UiFont) -> (f32, f32) {
        TextLayout::new(text, "Helvetica Neue", font.0, None, 0, 0).map_or((0.0, 0.0), |layout| layout.size())
    }
}

pub fn draw_area(
    _: &Painter, out: &mut Surface, area: Rect, draw: impl FnOnce(&Canvas),
) -> Result<(), String> {
    let context = unsafe { glint_cg_surface(out.pixels.as_mut_ptr(), out.w as usize, out.h as usize) };
    let context = OwnedContext(NonNull::new(context).ok_or("couldn't create the drawing surface")?);
    let canvas = Canvas { context: context.0, lifetime: PhantomData };
    canvas.with_area(area, draw);
    Ok(())
}

struct OwnedContext(NonNull<c_void>);

impl Drop for OwnedContext {
    fn drop(&mut self) {
        unsafe { glint_cg_release(self.0.as_ptr()) };
    }
}

pub struct Canvas<'a> {
    context: NonNull<c_void>,
    lifetime: PhantomData<&'a mut c_void>,
}

impl<'a> Canvas<'a> {
    /// # Safety
    /// The context must be valid and in top-left coordinates for the duration of the drawing pass.
    pub unsafe fn from_context(context: NonNull<c_void>) -> Self {
        Self { context, lifetime: PhantomData }
    }

    pub fn with_area(&self, area: Rect, draw: impl FnOnce(&Canvas)) {
        unsafe { glint_cg_begin(self.context.as_ptr(), area.into()) };
        let _restore = Restore(self.context);
        draw(self);
    }

    pub fn translate(&self, x: f32, y: f32) {
        unsafe { glint_cg_translate(self.context.as_ptr(), x, y) };
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, color: PaintColor) {
        self.round_rect(x, y, w, h, 0.0, color);
    }

    pub fn round_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: PaintColor) {
        self.round_rect_outline([x, y, w, h], radius, 0.0, color);
    }

    pub fn round_rect_outline(&self, rect: [f32; 4], radius: f32, width: f32, color: PaintColor) {
        if rect[2] > 0.0 && rect[3] > 0.0 {
            unsafe { glint_cg_rect(self.context.as_ptr(), rect.as_ptr(), radius, width, color) };
        }
    }

    pub fn rect_outline(&self, x: f32, y: f32, w: f32, h: f32, width: f32, color: PaintColor) {
        self.round_rect_outline([x, y, w, h], 0.0, width, color);
    }

    pub fn circle(&self, point: (f32, f32), radius: f32, color: PaintColor) {
        self.ring(point, radius, 0.0, color);
    }

    pub fn ring(&self, (x, y): (f32, f32), radius: f32, width: f32, color: PaintColor) {
        unsafe { glint_cg_circle(self.context.as_ptr(), x, y, radius, width, color) };
    }

    pub fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, color: PaintColor) {
        self.polyline(&[from, to], width, color);
    }

    pub fn polyline(&self, points: &[(f32, f32)], width: f32, color: PaintColor) {
        if let [point] = points {
            self.circle(*point, width / 2.0, color);
        } else {
            self.path(points, width, color);
        }
    }

    pub fn polygon(&self, points: &[(f32, f32)], color: PaintColor) {
        self.path(points, 0.0, color);
    }

    fn path(&self, points: &[(f32, f32)], width: f32, color: PaintColor) {
        let points: Vec<_> = points.iter().map(|&(x, y)| [x, y]).collect();
        unsafe { glint_cg_path(self.context.as_ptr(), points.as_ptr(), points.len(), width, color) };
    }

    pub fn image(&self, px: &[u32], stride: usize, size: (u32, u32), at: [f32; 4]) {
        self.image_faded(px, stride, size, at, 1.0);
    }

    pub fn image_faded(&self, px: &[u32], stride: usize, size: (u32, u32), at: [f32; 4], opacity: f32) {
        self.draw_image(px, stride, size, at, opacity, false);
    }

    pub fn opaque_image(&self, px: &[u32], stride: usize, size: (u32, u32), at: [f32; 4]) {
        self.draw_image(px, stride, size, at, 1.0, true);
    }

    fn draw_image(&self, px: &[u32], stride: usize, (w, h): (u32, u32), at: [f32; 4], opacity: f32, opaque: bool) {
        let (w, h) = (w as usize, h as usize);
        if w == 0 || h == 0 || stride < w || px.len() < (h - 1) * stride + w {
            return;
        }
        unsafe { glint_cg_image(self.context.as_ptr(), px.as_ptr(), stride, w, h, at.as_ptr(), opacity, opaque) };
    }

    pub fn text(&self, text: &str, font: &UiFont, bounds: [f32; 4], color: PaintColor) {
        self.text_line(text, "Helvetica Neue", font.0, 0, bounds, color);
    }

    pub fn text_line(
        &self, text: &str, font: &str, size: f32, flags: u32, [x, y, w, h]: [f32; 4], color: PaintColor,
    ) {
        let Some(layout) = TextLayout::new(text, font, size, None, flags, 0) else { return };
        unsafe { glint_cg_clip(self.context.as_ptr(), [x, y, w, h].as_ptr()) };
        let _restore = Restore(self.context);
        layout.draw(self, (x, y + (h - layout.size().1) / 2.0), color);
    }
}

struct Restore(NonNull<c_void>);

impl Drop for Restore {
    fn drop(&mut self) {
        unsafe { glint_cg_end(self.0.as_ptr()) };
    }
}

pub struct TextLayout {
    raw: NonNull<c_void>,
    size: (f32, f32),
}

impl TextLayout {
    pub fn new(text: &str, font: &str, px: f32, width: Option<f32>, flags: u32, align: u32) -> Option<Self> {
        let mut size = [0.0; 2];
        let raw = unsafe {
            glint_text_layout(text.as_ptr(), text.len(), font.as_ptr(), font.len(), px, width.unwrap_or(0.0),
                flags, align, size.as_mut_ptr())
        };
        NonNull::new(raw).map(|raw| Self { raw, size: (size[0], size[1]) })
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    pub fn caret(&self, pos: u32) -> (f32, f32, f32) {
        let mut value = [0.0; 3];
        unsafe { glint_text_caret(self.raw.as_ptr(), pos, value.as_mut_ptr()) };
        (value[0], value[1], value[2])
    }

    pub fn hit(&self, (x, y): (f32, f32)) -> u32 {
        unsafe { glint_text_hit(self.raw.as_ptr(), x, y) }
    }

    pub fn range(&self, from: u32, to: u32, min_width: f32) -> Vec<[f32; 4]> {
        unsafe extern "C" fn rect(user: *mut c_void, x: f32, y: f32, w: f32, h: f32) {
            unsafe { &mut *user.cast::<Vec<[f32; 4]>>() }.push([x, y, w, h]);
        }
        let mut boxes = Vec::new();
        unsafe { glint_text_range(self.raw.as_ptr(), from, to, min_width, rect, (&mut boxes as *mut Vec<[f32; 4]>).cast()) };
        boxes
    }

    pub fn draw(&self, canvas: &Canvas, (x, y): (f32, f32), color: PaintColor) {
        unsafe { glint_text_draw(self.raw.as_ptr(), canvas.context.as_ptr(), x, y, color) };
    }
}

impl Drop for TextLayout {
    fn drop(&mut self) {
        unsafe { glint_text_free(self.raw.as_ptr()) };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

impl Image {
    pub fn decode(bytes: &[u8]) -> Option<Image> {
        read_pixels(|read, user| unsafe { glint_cg_decode(bytes.as_ptr(), bytes.len(), read, user) })
    }

    /// # Safety
    /// The pointer must be a live CGImage for the duration of the call.
    pub unsafe fn from_cgimage(raw: NonNull<c_void>) -> Option<Image> {
        read_pixels(|read, user| unsafe { glint_cg_pixels(raw.as_ptr(), read, user) })
    }
}

type ReadPixels = unsafe extern "C" fn(*mut c_void, u32, u32, *const u32);

fn read_pixels(call: impl FnOnce(ReadPixels, *mut c_void)) -> Option<Image> {
    unsafe extern "C" fn read(user: *mut c_void, w: u32, h: u32, pixels: *const u32) {
        let size = w as usize * h as usize;
        let px = unsafe { std::slice::from_raw_parts(pixels, size) }.to_vec();
        unsafe { *user.cast::<Option<Image>>() = Some(Image { w, h, px }) };
    }
    let mut image = None;
    call(read, (&mut image as *mut Option<Image>).cast());
    image
}

pub fn read_picture() -> Option<Image> {
    read_pixels(|read, user| unsafe { glint_cg_clipboard_image(read, user) })
}

pub fn arrow() -> Option<(Image, (i32, i32))> {
    let mut point = [0; 2];
    let image = read_pixels(|read, user| unsafe { glint_cg_arrow(read, user, point.as_mut_ptr()) })?;
    Some((image, (point[0], point[1])))
}

type ReadString = unsafe extern "C" fn(*mut c_void, *const u8, usize);

unsafe extern "C" fn read_string(user: *mut c_void, data: *const u8, size: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(data, size) };
    unsafe { &mut *user.cast::<Vec<String>>() }.push(String::from_utf8_lossy(bytes).into_owned());
}

pub fn read_text() -> Option<String> {
    let mut values = Vec::new();
    unsafe { glint_cg_clipboard_text(read_string, (&mut values as *mut Vec<String>).cast()) };
    values.pop()
}

pub fn font_families() -> Vec<String> {
    let mut values = Vec::new();
    unsafe { glint_text_fonts(read_string, (&mut values as *mut Vec<String>).cast()) };
    values
}

pub fn copy_text(text: &str) -> Result<(), String> {
    unsafe { glint_cg_copy_text(text.as_ptr(), text.len()) }.then_some(()).ok_or_else(|| "couldn't copy text".into())
}

pub fn double_click_time() -> Duration {
    Duration::from_secs_f64(unsafe { glint_cg_double_click() })
}

unsafe extern "C" {
    fn glint_cg_surface(pixels: *mut u32, width: usize, height: usize) -> *mut c_void;
    fn glint_cg_release(context: *mut c_void);
    fn glint_cg_begin(context: *mut c_void, area: Area);
    fn glint_cg_clip(context: *mut c_void, rect: *const f32);
    fn glint_cg_end(context: *mut c_void);
    fn glint_cg_translate(context: *mut c_void, x: f32, y: f32);
    fn glint_cg_rect(context: *mut c_void, rect: *const f32, radius: f32, width: f32, color: PaintColor);
    fn glint_cg_circle(context: *mut c_void, x: f32, y: f32, radius: f32, width: f32, color: PaintColor);
    fn glint_cg_path(context: *mut c_void, points: *const [f32; 2], count: usize, width: f32, color: PaintColor);
    fn glint_cg_image(context: *mut c_void, pixels: *const u32, stride: usize, w: usize, h: usize, at: *const f32, opacity: f32, opaque: bool);
    fn glint_cg_pixels(image: *mut c_void, read: ReadPixels, user: *mut c_void);
    fn glint_cg_decode(bytes: *const u8, len: usize, read: ReadPixels, user: *mut c_void);
    fn glint_cg_clipboard_image(read: ReadPixels, user: *mut c_void);
    fn glint_cg_arrow(read: ReadPixels, user: *mut c_void, point: *mut i32);
    fn glint_cg_clipboard_text(read: ReadString, user: *mut c_void);
    fn glint_cg_copy_text(bytes: *const u8, len: usize) -> bool;
    fn glint_cg_double_click() -> f64;
    fn glint_text_fonts(read: ReadString, user: *mut c_void);
    fn glint_text_layout(text: *const u8, len: usize, font: *const u8, font_len: usize, size: f32,
        width: f32, flags: u32, align: u32, dimensions: *mut f32) -> *mut c_void;
    fn glint_text_caret(layout: *mut c_void, pos: u32, out: *mut f32);
    fn glint_text_hit(layout: *mut c_void, x: f32, y: f32) -> u32;
    fn glint_text_range(layout: *mut c_void, from: u32, to: u32, min_width: f32,
        read: unsafe extern "C" fn(*mut c_void, f32, f32, f32, f32), user: *mut c_void);
    fn glint_text_draw(layout: *mut c_void, context: *mut c_void, x: f32, y: f32, color: PaintColor);
    fn glint_text_free(layout: *mut c_void);
}
