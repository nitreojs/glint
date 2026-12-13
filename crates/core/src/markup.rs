pub mod palette;
pub mod selection;
pub mod toolbar;

/// What the shot does when it's finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Enter / done: whatever the settings say (copy, save or both).
    Default,
    Copy,
    Save,
    Upload,
    Pin,
    /// Copy the text it shows, or what the QR codes it shows hold, instead of the picture.
    Text,
    /// Not a result: the region is to be captured by scrolling.
    Scroll,
}

use crate::geom::rect::Rect;

pub const PALETTE: [[u8; 3]; 5] = [
    [0xE5, 0x40, 0x2F],
    [0xFF, 0xD6, 0x0A],
    [0x34, 0xC7, 0x59],
    [0x0A, 0x84, 0xFF],
    [0xFF, 0xFF, 0xFF],
];

pub const HIGHLIGHTER_ALPHA: f32 = 0.4;

#[derive(Clone, Copy)]
pub struct Strength {
    pub presets: [f32; 3],
    pub step: f32,
    pub min: f32,
    pub max: f32,
    pub name: &'static str,
}

pub fn strength(tool: usize) -> Option<Strength> {
    use crate::config::toolbar::TOOLS;
    let (presets, step, min, max, name) = match *TOOLS.get(tool)? {
        "pen" | "arrow" | "rectangle" => ([2.0, 4.0, 8.0], 1.0, 1.0, 40.0, "width"),
        "highlighter" => ([10.0, 16.0, 28.0], 2.0, 4.0, 80.0, "width"),
        "blur" => ([4.0, 8.0, 16.0], 1.0, 1.0, 40.0, "blur"),
        "pixelate" => ([6.0, 12.0, 20.0], 2.0, 2.0, 80.0, "block size"),
        "text" => ([16.0, 24.0, 36.0], 2.0, 8.0, 320.0, "size"),
        "step" => ([20.0, 28.0, 40.0], 2.0, 12.0, 120.0, "size"),
        "cursor" => ([75.0, 100.0, 150.0], 25.0, 50.0, 400.0, "size %"),
        _ => return None,
    };
    Some(Strength {
        presets,
        step,
        min,
        max,
        name,
    })
}

pub fn arrow_head(width: f32, len: f32) -> f32 {
    (width * 3.2 + 7.0).min(len)
}

/// Three box passes per axis (close to a Gaussian), clamped to the area's own edges so
/// nothing from outside the box bleeds in.
pub fn box_blur(px: &mut [u32], stride: usize, r: Rect, radius: usize) {
    let (w, h) = (r.w as usize, r.h as usize);
    let mut line = vec![0u32; w.max(h)];
    let mut tmp = vec![0u32; w.max(h)];
    for _ in 0..3 {
        for y in 0..h {
            let row = (r.y as usize + y) * stride + r.x as usize;
            line[..w].copy_from_slice(&px[row..row + w]);
            box_pass(&mut line[..w], &mut tmp[..w], radius);
            px[row..row + w].copy_from_slice(&line[..w]);
        }
        for x in 0..w {
            let col = r.y as usize * stride + r.x as usize + x;
            for y in 0..h {
                line[y] = px[col + y * stride];
            }
            box_pass(&mut line[..h], &mut tmp[..h], radius);
            for y in 0..h {
                px[col + y * stride] = line[y];
            }
        }
    }
}

fn box_pass(line: &mut [u32], tmp: &mut [u32], radius: usize) {
    let n = line.len() as isize;
    let get = |i: isize| line[i.clamp(0, n - 1) as usize];
    let ch = |p: u32| [(p >> 16) & 255, (p >> 8) & 255, p & 255];
    let div = (2 * radius + 1) as u32;
    let mut sum = [0u32; 3];
    for k in -(radius as isize)..=radius as isize {
        for (s, c) in sum.iter_mut().zip(ch(get(k))) {
            *s += c;
        }
    }
    for i in 0..n {
        tmp[i as usize] = ((sum[0] / div) << 16) | ((sum[1] / div) << 8) | (sum[2] / div);
        let (add, sub) = (ch(get(i + radius as isize + 1)), ch(get(i - radius as isize)));
        for k in 0..3 {
            sum[k] = sum[k] + add[k] - sub[k];
        }
    }
    line.copy_from_slice(tmp);
}

