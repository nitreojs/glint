use std::sync::Mutex;

use glint_core::config::toolbar::{Slot, ToolKeys, default_slots};
use glint_core::markup::toolbar::{self, Color, Point, groups, place};
pub(super) use glint_core::markup::toolbar::{Item, Tool, nearest, tool_tip};
use glint_core::geom::rect::Rect;
use super::native::PaintColor;
use super::native::UiFont;

use super::{Editor, hull};

use super::text::Typesetter;
use super::native::{Canvas, Painter, rgba};

pub(super) const BAR_BG: PaintColor = rgba(16, 16, 20, 0.92);
pub(super) const WHITE: PaintColor = rgba(255, 255, 255, 0.96);
/// Copying a shot's text needs a text recognizer, which only the Windows build has.
pub(super) const READS_TEXT: bool = cfg!(windows);
/// What sits between copy and done.
const OUTPUTS: &[Item] = if READS_TEXT {
    &[Item::CopyText, Item::Save, Item::Upload, Item::Pin]
} else if cfg!(target_os = "linux") {
    &[Item::Save]
} else {
    &[Item::Save, Item::Upload, Item::Pin]
};
/// The toolbar the next editor opens with: what the settings say, or the default.
static LAYOUT: Mutex<Option<(Vec<Slot>, ToolKeys)>> = Mutex::new(None);

/// The tools, separators and keys editors open with from now on (the settings', read as a
/// shot starts).
pub(crate) fn use_toolbar(slots: Vec<Slot>, keys: ToolKeys) {
    if let Ok(mut layout) = LAYOUT.lock() {
        *layout = Some((slots, keys));
    }
}

pub(super) fn layout() -> (Vec<Slot>, ToolKeys) {
    LAYOUT.lock().ok().and_then(|l| l.clone()).unwrap_or_else(|| (default_slots(), ToolKeys::default()))
}

impl Editor {
    /// Lays the toolbar out under the selection, or above it, or inside it when neither fits; with
    /// no selection, docked at the top of the monitor under the mouse, or summoned to the mouse.
    pub(super) fn place_bar(&mut self) {
        let groups = groups(self.region, self.customs.len(), &self.slots, OUTPUTS);
        let margin = self.px(10.0) as i32;
        let near = if self.selected { (self.sel.x + self.sel.w / 2, self.sel.bottom() - 1) } else { self.mouse };
        let room = nearest(&self.monitors, near).w - 2 * margin;
        let layout = toolbar::layout(&groups, self.scale, room);
        let (w, h) = layout.size;
        let (bar, monitor) = if self.selected {
            place(self.sel, (w, h), margin, &self.monitors)
        } else if self.summoned {
            summon(self.mouse, (w, h), margin, &self.monitors)
        } else {
            dock(self.mouse, (w, h), margin, &self.monitors)
        };
        self.bar_monitor = monitor;
        let (x, y) = (bar.x, bar.y);
        let cells = layout.cells.into_iter().map(|(item, rect)| (item, rect.offset(x, y))).collect();
        if bar == self.bar && cells == self.cells && layout.dividers == self.bar_dividers {
            return;
        }
        self.bar = bar;
        self.cells = cells;
        self.bar_dividers = layout.dividers;
        self.pill = None;
    }

    /// Whether what goes beside the bar (the tooltip, the text bar, the clipboard strip) goes
    /// under it: on the side away from the selection.
    pub(super) fn below_bar(&self) -> bool {
        !self.selected || self.bar.y >= self.sel.bottom()
    }

    /// Tooltip for the hovered button, beyond the bar and its panels on the side away from the
    /// selection.
    pub(super) fn place_pill(&self, item: Item, text: &str, painter: &Painter, font: &UiFont) -> Rect {
        let (tw, _) = painter.measure(text, font);
        let (w, h) = ((tw.ceil() + self.px(20.0)) as i32, self.px(26.0) as i32);
        let b = self.panel_rects().into_iter().fold(self.bar, hull);
        let cell = self.all_cells().into_iter().find(|(i, _)| *i == item).map_or(b, |(_, r)| r);
        let gap = self.px(6.0) as i32;
        let below = self.below_bar();
        let mut y = if below { b.bottom() + gap } else { b.y - gap - h };
        let m = self.bar_monitor;
        if y < m.y || y + h > m.bottom() {
            y = if below { b.y - gap - h } else { b.bottom() + gap };
        }
        let x = (cell.x + cell.w / 2 - w / 2).clamp(m.x, (m.right() - w).max(m.x));
        Rect { x, y, w, h }
    }

