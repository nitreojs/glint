use super::*;
use crate::scroll::layout::Status;

#[test]
fn the_reserved_room_holds_every_status_the_pill_can_say() {
    let painter = Painter::new().unwrap();
    let font = painter.font(13.0).unwrap();
    let (w, h) = reserved(&painter).unwrap();

    let all = [Status::Waiting, Status::Manual, Status::Auto, Status::End, Status::Lost, Status::Gone, Status::Unsupported, Status::Limit, Status::Broken];
    for status in all {
        for rows in [0, 999, 88_888] {
            let (text, _) = say(status, rows);
            let (needed, height) = size_for(&painter, &font, &text);
            assert!(needed <= w && height <= h, "{status:?} at {rows} needs {needed} of {w}");
        }
    }
}
