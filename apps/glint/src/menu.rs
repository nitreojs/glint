#[derive(Clone, Copy)]
pub(crate) enum Command {
    Record,
    RecordWindow,
    Pause,
    Region,
    CopyText,
    AllScreens,
    Monitor,
    Scroll,
    Trim,
    Gallery,
    Recent,
    Folder,
    Settings,
    Diagnostics,
    Update,
    Quit,
    Separator,
}

pub(crate) struct Item {
    pub command: Command,
    pub label: &'static str,
    pub enabled: bool,
}

pub(crate) struct MenuState {
    pub busy: bool,
    pub recording: bool,
    pub countdown: bool,
    pub paused: Option<bool>,
    pub record_window: bool,
    /// Copying the text in a picked region is offered.
    pub copy_text: bool,
    pub trim: Option<bool>,
    pub scroll: bool,
    pub gallery: bool,
    pub recent: bool,
    pub update: bool,
}

pub(crate) fn pause_label(paused: bool) -> &'static str {
    if paused { "resume" } else { "pause" }
}

pub(crate) fn items(state: MenuState) -> Vec<Item> {
    use Command::*;
    let item = |command, label, enabled| Item { command, label, enabled };
    let separator = || item(Separator, "", false);
    let idle = !state.busy && !state.recording && !state.countdown;
    let record = if state.countdown {
        "cancel countdown"
    } else if state.recording {
        "stop recording"
    } else {
        "record region"
    };
    let mut menu = vec![item(Record, record, !state.busy)];
    if state.record_window {
        menu.push(item(RecordWindow, "record window…", idle));
    }
    if let Some(paused) = state.paused {
        menu.push(item(Pause, pause_label(paused), true));
    }
    menu.push(item(Region, "screenshot", idle));
    if state.scroll {
        menu.push(item(Scroll, "scrolling screenshot", idle));
    }
    if state.copy_text {
        menu.push(item(CopyText, "copy text", idle));
    }
    menu.extend([item(AllScreens, "all screens", idle), item(Monitor, "this monitor", idle), separator()]);
    if let Some(can_trim) = state.trim {
        menu.push(item(Trim, "trim last recording", can_trim));
    }
    if state.gallery {
        menu.push(item(Gallery, "gallery", true));
    }
    menu.extend([
        item(Recent, "recent", state.recent),
        item(Folder, "open folder", true),
        item(Settings, "settings", true),
        item(Diagnostics, "diagnostics", true),
        separator(),
    ]);
    if state.update {
        menu.push(item(Update, "restart to update", true));
    }
    menu.push(item(Quit, "quit", true));
    menu
}
