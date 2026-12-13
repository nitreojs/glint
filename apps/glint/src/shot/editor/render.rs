use glint_core::geom::outline::{Sides, inward, outer};
use glint_core::geom::rect::Rect;
#[cfg(windows)]
use glint_media::rect::WinRect;
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BitBlt, CombineRgn, CreateRectRgn, DeleteObject, ExtSelectClipRgn, FillRect, GetStockObject,
    HBRUSH, HDC, RGN_AND, RGN_OR, RestoreDC, SRCCOPY, SaveDC, WHITE_BRUSH,
};

use super::effects::apply_effect;
use super::marks::{Edges, GRIPS, Mark, draw_mark, edge_point, numbered};
use super::native::{Canvas, PaintColor, Painter, Surface as Dib, UiFont, copy_area, draw_area, rgba, ring};
use super::text::Typesetter;
use super::toolbar::{BAR_BG, WHITE};
use super::textbar::Panel;
use super::{Drag, Editor};
#[cfg(windows)]
use super::hull;

pub(crate) const DIM: u32 = 150;
const BLACK: PaintColor = rgba(0, 0, 0, 1.0);
const OPAQUE_WHITE: PaintColor = rgba(255, 255, 255, 1.0);
const GRIP_EDGE: PaintColor = rgba(20, 20, 24, 0.9);
/// Selected text, over the letters.
const SELECTED: PaintColor = rgba(10, 132, 255, 0.38);

impl Editor {
    /// Brings `view` and the pills' placement up to date. `bright` is the frozen screen. Returns
    /// the pixels a moved pill changes.
    pub(crate) fn render(
        &mut self,
        bright: &Dib,
        painter: &Painter,
        font: &UiFont,
    ) -> Result<Vec<Rect>, String> {
        if self.view_dirty {
            self.render_view(bright, painter, None)?;
            self.view_dirty = false;
            self.patch = None;
        } else if let Some(part) = self.patch.take() {
            self.render_view(bright, painter, Some(part))?;
        }
        Ok(self.render_chrome(painter, font))
    }

    /// Places the tooltip; returns the pixels that changed.
    pub(crate) fn render_chrome(&mut self, painter: &Painter, font: &UiFont) -> Vec<Rect> {
        let mut moved = Vec::new();
        let want = self.pill_text();
        if self.pill.as_ref().map(|(_, item, text)| (*item, text)) != want.as_ref().map(|(item, text)| (*item, text)) {
            moved.extend(self.pill.take().map(|(r, ..)| r));
            self.pill = want.map(|(item, text)| (self.place_pill(item, &text, painter, font), item, text));
            moved.extend(self.pill.as_ref().map(|(r, ..)| *r));
        }
        moved
    }

