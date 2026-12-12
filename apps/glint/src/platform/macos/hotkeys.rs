use glint_core::config::Config;
use glint_core::config::hotkeys::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, hotkey_string, parse_hotkey};

#[derive(Clone, Copy)]
pub(crate) struct Field {
    pub label: &'static str,
    pub native_default: &'static str,
    stored_default: &'static str,
    field: fn(&mut Config) -> &mut String,
}

pub(crate) const FIELDS: [Field; 5] = [
    Field { label: "screenshot", native_default: "Ctrl+Shift+4", stored_default: "Ctrl+PrintScreen", field: |cfg| &mut cfg.screenshot_hotkey },
    Field { label: "record region", native_default: "Ctrl+Alt+Shift+4", stored_default: "Ctrl+Alt+PrintScreen", field: |cfg| &mut cfg.hotkey },
    Field { label: "this monitor", native_default: "Ctrl+Shift+3", stored_default: "Alt+PrintScreen", field: |cfg| &mut cfg.monitor_hotkey },
    Field { label: "all screens", native_default: "Ctrl+Alt+Shift+3", stored_default: "PrintScreen", field: |cfg| &mut cfg.fullscreen_hotkey },
    Field { label: "pause", native_default: "Ctrl+Alt+Shift+P", stored_default: "Pause", field: |cfg| &mut cfg.pause_hotkey },
];

impl Field {
    pub fn edit(self, cfg: &mut Config) -> &mut String {
        (self.field)(cfg)
    }

    pub fn display(self, stored: &str) -> &str {
        if stored == self.stored_default { self.native_default } else { stored }
    }
}

pub(crate) fn values(cfg: &Config) -> [&str; 5] {
    let stored = [&*cfg.screenshot_hotkey, &*cfg.hotkey, &*cfg.monitor_hotkey, &*cfg.fullscreen_hotkey, &*cfg.pause_hotkey];
    std::array::from_fn(|i| FIELDS[i].display(stored[i]))
}

fn key_code(key: u32) -> Option<u32> {
    match key {
        0x30..=0x39 => Some([29, 18, 19, 20, 21, 23, 22, 26, 28, 25][(key - 0x30) as usize]),
        0x41..=0x5a => Some([0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6][(key - 0x41) as usize]),
        0x60..=0x69 => Some([82, 83, 84, 85, 86, 87, 88, 89, 91, 92][(key - 0x60) as usize]),
        0x70..=0x83 => Some([122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90][(key - 0x70) as usize]),
        _ => None,
    }
}

pub(crate) fn parse(text: &str) -> Option<(u32, u32, String)> {
    let (mods, key) = parse_hotkey(text).ok()?;
    if mods == 0 {
        return None;
    }
    let code = key_code(key)?;
    let mut native = 0;
    for (flag, carbon) in [(MOD_CONTROL, 1 << 12), (MOD_SHIFT, 1 << 9), (MOD_ALT, 1 << 11), (MOD_WIN, 1 << 8)] {
        if mods & flag != 0 {
            native |= carbon;
        }
    }
    Some((code, native, hotkey_string(mods, key)?.replace("Win+", "Cmd+").replace("Alt+", "Option+")))
}

pub(super) fn bindings(cfg: &Config, recording: bool) -> [(u32, u32, String); 5] {
    let mut keys = values(cfg).map(|key| parse(key).unwrap_or_default());
    if !recording {
        keys[4] = Default::default();
    }
    keys
}