    pub(super) fn item_enabled(&self, item: Item) -> bool {
        match item {
            Item::Undo => self.history.depth().0 != 0,
            Item::Redo => self.history.depth().1 != 0,
            Item::Size(_) => self.current().is_some(),
            _ => true,
        }
    }

    pub(super) fn draw_bar(&self, c: &Canvas) {
        let (b, s) = (self.bar, self.scale);
        let (pressed, size, color) = (self.pressed(), self.current(), self.shown_ink());
        let (w, h) = (b.w as f32, b.h as f32);
        c.round_rect(0.0, 0.0, w, h, 10.0 * s, BAR_BG);
        let row_height = self.px(32.0) + 2.0 * self.px(4.0);
        for &(x, y) in &self.bar_dividers {
            let (x, y) = (x as f32 + 0.5, y as f32);
            c.line((x, y + row_height * 0.28), (x, y + row_height * 0.72), 1.0, rgba(255, 255, 255, 0.16));
        }
        let customs: Vec<_> = self.customs.iter().map(|ink| ink.0).collect();
        for &(item, r) in &self.cells {
            let (x, y) = ((r.x - b.x) as f32, (r.y - b.y) as f32);
            let (cw, ch) = (r.w as f32, r.h as f32);
            let active = match item {
                Item::Region => self.picks_region() && !self.scroll_armed,
                Item::Tool(Tool::Scroll) => self.scroll_armed,
                Item::Tool(t) => self.tool == Some(t),
                Item::Size(n) => size.is_some_and(|(_, s, v)| s.presets[n] == v),
                Item::Picker => self.picker.is_some(),
                _ => false,
            };
            let bg = if pressed == Some(item) {
                0.26
            } else if active {
                0.18
            } else if self.hover == Some(item) {
                0.10
            } else {
                0.0
            };
            if bg > 0.0 {
                c.round_rect(x + 2.0 * s, y + 2.0 * s, cw - 4.0 * s, ch - 4.0 * s, 7.0 * s, rgba(255, 255, 255, bg));
            }
            let enabled = self.item_enabled(item);
            let ink = if enabled { toolbar::WHITE } else { Color::rgb([255; 3], 0.3) };
            toolbar::draw_icon(&IconCanvas(c, &self.fonts), item, (x + cw / 2.0, y + ch / 2.0), s, ink, (color.0, &customs));
        }
    }
}

/// The bar at the top centre of the monitor under (or nearest) the mouse.
fn dock(mouse: (i32, i32), (w, h): (i32, i32), margin: i32, monitors: &[Rect]) -> (Rect, Rect) {
    let m = nearest(monitors, mouse);
    let x = (m.x + (m.w - w) / 2).max(m.x);
    (Rect { x, y: m.y + margin, w, h }, m)
}

fn summon((x, y): (i32, i32), (w, h): (i32, i32), margin: i32, monitors: &[Rect]) -> (Rect, Rect) {
    let m = nearest(monitors, (x, y));
    let below = y + margin;
    let y = if below + h <= m.bottom() - margin { below } else { y - margin - h };
    let fit = |v: i32, lo: i32, room: i32, len: i32| {
        let (min, max) = (lo + margin, lo + room - len - margin);
        v.clamp(min, max.max(min))
    };
    (Rect { x: fit(x - w / 2, m.x, m.w, w), y: fit(y, m.y, m.h, h), w, h }, m)
}


