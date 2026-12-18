//! In-memory screenshot graphics. No display connection is required.
use glint_core::geom::rect::Rect;
pub use glint_core::markup::toolbar::Color as PaintColor;
use pangocairo::cairo::{Context, Format, ImageSurface, LineCap, LineJoin};
use std::f64::consts::{FRAC_PI_2, TAU};

mod text;
pub use text::{TextLayout, font_families};

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> PaintColor {
    PaintColor::rgb([r, g, b], a)
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

pub struct Surface {
    pub w: i32,
    pub h: i32,
    pixels: Vec<u32>,
}

fn size(w: i32, h: i32) -> Result<usize, String> {
    if !(1..=32767).contains(&w) || !(1..=32767).contains(&h) {
        return Err("invalid cairo surface dimensions".into());
    }
    Ok((w * h) as usize)
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Result<Self, String> {
        let n = size(w, h)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(n).map_err(|e| e.to_string())?;
        pixels.resize(n, 0);
        Ok(Self { w, h, pixels })
    }

    pub fn from_image(image: Image) -> Result<Self, String> {
        let (w, h) = (image.w as i32, image.h as i32);
        if size(w, h)? != image.px.len() {
            return Err("invalid screenshot length".into());
        }
        Ok(Self {
            w,
            h,
            pixels: image.px,
        })
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.pixels
    }
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        ((0..self.w).contains(&x) && (0..self.h).contains(&y))
            .then(|| self.pixels[(y * self.w + x) as usize])
    }
}

pub fn copy_area(out: &mut Surface, src: &Surface, at: (i32, i32), from: Rect) {
    for row in 0..from.h {
        let start = ((from.y + row) * src.w + from.x) as usize;
        let dest = ((at.1 + row) * out.w + at.0) as usize;
        out.pixels[dest..dest + from.w as usize]
            .copy_from_slice(&src.pixels[start..start + from.w as usize]);
    }
}

pub struct Painter;
pub struct UiFont(pub f32);
pub struct Canvas<'a>(&'a Context);

pub fn paint(px: &mut [u32], w: i32, h: i32, draw: impl FnOnce(&Canvas)) -> Result<(), String> {
    if size(w, h)? != px.len() {
        return Err("invalid paint buffer length".into());
    }
    // SAFETY: tightly packed, exclusively borrowed words. The context and surface are
    // private and dropped before the borrow ends. Effects leave the high byte undefined.
    let surface = unsafe {
        ImageSurface::create_for_data_unsafe(px.as_mut_ptr().cast(), Format::Rgb24, w, h, w * 4)
    }
    .map_err(|e| e.to_string())?;
    let ctx = Context::new(&surface).map_err(|e| e.to_string())?;
    ctx.set_line_cap(LineCap::Round);
    ctx.set_line_join(LineJoin::Round);
    draw(&Canvas(&ctx));
    surface.flush();
    ctx.status()
        .and_then(|_| surface.status())
        .map_err(|e| e.to_string())
}

pub fn draw_area(
    _: &Painter,
    out: &mut Surface,
    area: Rect,
    draw: impl FnOnce(&Canvas),
) -> Result<(), String> {
    paint(&mut out.pixels, out.w, out.h, |c| c.with_area(area, draw))
}

