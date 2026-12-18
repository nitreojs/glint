use super::*;
use smithay_client_toolkit::{
    delegate_keyboard, delegate_pointer, delegate_seat,
    seat::{
        Capability, SeatHandler,
        keyboard::{KeyboardHandler, Keysym, RawModifiers},
        pointer::{
            BTN_LEFT, BTN_RIGHT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler,
            ThemeSpec,
        },
    },
};
use wayland_client::protocol::{wl_pointer::WlPointer, wl_seat::WlSeat};

pub(super) fn point(
    (x, y): (f64, f64),
    logical: (u32, u32),
    size: (u32, u32),
    selecting: bool,
) -> (i32, i32) {
    (
        Picker::pointer_axis(x, logical.0.into(), size.0, selecting),
        Picker::pointer_axis(y, logical.1.into(), size.1, selecting),
    )
}

pub(super) fn key(event: &KeyEvent, mods: Modifiers) -> (Option<u32>, Option<&str>) {
    // Prefer layout-aware letters, but keep shortcuts accessible in non-Latin groups.
    let vk = match event.keysym {
        Keysym::Escape => Some(0x1b),
        Keysym::Return | Keysym::KP_Enter => Some(0x0d),
        Keysym::Tab | Keysym::ISO_Left_Tab => Some(9),
        Keysym::BackSpace => Some(8),
        Keysym::Delete => Some(0x2e),
        Keysym::space => Some(0x20),
        Keysym::End => Some(0x23),
        Keysym::Home => Some(0x24),
        Keysym::Left => Some(0x25),
        Keysym::Up => Some(0x26),
        Keysym::Right => Some(0x27),
        Keysym::Down => Some(0x28),
        sym => match sym.raw() {
            v @ (65..=90 | 48..=57) => Some(v),
            v @ 97..=122 => Some(v - 32),
            v @ 0xffb0..=0xffb9 => Some(v - 0xffb0 + 0x60),
            _ => match event.raw_code {
                c @ 2..=10 => Some(c + 47),
                11 => Some(48),
                c @ 16..=25 => Some(b"QWERTYUIOP"[c as usize - 16] as u32),
                c @ 30..=38 => Some(b"ASDFGHJKL"[c as usize - 30] as u32),
                c @ 44..=50 => Some(b"ZXCVBNM"[c as usize - 44] as u32),
                26 => Some(0xdb),
                27 => Some(0xdd),
                _ => None,
            },
        },
    };
    let text = event.utf8.as_deref().filter(|s| {
        !mods.ctrl && !mods.alt && !mods.logo && !s.is_empty() && !s.chars().any(char::is_control)
    });
    (vk, text)
}

impl Host {
    pub(super) fn send(&mut self, input: Input) {
        if self.result.is_some() {
            return;
        }
        let Some(view) = self.views.get_mut(self.active) else {
            return;
        };
        let Some(picker) = &mut view.picker else {
            return;
        };
        match picker.input(input) {
            Ok(Action::None) => {}
            Ok(Action::Redraw) => view.dirty = true,
            terminal => self.result = Some(terminal),
        }
    }
    fn modifiers(&mut self, mods: Modifiers) {
        self.mods = mods;
        self.send(Input::Mods {
            ctrl: mods.ctrl,
            shift: mods.shift,
            alt: mods.alt,
        });
    }
    fn keyboard_event(&mut self, event: KeyEvent, pressed: bool) {
        let (vk, text) = key(&event, self.mods);
        if let Some(input) = keyboard_input(vk, text, pressed) {
            self.send(input);
        }
        if pressed {
            self.held = (!self.mods.ctrl && !self.mods.alt && !self.mods.logo).then_some(event);
        } else if self
            .held
            .as_ref()
            .is_some_and(|k| k.raw_code == event.raw_code)
        {
            self.held = None;
        }
    }
    fn repeat(&mut self, _: &WlKeyboard, event: KeyEvent) {
        if let Some(input) = repeat_input(self.held.as_ref(), &event, self.mods) {
            self.send(input);
        }
    }
}

