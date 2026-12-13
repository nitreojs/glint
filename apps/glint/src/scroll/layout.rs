//! What the session says and where its preview goes.

use glint_core::geom::rect::Rect;

use crate::indicator::clamp_into;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    /// Nothing scrolled yet.
    Waiting,
    /// The user scrolls.
    Manual,
    /// Scrolling by itself.
    Auto,
    End,
    Lost,
    /// The window being scrolled went away or changed.
    Gone,
    /// Posted wheel messages change nothing in the target.
    Unsupported,
    Limit,
    /// The capture loop failed.
    Broken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Calm,
    Amber,
}

/// `2340` as "2 340".
pub(super) fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// The pill's text for a capture `rows` tall, and whether it's good news.
pub(super) fn say(status: Status, rows: usize) -> (String, Tone) {
    let kept = grouped(rows);
    match status {
        Status::Waiting => ("scroll to add more".into(), Tone::Calm),
        Status::Manual => (format!("{kept} px · keep scrolling"), Tone::Calm),
        Status::Auto => (format!("scrolling… {kept} px"), Tone::Calm),
        Status::End => (format!("reached the end · {kept} px"), Tone::Calm),
        Status::Lost => ("lost the place · scroll back a little".into(), Tone::Amber),
        Status::Gone => (format!("the window went away · {kept} px kept"), Tone::Amber),
        Status::Unsupported => ("this window doesn't scroll by itself · scroll it by hand".into(), Tone::Amber),
        Status::Limit => (format!("that's the limit · {kept} px"), Tone::Amber),
        Status::Broken => (format!("something went wrong · {kept} px kept"), Tone::Amber),
    }
}

/// Where the `w`x`h` preview goes: beside the frame `outer` around `capture` (right, then left)
/// on its monitor `home`, then on the other `screens`, at the first spot clear of the frame and
/// of `avoid`; failing that inside the region along its right edge, where it has to be excluded
/// from capture (the flag).
pub(super) fn panel_spot(
    capture: Rect,
    outer: Rect,
    home: Rect,
    screens: &[Rect],
    (w, h): (i32, i32),
    gap: i32,
    avoid: &[Rect],
) -> (Rect, bool) {
    let others = screens.iter().filter(|s| **s != home);
    for s in std::iter::once(&home).chain(others) {
        let f = outer.intersect(&s.inflate(-1)).unwrap_or(outer);
        let height = h.min(s.h - 2 * gap);
        let beside = [(f.right() + 1 + gap, f.y), (f.x - 1 - gap - w, f.y)];
        for (x, y) in beside {
            let spot = clamp_into(x, y, w, height, *s);
            let clear = outer.intersect(&spot).is_none() && avoid.iter().all(|r| r.intersect(&spot).is_none());
            if clear {
                return (spot, false);
            }
        }
    }
    let height = h.min(capture.h - 2 * gap).max(1);
    let mut spot = Rect { x: capture.right() - w - gap, y: capture.y + gap, w, h: height };
    if avoid.iter().any(|r| r.intersect(&spot).is_some()) {
        spot.y = capture.bottom() - gap - height;
    }
    (spot, true)
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