impl Canvas<'_> {
    pub fn with_area(&self, area: Rect, draw: impl FnOnce(&Canvas)) {
        let c = self.0;
        if c.save().is_err() {
            return;
        }
        c.translate(area.x as f64, area.y as f64);
        c.rectangle(0., 0., area.w as f64, area.h as f64);
        c.clip();
        draw(self);
        let _ = c.restore();
    }

    pub fn translate(&self, x: f32, y: f32) {
        self.0.translate(x.into(), y.into());
    }

    fn source(&self, color: PaintColor) {
        self.0.set_source_rgba(
            color.r.into(),
            color.g.into(),
            color.b.into(),
            color.a.into(),
        );
    }

    // Cairo errors are sticky and reported once at the end of paint.
    fn finish(&self, color: PaintColor, width: Option<f32>) {
        self.source(color);
        if let Some(width) = width {
            self.0.set_line_width(width.into());
            let _ = self.0.stroke();
        } else {
            let _ = self.0.fill();
        }
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, color: PaintColor) {
        self.0.rectangle(x.into(), y.into(), w.into(), h.into());
        self.finish(color, None);
    }

    fn rounded(&self, [x, y, w, h]: [f32; 4], radius: f32) {
        let r = radius.min(w / 2.).min(h / 2.).max(0.);
        let corners = [
            (x + w - r, y + r),
            (x + w - r, y + h - r),
            (x + r, y + h - r),
            (x + r, y + r),
        ];
        for (i, (x, y)) in corners.into_iter().enumerate() {
            let end = i as f64 * FRAC_PI_2;
            self.0
                .arc(x.into(), y.into(), r.into(), end - FRAC_PI_2, end);
        }
        self.0.close_path();
    }

    pub fn round_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: PaintColor) {
        self.rounded([x, y, w, h], radius);
        self.finish(color, None);
    }

    pub fn round_rect_outline(&self, rect: [f32; 4], radius: f32, width: f32, color: PaintColor) {
        self.rounded(rect, radius);
        self.finish(color, Some(width));
    }

    pub fn rect_outline(&self, x: f32, y: f32, w: f32, h: f32, width: f32, color: PaintColor) {
        self.0.rectangle(x.into(), y.into(), w.into(), h.into());
        self.finish(color, Some(width));
    }

    pub fn circle(&self, (x, y): (f32, f32), radius: f32, color: PaintColor) {
        self.0.arc(x.into(), y.into(), radius.into(), 0., TAU);
        self.finish(color, None);
    }

    pub fn ring(&self, (x, y): (f32, f32), radius: f32, width: f32, color: PaintColor) {
        self.0.arc(x.into(), y.into(), radius.into(), 0., TAU);
        self.finish(color, Some(width));
    }

    pub fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, color: PaintColor) {
        self.polyline(&[from, to], width, color);
    }

    pub fn polyline(&self, points: &[(f32, f32)], width: f32, color: PaintColor) {
        if let &[p] = points {
            return self.circle(p, width / 2., color);
        }
        for &(x, y) in points {
            self.0.line_to(x.into(), y.into());
        }
        self.finish(color, Some(width));
    }

    pub fn polygon(&self, points: &[(f32, f32)], color: PaintColor) {
        for &(x, y) in points {
            self.0.line_to(x.into(), y.into());
        }
        self.finish(color, None);
    }

    pub fn image(&self, px: &[u32], stride: usize, size: (u32, u32), at: [f32; 4]) {
        self.image_faded(px, stride, size, at, 1.);
    }

    pub fn image_faded(
        &self,
        px: &[u32],
        stride: usize,
        (w, h): (u32, u32),
        [x, y, dw, dh]: [f32; 4],
        opacity: f32,
    ) {
        let (w, h) = (w as usize, h as usize);
        if w == 0
            || h == 0
            || stride < w
            || dw <= 0.
            || dh <= 0.
            || px.len().saturating_sub(w) / stride < h - 1
            || px.len() < w
        {
            return;
        }
        let Ok(mut image) = ImageSurface::create(Format::ARgb32, w as i32, h as i32) else {
            return;
        };
        {
            let Ok(mut bytes) = image.data() else { return };
            for (row, src) in bytes.chunks_exact_mut(w * 4).zip(px.chunks(stride)) {
                for (dst, pixel) in row.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                    dst.copy_from_slice(&pixel.to_ne_bytes());
                }
            }
        }
        let c = self.0;
        if c.save().is_err() {
            return;
        }
        self.translate(x, y);
        c.scale(dw as f64 / w as f64, dh as f64 / h as f64);
        c.rectangle(0., 0., w as f64, h as f64);
        c.clip();
        if c.set_source_surface(&image, 0., 0.).is_ok() {
            c.source().set_extend(pangocairo::cairo::Extend::Pad);
            let _ = c.paint_with_alpha(opacity.into());
        }
        let _ = c.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_drawing_is_local_and_preserves_channel_order() {
        let mut pixels = [0xff112233; 12];
        paint(&mut pixels, 4, 3, |c| {
            c.with_area(
                Rect {
                    x: 1,
                    y: 1,
                    w: 2,
                    h: 1,
                },
                |c| {
                    c.fill(0., 0., 4., 3., rgba(255, 0, 0, 1.));
                },
            );
        })
        .unwrap();
        let mut expected = [0xff112233; 12];
        expected[5..7].fill(0xffff0000);
        assert_eq!(pixels, expected);
    }

    #[test]
    fn text_hit_and_caret_use_editor_utf16_offsets() {
        let layout = TextLayout::new("a\u{1f601}b", "Sans", 24., None, 0, 0).unwrap();
        let (x, y, h) = layout.caret(3);
        assert!(x > layout.caret(1).0 && h > 0.);
        assert_eq!(layout.hit((x, y + h / 2.)), 3);
        assert!(!layout.range(1, 3, 1.).is_empty());
    }
}
