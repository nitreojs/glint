//! glint's tray menu: capture, the recent captures, the folder, settings and the log, in our own
//! popup (see `glint_shell::menu`).

use glint_core::format::human_size;
use glint_core::history::{self, Entry, Kind as HistoryKind};
use glint_shell::clipboard;
use glint_shell::menu::{self, Glyph, Header, Item, Menu};
use glint_shell::time::local_time;
use glint_shell::update::Host;
use windows::Win32::Foundation::HWND;

use super::{ClickTarget, State, open_settings, with_app};
use crate::platform::paths::output_dir;
use crate::upload;

const ID_RECORD: usize = 100;
const ID_SHOT: usize = 105;
const ID_SHOT_ALL: usize = 106;
const ID_FOLDER: usize = 101;
const ID_SETTINGS: usize = 102;
const ID_LOG: usize = 103;
const ID_EXIT: usize = 104;
const ID_PAUSE: usize = 107;
const ID_TRIM: usize = 108;
const ID_UPDATE: usize = 109;
const ID_SHOT_MONITOR: usize = 110;
const ID_GALLERY: usize = 111;
const ID_COPY_TEXT: usize = 112;
const ID_SHOT_SCROLL: usize = 113;
const ID_RECENT: usize = 1000;
const ID_CLEAR_HISTORY: usize = 1199;
const RECENT: usize = 10;
const OPEN: usize = 0;
const OPEN_LINK: usize = 1;
const SHOW: usize = 2;
const COPY_LINK: usize = 3;
const UPLOAD: usize = 4;
const TRIM: usize = 5;
const ACTIONS: usize = 8;

fn recent_menu(entries: &[Entry]) -> Vec<Item> {
    let mut items: Vec<Item> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let id = |action: usize| ID_RECENT + i * ACTIONS + action;
            let exists = e.exists();
            let mut actions = Vec::new();
            if exists {
                actions.push(Item::command(id(OPEN), "open").glyph(Glyph::Open));
                actions.push(Item::command(id(SHOW), "show in folder").glyph(Glyph::Folder));
            }
            if e.url.is_some() {
                actions.push(Item::command(id(OPEN_LINK), "open link").glyph(Glyph::Open));
                actions.push(Item::command(id(COPY_LINK), "copy link").glyph(Glyph::Copy));
            } else if exists {
                actions.push(Item::command(id(UPLOAD), "upload").glyph(Glyph::Upload));
            }
            if exists && e.is_mp4() {
                actions.push(Item::command(id(TRIM), "trim…").glyph(Glyph::Trim));
            }
            let glyph = match e.kind {
                HistoryKind::Shot => Glyph::Image,
                HistoryKind::Recording => Glyph::Video,
            };
            let size = if exists { human_size(e.size) } else { "link".into() };
            let detail = if e.is_gif() { format!("gif · {size}") } else { size };
            Item::submenu(&e.when(local_time), actions).glyph(glyph).hint(Some(&detail))
        })
        .collect();
    items.push(Item::separator());
    items.push(Item::command(ID_CLEAR_HISTORY, "clear history").glyph(Glyph::Clear));
    items
}

fn recent_action(hwnd: HWND, e: &Entry, action: usize) {
    let path = e.path.as_deref();
    let url = e.url.as_deref();
    let failed = |title: &str, text: String| {
        with_app(|a| a.notify(title, &text, true, ClickTarget::None));
    };
    match (action, path, url) {
        (OPEN, Some(path), _) => {
            let _ = glint_shell::files::open_path(path);
        }
        (SHOW, Some(path), _) => {
            let _ = glint_shell::files::reveal(path);
        }
        (OPEN_LINK, _, Some(url)) => {
            let _ = glint_shell::files::open_url(url);
        }
        (COPY_LINK, _, Some(u)) => {
            if let Err(e) = clipboard::copy_text(Some(hwnd), u) {
                failed("glint: couldn't copy the link", e);
            }
        }
        (UPLOAD, Some(p), _) => {
            if let Some(Err(err)) = with_app(|a| upload::start_file(&a.cfg, e.kind, p, a.hwnd)) {
                failed("glint: couldn't upload", err);
            }
        }
        (TRIM, Some(p), _) => {
            if let Err(e) = crate::clip::spawn(p) {
                failed("glint: can't open the trimmer", e.to_string());
            }
        }
        _ => {}
    }
}

/// What glint is doing, for the menu's header: the version when there's nothing to say.
fn status() -> Option<String> {
    with_app(|a| match &a.state {
        _ if a.scroll.is_some() => "scrolling capture".to_string(),
        State::Idle if upload::active() => "uploading…".to_string(),
        State::Idle => match a.update.ready_version() {
            Some(v) => format!("{} → {v}", env!("CARGO_PKG_VERSION")),
            None => env!("CARGO_PKG_VERSION").to_string(),
        },
        State::Selecting(_) => "picking a region".to_string(),
        State::Countdown(super::Countdown { left, .. }) => format!("starting in {left}"),
        State::Recording(super::Recording { rec, size, .. }) => {
            let what = if rec.paused() { "paused" } else { "recording" };
            format!("{what} · {}×{}", size.0, size.1)
        }
        State::Saving(_) => "saving…".to_string(),
        State::Editing(never) | State::Starting(never) => match *never {},
    })
}

