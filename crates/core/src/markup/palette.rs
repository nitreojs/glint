use crate::config::color::hsv_to_rgb;
use crate::geom::rect::Rect;

/// Saturation and brightness at `p` in the square `r`: saturation grows to the right, brightness
/// upwards; outside, the nearest edge.
pub fn sv_at(r: Rect, (x, y): (i32, i32)) -> (f32, f32) {
    let s = (x - r.x) as f32 / (r.w - 1).max(1) as f32;
    let v = 1.0 - (y - r.y) as f32 / (r.h - 1).max(1) as f32;
    (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

/// The hue (0 to 1) at `x` along the strip `r`.
pub fn hue_at(r: Rect, x: i32) -> f32 {
    ((x - r.x) as f32 / (r.w - 1).max(1) as f32).clamp(0.0, 1.0)
}

/// The square's pixels for `hue`: `w`×`h`, white top left, the pure hue top right, black below.
pub fn sv_pixels(hue: f32, w: u32, h: u32) -> Vec<u32> {
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let v = 1.0 - y as f32 / (h - 1).max(1) as f32;
        for x in 0..w {
            let s = x as f32 / (w - 1).max(1) as f32;
            let [r, g, b] = hsv_to_rgb([hue, s, v]);
            px.push(u32::from_be_bytes([0xFF, r, g, b]));
        }
    }
    px
}

/// The strip's pixels: every hue, left to right, `w`×`h`.
pub fn hue_pixels(w: u32, h: u32) -> Vec<u32> {
    let row: Vec<u32> = (0..w)
        .map(|x| {
            let [r, g, b] = hsv_to_rgb([x as f32 / (w - 1).max(1) as f32, 1.0, 1.0]);
            u32::from_be_bytes([0xFF, r, g, b])
        })
        .collect();
    (0..h).flat_map(|_| row.iter().copied()).collect()
}

/// The picker's parts (client coordinates).
pub struct Layout {
    pub rect: Rect,
    pub square: Rect,
    pub strip: Rect,
    pub swatch: Rect,
    pub hex: Rect,
}

pub fn layout(anchor: Rect, bar: Rect, panel: Option<Rect>, monitor: Rect, below: bool, scale: f32) -> Layout {
    let px = |value: f32| (value * scale).round() as i32;
    let (pad, gap) = (px(10.0), px(8.0));
    let (sw, sh, strip_h, row) = (px(210.0), px(140.0), px(14.0), px(26.0));
    let (w, h) = (sw + 2 * pad, 2 * pad + sh + strip_h + row + 2 * gap);
    let margin = px(6.0);
    let top = panel.map_or(bar.y, |p| p.y.min(bar.y));
    let bottom = panel.map_or(bar.bottom(), |p| p.bottom().max(bar.bottom()));
    let mut y = if below { bottom + margin } else { top - margin - h };
    if y < monitor.y || y + h > monitor.bottom() {
        y = if below { top - margin - h } else { bottom + margin };
    }
    let x = (anchor.x + anchor.w / 2 - w / 2).clamp(monitor.x, (monitor.right() - w).max(monitor.x));
    let square = Rect { x: x + pad, y: y + pad, w: sw, h: sh };
    let strip = Rect { x: square.x, y: square.bottom() + gap, w: sw, h: strip_h };
    let swatch = Rect { x: square.x, y: strip.bottom() + gap, w: row, h: row };
    let hex = Rect { x: swatch.right() + gap, y: swatch.y, w: sw - row - gap, h: row };
    Layout { rect: Rect { x, y, w, h }, square, strip, swatch, hex }
}