    /// Redraws the view, or only its `part` (client coordinates) when the base is still good.
    pub(super) fn render_view(&mut self, bright: &Dib, painter: &Painter, part: Option<Rect>) -> Result<(), String> {
        let s = self.area;
        let editing = match &self.drag {
            Some(Drag::Edit { index, .. }) if self.marks[*index].is_effect() => Some(*index),
            _ => None,
        };
        let committed =
            || self.marks.iter().enumerate().filter(move |&(i, m)| m.is_effect() && Some(i) != editing).map(|(_, m)| m);
        let fresh = self.base.as_ref().is_some_and(|(r, fx, _)| *r == s && fx.iter().eq(committed()));
        if !fresh {
            let mut base = Dib::new(s.w, s.h)?;
            copy_area(&mut base, bright, (0, 0), s);
            for m in committed() {
                apply_effect(&mut base, m, s, self.scale);
            }
            self.base = Some((s, committed().cloned().collect(), base));
        }
        let (_, _, base) = self.base.as_ref().expect("built above");
        let mut r = s;
        if self.view.as_ref().is_none_or(|v| (v.w, v.h) != (s.w, s.h)) {
            self.view = Some(Dib::new(s.w, s.h)?);
        } else if let Some(part) = part.filter(|_| fresh) {
            let Some(p) = part.intersect(&s) else { return Ok(()) };
            r = p;
        }
        let l = r.offset(-s.x, -s.y);
        let view = self.view.as_mut().expect("allocated above");
        copy_area(view, base, (l.x, l.y), l);
        // a grab being dragged only shows its source's outline
        let drawing = match &self.drag {
            Some(Drag::Mark { mark, .. }) if !matches!(mark, Mark::Grab { .. }) => Some(mark),
            _ => None,
        };
        for m in drawing.into_iter().chain(editing.map(|i| &self.marks[i])).filter(|m| m.is_effect()) {
            apply_effect(view, m, s, self.scale);
        }
        // The capture is a crop, not the canvas. Keep its surroundings dim without hiding ink.
        let clear = self.cutout.as_deref().unwrap_or(std::slice::from_ref(&self.sel));
        let px = view.pixels_mut();
        rows_outside(r, clear, |y, x0, x1| {
            px[index(s, y, x0)..index(s, y, x1)].iter_mut().for_each(|p| *p = dim(*p));
        });
        let (shapes, scale, fonts) = (self.marks.iter().chain(drawing), self.scale, &self.fonts);
        let shift = (-r.x as f32, -r.y as f32);
        draw_area(painter, view, l, |c| draw_shapes(c, shapes, shift, scale, fonts, bright))?;
        if let Some(cut) = &self.cutout {
            let (src, dst) = (base.pixels(), view.pixels_mut());
            rows_outside(r.intersect(&self.sel).unwrap_or_default(), cut, |y, x0, x1| {
                let span = index(s, y, x0)..index(s, y, x1);
                dst[span.clone()].iter_mut().zip(&src[span]).for_each(|(dst, src)| *dst = dim(*src));
            });
        }
        Ok(())
    }

    /// The whole client area with every mark: what a re-pick shows.
    #[cfg(windows)]
    pub(crate) fn flattened(&self, bright: &Dib, painter: &Painter) -> Result<Dib, String> {
        let a = self.area;
        let mut out = Dib::new(a.w, a.h)?;
        copy_area(&mut out, bright, (0, 0), a);
        for m in self.marks.iter().filter(|m| m.is_effect()) {
            apply_effect(&mut out, m, a, self.scale);
        }
        let shift = (-a.x as f32, -a.y as f32);
        draw_area(painter, &mut out, Rect { x: 0, y: 0, ..a }, |c| {
            draw_shapes(c, self.marks.iter(), shift, self.scale, &self.fonts, bright)
        })?;
        Ok(out)
    }

    /// Paints the editor's part of `rp` over `dim`, composed off-screen so each window pixel is written once.
    #[cfg(windows)]
    pub(crate) fn paint(
        &mut self,
        hdc: HDC,
        rp: Rect,
        dim: &Dib,
        painter: &Painter,
        font: &UiFont,
    ) -> Result<(), String> {
        let extent = self.extent();
        let hit = extent[1..].iter().filter(|r| r.intersect(&rp).is_some());
        let area = hit.fold(extent[0].intersect(&rp), |a, r| Some(a.map_or(*r, |a| hull(a, *r))));
        let Some(area) = area else { return Ok(()) };
        let (bw, bh) = self.back.as_ref().map_or((0, 0), |b| (b.w, b.h));
        if bw < area.w || bh < area.h {
            self.back = Some(Dib::new(bw.max(area.w), bh.max(area.h))?);
        }
        let back = self.back.as_ref().expect("allocated above");
        unsafe {
            let _ = BitBlt(back.dc, 0, 0, area.w, area.h, Some(dim.dc), area.x, area.y, SRCCOPY);
            self.draw_canvas(back.dc, area, rp, painter)?;
            self.draw_chrome(back.dc, area, rp, painter, font)?;
            let clip = CreateRectRgn(0, 0, 0, 0);
            for r in &extent {
                let part = CreateRectRgn(r.x, r.y, r.right(), r.bottom());
                CombineRgn(Some(clip), Some(clip), Some(part), RGN_OR);
                let _ = DeleteObject(part.into());
            }
            let saved = SaveDC(hdc);
            ExtSelectClipRgn(hdc, Some(clip), RGN_AND);
            let _ = DeleteObject(clip.into());
            let _ = BitBlt(hdc, area.x, area.y, area.w, area.h, Some(back.dc), 0, 0, SRCCOPY);
            let _ = RestoreDC(hdc, saved);
        }
        Ok(())
    }

