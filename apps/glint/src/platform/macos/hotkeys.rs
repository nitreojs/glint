use glint_core::config::Config;
use glint_core::config::hotkeys::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, hotkey_string, parse_hotkey};

pub(super) fn values(cfg: &Config) -> [&str; 4] {
    [
        if cfg.screenshot_hotkey == "Ctrl+PrintScreen" { "Ctrl+Shift+4" } else { &cfg.screenshot_hotkey },
        if cfg.hotkey == "Ctrl+Alt+PrintScreen" { "Ctrl+Alt+Shift+4" } else { &cfg.hotkey },
        if cfg.monitor_hotkey == "Alt+PrintScreen" { "Ctrl+Shift+3" } else { &cfg.monitor_hotkey },
        if cfg.fullscreen_hotkey == "PrintScreen" { "Ctrl+Alt+Shift+3" } else { &cfg.fullscreen_hotkey },
    ]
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

pub(super) fn parse(text: &str) -> Option<(u32, u32, String)> {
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

pub(super) fn bindings(cfg: &Config) -> [(u32, u32, String); 4] {
    values(cfg).map(|key| parse(key).unwrap_or_default())
}
