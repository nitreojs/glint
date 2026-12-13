use crate::config::toolbar::{self, Keys, Slot};
use crate::geom::rect::Rect;

use super::{PALETTE, Strength, arrow_head};

pub fn place_panel(bar: Rect, monitor: Rect, below: bool, (w, h): (i32, i32), gap: i32) -> Rect {
    let above = bar.y - gap - h;
    let under = bar.bottom() + gap;
    let (preferred, fallback) = if below { (under, above) } else { (above, under) };
    let y = if preferred < monitor.y || preferred + h > monitor.bottom() { fallback } else { preferred };
    let x = (bar.x + bar.w / 2 - w / 2).clamp(monitor.x, (monitor.right() - w).max(monitor.x));
    Rect { x, y, w, h }
}

pub fn strip_layout(shots: impl IntoIterator<Item = bool>, scale: f32, width: i32) -> ((i32, i32), Vec<Rect>) {
    let px = |value: f32| (value * scale).round() as i32;
    let (cw, ch, pad) = (px(84.0), px(56.0), px(6.0));
    let mut cells = Vec::new();
    let mut last = None;
    for shot in shots {
        let start = cells.last().map_or(0, |cell: &Rect| {
            cell.right() - pad + px(if last == Some(shot) { 5.0 } else { 12.0 })
        });
        if start + cw > width - 2 * pad {
            break;
        }
        cells.push(Rect { x: start + pad, y: pad, w: cw, h: ch });
        last = Some(shot);
    }
    let w = cells.last().map_or(px(200.0) + 2 * pad, |cell| cell.right() + pad).min(width);
    ((w, ch + 2 * pad), cells)
}

const COLOR_TIPS: [&str; 5] =
    ["red  ·  Shift+1", "yellow  ·  Shift+2", "green  ·  Shift+3", "blue  ·  Shift+4", "white  ·  Shift+5"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlighter,
    Arrow,
    Rectangle,
    Blur,
    Pixelate,
    Eraser,
    Text,
    Step,
    Cursor,
    Grab,
    /// Pictures from the clipboard: pasted, or picked from the recent ones.
    Image,
    /// Opaque masks over sensitive text.
    Redact,
    /// Starts a scrolling capture of the region.
    Scroll,
}

/// Every tool, in the order of `Tool` and of the config's names ([`toolbar::TOOLS`]).
pub const TOOLS: [Tool; toolbar::TOOLS.len()] = [
    Tool::Pen,
    Tool::Highlighter,
    Tool::Arrow,
    Tool::Rectangle,
    Tool::Blur,
    Tool::Pixelate,
    Tool::Eraser,
    Tool::Text,
    Tool::Step,
    Tool::Cursor,
    Tool::Grab,
    Tool::Image,
    Tool::Redact,
    Tool::Scroll,
];

impl Tool {
    /// What its tooltip calls it, before its keys.
    pub fn label(self) -> &'static str {
        match self {
            Tool::Pen => "pen",
            Tool::Highlighter => "highlighter",
            Tool::Arrow => "arrow",
            Tool::Rectangle => "rectangle",
            Tool::Blur => "blur",
            Tool::Pixelate => "pixelate",
            Tool::Eraser => "smart eraser",
            Tool::Text => "text",
            Tool::Step => "step",
            Tool::Cursor => "cursor",
            Tool::Grab => "grab a piece of the screen",
            Tool::Image => "clipboard",
            Tool::Redact => "hide sensitive text",
            Tool::Scroll => "scrolling capture",
        }
    }

    pub fn strength(self) -> Option<Strength> {
        super::strength(self as usize)
    }

    pub fn picks_rects(self) -> bool {
        matches!(self, Tool::Rectangle | Tool::Blur | Tool::Pixelate | Tool::Eraser | Tool::Grab | Tool::Redact)
    }
}