    /// Draws the scene and selection onto `dc`, which shows client `area`, without editor chrome.
    #[cfg(windows)]
    pub(crate) unsafe fn draw_canvas(
        &self, dc: HDC, area: Rect, rp: Rect, painter: &Painter,
    ) -> Result<(), String> {
        if let Some(view) = &self.view
            && let Some(r) = self.drawn().intersect(&self.area).and_then(|r| r.intersect(&area))
        {
            unsafe {
                let _ = BitBlt(dc, r.x - area.x, r.y - area.y, r.w, r.h, Some(view.dc),
                    r.x - self.area.x, r.y - self.area.y, SRCCOPY);
            }
        }
        self.draw_handles(&WindowTarget { dc, origin: area, painter }, rp)
    }

    #[cfg(windows)]
    pub(crate) fn draw_chrome(
        &self, dc: HDC, area: Rect, rp: Rect, painter: &Painter, font: &UiFont,
    ) -> Result<(), String> {
        self.draw_controls(&WindowTarget { dc, origin: area, painter }, rp, font)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn paint_macos(&self, canvas: &Canvas, dirty: Rect, font: &UiFont) -> Result<(), String> {
        if let Some(view) = &self.view
            && let Some(part) = self.area.intersect(&dirty)
        {
            let ix = index(self.area, part.y, part.x);
            canvas.opaque_image(&view.pixels()[ix..], view.w as usize, (part.w as u32, part.h as u32),
                [part.x as f32, part.y as f32, part.w as f32, part.h as f32]);
        }
        self.draw_handles(canvas, dirty)?;
        self.draw_controls(canvas, dirty, font)
    }

    fn draw_handles(&self, target: &impl Target, rp: Rect) -> Result<(), String> {
        let visible = |r: Rect| r.intersect(&rp).is_some();
        let outline = |outer: Rect, inner: Rect, color| {
            for strip in ring(outer, inner) {
                target.solid(strip, color);
            }
        };
        if self.selected {
            let o = outer(self.sel, inward(self.sel, &self.monitors, 2), 2);
            outline(o.inflate(-1), o.inflate(-2), OPAQUE_WHITE);
            outline(o, o.inflate(-1), BLACK);
            let hs = self.px(7.0) as i32;
            let sides = inward(self.sel, &self.monitors, hs / 2 + 1);
            for e in GRIPS {
                let outer = handle_box(self.sel, e, hs, sides);
                target.solid(outer, BLACK);
                target.solid(outer.inflate(-1), OPAQUE_WHITE);
            }
        }
        if let Some(r) = self.pick {
            outline(r, r.inflate(-1), BLACK);
            outline(r.inflate(-1), r.inflate(-2), OPAQUE_WHITE);
        }
        for m in &self.marks {
            if let Mark::Mask { rect, off: true, .. } = m
                && visible(rect.inflate(2))
            {
                dashed_box(target, *rect, self.px(4.0) as i32);
            }
        }
        if let Some(m) = self.picked_mark() {
            if let Mark::Stroke { .. } | Mark::Text { .. } | Mark::Step { .. } | Mark::Cursor { .. } = m {
                dashed_box(target, self.outline(m), self.px(4.0) as i32);
            }
            for r in self.selection_rects().into_iter().filter(|r| visible(*r)) {
                target.layer(r, |canvas| canvas.fill(0.0, 0.0, r.w as f32, r.h as f32, SELECTED))?;
            }
            if let Some(caret) = self.caret_rect() {
                target.solid(caret.inflate(1), BLACK);
                target.solid(caret, OPAQUE_WHITE);
            }
            let (r, edge) = (4.5 * self.scale, 1.5 * self.scale);
            for (_, q) in self.grips_of(m) {
                let bounds = self.grip_box(q);
                if visible(bounds) {
                    let at = (q.0 - bounds.x as f32, q.1 - bounds.y as f32);
                    target.layer(bounds, |canvas| {
                        canvas.circle(at, r + edge, GRIP_EDGE);
                        canvas.circle(at, r, WHITE);
                    })?;
                }
            }
        }
        Ok(())
    }

    fn draw_controls(&self, target: &impl Target, rp: Rect, font: &UiFont) -> Result<(), String> {
        let visible = |r: Rect| r.intersect(&rp).is_some();
        for m in &self.marks {
            let Mark::Mask { rect, kind, off: true } = m else { continue };
            let text = kind.map_or("mask", |k| k.name());
            let (w, h) = ((target.measure(text, font) + self.px(14.0)).ceil() as i32, self.px(20.0) as i32);
            let above = rect.y - h - self.px(2.0) as i32;
            let tag = Rect { x: rect.x, y: if above >= self.area.y { above } else { rect.bottom() + self.px(2.0) as i32 }, w, h };
            if visible(tag) {
                let pad = self.px(7.0);
                target.layer(tag, |canvas| {
                    canvas.round_rect(0.0, 0.0, w as f32, h as f32, h as f32 / 2.0, BAR_BG);
                    canvas.text(text, font, [pad, 0.0, w as f32 - pad, h as f32], WHITE);
                })?;
            }
        }
        if visible(self.bar) {
            target.layer(self.bar, |canvas| self.draw_bar(canvas))?;
        }
        if let Some((panel, rect, cells)) = self.panel_layout()
            && visible(rect)
        {
            target.layer(rect, |canvas| match panel {
                Panel::Text => self.draw_text_bar(canvas, rect, &cells),
                Panel::Strip => self.draw_strip(canvas, rect, &cells),
            })?;
        }
        if let Some(list) = self.font_list()
            && visible(list.rect)
        {
            target.layer(list.rect, |canvas| self.draw_font_list(canvas, &list))?;
        }
        if let Some(layout) = self.picker_layout()
            && visible(layout.rect)
        {
            target.layer(layout.rect, |canvas| self.draw_picker(canvas, &layout))?;
        }
        if let Some((r, _, text)) = &self.pill
            && visible(*r)
        {
            let (w, h, pad) = (r.w as f32, r.h as f32, self.px(10.0));
            target.layer(*r, |canvas| {
                canvas.round_rect(0.0, 0.0, w, h, h / 2.0, BAR_BG);
                canvas.text(text, font, [pad, 0.0, w - pad, h], WHITE);
            })?;
        }
        Ok(())
    }

    /// The finished shot as 0xAARRGGBB rows, the client rect it covers, and whether its alpha is
    /// meaningful (a cutout: transparent outside the windows); otherwise the top byte is garbage.
    pub(crate) fn pixels(&mut self, bright: &Dib, painter: &Painter) -> Result<(Vec<u32>, Rect, bool), String> {
        self.commit();
        // a colour still in the picker joins the custom swatches
        self.close_picker();
        self.drag = None;
        let (mut px, out) = self.raster(bright, painter)?;
        let alpha = self.cutout.as_ref().map(|cut| cut_alpha(&mut px, out, cut)).is_some();
        Ok((px, out, alpha))
    }

    /// The finished shot's pixels and the client rect they cover, as they are now.
    pub(crate) fn raster(&mut self, bright: &Dib, painter: &Painter) -> Result<(Vec<u32>, Rect), String> {
        self.render_view(bright, painter, None)?;
        let v = self.view.as_ref().expect("rendered above");
        let out = self.output_rect().intersect(&self.sel).unwrap_or(self.sel);
        let (x0, x1) = ((out.x - self.area.x) as usize, (out.right() - self.area.x) as usize);
        let rows = (out.y - self.area.y) as usize..(out.bottom() - self.area.y) as usize;
        let stride = v.w as usize;
        let mut px = Vec::with_capacity(out.w as usize * out.h as usize);
        for y in rows {
            px.extend_from_slice(&v.pixels()[y * stride + x0..y * stride + x1]);
        }

        Ok((px, out))
    }
}

/// Draws the shapes among `marks` (effects are skipped), numbering step markers in order. Masks go on last: they hide whatever is under them, grabs included.
fn draw_shapes<'a>(
    c: &Canvas,
    marks: impl Iterator<Item = &'a Mark>,
    shift: (f32, f32),
    scale: f32,
    fonts: &Typesetter,
    screen: &Dib,
) {
    let marks: Vec<&Mark> = marks.filter(|m| !m.is_effect()).collect();
    for (m, step) in numbered(marks.iter().copied().filter(|m| !m.is_mask())) {
        draw_mark(c, m, shift, scale, fonts, step, screen);
    }
    for m in marks.iter().filter(|m| m.is_mask()) {
        draw_mark(c, m, shift, scale, fonts, 0, screen);
    }
}