pub(super) fn show_menu(hwnd: HWND, keyboard: bool) {
    let Some((counting, paused, busy, keys, accent)) = with_app(|a| {
        let paused = match &a.state {
            State::Recording(super::Recording { rec, .. }) => Some(rec.paused()),
            _ => None,
        };
        let counting = matches!(a.state, State::Countdown(_));
        let busy = a.state.is_busy() || a.scroll.is_some();
        let keys = [&a.hotkey, &a.shot_hotkey, &a.full_hotkey, &a.monitor_hotkey, &a.pause_hotkey].map(Clone::clone);
        (counting, paused, busy, keys, a.cfg.accent_rgb())
    }) else {
        return;
    };
    let [hotkey, shot_hotkey, full_hotkey, monitor_hotkey, pause_hotkey] = keys;
    let last = history::last_recording();
    let recent = history::recent(RECENT);
    let update = with_app(|a| a.update.ready_version()).flatten();
    let items = crate::menu::items(crate::menu::MenuState {
        busy,
        recording: paused.is_some(),
        countdown: counting,
        paused,
        record_window: false,
        copy_text: true,
        trim: Some(last.is_some()),
        scroll: true,
        gallery: true,
        recent: !recent.is_empty(),
        update: update.is_some(),
    }).into_iter().map(|item| {
        use crate::menu::Command::*;
        let label = item.label;
        let command = |id, glyph| Item::command(id, label).glyph(glyph).enabled(item.enabled);
        match item.command {
            Record => {
                let glyph = if counting { Glyph::Clear } else if paused.is_some() { Glyph::Stop } else { Glyph::Record };
                let record = command(ID_RECORD, glyph).keys(hotkey.as_deref());
                if counting { record } else { record.accented() }
            }
            Pause => command(ID_PAUSE, if paused == Some(true) { Glyph::Play } else { Glyph::Pause }).keys(pause_hotkey.as_deref()),
            Region => command(ID_SHOT, Glyph::Region).keys(shot_hotkey.as_deref()),
            CopyText => command(ID_COPY_TEXT, Glyph::Text),
            AllScreens => command(ID_SHOT_ALL, Glyph::Screens).keys(full_hotkey.as_deref()),
            Monitor => command(ID_SHOT_MONITOR, Glyph::Monitor).keys(monitor_hotkey.as_deref()),
            Scroll => command(ID_SHOT_SCROLL, Glyph::Scroll),
            Trim => command(ID_TRIM, Glyph::Trim),
            Gallery => command(ID_GALLERY, Glyph::Gallery),
            Recent => Item::submenu(label, if recent.is_empty() { Vec::new() } else { recent_menu(&recent) }).glyph(Glyph::Recent),
            Folder => command(ID_FOLDER, Glyph::Folder),
            Settings => command(ID_SETTINGS, Glyph::Settings),
            Diagnostics => command(ID_LOG, Glyph::Log),
            Update => command(ID_UPDATE, Glyph::Update).accented().hint(update.as_deref()),
            Quit => command(ID_EXIT, Glyph::Quit),
            Separator => Item::separator(),
            RecordWindow => unreachable!("record window is not a windows menu command"),
        }
    }).collect();
    let header = Header { title: "glint".into(), status: status().unwrap_or_default() };
    let menu = Menu { accent, header: Some(header), items };
    let Some(cmd) = menu::track(hwnd, &menu, keyboard, status) else { return };
    match cmd {
        ID_RECORD => {
            with_app(|a| a.toggle(false));
        }
        ID_PAUSE => {
            with_app(|a| a.capture_command(crate::session::Command::Pause));
        }
        ID_SHOT => {
            with_app(|a| a.toggle(true));
        }
        ID_COPY_TEXT => {
            with_app(|a| a.copy_text());
        }
        ID_SHOT_ALL | ID_SHOT_MONITOR => {
            with_app(|a| a.shot_screens(cmd == ID_SHOT_MONITOR));
        }
        ID_SHOT_SCROLL => {
            with_app(|a| a.start_scroll_selection());
        }
        ID_TRIM => {
            if let Some(path) = last
                && let Err(e) = crate::clip::spawn(&path)
            {
                with_app(|a| a.notify("glint: can't open the trimmer", &e.to_string(), true, ClickTarget::None));
            }
        }
        ID_FOLDER => {
            if let Some(dir) = with_app(|a| output_dir(&a.cfg)) {
                let _ = std::fs::create_dir_all(&dir);
                let _ = glint_shell::files::open_path(&dir);
            }
        }
        ID_SETTINGS => open_settings(),
        ID_GALLERY => crate::gallery::open(None),
        ID_LOG => glint_ui::diagnostics::open(glint_core::gallery::Maker::Glint),
        ID_CLEAR_HISTORY => history::clear(),
        c if (ID_RECENT..ID_RECENT + RECENT * ACTIONS).contains(&c) => {
            let i = (c - ID_RECENT) / ACTIONS;
            if let Some(e) = recent.get(i) {
                recent_action(hwnd, e, (c - ID_RECENT) % ACTIONS);
            }
        }
        ID_UPDATE => {
            with_app(|a| a.install_update());
        }
        ID_EXIT => {
            with_app(|a| a.exit());
        }
        _ => {}
    }
}