/// A tool's tooltip: its name and its keys ("pen  ·  1 / P").
pub fn tool_tip(tool: Tool, keys: Keys) -> String {
    let keys: Vec<String> = [keys.digit, keys.letter].into_iter().flatten().map(|k| (k as char).to_string()).collect();
    let mut tip = tool.label().to_owned();
    if !keys.is_empty() {
        tip = format!("{tip}  ·  {}", keys.join(" / "));
    }
    tip.push_str(match tool {
        Tool::Image => "  ·  Ctrl+V pastes",
        Tool::Pen => "  ·  shift for a straight line",
        Tool::Blur | Tool::Pixelate => "  ·  shift+drag to paint",
        Tool::Redact => "  ·  click a mask to keep it",
        _ => "",
    });
    tip
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Region,
    Tool(Tool),
    Color(usize),
    /// A custom colour picked lately (an index into the editor's customs).
    Custom(usize),
    /// The palette's last swatch: opens the colour picker.
    Picker,
    /// The picker's saturation / brightness square, hue strip and hex field.
    Sv,
    Hue,
    Hex,
    Size(usize),
    Undo,
    Redo,
    Copy,
    /// Copies the text the shot shows, or a QR code's contents.
    CopyText,
    Save,
    Upload,
    Pin,
    Done,
    Close,
    // the text bar
    Font,
    Smaller,
    Bigger,
    Bold,
    Italic,
    Underline,
    Strike,
    Align,
    VAlign,
    Back,
    /// A family in the font list (an index into what the search found).
    FontRow(usize),
    /// A picture in the clipboard strip.
    Recent(usize),
}

impl Item {
    pub fn tip(self) -> Option<&'static str> {
        Some(match self {
            Item::Region => "region  ·  Q",
            Item::Tool(_) => return None,
            Item::Color(i) => COLOR_TIPS[i],
            Item::Custom(_) => "custom colour",
            Item::Picker => "pick a colour",
            Item::Hex => "hex  ·  type it",
            Item::Size(_) => "size  ·  [ ]",
            Item::Undo => "undo  ·  Ctrl+Z",
            Item::Redo => "redo  ·  Ctrl+Y",
            Item::Copy => "copy  ·  Ctrl+C",
            Item::CopyText => "copy text  ·  Ctrl+Shift+C",
            Item::Save => "save  ·  Ctrl+S",
            Item::Upload => "upload  ·  Ctrl+U",
            Item::Pin => "pin to screen",
            Item::Done => "done  ·  Enter",
            Item::Close => "cancel  ·  Esc",
            Item::Font => "font",
            Item::Smaller => "smaller  ·  [",
            Item::Bigger => "bigger  ·  ]",
            Item::Bold => "bold  ·  Ctrl+B",
            Item::Italic => "italic  ·  Ctrl+I",
            Item::Underline => "underline  ·  Ctrl+U",
            Item::Strike => "strikethrough",
            Item::Align => "align",
            Item::VAlign => "top · middle · bottom",
            Item::Back => "backdrop",
            Item::FontRow(_) | Item::Recent(_) | Item::Sv | Item::Hue => return None,
        })
    }
}

/// Toolbar groups, left to right; a separator goes between groups. `region`: canvas mode's region
/// tool; `customs`: how many custom colours sit between the palette and the picker swatch;
/// `slots`: the tools shown, with separators splitting them into groups of their own; `outputs`:
/// what the platform offers between copy and done.
pub fn groups(region: bool, customs: usize, slots: &[Slot], outputs: &[Item]) -> Vec<Vec<Item>> {
    let mut groups = if region { vec![vec![Item::Region]] } else { Vec::new() };
    for part in slots.split(|s| *s == Slot::Separator) {
        let tools = part.iter().filter_map(|s| match s {
            Slot::Tool(t) if toolbar::offered(*t) => TOOLS.get(*t).map(|&t| Item::Tool(t)),
            Slot::Tool(_) => None,
            Slot::Separator => None,
        });
        groups.push(tools.collect());
    }
    groups.retain(|g| !g.is_empty());
    let mut output = vec![Item::Copy];
    output.extend_from_slice(outputs);
    output.extend([Item::Done, Item::Close]);
    let colours = (0..PALETTE.len()).map(Item::Color).chain((0..customs).map(Item::Custom)).chain([Item::Picker]);
    groups.extend([
        colours.collect(),
        (0..3).map(Item::Size).collect(),
        vec![Item::Undo, Item::Redo],
        output,
    ]);
    groups
}