/// The selection handle at `e` of `s`, `hs` px plus a 1 px border, centred on the edge; on
/// `inside` sides it sits just inside the selection instead.
fn handle_box(s: Rect, e: Edges, hs: i32, inside: Sides) -> Rect {
    let (x, y) = edge_point(s, e);
    let size = hs + 2;
    let mut b = Rect { x: x as i32 - hs / 2 - 1, y: y as i32 - hs / 2 - 1, w: size, h: size };
    if e.l && inside.l {
        b.x = s.x;
    }
    if e.r && inside.r {
        b.x = s.right() - size;
    }
    if e.t && inside.t {
        b.y = s.y;
    }
    if e.b && inside.b {
        b.y = s.bottom() - size;
    }
    b
}

fn dim(p: u32) -> u32 {
    let rb = (((p & 0x00FF_00FF) * DIM) >> 8) & 0x00FF_00FF;
    let g = (((p & 0x0000_FF00) * DIM) >> 8) & 0x0000_FF00;
    rb | g
}

/// Where client pixel `(x, y)` sits in rows showing `r`.
fn index(r: Rect, y: i32, x: i32) -> usize {
    (y - r.y) as usize * r.w as usize + (x - r.x) as usize
}

/// Calls `f(y, x0, x1)` for each run of pixels in `r` outside every cutout rect (client coordinates).
fn rows_outside(r: Rect, cutout: &[Rect], mut f: impl FnMut(i32, i32, i32)) {
    let mut spans: Vec<(i32, i32)> = Vec::new();
    for y in r.y..r.bottom() {
        spans.clear();
        spans.extend(cutout.iter().filter(|c| y >= c.y && y < c.bottom()).map(|c| (c.x, c.right())));
        spans.sort_unstable();
        let mut x = r.x;
        for &(a, b) in spans.iter().chain([(r.right(), r.right())].iter()) {
            let a = a.clamp(r.x, r.right());
            if a > x {
                f(y, x, a);
            }
            x = x.max(b.clamp(r.x, r.right()));
        }
    }
}

