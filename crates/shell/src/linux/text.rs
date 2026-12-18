use super::{Canvas, PaintColor, Painter, UiFont};
use pangocairo::{
    FontMap,
    pango::{self, prelude::*},
};

const SCALE: f32 = pango::SCALE as f32;

pub fn font_families() -> Vec<String> {
    FontMap::default()
        .list_families()
        .iter()
        .map(|f| f.name().to_string())
        .collect()
}

pub struct TextLayout {
    layout: pango::Layout,
    width: Option<f32>,
}

impl TextLayout {
    pub fn new(
        text: &str,
        font: &str,
        px: f32,
        width: Option<f32>,
        flags: u32,
        align: u32,
    ) -> Option<Self> {
        if text.contains('\0') || font.contains('\0') {
            return None;
        }
        let layout = pango::Layout::new(&FontMap::default().create_context());
        let mut desc = pango::FontDescription::new();
        desc.set_family(font);
        desc.set_absolute_size((px * SCALE).into());
        if flags & 1 != 0 {
            desc.set_weight(pango::Weight::Bold);
        }
        if flags & 2 != 0 {
            desc.set_style(pango::Style::Italic);
        }
        let attrs = pango::AttrList::new();
        if flags & 4 != 0 {
            attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
        }
        if flags & 8 != 0 {
            attrs.insert(pango::AttrInt::new_strikethrough(true));
        }
        layout.set_attributes(Some(&attrs));
        layout.set_font_description(Some(&desc));
        layout.set_text(text);
        if let Some(w) = width {
            layout.set_width((w * SCALE) as i32);
            layout.set_wrap(pango::WrapMode::WordChar);
        }
        layout.set_alignment(match align {
            1 => pango::Alignment::Center,
            2 => pango::Alignment::Right,
            _ => pango::Alignment::Left,
        });
        Some(Self { layout, width })
    }

    pub fn size(&self) -> (f32, f32) {
        let (w, h) = self.layout.size();
        (self.width.unwrap_or(w as f32 / SCALE), h as f32 / SCALE)
    }

    // The shared typesetter uses UTF-16 offsets; Pango uses UTF-8 bytes.
    fn byte(&self, mut units: u32) -> i32 {
        let text = self.layout.text();
        for (i, c) in text.char_indices() {
            let Some(left) = units.checked_sub(c.len_utf16() as u32) else {
                return i as i32;
            };
            units = left;
        }
        text.len() as i32
    }

    pub fn caret(&self, pos: u32) -> (f32, f32, f32) {
        let (r, _) = self.layout.cursor_pos(self.byte(pos));
        (
            r.x() as f32 / SCALE,
            r.y() as f32 / SCALE,
            r.height() as f32 / SCALE,
        )
    }

    pub fn hit(&self, (x, y): (f32, f32)) -> u32 {
        let (_, i, trailing) = self
            .layout
            .xy_to_index((x * SCALE) as i32, (y * SCALE) as i32);
        let text = self.layout.text();
        let (start, end) = text.split_at(i as usize);
        (start.encode_utf16().count()
            + end
                .chars()
                .take(trailing as usize)
                .map(char::len_utf16)
                .sum::<usize>()) as u32
    }

    pub fn range(&self, from: u32, to: u32, min_width: f32) -> Vec<[f32; 4]> {
        let (from, to) = (self.byte(from), self.byte(to));
        let mut iter = self.layout.iter();
        let mut rects = Vec::new();
        while let Some(line) = iter.line_readonly() {
            let (top, bottom) = iter.line_yrange();
            if from <= line.start_index() + line.length() && to > line.start_index() {
                for pair in line.x_ranges(from, to).as_chunks::<2>().0 {
                    rects.push([
                        pair[0] as f32 / SCALE,
                        top as f32 / SCALE,
                        ((pair[1] - pair[0]) as f32 / SCALE).max(min_width),
                        (bottom - top) as f32 / SCALE,
                    ]);
                }
            }
            if !iter.next_line() {
                break;
            }
        }
        rects
    }

    pub fn draw(&self, c: &Canvas, (x, y): (f32, f32), color: PaintColor) {
        c.source(color);
        c.0.move_to(x.into(), y.into());
        pangocairo::functions::show_layout(c.0, &self.layout);
        c.0.new_path();
    }
}

impl Painter {
    pub fn measure(&self, text: &str, font: &UiFont) -> (f32, f32) {
        TextLayout::new(text, "Sans", font.0, None, 0, 0).map_or((0., 0.), |l| l.size())
    }
}

impl Canvas<'_> {
    pub fn text(&self, text: &str, font: &UiFont, bounds: [f32; 4], color: PaintColor) {
        self.text_line(text, "Sans", font.0, 0, bounds, color);
    }

    pub fn text_line(
        &self,
        text: &str,
        font: &str,
        size: f32,
        flags: u32,
        [x, y, w, h]: [f32; 4],
        color: PaintColor,
    ) {
        let Some(layout) = TextLayout::new(text, font, size, None, flags, 0) else {
            return;
        };
        if self.0.save().is_err() {
            return;
        }
        self.0.rectangle(x.into(), y.into(), w.into(), h.into());
        self.0.clip();
        layout.draw(self, (x, y + (h - layout.size().1) / 2.), color);
        let _ = self.0.restore();
    }
}
