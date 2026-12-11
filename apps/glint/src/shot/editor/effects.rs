use glint_core::geom::rect::Rect;
use glint_core::markup::{Brush, box_blur, paint_brush, pixelate};

use super::marks::Mark;
use super::native::Surface as Dib;

/// Applies a blur / pixelate mark to `dib`, which shows the screen area `sel`.
pub(super) fn apply_effect(dib: &mut Dib, m: &Mark, sel: Rect, scale: f32) {
    let (r, blur, strength) = match m {
        Mark::Blur { rect, radius } => (*rect, true, *radius),
        Mark::Pixelate { rect, block } => (*rect, false, *block),
        Mark::EffectBrush { points, blur, strength } => {
            if let Some(bounds) = m.ink(scale).intersect(&sel) {
                let stride = dib.w as usize;
                paint_brush(dib.pixels_mut(), sel, stride, bounds, points, Brush { blur: *blur, strength: *strength, scale });
            }
            return;
        }
        _ => return,
    };
    let Some(r) = r.intersect(&sel).map(|r| r.offset(-sel.x, -sel.y)) else { return };
    let stride = dib.w as usize;
    let px = dib.pixels_mut();
    if blur {
        box_blur(px, stride, r, (strength * scale).round().max(1.0) as usize);
    } else {
        pixelate(px, stride, r, (strength * scale).round().max(2.0) as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_and_pixelate_stay_inside_their_box() {
        // 8x4 image: left half black, right half white; effect on the middle 4x2 only.
        let (stride, h) = (8usize, 4usize);
        let fresh = || (0..stride * h).map(|i| if i % stride < 4 { 0 } else { 0x00FF_FFFF }).collect::<Vec<u32>>();
        let area = Rect { x: 2, y: 1, w: 4, h: 2 };
        for blur in [true, false] {
            let mut px = fresh();
            if blur { box_blur(&mut px, stride, area, 2) } else { pixelate(&mut px, stride, area, 4) }
            for (i, (&a, &b)) in px.iter().zip(&fresh()).enumerate() {
                let (x, y) = ((i % stride) as i32, (i / stride) as i32);
                if area.contains(x, y) {
                    assert!(a != 0 && a != 0x00FF_FFFF, "{blur} {x},{y} should be mixed, got {a:#x}");
                } else {
                    assert_eq!(a, b, "{blur} {x},{y} outside the box changed");
                }
            }
        }
    }
}