/// Opaque inside the cutout rects, fully transparent elsewhere; `px` shows `r`.
fn cut_alpha(px: &mut [u32], r: Rect, cutout: &[Rect]) {
    px.iter_mut().for_each(|p| *p |= 0xFF00_0000);
    rows_outside(r, cutout, |y, x0, x1| {
        px[index(r, y, x0)..index(r, y, x1)].iter_mut().for_each(|p| *p &= 0x00FF_FFFF)
    });
}

trait Target {
    fn measure(&self, text: &str, font: &UiFont) -> f32;
    fn solid(&self, rect: Rect, color: PaintColor);
    fn layer(&self, rect: Rect, draw: impl FnOnce(&Canvas)) -> Result<(), String>;
}

#[cfg(windows)]
struct WindowTarget<'a> {
    dc: HDC,
    origin: Rect,
    painter: &'a Painter,
}

#[cfg(windows)]
impl Target for WindowTarget<'_> {
    fn measure(&self, text: &str, font: &UiFont) -> f32 {
        self.painter.measure(text, font).0
    }

    fn solid(&self, rect: Rect, color: PaintColor) {
        let local = rect.offset(-self.origin.x, -self.origin.y);
        unsafe {
            let brush = if color.r == 0.0 { BLACK_BRUSH } else { WHITE_BRUSH };
            FillRect(self.dc, &local.to_win(), HBRUSH(GetStockObject(brush).0));
        }
    }

    fn layer(&self, rect: Rect, draw: impl FnOnce(&Canvas)) -> Result<(), String> {
        self.painter.draw_on(self.dc, rect.offset(-self.origin.x, -self.origin.y).to_win(), draw)
    }
}

