use super::*;
use crate::config::toolbar::default_slots;

fn bar(max: i32, scale: f32) -> Layout {
    let outputs = [Item::CopyText, Item::Save, Item::Upload, Item::Pin];
    layout(&groups(false, 0, &default_slots(), &outputs), scale, max)
}

#[test]
fn a_bar_that_fits_stays_one_row() {
    let wide = bar(4000, 1.0);

    assert_eq!(wide.size.1, 40);
    assert!(wide.cells.iter().all(|(_, r)| r.y == 4));
    assert_eq!(wide.dividers.len(), 4);
}

#[test]
fn a_bar_too_wide_for_its_monitor_wraps_between_groups() {
    let one = bar(4000, 1.5);
    let room = one.size.0 - 100;

    let wrapped = bar(room, 1.5);

    assert!(wrapped.size.0 <= room, "{} px", wrapped.size.0);
    assert_eq!(wrapped.size.1, 6 + 2 * (48 + 6));
    assert_eq!(wrapped.cells.len(), one.cells.len());
    let rows = |item: Item| wrapped.cells.iter().find(|(i, _)| *i == item).map(|(_, r)| r.y).unwrap();
    assert_eq!(rows(Item::Tool(Tool::Pen)), 6);
    assert_eq!(rows(Item::Close), 60, "the outputs go to the second row");
    assert_eq!(rows(Item::Copy), rows(Item::Close), "a group never splits");
    for (_, r) in &wrapped.cells {
        assert!(r.right() <= wrapped.size.0 && r.bottom() <= wrapped.size.1, "{r:?} outside the bar");
    }
}