struct IconCanvas<'a, 'b>(&'a Canvas<'b>, &'a Typesetter);

fn paint(Color { r, g, b, a }: Color) -> PaintColor {
    PaintColor { r, g, b, a }
}

impl toolbar::Painter for IconCanvas<'_, '_> {
    fn polyline(&self, points: &[Point], width: f32, color: Color) {
        self.0.polyline(points, width, paint(color));
    }
    fn polygon(&self, points: &[Point], color: Color) {
        self.0.polygon(points, paint(color));
    }
    fn round_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
        self.0.round_rect(x, y, w, h, radius, paint(color));
    }
    fn round_rect_outline(&self, rect: [f32; 4], radius: f32, width: f32, color: Color) {
        self.0.round_rect_outline(rect, radius, width, paint(color));
    }
    fn circle(&self, centre: Point, radius: f32, color: Color) {
        self.0.circle(centre, radius, paint(color));
    }
    fn ring(&self, centre: Point, radius: f32, width: f32, color: Color) {
        self.0.ring(centre, radius, width, paint(color));
    }
    fn label(&self, label: &str, size: f32, centre: Point, color: Color) {
        self.1.draw_centred(self.0, label, size, centre, paint(color));
    }
    fn rect_outline(&self, x: f32, y: f32, w: f32, h: f32, width: f32, color: Color) {
        self.0.rect_outline(x, y, w, h, width, paint(color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (i32, i32) = (556, 40);
    const MARGIN: i32 = 10;
    /// Desktop layout with gaps: a wide monitor, one to its lower left, one above it.
    const MONITORS: [Rect; 3] = [
        Rect { x: 0, y: 0, w: 3440, h: 1440 },
        Rect { x: -1920, y: 540, w: 1920, h: 1080 },
        Rect { x: 365, y: -1440, w: 2560, h: 1440 },
    ];

    fn bar(sel: Rect) -> (Rect, Rect) {
        place(sel, SIZE, MARGIN, &MONITORS)
    }

    #[test]
    fn bar_goes_below_then_above_then_inside() {
        let sel = Rect { x: 1000, y: 200, w: 800, h: 600 };
        assert_eq!(bar(sel), (Rect { x: 1122, y: 810, w: 556, h: 40 }, MONITORS[0]));
        let low = Rect { x: -1800, y: 1000, w: 800, h: 610 };
        assert_eq!(bar(low), (Rect { x: -1678, y: 950, w: 556, h: 40 }, MONITORS[1]));
        let top = (Rect { x: 1367, y: -50, w: 556, h: 40 }, MONITORS[2]);
        assert_eq!(bar(MONITORS[2]), top, "not on the monitor below");
        let both = Rect { x: 0, y: -1440, w: 3440, h: 2880 };
        assert_eq!(bar(both), (Rect { x: 1442, y: 1390, w: 556, h: 40 }, MONITORS[0]));
    }

    #[test]
    fn bar_avoids_gaps() {
        // bottom centre in the gap under the wide monitor; the left one has no room below
        let sel = Rect { x: -500, y: 1000, w: 1000, h: 600 };
        assert_eq!(bar(sel), (Rect { x: 10, y: 950, w: 556, h: 40 }, MONITORS[0]));
        for x in (-1920..3440).step_by(97) {
            for y in (-1440..1620).step_by(89) {
                for (w, h) in [(40, 30), (700, 500), (2600, 1700), (5360, 3060)] {
                    let sel = Rect { x, y, w, h };
                    let (b, m) = bar(sel);
                    assert!(MONITORS.contains(&m));
                    assert_eq!(m.intersect(&b), Some(b), "{sel:?} put the bar at {b:?}");
                }
            }
        }
    }

    #[test]
    fn summoned_bar_sits_under_the_cursor_on_its_monitor() {
        let at = |p: (i32, i32)| summon(p, SIZE, MARGIN, &MONITORS);
        assert_eq!(at((1720, 500)), (Rect { x: 1442, y: 510, w: 556, h: 40 }, MONITORS[0]));
        assert_eq!(at((3430, 500)).0, Rect { x: 2874, y: 510, w: 556, h: 40 }, "clamped at the right edge");
        assert_eq!(at((1000, 1420)).0, Rect { x: 722, y: 1370, w: 556, h: 40 }, "above when there's no room below");
        assert_eq!(at((-1900, 600)), (Rect { x: -1910, y: 610, w: 556, h: 40 }, MONITORS[1]));
        assert_eq!(at((-100, 200)), (Rect { x: 10, y: 210, w: 556, h: 40 }, MONITORS[0]), "from a gap, the nearest");
        for x in (-1920..3440).step_by(53) {
            for y in (-1440..1620).step_by(47) {
                let (b, m) = at((x, y));
                assert_eq!(m.intersect(&b), Some(b), "({x}, {y}) put the bar at {b:?}");
            }
        }
    }

    #[test]
    fn docked_bar_sits_at_the_top_of_the_mouses_monitor() {
        let at = |p: (i32, i32)| dock(p, SIZE, MARGIN, &MONITORS);
        assert_eq!(at((100, 1300)), (Rect { x: 1442, y: 10, w: 556, h: 40 }, MONITORS[0]));
        assert_eq!(at((-1000, 1000)), (Rect { x: -1238, y: 550, w: 556, h: 40 }, MONITORS[1]));
        assert_eq!(at((2000, -5)), (Rect { x: 1367, y: -1430, w: 556, h: 40 }, MONITORS[2]));
        assert_eq!(at((-100, 200)).1, MONITORS[0], "from a gap, the nearest");
    }
}
