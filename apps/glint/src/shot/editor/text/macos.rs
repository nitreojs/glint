use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glint_shell::macos::graphics::TextLayout;

use super::{Align, Back, Style, UI_FONT, byte_at, draw_backdrop, utf16_len};
use crate::shot::editor::native::{Canvas, PaintColor};

#[derive(PartialEq)]
struct Key {
    text: String,
    style: Style,
    size: f32,
    width: Option<f32>,
}

pub(in crate::shot::editor) struct Typesetter {
    cache: RefCell<VecDeque<(Key, TextLayout)>>,
    preview_frame: Cell<Option<Instant>>,
    deferred: Cell<bool>,
}

impl Typesetter {
    pub(in crate::shot::editor) fn new() -> Self {
        Self { cache: RefCell::default(), preview_frame: Cell::default(), deferred: Cell::default() }
    }

    fn flags(style: &Style) -> u32 {
        u32::from(style.bold) | (u32::from(style.italic) << 1)
            | (u32::from(style.underline) << 2) | (u32::from(style.strike) << 3)
    }

    fn laid<T>(
        &self, text: &str, style: &Style, size: f32, width: Option<f32>, read: impl FnOnce(&TextLayout) -> T,
    ) -> Option<T> {
        let mut cache = self.cache.borrow_mut();
        let same = cache.iter().position(|(key, _)| {
            key.text == text && key.style == *style && key.size == size && key.width == width
        });
        let (key, layout) = if let Some(i) = same {
            cache.remove(i)?
        } else {
            let align = match style.align { Align::Left => 0, Align::Centre => 1, Align::Right => 2 };
            let layout = TextLayout::new(text, &style.font, size, width, Self::flags(style), align)?;
            (Key { text: text.into(), style: style.clone(), size, width }, layout)
        };
        let value = read(&layout);
        if cache.len() >= 256 {
            cache.pop_front();
        }
        cache.push_back((key, layout));
        Some(value)
    }

    pub(in crate::shot::editor) fn extent(&self, text: &str, style: &Style, px: f32, width: Option<f32>) -> (f32, f32) {
        self.laid(text, style, px, width, TextLayout::size).unwrap_or((width.unwrap_or(0.0), px))
    }

    pub(in crate::shot::editor) fn caret(
        &self, text: &str, style: &Style, px: f32, width: Option<f32>, caret: usize,
    ) -> (f32, f32, f32) {
        self.laid(text, style, px, width, |layout| layout.caret(utf16_len(&text[..caret])))
            .unwrap_or((0.0, 0.0, px))
    }

    pub(in crate::shot::editor) fn hit(&self, text: &str, style: &Style, px: f32, width: Option<f32>, at: (f32, f32)) -> usize {
        self.laid(text, style, px, width, |layout| byte_at(text, layout.hit(at))).unwrap_or(text.len())
    }

    pub(in crate::shot::editor) fn range(
        &self, text: &str, style: &Style, px: f32, width: Option<f32>, (from, to): (usize, usize),
    ) -> Vec<[f32; 4]> {
        self.laid(text, style, px, width, |layout| {
            layout.range(utf16_len(&text[..from]), utf16_len(&text[..to]), px / 4.0)
        }).unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shot::editor) fn draw(
        &self, c: &Canvas, text: &str, style: &Style, px: f32, (width, height): (Option<f32>, Option<f32>),
        at: (f32, f32), color: PaintColor, ink_on_color: PaintColor,
    ) {
        self.laid(text, style, px, width, |layout| {
            draw_backdrop(c, !text.is_empty(), style, px, layout.size(), height, at, color, ink_on_color,
                |origin, ink| layout.draw(c, origin, ink));
        });
    }

    pub(in crate::shot::editor) fn draw_line(
        &self, c: &Canvas, text: &str, style: &Style, px: f32, bounds: [f32; 4], color: PaintColor,
    ) {
        c.text_line(text, &style.font, px, Self::flags(style), bounds, color);
    }

    pub(in crate::shot::editor) fn draw_centred(
        &self, c: &Canvas, text: &str, px: f32, centre: (f32, f32), color: PaintColor,
    ) {
        self.draw_glyph(c, text, &Style::default(), px, centre, color);
    }

    pub(in crate::shot::editor) fn draw_glyph(
        &self, c: &Canvas, text: &str, style: &Style, px: f32, centre: (f32, f32), color: PaintColor,
    ) {
        self.laid(text, style, px, None, |layout| {
            let (w, h) = layout.size();
            layout.draw(c, (centre.0 - w / 2.0, centre.1 - h / 2.0), color);
        });
    }

    pub(in crate::shot::editor) fn measure(&self, text: &str, px: f32) -> f32 {
        self.extent(text, &Style { bold: false, ..Style::default() }, px, None).0
    }

    pub(in crate::shot::editor) fn begin_previews(&self) {
        self.preview_frame.set(Some(Instant::now()));
    }

    pub(in crate::shot::editor) fn previews_deferred(&self) -> bool {
        self.deferred.get()
    }

    pub(in crate::shot::editor) fn take_deferred(&self) -> bool {
        self.deferred.replace(false)
    }

    pub(in crate::shot::editor) fn draw_preview(
        &self, c: &Canvas, name: &Arc<str>, own: bool, px: f32, [x, y, w, h]: [f32; 4], color: PaintColor,
    ) {
        let mut style = Style { font: name.clone(), bold: false, back: Back::None, ..Style::default() };
        let cached = self.cache.borrow().iter().any(|(key, _)| key.text == **name && key.style == style && key.size == px);
        if !own || (!cached && self.preview_frame.get().is_some_and(|at| at.elapsed() >= Duration::from_millis(4))) {
            self.deferred.set(own || self.deferred.get());
            style.font = Arc::from(UI_FONT);
        }
        let bounds = glint_core::geom::rect::Rect {
            x: x.floor() as i32, y: y.floor() as i32, w: w.ceil() as i32, h: h.ceil() as i32,
        };
        c.with_area(bounds, |canvas| {
            self.laid(name, &style, px, None, |layout| {
                layout.draw(canvas, (0.0, (h - layout.size().1) / 2.0), color);
            });
        });
    }
}