/// Averages `block`-sized squares, aligned to the area's top-left corner.
pub fn pixelate(px: &mut [u32], stride: usize, r: Rect, block: i32) {
    pixelate_aligned(px, stride, r, block, (0, 0));
}

pub fn pixelate_aligned(px: &mut [u32], stride: usize, r: Rect, block: i32, phase: (i32, i32)) {
    let mut by = r.y;
    while by < r.bottom() {
        let bh = (if by == r.y { block - phase.1 } else { block }).min(r.bottom() - by);
        let mut bx = r.x;
        while bx < r.right() {
            let bw = (if bx == r.x { block - phase.0 } else { block }).min(r.right() - bx);
            let mut sum = [0u64; 3];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let p = px[y as usize * stride + x as usize];
                    sum[0] += ((p >> 16) & 255) as u64;
                    sum[1] += ((p >> 8) & 255) as u64;
                    sum[2] += (p & 255) as u64;
                }
            }
            let n = (bw * bh) as u64;
            let avg = ((sum[0] / n) as u32) << 16 | ((sum[1] / n) as u32) << 8 | (sum[2] / n) as u32;
            for y in by..by + bh {
                for x in bx..bx + bw {
                    px[y as usize * stride + x as usize] = avg;
                }
            }
            bx += block;
        }
        by += block;
    }
}

pub fn brush_radius(blur: bool, strength: f32, scale: f32) -> f32 {
    (if blur { strength * 3.0 } else { strength * 1.5 }).max(8.0) * scale
}

pub struct Brush {
    pub blur: bool,
    pub strength: f32,
    pub scale: f32,
}

pub fn paint_brush(
    pixels: &mut [u32],
    canvas: Rect,
    stride: usize,
    bounds: Rect,
    points: &[(f32, f32)],
    Brush { blur, strength, scale }: Brush,
) {
    let (w, h) = (bounds.w as usize, bounds.h as usize);
    let at = (bounds.y - canvas.y) as usize * stride + (bounds.x - canvas.x) as usize;
    let mut filtered = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = at + y * stride;
        filtered.extend_from_slice(&pixels[row..row + w]);
    }

    let local = Rect { x: 0, y: 0, w: bounds.w, h: bounds.h };
    if blur {
        box_blur(&mut filtered, w, local, (strength * scale).round().max(1.0) as usize);
    } else {
        let block = (strength * scale).round().max(2.0) as i32;
        pixelate_aligned(&mut filtered, w, local, block, (bounds.x.rem_euclid(block), bounds.y.rem_euclid(block)));
    }

    let radius = brush_radius(blur, strength, scale);
    let mut segment = |(ax, ay): (f32, f32), (bx, by): (f32, f32)| {
        let dx = bx - ax;
        let dy = by - ay;
        let len2 = dx * dx + dy * dy;
        let y0 = ((ay.min(by) - radius).floor() as i32).max(bounds.y);
        let y1 = ((ay.max(by) + radius).ceil() as i32).min(bounds.bottom() - 1);
        for y in y0..=y1 {
            let fy = y as f32 + 0.5;
            let (lo, hi) = if dy == 0.0 {
                (0.0, 1.0)
            } else {
                let a = (fy - radius - ay) / dy;
                let b = (fy + radius - ay) / dy;

                (a.min(b).clamp(0.0, 1.0), a.max(b).clamp(0.0, 1.0))
            };
            let left = ax + lo * dx;
            let right = ax + hi * dx;
            let x0 = ((left.min(right) - radius).floor() as i32).max(bounds.x);
            let x1 = ((left.max(right) + radius).ceil() as i32).min(bounds.right() - 1);
            let row = (y - bounds.y) as usize;
            for x in x0..=x1 {
                let (x_rel, y_rel) = (x as f32 + 0.5 - ax, fy - ay);
                let t = if len2 > 0.0 { ((x_rel * dx + y_rel * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let (rx, ry) = (x_rel - t * dx, y_rel - t * dy);
                if rx * rx + ry * ry <= radius * radius {
                    let col = (x - bounds.x) as usize;
                    pixels[at + row * stride + col] = filtered[row * w + col];
                }
            }
        }
    };
    if let [point] = points {
        segment(*point, *point);
    } else {
        for pair in points.windows(2) {
            segment(pair[0], pair[1]);
        }
    }
}