pub struct Layout {
    pub size: (i32, i32),
    pub cells: Vec<(Item, Rect)>,
    pub dividers: Vec<(i32, i32)>,
}

/// The bar's cells and dividers, a group never split: one row, or when that's wider than `max` (a
/// monitor's width) as few rows as fit, as even as they can be, each centred.
pub fn layout(groups: &[Vec<Item>], scale: f32, max: i32) -> Layout {
    let px = |value: f32| (value * scale).round() as i32;
    let (cell, pad, gap) = (px(32.0), px(4.0), px(9.0));
    let groups: Vec<&Vec<Item>> = groups.iter().filter(|g| !g.is_empty()).collect();
    let widths: Vec<i32> = groups.iter().map(|g| g.len() as i32 * cell).collect();
    let rows = |limit: i32| {
        let mut rows: Vec<(usize, i32)> = Vec::new();
        for &w in &widths {
            match rows.last_mut() {
                Some((n, row)) if *row + gap + w + 2 * pad <= limit => {
                    *n += 1;
                    *row += gap + w;
                }
                _ => rows.push((1, w)),
            }
        }
        rows
    };
    let count = rows(max).len();
    let (mut lo, mut hi) = (widths.iter().copied().max().unwrap_or(0) + 2 * pad, max.max(1));
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if rows(mid).len() <= count { hi = mid } else { lo = mid + 1 }
    }
    let rows = rows(if count > 1 { lo } else { max });
    let width = rows.iter().map(|(_, w)| w + 2 * pad).max().unwrap_or(2 * pad);
    let mut cells = Vec::new();
    let mut dividers = Vec::new();
    let mut next = groups.iter();
    for (r, &(n, row)) in rows.iter().enumerate() {
        let y = r as i32 * (cell + pad);
        let mut x = (width - row) / 2;
        for (k, group) in next.by_ref().take(n).enumerate() {
            if k > 0 {
                dividers.push((x + px(4.0), y));
                x += gap;
            }
            for &item in group.iter() {
                cells.push((item, Rect { x, y: y + pad, w: cell, h: cell }));
                x += cell;
            }
        }
    }

    Layout { size: (width, pad + rows.len() as i32 * (cell + pad)), cells, dividers }
}

/// The bar and the monitor it lies on; it never straddles monitors or sits in a gap.
pub fn place(sel: Rect, (w, h): (i32, i32), margin: i32, monitors: &[Rect]) -> (Rect, Rect) {
    let cx = sel.x + sel.w / 2;
    let on = |m: Rect, y: i32| {
        Rect { x: (cx - w / 2).max(m.x + margin).min((m.right() - w - margin).max(m.x)), y, w, h }
    };
    let low = nearest(monitors, (cx, sel.bottom() - 1));
    let below = (sel.bottom() + margin).max(low.y + margin);
    if below + h <= low.bottom() - margin {
        return (on(low, below), low);
    }
    let high = nearest(monitors, (cx, sel.y));
    let above = (sel.y - margin - h).min(high.bottom() - margin - h);
    if above >= high.y + margin {
        return (on(high, above), high);
    }
    let inside = (sel.bottom() - margin - h).min(low.bottom() - margin - h).max(low.y + margin);
    (on(low, inside), low)
}

pub fn nearest(monitors: &[Rect], (x, y): (i32, i32)) -> Rect {
    let gap = |m: &&Rect| {
        let dx = (m.x - x).max(x - (m.right() - 1)).max(0) as i64;
        let dy = (m.y - y).max(y - (m.bottom() - 1)).max(0) as i64;
        dx * dx + dy * dy
    };
    *monitors.iter().min_by_key(gap).expect("at least one monitor")
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb([r, g, b]: [u8; 3], a: f32) -> Self {
        Self { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
    }
}

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::rgb([r, g, b], a)
}

pub const BAR_BG: Color = rgba(16, 16, 20, 0.92);
pub const WHITE: Color = rgba(255, 255, 255, 0.96);

pub type Point = (f32, f32);

