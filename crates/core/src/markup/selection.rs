use crate::geom::{rect::Rect, snap};

pub fn edge_point(r: Rect, e: Edges) -> (f32, f32) {
    let at = |lo: bool, hi: bool, start: i32, len: i32| {
        (if lo {
            start
        } else if hi {
            start + len
        } else {
            start + len / 2
        }) as f32
    };
    (at(e.l, e.r, r.x, r.w), at(e.t, e.b, r.y, r.h))
}

pub fn resize(r: Rect, e: Edges, (dx, dy): (i32, i32), b: Rect, min: i32) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (r.x, r.y, r.right(), r.bottom());
    if e.l {
        x0 = (x0 + dx).max(b.x).min(x1 - min);
    }
    if e.r {
        x1 = (x1 + dx).min(b.right()).max(x0 + min);
    }
    if e.t {
        y0 = (y0 + dy).max(b.y).min(y1 - min);
    }
    if e.b {
        y1 = (y1 + dy).min(b.bottom()).max(y0 + min);
    }
    Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

pub fn shift_within(r: Rect, (dx, dy): (i32, i32), b: Rect) -> (i32, i32) {
    let fit = |d: i32, lo: i32, hi: i32| d.clamp(lo.min(hi), lo.max(hi));
    (fit(dx, b.x - r.x, b.right() - r.right()), fit(dy, b.y - r.y, b.bottom() - r.bottom()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    pub l: bool,
    pub t: bool,
    pub r: bool,
    pub b: bool,
}

pub const GRIPS: [Edges; 8] = {
    const fn e(l: bool, t: bool, r: bool, b: bool) -> Edges {
        Edges { l, t, r, b }
    }
    [
        e(true, true, false, false),
        e(false, true, false, false),
        e(false, true, true, false),
        e(true, false, false, false),
        e(false, false, true, false),
        e(true, false, false, true),
        e(false, false, false, true),
        e(false, false, true, true),
    ]
};

pub fn edges_at(rect: Rect, point: (i32, i32), radius: i32) -> Option<Edges> {
    let outer = rect.inflate(radius);
    if point.0 < outer.x || point.0 > outer.right() || point.1 < outer.y || point.1 > outer.bottom() {
        return None;
    }
    let margin_x = radius.min(rect.w / 3).max(1);
    let margin_y = radius.min(rect.h / 3).max(1);
    let edges = Edges {
        l: (point.0 - rect.x).abs() <= margin_x,
        r: (point.0 - rect.right()).abs() <= margin_x,
        t: (point.1 - rect.y).abs() <= margin_y,
        b: (point.1 - rect.bottom()).abs() <= margin_y,
    };
    (edges.l || edges.r || edges.t || edges.b).then_some(edges)
}

pub fn snap_point((x, y): (i32, i32), to: &snap::Edges, th: i32) -> (i32, i32) {
    (snap::snap_edge(x, (y, y), &to.xs, th), snap::snap_edge(y, (x, x), &to.ys, th))
}

/// `r` moved so whichever of its sides is nearer an edge running alongside it (per axis) lands on it.
pub fn snap_moved(r: Rect, to: &snap::Edges, th: i32) -> Rect {
    let axis = |lo: i32, len: i32, across: (i32, i32), edges: &[snap::Segment]| {
        let a = snap::snap_edge(lo, across, edges, th) - lo;
        let b = snap::snap_edge(lo + len, across, edges, th) - (lo + len);
        lo + if a != 0 && (b == 0 || a.abs() <= b.abs()) { a } else { b }
    };
    let x = axis(r.x, r.w, (r.y, r.bottom()), &to.xs);
    Rect { x, y: axis(r.y, r.h, (r.x, r.right()), &to.ys), ..r }
}

/// `r` with its dragged `edges` snapped to edges running past the cursor `at`, never inverting it.
pub fn snap_resized(r: Rect, edges: Edges, at: (i32, i32), to: &snap::Edges, th: i32) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (r.x, r.y, r.right(), r.bottom());
    let x = |v: i32| snap::snap_edge(v, (at.1, at.1), &to.xs, th);
    let y = |v: i32| snap::snap_edge(v, (at.0, at.0), &to.ys, th);
    if edges.l {
        x0 = x(x0).min(x1 - 1);
    }
    if edges.r {
        x1 = x(x1).max(x0 + 1);
    }
    if edges.t {
        y0 = y(y0).min(y1 - 1);
    }
    if edges.b {
        y1 = y(y1).max(y0 + 1);
    }
    Rect::from_points(x0, y0, x1, y1)
}

/// Magnified pixels across and down.
pub const LOUPE_CELLS: i32 = 15;

/// Where a `len` long box goes on one axis: `gap` past the pixel at `p`, before it if `before`,
/// on the other side where it doesn't fit inside `lo..hi`, pushed inside if neither side fits.
pub fn beside(p: i32, len: i32, gap: i32, before: bool, (lo, hi): (i32, i32)) -> i32 {
    let (ahead, behind) = (p + 1 + gap, p - gap - len);
    let (fits_ahead, fits_behind) = (ahead + len <= hi, behind >= lo);
    match (before, fits_ahead, fits_behind) {
        (false, true, _) | (true, true, false) => ahead,
        (true, _, true) | (false, false, true) => behind,
        _ => ahead.min(hi - len).max(lo),
    }
}