#[cfg(target_os = "macos")]
impl Target for Canvas<'_> {
    fn measure(&self, text: &str, font: &UiFont) -> f32 {
        Painter.measure(text, font).0
    }

    fn solid(&self, rect: Rect, color: PaintColor) {
        if rect.w > 0 && rect.h > 0 {
            self.fill(rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32, color);
        }
    }

    fn layer(&self, rect: Rect, draw: impl FnOnce(&Canvas)) -> Result<(), String> {
        self.with_area(rect, draw);
        Ok(())
    }
}

fn dashed_box(target: &impl Target, rect: Rect, dash: i32) {
    let outer = rect.inflate(1);
    let step = (2 * dash.max(1)) as usize;
    for strip in ring(outer, rect) {
        target.solid(strip, BLACK);
    }
    for x in (outer.x..outer.right()).step_by(step) {
        let w = dash.min(outer.right() - x);
        for y in [outer.y, rect.bottom()] {
            target.solid(Rect { x, y, w, h: 1 }, OPAQUE_WHITE);
        }
    }
    for y in (outer.y..outer.bottom()).step_by(step) {
        let h = dash.min(outer.bottom() - y);
        for x in [outer.x, rect.right()] {
            target.solid(Rect { x, y, w: 1, h }, OPAQUE_WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutout_keeps_only_the_windows_opaque() {
        let r = Rect { x: 10, y: 20, w: 6, h: 3 };
        let cut = [Rect { x: 8, y: 20, w: 4, h: 2 }, Rect { x: 13, y: 21, w: 2, h: 5 }];
        let mut px = vec![0x0012_3456; 18];
        cut_alpha(&mut px, r, &cut);
        let alpha: Vec<u32> = px.iter().map(|p| p >> 24).collect();
        #[rustfmt::skip]
        assert_eq!(alpha, [
            255, 255, 0, 0, 0, 0,
            255, 255, 0, 255, 255, 0,
            0, 0, 0, 255, 255, 0,
        ]);
        assert!(px.iter().all(|p| p & 0x00FF_FFFF == 0x12_3456), "colours stay");
    }

    #[test]
    fn overlapping_cutouts_leave_no_gaps() {
        let r = Rect { x: 0, y: 0, w: 10, h: 1 };
        let mut runs = Vec::new();
        rows_outside(r, &[Rect { x: 2, y: 0, w: 5, h: 1 }, Rect { x: 3, y: 0, w: 2, h: 1 }], |y, a, b| {
            runs.push((y, a, b))
        });
        assert_eq!(runs, [(0, 0, 2), (0, 7, 10)]);
        let mut runs = Vec::new();
        rows_outside(Rect { x: 5, y: 7, w: 4, h: 2 }, &[Rect { x: 6, y: 8, w: 1, h: 1 }], |y, a, b| {
            runs.push((y, a, b))
        });
        assert_eq!(runs, [(7, 5, 9), (8, 5, 6), (8, 7, 9)]);
    }

    #[test]
    fn handles_on_a_monitors_edge_stay_inside() {
        let monitors = [Rect { x: 0, y: 0, w: 3440, h: 1440 }, Rect { x: 365, y: -1440, w: 2560, h: 1440 }];
        let s = Rect { x: 1000, y: 0, w: 400, h: 300 };
        let sides = inward(s, &monitors, 4);
        assert_eq!(sides, Sides { t: true, ..Sides::default() });
        let at = |l, t, r, b| handle_box(s, Edges { l, t, r, b }, 7, sides);
        assert_eq!(at(false, true, false, false), Rect { x: 1196, y: 0, w: 9, h: 9 }, "top edge: inside");
        assert_eq!(at(true, true, false, false), Rect { x: 996, y: 0, w: 9, h: 9 }, "top left: only down");
        assert_eq!(at(false, false, true, true), Rect { x: 1396, y: 296, w: 9, h: 9 }, "elsewhere centred");
        let sides = inward(monitors[0], &monitors, 4);
        let corner = handle_box(monitors[0], Edges { l: false, t: false, r: true, b: true }, 7, sides);
        assert_eq!(corner, Rect { x: 3431, y: 1431, w: 9, h: 9 });
    }
}