pub trait Painter {
    fn polyline(&self, points: &[Point], width: f32, color: Color);
    fn polygon(&self, points: &[Point], color: Color);
    fn round_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color);
    fn round_rect_outline(&self, rect: [f32; 4], radius: f32, width: f32, color: Color);
    fn circle(&self, centre: Point, radius: f32, color: Color);
    fn ring(&self, centre: Point, radius: f32, width: f32, color: Color);
    fn label(&self, label: &str, size: f32, centre: Point, color: Color);

    fn rect_outline(&self, x: f32, y: f32, w: f32, h: f32, width: f32, color: Color) {
        self.round_rect_outline([x, y, w, h], 0.0, width, color);
    }
}

pub fn draw_icon(c: &impl Painter, item: Item, (x, y): Point, s: f32, ink: Color, (color, customs): ([u8; 3], &[[u8; 3]])) {
    let p = |dx: f32, dy: f32| (x + dx * s, y + dy * s);
    match item {
        Item::Region => {
            c.polyline(&[p(-3.5, -7.0), p(-3.5, 3.5), p(7.0, 3.5)], 1.6 * s, ink);
            c.polyline(&[p(-7.0, -3.5), p(3.5, -3.5), p(3.5, 7.0)], 1.6 * s, ink);
        }
        Item::Tool(Tool::Pen) => {
            c.polyline(&[p(-5.0, 5.0), p(5.0, -5.0)], 2.0 * s, ink);
            c.polygon(&[p(-6.5, 6.5), p(-5.5, 3.5), p(-3.5, 5.5)], ink);
        }
        Item::Tool(Tool::Highlighter) => {
            c.polyline(&[p(-5.0, 3.0), p(5.0, -3.0)], 6.0 * s, Color { a: 0.45, ..ink });
            c.polyline(&[p(-6.0, 7.0), p(6.0, 7.0)], 1.5 * s, ink);
        }
        Item::Tool(Tool::Arrow) => draw_arrow(c, p(-5.5, 5.5), p(6.0, -6.0), 1.8 * s, ink),
        Item::Tool(Tool::Rectangle) => c.rect_outline(x - 6.5 * s, y - 5.0 * s, 13.0 * s, 10.0 * s, 1.6 * s, ink),
        Item::Tool(Tool::Blur) => {
            c.circle((x, y), 7.0 * s, Color { a: 0.22, ..ink });
            c.circle((x, y), 5.0 * s, Color { a: 0.45, ..ink });
            c.circle((x, y), 2.8 * s, ink);
        }
        Item::Tool(Tool::Pixelate) => {
            let q = 4.0 * s;
            for row in 0..3 {
                for col in 0..3 {
                    let a = if (row + col) % 2 == 0 { 1.0 } else { 0.35 };
                    let (qx, qy) = (x - 6.0 * s + col as f32 * q, y - 6.0 * s + row as f32 * q);
                    c.round_rect(qx, qy, q - 0.6 * s, q - 0.6 * s, 0.6 * s, Color { a: a * ink.a, ..ink });
                }
            }
        }
        Item::Tool(Tool::Eraser) => {
            let body = [p(-6.7, 2.5), p(-2.5, 6.7), p(6.7, -2.5), p(2.5, -6.7)];
            c.polygon(&[body[0], body[1], p(1.1, 3.2), p(-3.2, -1.1)], ink);
            c.polyline(&[body[0], body[1], body[2], body[3], body[0]], 1.5 * s, ink);
        }
        Item::Tool(Tool::Text) => {
            c.polyline(&[p(-5.5, -5.5), p(5.5, -5.5)], 2.0 * s, ink);
            c.polyline(&[p(0.0, -5.5), p(0.0, 6.0)], 2.0 * s, ink);
        }
        Item::Tool(Tool::Step) => {
            c.circle((x, y), 7.5 * s, ink);
            c.label("1", 10.0 * s, (x, y), BAR_BG);
        }
        Item::Tool(Tool::Cursor) => {
            let tip = [p(-4.5, -7.0), p(-4.5, 5.5), p(-1.5, 2.5), p(1.0, 7.5), p(3.0, 6.5), p(0.5, 1.5), p(4.5, 1.5)];
            c.polygon(&tip, ink);
        }
        Item::Tool(Tool::Grab) => {
            // a dashed source box, and the piece it became
            for (a, b) in [((-7.0, -7.0), (-3.0, -7.0)), ((-7.0, -7.0), (-7.0, -3.0)), ((1.0, -7.0), (3.0, -7.0))] {
                c.polyline(&[p(a.0, a.1), p(b.0, b.1)], 1.4 * s, ink);
            }
            c.polyline(&[p(-7.0, 1.0), p(-7.0, 3.0)], 1.4 * s, ink);
            c.round_rect(x - 2.0 * s, y - 2.0 * s, 9.0 * s, 9.0 * s, 1.5 * s, ink);
        }
        Item::Tool(Tool::Image) => {
            // a clipboard with a picture on it
            c.round_rect_outline([x - 6.0 * s, y - 5.5 * s, 12.0 * s, 13.0 * s], 1.5 * s, 1.4 * s, ink);
            c.round_rect(x - 3.0 * s, y - 7.5 * s, 6.0 * s, 3.5 * s, 1.0 * s, ink);
            c.polygon(&[p(-3.5, 5.0), p(-0.5, 1.0), p(1.5, 3.0), p(2.5, 2.0), p(3.5, 5.0)], ink);
        }
        Item::Tool(Tool::Redact) => {
            c.polyline(&[p(-6.5, -6.0), p(3.5, -6.0)], 1.6 * s, ink);
            c.round_rect(x - 6.5 * s, y - 2.5 * s, 13.0 * s, 5.0 * s, 1.2 * s, ink);
            c.polyline(&[p(-6.5, 6.0), p(1.5, 6.0)], 1.6 * s, ink);
        }
        Item::Tool(Tool::Scroll) => {
            c.polyline(&[p(-5.5, 2.0), p(-5.5, -6.5), p(3.0, -6.5), p(6.0, -3.5), p(6.0, 2.0)], 1.4 * s, ink);
            c.polyline(&[p(-2.0, -2.5), p(2.5, -2.5)], 1.4 * s, ink);
            c.polyline(&[p(-3.5, 3.5), p(0.0, 7.0), p(3.5, 3.5)], 1.6 * s, ink);
            c.polyline(&[p(0.0, 0.5), p(0.0, 7.0)], 1.6 * s, ink);
        }
        Item::Color(_) | Item::Custom(_) => {
            let swatch = match item {
                Item::Color(i) => PALETTE[i],
                Item::Custom(i) => customs[i],
                _ => unreachable!(),
            };
            c.circle((x, y), 6.0 * s, Color::rgb(swatch, 1.0));
            if swatch == color {
                c.ring((x, y), 9.0 * s, 1.5 * s, ink);
            }
        }
        Item::Picker => {
            // a ring of every hue around the colour shown, when it's none of the swatches
            let r = 6.5 * s;
            for k in 0..24 {
                let (a0, a1) = (k as f32 / 24.0, (k + 1) as f32 / 24.0);
                let at = |t: f32| {
                    let a = t * std::f32::consts::TAU;
                    (x + r * a.cos(), y + r * a.sin())
                };
                let [cr, cg, cb] = crate::config::color::hsv_to_rgb([a0, 0.8, 1.0]);
                c.polyline(&[at(a0), at(a1)], 2.6 * s, rgba(cr, cg, cb, ink.a));
            }
            let custom = !PALETTE.contains(&color) && !customs.contains(&color);
            let centre = if custom { Color::rgb(color, 1.0) } else { rgba(255, 255, 255, 0.9 * ink.a) };
            c.circle((x, y), 3.4 * s, centre);
            if custom {
                c.ring((x, y), 9.5 * s, 1.5 * s, ink);
            }
        }
        Item::Size(i) => c.circle((x, y), [1.5, 3.0, 5.0][i] * s, ink),
        Item::Undo | Item::Redo => {
            // An arch with its arrowhead on the left (undo) or the right (redo).
            let dir = if item == Item::Undo { 1.0 } else { -1.0 };
            let arc: Vec<(f32, f32)> = (0..=12)
                .map(|i| std::f32::consts::PI * (1.0 + i as f32 / 12.0))
                .map(|a| p(-dir * 5.0 * a.cos(), 2.0 + 5.0 * a.sin()))
                .collect();
            c.polyline(&arc, 1.6 * s, ink);
            c.polygon(&[p(-dir * 5.0, 6.0), p(-dir * 8.0, 1.5), p(-dir * 2.0, 1.5)], ink);
        }
        Item::Copy => {
            c.rect_outline(x - 5.5 * s, y - 2.5 * s, 8.0 * s, 8.0 * s, 1.4 * s, ink);
            c.polyline(&[p(-2.5, -3.5), p(-2.5, -5.5), p(5.5, -5.5), p(5.5, 2.5), p(3.5, 2.5)], 1.4 * s, ink);
        }
        Item::CopyText => {
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                c.polyline(&[p(7.0 * dx, 3.5 * dy), p(7.0 * dx, 7.0 * dy), p(3.5 * dx, 7.0 * dy)], 1.4 * s, ink);
            }
            c.polyline(&[p(-3.5, -2.5), p(3.5, -2.5)], 1.5 * s, ink);
            c.polyline(&[p(-3.5, 0.5), p(3.5, 0.5)], 1.5 * s, ink);
            c.polyline(&[p(-3.5, 3.5), p(1.0, 3.5)], 1.5 * s, ink);
        }
        Item::Save => {
            c.polyline(&[p(0.0, -6.0), p(0.0, 2.5)], 1.6 * s, ink);
            c.polyline(&[p(-3.5, -1.0), p(0.0, 2.5), p(3.5, -1.0)], 1.6 * s, ink);
            c.polyline(&[p(-6.0, 3.0), p(-6.0, 6.0), p(6.0, 6.0), p(6.0, 3.0)], 1.6 * s, ink);
        }
        Item::Upload => {
            c.polyline(&[p(0.0, 2.5), p(0.0, -6.0)], 1.6 * s, ink);
            c.polyline(&[p(-3.5, -2.5), p(0.0, -6.0), p(3.5, -2.5)], 1.6 * s, ink);
            c.polyline(&[p(-6.0, 3.0), p(-6.0, 6.0), p(6.0, 6.0), p(6.0, 3.0)], 1.6 * s, ink);
        }
        Item::Pin => {
            c.polyline(&[p(-4.0, -6.5), p(4.0, -6.5)], 1.6 * s, ink);
            c.polygon(&[p(-2.5, -6.5), p(2.5, -6.5), p(3.5, -1.0), p(-3.5, -1.0)], ink);
            c.polyline(&[p(-5.5, -1.0), p(5.5, -1.0)], 1.6 * s, ink);
            c.polyline(&[p(0.0, -1.0), p(0.0, 7.0)], 1.4 * s, ink);
        }
        Item::Done => c.polyline(&[p(-5.5, 0.5), p(-1.5, 4.5), p(6.0, -4.0)], 2.0 * s, ink),
        Item::Close => {
            c.polyline(&[p(-5.0, -5.0), p(5.0, 5.0)], 1.6 * s, ink);
            c.polyline(&[p(-5.0, 5.0), p(5.0, -5.0)], 1.6 * s, ink);
        }
        // the panels draw their own buttons
        Item::Font
        | Item::Smaller
        | Item::Bigger
        | Item::Bold
        | Item::Italic
        | Item::Underline
        | Item::Strike
        | Item::Align
        | Item::VAlign
        | Item::Back
        | Item::FontRow(_)
        | Item::Recent(_)
        | Item::Sv
        | Item::Hue
        | Item::Hex => {}
    }
}

/// A shaft with a filled head whose size follows the stroke width.
pub fn draw_arrow(c: &impl Painter, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let head = arrow_head(width, len);
    let half = head * 0.55;
    let base = (to.0 - ux * head, to.1 - uy * head);
    // The shaft ends inside the head so the joint doesn't show.
    c.polyline(&[from, (base.0 + ux * head * 0.3, base.1 + uy * head * 0.3)], width, color);
    c.polygon(&[to, (base.0 - uy * half, base.1 + ux * half), (base.0 + uy * half, base.1 - ux * half)], color);
}

#[cfg(test)]
#[path = "toolbar_tests.rs"]
mod tests;