pub(super) fn repeat_input(
    held: Option<&KeyEvent>,
    event: &KeyEvent,
    mods: Modifiers,
) -> Option<Input> {
    let held = held.filter(|k| k.raw_code == event.raw_code)?;
    if mods.ctrl || mods.alt || mods.logo {
        return None;
    }
    // SCTK 0.20 omits utf8 on compositor repeats. Never replay printable shortcuts.
    let (vk, text) = key(if event.utf8.is_some() { event } else { held }, mods);
    match vk {
        Some(code @ (8 | 0x25..=0x28)) => Some(Input::Key(code, true)),
        _ => text.map(|s| Input::Text(s.into())),
    }
}

pub(super) fn keyboard_input(vk: Option<u32>, text: Option<&str>, pressed: bool) -> Option<Input> {
    match (vk, text, pressed) {
        (Some(code), Some(s), true) => Some(Input::Printable(code, s.into())),
        (Some(code), _, _) => Some(Input::Key(code, pressed)),
        (None, Some(s), true) => Some(Input::Text(s.into())),
        _ => None,
    }
}

impl PointerHandler for Host {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        use PointerEventKind::*;
        for event in events {
            let Some(i) = self
                .views
                .iter()
                .position(|v| v.layer.wl_surface() == &event.surface)
            else {
                continue;
            };
            if matches!(event.kind, Leave { .. }) {
                continue;
            }
            if self.active != i {
                // A pointer enter after the implicit grab must not steal editor focus.
                if self.views[self.active]
                    .picker
                    .as_ref()
                    .is_some_and(Picker::owns_input)
                {
                    continue;
                }
                self.active = i;
                self.modifiers(self.mods);
            }
            let view = &self.views[i];
            let selecting = view.picker.as_ref().is_some_and(Picker::selecting);
            let (x, y) = point(event.position, view.logical, view.size, selecting);
            match event.kind {
                Enter { .. } => {
                    if let Some(p) = &self.pointer {
                        let _ = p.set_cursor(conn, CursorIcon::Crosshair);
                    }
                    self.send(Input::Move(x, y));
                }
                Motion { .. } => self.send(Input::Move(x, y)),
                Press {
                    button: BTN_LEFT, ..
                } => self.send(Input::Down(x, y)),
                Release {
                    button: BTN_LEFT, ..
                } => self.send(Input::Up(x, y)),
                Press {
                    button: BTN_RIGHT, ..
                } => self.send(Input::Right(x, y)),
                Axis { vertical: v, .. } => {
                    let delta = if v.value120 != 0 {
                        v.value120
                    } else if v.discrete != 0 {
                        v.discrete.saturating_mul(120)
                    } else {
                        (v.absolute * 12.).round() as i32
                    };
                    if delta != 0 {
                        self.send(Input::Scroll(delta.saturating_neg()));
                    }
                }
                _ => {}
            }
        }
    }
}

impl KeyboardHandler for Host {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
        self.held = None;
        self.modifiers(Modifiers::default());
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.keyboard_event(event, true);
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.repeat(keyboard, event);
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.keyboard_event(event, false);
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        mods: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers(mods);
    }
}

impl SeatHandler for Host {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {
        self.cancel();
    }
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        cap: Capability,
    ) {
        match cap {
            Capability::Keyboard if self.keyboard.is_none() => {
                self.keyboard = self
                    .seats
                    .get_keyboard_with_repeat(
                        qh,
                        &seat,
                        None,
                        self.loop_handle.clone(),
                        Box::new(Self::repeat),
                    )
                    .ok()
            }
            Capability::Pointer if self.pointer.is_none() => {
                let cursor = self.compositor.create_surface(qh);
                self.pointer = self
                    .seats
                    .get_pointer_with_theme(
                        qh,
                        &seat,
                        self.shm.wl_shm(),
                        cursor,
                        ThemeSpec::default(),
                    )
                    .ok();
            }
            _ => {}
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        cap: Capability,
    ) {
        if matches!(cap, Capability::Pointer | Capability::Keyboard) {
            self.cancel();
        }
    }
}
delegate_seat!(Host);
delegate_pointer!(Host);
delegate_keyboard!(Host);
