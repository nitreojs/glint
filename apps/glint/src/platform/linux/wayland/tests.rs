use super::*;
use capture::Layout;
use wl_shm::Format;

#[test]
fn stalled_compositor_does_not_block_discovery() {
    let (client, _silent_server) = std::os::unix::net::UnixStream::pair().unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let _guard = discovery_timeout(&conn, Duration::from_millis(50)).unwrap();
    assert!(registry_queue_init::<Host>(&conn).is_err());
}

#[test]
fn ten_bit_channels_are_downsampled_before_swapping() {
    let bytes = ((1023_u32 << 20) | (512 << 10) | 4).to_ne_bytes();
    let layout = Layout::new(1, 1, 4, Format::Xbgr2101010).unwrap();
    assert_eq!(layout.decode(&bytes, false).unwrap(), [0xff0180ff]);
}

#[test]
fn padded_inverted_rows_are_tight_opaque_rgb() {
    let bytes = [0x00332211u32, 0, 0x80665544, 0]
        .map(u32::to_ne_bytes)
        .concat();
    let layout = Layout::new(1, 2, 8, Format::Abgr8888).unwrap();
    assert_eq!(
        layout.decode(&bytes, true).unwrap(),
        [0xff445566, 0xff112233]
    );
    let layout = Layout::new(1, 2, 8, Format::Xrgb8888).unwrap();
    assert_eq!(
        layout.decode(&bytes, false).unwrap(),
        [0xff332211, 0xff665544]
    );
    assert!(layout.decode(&bytes[..15], false).is_err());
}

#[test]
fn invalid_frame_sizes_are_rejected_before_allocation() {
    for (w, h, s) in [
        (0, 2, 4),
        (1, 0, 4),
        (2, 2, 7),
        (1, u32::MAX, 8),
        (u32::MAX, 1, 4),
    ] {
        assert!(Layout::new(w, h, s, Format::Xrgb8888).is_err());
    }
}

#[test]
fn coordinates_use_each_configured_axis_and_clamp_grab() {
    assert_eq!(
        input::point((1920., 810.), (3840, 1620), (5120, 2160), true),
        (2560, 1080)
    );
    assert_eq!(
        input::point((1920., 810.), (2560, 1440), (2560, 1440), true),
        (1920, 810)
    );
    assert_eq!(
        input::point((-20., 1700.), (3840, 1620), (5120, 2160), true),
        (0, 2160)
    );
}

#[test]
fn reachable_corners_export_the_whole_output_in_either_direction() {
    let size = (2560, 1440);
    for (logical, start, end) in [
        (size, (0., 0.), (2559., 1439.)),
        ((2048, 1152), (2047., 1151.), (0., 0.)),
    ] {
        let mut picker = Picker::new(
            2560,
            1440,
            vec![0; 2560 * 1440],
            2560. / logical.0 as f32,
            &Config::default(),
        )
        .unwrap();
        let (x, y) = input::point(start, logical, size, picker.selecting());
        picker.input(Input::Down(x, y)).unwrap();
        let (x, y) = input::point(end, logical, size, picker.selecting());
        picker.input(Input::Up(x, y)).unwrap();
        assert_eq!(
            input::point(
                (logical.0 as f64 - 0.25, logical.1 as f64 - 0.25),
                logical,
                size,
                picker.selecting()
            ),
            (2559, 1439)
        );
        assert!(matches!(
            picker.input(Input::Key(13, true)).unwrap(),
            Action::Finish {
                w: 2560,
                h: 1440,
                ..
            }
        ));
    }
}

#[test]
fn cross_output_drag_keeps_input_after_release_unless_empty() {
    let mut picker = Picker::new(1024, 768, vec![0; 1024 * 768], 1., &Config::default()).unwrap();
    assert!(!picker.owns_input());
    picker.input(Input::Down(784, 100)).unwrap();
    assert!(picker.owns_input());
    picker.input(Input::Up(784, 400)).unwrap();
    assert!(!picker.owns_input());

    picker.input(Input::Down(784, 100)).unwrap();
    let (x, y) = input::point((1264., 400.), (1024, 768), (1024, 768), picker.selecting());
    picker.input(Input::Up(x, y)).unwrap();
    assert!(picker.owns_input());
    picker
        .input(Input::Mods {
            ctrl: true,
            shift: false,
            alt: false,
        })
        .unwrap();
    assert!(matches!(
        picker.input(Input::Key(0x43, true)).unwrap(),
        Action::Finish {
            w: 240,
            h: 300,
            mode: crate::shot::editor::linux::Mode::Copy,
            ..
        }
    ));
}

#[test]
fn consecutive_letters_survive_pending_damage() {
    let mut picker = Picker::typing_fixture();
    for (code, text) in [(0x41, "a"), (0x42, "b"), (0x42, "b")] {
        for pressed in [true, false] {
            let input = input::keyboard_input(Some(code), Some(text), pressed).unwrap();
            picker.input(input).unwrap();
        }
    }
    assert_eq!(picker.typed_text(), "abb");
}

#[test]
fn repeats_edit_text_without_replaying_shortcuts() {
    use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
    let mut picker = Picker::typing_fixture();
    let mods = Modifiers::default();
    let mut event = KeyEvent {
        time: 0,
        raw_code: 46,
        keysym: Keysym::c,
        utf8: Some("c".into()),
    };
    let held = event.clone();
    for text in [Some("C".into()), None] {
        event.utf8 = text;
        let input = input::repeat_input(Some(&held), &event, mods).unwrap();
        assert!(matches!(input, Input::Text(_)));
        picker.input(input).unwrap();
    }
    assert_eq!(picker.typed_text(), "Cc");
    assert!(input::repeat_input(None, &event, mods).is_none());
    let ctrl = Modifiers { ctrl: true, ..mods };
    assert!(input::repeat_input(Some(&held), &event, ctrl).is_none());
    for sym in [Keysym::Left, Keysym::BackSpace] {
        event.keysym = sym;
        picker
            .input(input::repeat_input(Some(&event), &event, mods).unwrap())
            .unwrap();
    }
    assert_eq!(picker.typed_text(), "c");
    for sym in [Keysym::Return, Keysym::Escape, Keysym::Tab] {
        event.keysym = sym;
        assert!(input::repeat_input(Some(&event), &event, mods).is_none());
    }
}

#[test]
fn shortcut_does_not_type_into_editor() {
    use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym, Modifiers};
    let key = KeyEvent {
        time: 0,
        raw_code: 46,
        keysym: Keysym::c,
        utf8: Some("c".into()),
    };
    let (vk, text) = input::key(
        &key,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    assert_eq!((vk, text), (Some(0x43), None));
    assert_eq!(input::key(&key, Modifiers::default()).1, Some("c"));
}

#[test]
fn capture_wait_cannot_outlive_deadline_or_override_cancel() {
    let now = Instant::now();
    assert!(matches!(
        waiting(Some(Ok(Action::Cancel)), now),
        Ok(Some(Action::Cancel))
    ));
    assert!(waiting(None, now).is_err());
    assert!(waiting(Some(Err("denied".into())), now + TIMEOUT).is_err());
}

#[test]
fn only_pre_layer_errors_retry() {
    for layered in [false, true] {
        let timeout = waiting(None, Instant::now());
        assert_eq!(native_result(timeout, layered).is_err(), layered);
        assert!(matches!(
            native_result(Ok(Some(Action::Cancel)), layered),
            Ok(Some(Action::Cancel))
        ));
    }
}
