//! The gallery both apps open with `--gallery [file]`: every capture glint and afterglow made
//! (whichever app's window it is), newest first and grouped by day, as a grid of thumbnails, each
//! marked with the app that made it once both have. Hovering a tile for half a second grows it
//! into a bigger preview (recordings and gifs play in it, muted); a click opens it, the context
//! menu and the keys do the rest, the search box and the filter narrow the list, and the gear
//! opens the app's settings. The app says what opening an item does and which lines of its own
//! the menu has ([`Host`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU8;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Event, Key, Modifiers, Pos2, Rect, Ui, UiBuilder, pos2, vec2};
#[cfg(windows)]
use eframe::egui::Id;
use glint_core::config::{DEFAULT_ACCENT, parse_hex};
use glint_core::gallery::filter::{self, Counts, Index, Narrow, Vocabulary};
use glint_core::gallery::grid::{Grid, Spec, Step};
use glint_core::gallery::text::{Excerpt, Needle, Reads, Text};
#[cfg(windows)]
use glint_core::gallery::text::Store;
use glint_core::gallery::thumb::{self, Meta};
use glint_core::gallery::{self, Date, Day, Item, Kind, Maker, path_id};
use glint_core::history::Local;
use glint_core::icon::icon_rgba;
use glint_core::log::log;
use glint_core::paths::app_dir_for;
#[cfg(windows)]
use glint_shell::{clipboard, drag};
use glint_shell::time::local_time;
#[cfg(not(target_os = "linux"))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;

use crate::widgets::{self, Look};
#[cfg(windows)]
use crate::widgets::{BAR_H, TitleAction};
#[cfg(windows)]
use crate::window;

mod decode;
mod library;
mod overlay;
mod play;
#[cfg(windows)]
mod reading;
mod search;
mod textures;
mod texts;
mod thumbs;
mod view;

pub use library::{length, list, sources};
#[cfg(windows)]
pub use thumbs::drag_preview;
use library::Library;
use overlay::Entry;
use play::Playback;
#[cfg(windows)]
use reading::{Done as Read, Filler};
use search::Search;
use textures::{Texture, Textures};
pub use texts::Finding;
use texts::Found;
use thumbs::{Done, Job, Pool};
use view::Flip;

pub use crate::launch::GALLERY_ARG;
pub const BACKGROUND_EDITOR: &str = "GLINT_BACKGROUND_EDITOR";
/// What starts an app's settings window.
const SETTINGS_ARG: &str = "--settings";
const WINDOW: [f32; 2] = [1120.0, 760.0];
const MIN_WINDOW: [f32; 2] = [640.0, 480.0];
/// The toolbar under the title bar: the filter, the search box and the gear.
const TOOL_H: f32 = 52.0;
/// Tiles are at least this wide (ctrl+wheel changes it), 16:10.
const TILE: f32 = 220.0;
const TILE_RANGE: (f32, f32) = (140.0, 440.0);
/// How long a tile is hovered before it grows.
const HOVER: f64 = 0.5;
/// How long a deletion can be undone before the file goes to the recycle bin.
const UNDO: f64 = 6.0;
/// New textures a frame at most, so a burst of thumbnails doesn't stall one.
/// Characters of text kept around a match, to show as much of them as a tile has room for.
const EXCERPT: usize = 96;
const UPLOADS_PER_FRAME: usize = 3;
/// Textures kept at least; far-away ones beyond this go.
const KEEP_TEXTURES: usize = 240;
/// Apps' icons, in pixels.
#[cfg(windows)]
const ICON_PX: u32 = 32;
/// The picture dragged along with a file is at most this big, in pixels.
#[cfg(windows)]
const DRAG_IMAGE: f32 = 256.0;

/// What an app's gallery is made of; the captures are both apps' ([`sources`]).
pub struct Setup {
    /// The app's name: the window is "<app> gallery", its thumbnails are cached in
    /// `%LOCALAPPDATA%\<app>\thumbs` and its size is kept in `%APPDATA%\<app>\gallery.json`.
    pub app: &'static str,
    pub accent: [u8; 3],
    /// The settings window's title: the gear brings it forward, or starts `<exe> --settings`.
    pub settings: &'static str,
    /// What an empty gallery says.
    pub empty: &'static str,
}

impl Setup {
    /// Which app's window it is.
    fn maker(&self) -> Maker {
        Maker::ALL.into_iter().find(|m| m.name() == self.app).unwrap_or(Maker::Glint)
    }
}

/// A line of the app's own in an item's menu.
pub struct Extra {
    pub key: u32,
    pub name: &'static str,
    /// Right under the first line; otherwise right above delete.
    pub top: bool,
}

/// What work on an item ends with: the toast's text, and a link it offers to open, or else text
/// it offers to copy (the action's label and the text).
pub struct Note {
    pub text: String,
    pub link: Option<String>,
    pub copy: Option<(&'static str, String)>,
}

/// Work on one item running in the background (an upload); its tile shows a moving bar until it
/// ends. An error is the toast's text.
pub type Work = JoinHandle<Result<Note, String>>;

#[derive(Clone, Copy, Default)]
pub struct Handle {
    #[cfg(windows)]
    hwnd: HWND,
}

impl Handle {
    #[cfg(windows)]
    pub fn hwnd(self) -> HWND {
        self.hwnd
    }
}

/// What the app does with its items, on the window's thread.
pub trait Host {
    /// The menu's first line for `item`: what a click and enter do.
    fn open_label(&self, _item: &Item) -> &'static str {
        "open"
    }

    #[cfg(not(target_os = "linux"))]
    fn open(&mut self, item: &Item, background: bool) -> Result<(), String>;
    #[cfg(target_os = "linux")]
    fn open(&mut self, item: &Item, background: bool) -> Result<Work, String>;

    /// The app's own lines in `item`'s menu; `busy` while work on it runs.
    fn extras(&self, _item: &Item, _busy: bool) -> Vec<Extra> {
        Vec::new()
    }

    fn can_pick_busy(&self, _key: u32) -> bool {
        false
    }

    /// The app reads `item`'s text: its menu offers copy text (ctrl+shift+c).
    fn reads_text(&self, _item: &Item) -> bool {
        false
    }

    /// Copies the text `item` shows; the work runs with a bar on the tile.
    fn read_text(&mut self, _item: &Item, _owner: Handle) -> Result<Work, String> {
        Err("copying text isn't available here".into())
    }

    /// The extra `key` was picked on `item`; work it starts runs with a bar on the tile.
    fn pick(&mut self, _key: u32, _item: &Item, _owner: Handle) -> Result<Option<Work>, String> {
        Ok(None)
    }

    /// What search does with the text read in screenshots; asked again whenever the window comes
    /// back to the front.
    fn finding(&self) -> Finding {
        Finding::Read
    }

    /// The window came back to the front: the settings may have changed since.
    fn refocus(&mut self) {}
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Saved {
    rect: Option<[i32; 4]>,
    #[cfg(target_os = "linux")]
    size: Option<[f32; 2]>,
    tile: Option<f32>,
}

impl Saved {
    fn load(path: &Path) -> Saved {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_default()).unwrap_or_default()
    }

    fn store(&self, path: &Path) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}

pub(crate) fn open_url(url: &str) {
    if let Err(error) = glint_shell::files::open_url(url) {
        log(&error);
    }
}

/// Opens the capture in its registered player or viewer.
pub fn open_file(path: &Path) {
    if let Err(error) = glint_shell::files::open_path(path) {
        log(&error);
    }
}

/// The newest `n` recordings in `own`'s library (the other app's too once it has run here), newest
/// first, each with its length when that's known or quick to read. It reads the folders: call it
/// off the UI thread.
pub fn recent_recordings(own: Maker, n: usize) -> Vec<Item> {
    let mut items: Vec<Item> = list(&sources(own)).into_iter().filter(|i| i.kind == Kind::Recording).take(n).collect();
    for i in items.iter_mut().filter(|i| i.duration_ms.is_none()) {
        i.duration_ms = length(&i.path);
    }
    items
}

/// `item`'s gallery thumbnail, from `app`'s cache or made (and cached) now. Blocking, and the
/// calling thread needs COM.
pub fn thumbnail(app: &str, item: &Item) -> Option<egui::ColorImage> {
    let job = Job { id: item.id, key: thumb::key(&item.path, item.size, item.modified), path: item.path.clone(), kind: item.kind };
    thumbs::one(&thumbs::cache_dir(app), &job).map_err(|e| log(&format!("no thumbnail for {}: {e}", item.path.display()))).ok().map(|(image, _)| image)
}

/// An app's icon read, by the app's key.
type Icon = (String, egui::ColorImage);

/// The local date now.
fn today() -> Date {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    local_time(now).map(Date::of).unwrap_or(Date { year: 1970, month: 1, day: 1 })
}

/// The gallery window's title.
pub fn title(app: &str) -> String {
    format!("{app} gallery")
}

/// Starts this exe with `arg` (and `file`).
fn spawn(arg: &str, file: Option<&Path>) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.arg(arg);
    if let Some(p) = file {
        cmd.arg(p);
    }
    cmd.spawn().map(|_| ())
}

/// Launches one Glint editor per video; a background launch leaves the gallery focused.
pub fn open_editor(exe: &Path, video: &Path, background: bool) -> std::io::Result<()> {
    let mut command = std::process::Command::new(exe);
    command.arg("--clip").arg(video);
    if background {
        command.env(BACKGROUND_EDITOR, "1");
    }

    command.spawn().map(|_| ())
}

/// Brings `app`'s gallery forward, or starts it (on `select`, when given).
#[cfg(windows)]
pub fn open(app: &str, select: Option<&Path>) {
    // a test run's gallery is its own, beside the user's
    if !window::quiet()
        && let Some(h) = window::find(&title(app))
    {
        return window::bring_forward(h);
    }
    if let Err(e) = spawn(GALLERY_ARG, select) {
        log(&format!("can't open the gallery: {e}"));
    }
}

pub fn run(setup: Setup, host: impl Host + 'static, select: Option<PathBuf>) {
    let _ = try_run(setup, host, select);
}

pub fn try_run(setup: Setup, host: impl Host + 'static, select: Option<PathBuf>) -> eframe::Result {
    let title = title(setup.app);
    // a test run's gallery is its own, beside the user's
    #[cfg(windows)]
    if !window::quiet()
        && let Some(h) = window::find(&title)
    {
        window::bring_forward(h);
        return Ok(());
    }
    let started = Instant::now();
    let ctx_cell = Arc::new(OnceLock::new());
    // the list is read while the window comes up
    let finding = Arc::new(AtomicU8::new(0));
    host.finding().store(&finding);
    let library = Library::start(setup.maker(), thumbs::cache_dir(setup.app), ctx_cell.clone(), finding.clone());
    let saved_at = app_dir_for(setup.app).join("gallery.json");
    let saved = Saved::load(&saved_at);
    let viewport = egui::ViewportBuilder::default()
        .with_title(&title).with_inner_size(WINDOW).with_min_inner_size(MIN_WINDOW).with_resizable(true)
        .with_icon(egui::IconData { rgba: icon_rgba(64, setup.accent), width: 64, height: 64 });
    #[cfg(windows)]
    let viewport = viewport.with_decorations(false).with_transparent(window::transparent()).with_active(!window::quiet());
    #[cfg(target_os = "linux")]
    let viewport = viewport.with_inner_size(saved.size.unwrap_or(WINDOW));
    #[cfg(not(windows))]
    let viewport = if let Some([x, y, w, h]) = saved.rect {
        viewport.with_position(pos2(x as f32, y as f32)).with_inner_size([w as f32, h as f32])
    } else {
        viewport
    };
    let options = eframe::NativeOptions {
        viewport,
        centered: saved.rect.is_none(),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        options,
        Box::new(move |cc| {
            crate::theme::fonts(&cc.egui_ctx);
            let _ = ctx_cell.set(cc.egui_ctx.clone());
            #[cfg(windows)]
            let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => Some(HWND(h.hwnd.get() as _)),
                _ => None,
            };
            #[cfg(windows)]
            if let Some(h) = hwnd {
                window::frameless(h, true);
            }
            #[cfg(windows)]
            if let (Some(h), Some(r)) = (hwnd, saved.rect) {
                window::place(h, r);
            }
            #[cfg(target_os = "macos")]
            let ns_view = match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::AppKit(h)) => Some(h.ns_view),
                _ => None,
            };
            let mut app = Gallery::new(cc, setup, Box::new(host), library, saved, saved_at, started)?;
            #[cfg(windows)]
            { app.hwnd = hwnd; }
            #[cfg(target_os = "macos")]
            { app.ns_view = ns_view; }
            app.select = select.as_deref().map(path_id);
            Ok(Box::new(app))
        }),
    )
}

/// A thumbnail on the GPU.
struct Tex {
    tex: Texture,
    /// When it came, for its fade-in.
    at: f64,
    /// The frame it was last drawn in.
    used: u64,
}

/// The grown preview of one item.
struct Preview {
    id: u64,
    /// Opened with the keyboard: stays until space / esc, follows the focus.
    pinned: bool,
    /// The tile it grows out of, on screen, as last seen.
    tile: Rect,
    /// Where it's drawn now, for hovering.
    rect: Rect,
    /// The picture at its shown size (screenshots), or the playing frame.
    full: Option<Texture>,
    /// When `full` came, for its fade over the thumbnail.
    full_at: f64,
    play: Option<Playback>,
    /// The grow motion: since when, from and to (0 in its tile, 1 grown).
    grow: (f64, f32, f32),
    closing: bool,
}

impl Preview {
    /// How far it has grown, 0..=1.
    fn progress(&self, now: f64) -> f32 {
        let (start, from, to) = self.grow;
        let k = if widgets::motion() { ((now - start) as f32 / view::GROW).clamp(0.0, 1.0) } else { 1.0 };
        from + (to - from) * k
    }
}

struct Menu {
    id: u64,
    at: Pos2,
}

/// The left button went down on a tile; moved far enough, it drags the file out.
#[cfg(not(target_os = "linux"))]
#[derive(Clone, Copy)]
struct Press {
    id: u64,
    /// Where it went down, and the tile (or preview) it went down on, on screen.
    at: Pos2,
    on: Rect,
    dragged: bool,
}

#[derive(Clone)]
enum Action {
    Undo,
    Link(String),
    /// Copies the text; the toast then says the other text.
    Copy(String, &'static str),
}

struct Toast {
    text: String,
    action: Option<(&'static str, Action)>,
    at: f64,
    warn: bool,
}

/// Work the app runs on an item.
struct Busy {
    id: u64,
    work: Option<Work>,
}

/// Deleted items waiting for their undo to run out. One undo brings all of them back, so they all
/// wait for the latest deletion's.
#[derive(Default)]
struct Deletions {
    items: Vec<Item>,
    last: f64,
}

impl Deletions {
    fn add(&mut self, item: Item, now: f64) {
        self.items.push(item);
        self.last = now;
    }

    fn len(&self) -> usize {
        self.items.len()
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn holds(&self, id: u64) -> bool {
        self.items.iter().any(|i| i.id == id)
    }

    /// Keeps the undo open a little longer (its toast is under the pointer).
    fn hold(&mut self, now: f64) {
        if !self.items.is_empty() {
            self.last = self.last.max(now - UNDO + 0.5);
        }
    }

    /// When they go to the recycle bin.
    fn due_at(&self) -> Option<f64> {
        (!self.items.is_empty()).then_some(self.last + UNDO)
    }

    /// Brings everything back; the id of the last one deleted.
    fn undo(&mut self) -> Option<u64> {
        let last = self.items.last().map(|i| i.id);
        self.items.clear();
        last
    }

    /// What goes to the recycle bin now: everything once the undo ran out, or with `all`.
    fn due(&mut self, now: f64, all: bool) -> Vec<Item> {
        if all || self.due_at().is_some_and(|at| now >= at) { std::mem::take(&mut self.items) } else { Vec::new() }
    }
}

struct Gallery {
    setup: Setup,
    ctx: egui::Context,
    host: Box<dyn Host>,
    #[cfg(windows)]
    hwnd: Option<HWND>,
    #[cfg(target_os = "macos")]
    ns_view: Option<std::ptr::NonNull<std::ffi::c_void>>,
    light: Option<bool>,
    keyboard: bool,
    saved: Saved,
    saved_at: PathBuf,
    /// The thumbnail cache.
    cache: PathBuf,
    started: Instant,
    /// Open time is logged once the first view has its thumbnails.
    reported: bool,
    now: f64,
    frame: u64,
    focused: bool,

    library: Library,
    loaded: bool,
    items: Vec<Item>,
    /// Each item's local time, made once per list.
    locals: Vec<Option<Local>>,
    /// What the filters look at in each item, and the apps among them: made once per list.
    index: Index,
    /// How many each filter option would show, as things are.
    counts: Counts,
    /// The local date the filters count days from.
    today: Date,
    /// The marks of the apps that made the captures, by [`Maker::ALL`].
    accents: [[u8; 3]; 2],
    search: Search,
    finding: Arc<AtomicU8>,
    /// What's been read in the screenshots, and in which of them now: by item id.
    reads: Arc<Reads>,
    read_of: HashMap<u64, Arc<Text>>,
    /// What this session read itself, kept over whatever the index file says meanwhile.
    filled: Vec<(u64, u64, Arc<Text>)>,
    /// What the text index is used for now, as the list thread found it.
    active: Finding,
    /// The search's words, the items that hold them only in their text, and what to show of each
    /// once it's drawn.
    needles: Vec<Needle>,
    only_text: HashSet<u64>,
    why: HashMap<u64, Option<Excerpt>>,
    #[cfg(windows)]
    filler: Option<Filler>,
    /// Screenshots handed to the filler, by id and file key.
    #[cfg(windows)]
    queued: HashSet<(u64, u64)>,
    #[cfg(windows)]
    feed_due: bool,
    /// Indices into `items`: what the filters and search let through, newest first.
    shown: Vec<usize>,
    days: Vec<Day>,
    grid: Grid,
    spec: Option<Spec>,
    /// The list or the filter changed: the grid has to be laid out again.
    dirty: bool,
    flip: Flip,

    pool: Pool,
    textures: Textures,
    tex: HashMap<u64, Tex>,
    versions: HashMap<u64, u64>,
    meta: HashMap<u64, Meta>,
    failed: HashSet<u64>,
    /// Apps' icons by their key, those asked for, and where they come in.
    icons: HashMap<String, Texture>,
    #[cfg(windows)]
    icons_asked: HashSet<String>,
    icons_in: (Sender<Icon>, Receiver<Icon>),

    /// The tile under the pointer and since when.
    hover: Option<(u64, f64)>,
    preview: Option<Preview>,
    fading: Option<Preview>,
    focus: Option<u64>,
    /// Scroll so this item is in view.
    scroll_to: Option<u64>,
    /// A keyboard preview waiting for its tile to come into view.
    follow: Option<u64>,
    /// The file the gallery was opened on, until the list holds it.
    select: Option<u64>,
    /// Drawn tiles on screen this frame.
    drawn: HashMap<u64, Rect>,
    /// The part of the window the grid scrolls in.
    panel: Rect,
    menu: Option<Menu>,
    toast: Option<Toast>,
    pending: Deletions,
    busy: Vec<Busy>,
    copying: Option<JoinHandle<Result<(), String>>>,
    #[cfg(not(target_os = "linux"))]
    press: Option<Press>,
    /// A press that just became a drag: it starts at the next frame's beginning, once a frame
    /// without the preview is on screen (the window doesn't paint while it lasts).
    #[cfg(not(target_os = "linux"))]
    drag: Option<Press>,
}

impl Gallery {
    fn new(
        cc: &eframe::CreationContext<'_>,
        setup: Setup,
        host: Box<dyn Host>,
        library: Library,
        saved: Saved,
        saved_at: PathBuf,
        started: Instant,
    ) -> Result<Gallery, String> {
        let gl = cc.gl.clone().ok_or("the gallery draws with OpenGL, and there's none")?;
        let cache = thumbs::cache_dir(setup.app);
        let finding = library.finding.clone();
        Ok(Gallery {
            pool: Pool::start(&cc.egui_ctx, cache.clone()),
            textures: Textures::new(gl),
            setup,
            ctx: cc.egui_ctx.clone(),
            host,
            #[cfg(windows)]
            hwnd: None,
            #[cfg(target_os = "macos")]
            ns_view: None,
            light: None,
            keyboard: false,
            saved,
            saved_at,
            cache,
            started,
            reported: false,
            now: 0.0,
            frame: 0,
            focused: true,
            library,
            loaded: false,
            items: Vec::new(),
            locals: Vec::new(),
            index: Index::default(),
            counts: Counts::default(),
            today: today(),
            accents: [parse_hex(DEFAULT_ACCENT).unwrap_or_default(), glint_core::gallery::source::AMBER],
            search: Search::default(),
            finding,
            reads: Arc::new(Reads::default()),
            read_of: HashMap::new(),
            filled: Vec::new(),
            active: Finding::Off,
            needles: Vec::new(),
            only_text: HashSet::new(),
            why: HashMap::new(),
            #[cfg(windows)]
            filler: None,
            #[cfg(windows)]
            queued: HashSet::new(),
            #[cfg(windows)]
            feed_due: true,
            shown: Vec::new(),
            days: Vec::new(),
            grid: Grid::default(),
            spec: None,
            dirty: true,
            flip: Flip::default(),
            tex: HashMap::new(),
            versions: HashMap::new(),
            meta: HashMap::new(),
            failed: HashSet::new(),
            icons: HashMap::new(),
            #[cfg(windows)]
    icons_asked: HashSet::new(),
            icons_in: mpsc::channel(),
            hover: None,
            preview: None,
            fading: None,
            focus: None,
            scroll_to: None,
            follow: None,
            select: None,
            drawn: HashMap::new(),
            panel: Rect::NOTHING,
            menu: None,
            toast: None,
            pending: Deletions::default(),
            busy: Vec::new(),
            copying: None,
            #[cfg(not(target_os = "linux"))]
            press: None,
            #[cfg(not(target_os = "linux"))]
            drag: None,
        })
    }

    #[cfg(windows)]
    fn owner(&self) -> HWND {
        self.hwnd.unwrap_or_default()
    }

    fn tile_width(&self) -> f32 {
        self.saved.tile.unwrap_or(TILE).clamp(TILE_RANGE.0, TILE_RANGE.1)
    }

    fn item(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Where `id` is among the shown items.
    fn index(&self, id: u64) -> Option<usize> {
        self.shown.iter().position(|&i| self.items[i].id == id)
    }

    fn shown_item(&self, index: usize) -> Option<&Item> {
        self.shown.get(index).map(|&i| &self.items[i])
    }

    /// Narrows and groups the list again, and counts what each filter option would show; what
    /// moves, comes or goes animates.
    fn refilter(&mut self) {
        let vocab = Vocabulary { index: &self.index, today: self.today };
        // the search box's whole phrases narrow as they're typed, the rest is searched for
        let (tokens, words) = search::read(&self.search.query, &vocab);
        let narrow = Narrow::new(&self.search.filters.with(&tokens), &self.index, self.today);
        let needles = Needle::all(&words);
        let (items, pending, read_of) = (&self.items, &self.pending, &self.read_of);
        let visible = |i: usize| !pending.holds(items[i].id) && items[i].holds_with(&needles, read_of.get(&items[i].id).map(|t| &**t));
        filter::apply(&self.index, &narrow, visible, &mut self.shown, &mut self.counts);
        let shown = |id| self.shown.iter().any(|&i| items[i].id == id);
        self.preview = self.preview.take().filter(|pv| shown(pv.id));
        self.fading = self.fading.take().filter(|pv| shown(pv.id));
        self.follow = self.follow.filter(|&id| shown(id));
        self.hover = self.hover.filter(|&(id, _)| shown(id));
        self.only_text = if words.is_empty() {
            HashSet::new()
        } else {
            self.shown.iter().map(|&i| &items[i]).filter(|i| !i.holds(&words)).map(|i| i.id).collect()
        };
        self.why.clear();
        self.needles = needles;
        self.search.offers = self.offers();
        // grouped by position in `items`, whose local times are made already
        self.days = gallery::days(self.shown.iter().map(|&i| i as u64), |i| self.locals[i as usize]);
        self.dirty = true;
    }

    /// What was read in each of the screenshots as they are now.
    fn match_reads(&mut self) {
        self.read_of = if self.active == Finding::Off {
            HashMap::new()
        } else {
            self.items.iter().filter_map(|i| Some((i.id, self.reads.get(i.id, i.key())?.clone()))).collect()
        };
        #[cfg(windows)]
        {
            self.feed_due = true;
        }
    }

    /// The index file changed: what it says, and what this session read since.
    fn set_reads(&mut self, found: Found) {
        self.active = found.finding;
        if found.finding == Finding::Off || !found.present {
            self.filled.clear();
        }
        let mut reads = found.reads;
        let own = Arc::make_mut(&mut reads);
        for (id, key, text) in &self.filled {
            own.insert(*id, *key, text.clone());
        }
        self.reads = reads;
        self.match_reads();
        self.refilter();
    }

    /// Hands the screenshots nobody read to the reading thread, and takes in what it read.
    #[cfg(windows)]
    fn fill_reads(&mut self, ctx: &egui::Context) {
        if self.active != Finding::Fill {
            if let Some(filler) = self.filler.as_mut() {
                while filler.poll().is_some() {}
                if !self.queued.is_empty() {
                    filler.stop();
                    self.queued.clear();
                }
            }
            return;
        }
        let mut changed = false;
        while let Some(done) = self.filler.as_ref().and_then(Filler::poll) {
            match done {
                Read::Read { id, key, text } => {
                    let text = Arc::new(Text::new(text));
                    Arc::make_mut(&mut self.reads).insert(id, key, text.clone());
                    self.filled.push((id, key, text.clone()));
                    if self.item(id).is_some_and(|i| i.key() == key) {
                        self.read_of.insert(id, text);
                        changed = true;
                    }
                }
                Read::NoLanguage => {
                    log("gallery: Windows can't read text in any of the user's languages");
                    if let Some(filler) = &mut self.filler {
                        filler.stop();
                    }
                    self.feed_due = false;
                }
            }
        }
        if changed && !self.needles.is_empty() {
            self.refilter();
        }
        if !self.feed_due || !self.loaded {
            return;
        }
        if !self.reported && self.started.elapsed() < Duration::from_secs(4) {
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        self.feed_due = false;
        let todo: Vec<(u64, u64, PathBuf)> = self
            .items
            .iter()
            .filter(|i| i.kind == Kind::Shot && !self.read_of.contains_key(&i.id) && !self.queued.contains(&(i.id, i.key())))
            .map(|i| (i.id, i.key(), i.path.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        self.queued.extend(todo.iter().map(|(id, key, _)| (*id, *key)));
        let filler = self.filler.get_or_insert_with(|| Filler::start(ctx, Store::glint(), self.library.appended.clone()));
        filler.read(todo.into_iter().map(|(_, _, path)| path).collect());
    }

    /// What of the text read in `id` its tile shows, when only that text matched the search.
    fn why(&mut self, id: u64) -> Option<&Excerpt> {
        if !self.only_text.contains(&id) {
            return None;
        }
        let (read_of, needles) = (&self.read_of, &self.needles);
        self.why.entry(id).or_insert_with(|| read_of.get(&id)?.excerpt(needles, EXCERPT)).as_ref()
    }

    fn set_items(&mut self, loaded: library::Loaded) {
        let first = !self.loaded;
        self.loaded = true;
        self.accents = loaded.accents;
        self.locals = loaded.items.iter().map(|i| local_time(i.time)).collect();
        let fresh = loaded.items.first().map(|i| i.id).filter(|id| !first && !self.versions.contains_key(id));
        let versions: HashMap<_, _> = loaded.items.iter().map(|i| (i.id, thumb::key(&i.path, i.size, i.modified))).collect();
        let unchanged = |id: &u64| versions.get(id).is_some_and(|key| self.versions.get(id) == Some(key));
        self.tex.retain(|id, _| unchanged(id));
        self.meta.retain(|id, _| unchanged(id));
        self.failed.retain(unchanged);
        self.preview = self.preview.take().filter(|pv| unchanged(&pv.id));
        self.fading = self.fading.take().filter(|pv| unchanged(&pv.id));
        self.versions = versions;
        self.items = loaded.items;
        let keys: HashMap<u64, u64> = self.items.iter().map(|i| (i.id, i.key())).collect();
        self.filled.retain(|(id, key, _)| keys.get(id) == Some(key));
        self.match_reads();
        let locals = &self.locals;
        self.index = Index::new(&self.items, |i| locals[i].map(Date::of));
        #[cfg(windows)]
        self.want_icons();
        self.refilter();
        if first {
            log(&format!(
                "gallery: {} captures in {} ms (listed in {} ms)",
                self.items.len(),
                self.started.elapsed().as_millis(),
                loaded.took.as_millis()
            ));
            let live = self.versions.values().copied().collect();
            let cache = self.cache.clone();
            let _ = std::thread::Builder::new().name("sweep".into()).spawn(move || thumbs::sweep(&cache, live));
        }
        if let Some(id) = self.select.filter(|id| self.index(*id).is_some()) {
            self.select = None;
            self.focus = Some(id);
            self.scroll_to = Some(id);
            self.keyboard = true;
        } else if let Some(id) = fresh {
            // something was just captured: it's what comes into focus
            self.focus = Some(id);
            self.scroll_to = Some(id);
        }
    }

    fn poll(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(l) = self.library.poll() {
            self.set_items(l);
        }
        if let Some(reads) = self.library.poll_reads() {
            self.set_reads(reads);
        }
        #[cfg(windows)]
        self.fill_reads(ctx);
        // every texture this frame may take is made before anything is uploaded: the thumbnails,
        // a screenshot's preview and a playing preview's first frame
        self.textures.reserve(frame, UPLOADS_PER_FRAME + 3);
        let mut uploaded = 0;
        while uploaded < UPLOADS_PER_FRAME {
            let Some(done) = self.pool.poll() else { break };
            match done {
                Done::Thumb { id, key, image, meta } => {
                    if self.versions.get(&id) != Some(&key) { continue; }
                    self.meta.insert(id, meta);
                    match image {
                        Some(image) => {
                            if let Some(tex) = self.textures.upload(&image, true) {
                                self.tex.insert(id, Tex { tex, at: self.now, used: self.frame });
                            }
                            uploaded += 1;
                        }
                        None => {
                            self.failed.insert(id);
                        }
                    }
                }
                Done::Full { id, key, image } => {
                    if let (Some(pv), Some(image)) = (&mut self.preview, image)
                        && pv.id == id
                        && self.versions.get(&id) == Some(&key)
                    {
                        pv.full = self.textures.upload(&image, false);
                        pv.full_at = self.now;
                    }
                }
            }
        }
        // an app's icon, one a frame: they're small, and only the filter shows them
        if let Ok((key, image)) = self.icons_in.1.try_recv() {
            if let Some(tex) = self.textures.upload(&image, true) {
                self.icons.insert(key, tex);
            }
            ctx.request_repaint();
        }
        if uploaded == UPLOADS_PER_FRAME {
            ctx.request_repaint();
        }
        // past midnight "today" and "this week" are other days
        let today = today();
        if today != self.today {
            self.today = today;
            self.refilter();
        }
        self.poll_busy(ctx);
        if cfg!(target_os = "linux") {
            return;
        }
        if let Some(t) = self.copying.take_if(|t| t.is_finished()) {
            match t.join().unwrap_or_else(|_| Err("the copy crashed".into())) {
                Ok(()) => self.say("copied, paste it anywhere", None, false),
                Err(e) => self.say(&format!("couldn't copy: {e}"), None, true),
            }
        } else if self.copying.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if self.pending.due_at().is_some_and(|at| self.now >= at) {
            self.commit(false);
        }
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Reads the icons of the apps whose icons weren't asked for yet, off the UI thread.
    #[cfg(windows)]
    fn want_icons(&mut self) {
        let todo: Vec<(String, String)> = self
            .index
            .apps
            .iter()
            .filter(|a| !self.icons_asked.contains(&a.key))
            .filter_map(|a| Some((a.key.clone(), a.exe.clone()?)))
            .collect();
        if todo.is_empty() {
            return;
        }
        self.icons_asked.extend(todo.iter().map(|(k, _)| k.clone()));
        let (tx, ctx) = (self.icons_in.0.clone(), self.ctx.clone());
        let spawned = std::thread::Builder::new().name("app icons".into()).spawn(move || {
            for (key, exe) in todo {
                let Some(icon) = glint_shell::icon::exe_icon(&exe, ICON_PX) else { continue };
                let size = icon.size as usize;
                if tx.send((key, egui::ColorImage::from_rgba_unmultiplied([size, size], &icon.rgba))).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        if let Err(e) = spawned {
            log(&format!("gallery: can't read app icons: {e}"));
        }
    }

    fn say(&mut self, text: &str, action: Option<(&'static str, Action)>, warn: bool) {
        let action = action.filter(|_| !cfg!(target_os = "linux"));
        self.toast = Some(Toast { text: text.to_string(), action, at: self.now, warn });
    }

    // ---- actions --------------------------------------------------------------------------------

    fn open_item(&mut self, id: u64, background: bool) {
        let Some(item) = self.item(id).cloned() else { return };
        #[cfg(target_os = "linux")]
        if self.is_busy(id) { return; }
        match self.host.open(&item, background && item.kind == Kind::Recording) {
            #[cfg(target_os = "linux")]
            Ok(work) => self.busy.push(Busy { id, work: Some(work) }),
            #[cfg(not(target_os = "linux"))]
            Ok(()) => {}
            Err(e) => self.say(&e, None, true),
        }
    }

    /// Screenshots go on the clipboard as pictures, the rest (or with `file`) as files.
    #[cfg(windows)]
    fn copy(&mut self, id: u64, file: bool) {
        let Some(item) = self.item(id).cloned() else { return };
        if item.kind != Kind::Shot || file {
            match clipboard::copy_files(self.hwnd, std::slice::from_ref(&item.path)) {
                Ok(()) => self.say("copied, paste it anywhere", None, false),
                Err(e) => self.say(&format!("couldn't copy: {e}"), None, true),
            }
            return;
        }
        if self.copying.is_some() {
            return;
        }
        let owner = self.owner().0 as isize;
        self.copying = Some(std::thread::spawn(move || {
            let _com = glint_media::clip::media::Com::init();
            let wic = decode::Decoder::new()?;
            let (px, _) = wic.file(&item.path, |w, h| (w, h))?;
            let alpha = px.alpha();
            clipboard::copy_image(Some(HWND(owner as _)), &px.argb(), px.w, px.h, alpha)
        }));
    }

    #[cfg(target_os = "macos")]
    fn copy(&mut self, id: u64, file: bool) {
        let Some(item) = self.item(id) else { return };
        match glint_shell::macos::media::copy_file(&item.path, item.kind == Kind::Shot && !file) {
            Ok(()) => self.say("copied, paste it anywhere", None, false),
            Err(error) => self.say(&format!("couldn't copy: {error}"), None, true),
        }
    }

    /// Starts copying the text `id` shows, unless work on it runs already.
    fn read_text(&mut self, id: u64) {
        let Some(item) = self.item(id).cloned() else { return };
        if self.is_busy(id) || !self.host.reads_text(&item) {
            return;
        }
        let owner = Handle {
            #[cfg(windows)]
            hwnd: self.owner(),
        };
        match self.host.read_text(&item, owner) {
            Ok(work) => self.busy.push(Busy { id, work: Some(work) }),
            Err(e) => self.say(&e, None, true),
        }
    }

    /// Puts `text` on the clipboard and says `done`.
    fn copy_text(&mut self, text: &str, done: &str) {
        #[cfg(windows)]
        let result = clipboard::copy_text(self.hwnd, text);
        #[cfg(target_os = "macos")]
        let result = glint_shell::macos::media::copy_link(text);
        #[cfg(not(any(windows, target_os = "macos")))]
        let result: Result<(), String> = Err(format!("no clipboard here for {} characters", text.len()));
        match result {
            Ok(()) => self.say(done, None, false),
            Err(e) => self.say(&format!("couldn't copy: {e}"), None, true),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn copy_link(&mut self, url: &str) {
        #[cfg(windows)]
        let result = clipboard::copy_text(self.hwnd, url);
        #[cfg(target_os = "macos")]
        let result = glint_shell::macos::media::copy_link(url);
        match result {
            Ok(()) => self.say("link copied", None, false),
            Err(e) => self.say(&format!("couldn't copy the link: {e}"), None, true),
        }
    }

    /// Follows a press on a tile (`over`, under the pointer): moved past the system's drag
    /// distance, it becomes a drag that starts with the next frame. True while it's a drag, so the
    /// button going up isn't a click.
    #[cfg(not(target_os = "linux"))]
    fn track_press(&mut self, ctx: &egui::Context, over: Option<u64>) -> bool {
        let (pressed, down, at) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos()));
        if pressed {
            let on = |id: u64, at: Pos2| {
                let preview = self.preview.as_ref().filter(|pv| pv.id == id && pv.rect.contains(at)).map(|pv| pv.rect);
                preview.or_else(|| self.drawn.get(&id).copied())
            };
            self.press = match (over, at) {
                (Some(id), Some(at)) if self.menu.is_none() => on(id, at).map(|on| Press { id, at, on, dragged: false }),
                _ => None,
            };
        }
        let Some(press) = &mut self.press else { return false };
        let dragged = press.dragged;
        if !down {
            self.press = None;
            return dragged;
        }
        if let Some(now) = at
            && !dragged
        {
            let moved = (now - press.at) * ctx.pixels_per_point();
            #[cfg(windows)]
            let started = drag::started(moved.x, moved.y, drag::threshold());
            #[cfg(target_os = "macos")]
            let started = moved.length_sq() >= 25.0 && self.ns_view.is_some();
            if started {
                press.dragged = true;
                self.drag = Some(*press);
                // gone at once, not shrinking back: the window holds still while the drag lasts
                self.preview = None;
                self.fading = None;
                self.hover = None;
                ctx.request_repaint();
            }
        }
        self.press.is_some_and(|p| p.dragged)
    }

    /// Drags `press`'s file out of the window (into a chat, a browser, a folder) as a copy, its
    /// thumbnail under the pointer.
    #[cfg(not(target_os = "linux"))]
    fn drag_out(&mut self, ctx: &egui::Context, press: Press) {
        let Some(item) = self.item(press.id).cloned() else { return };
        if !ctx.input(|i| i.pointer.primary_down()) {
            return;
        }
        #[cfg(windows)]
        let result = {
            let image = self.drag_image(&item, press, ctx.pixels_per_point());
            drag::files(self.hwnd, std::slice::from_ref(&item.path), image.as_ref())
        };
        #[cfg(target_os = "macos")]
        let result = self.ns_view.map(|view| {
            let size = press.on.size();
            unsafe { glint_shell::macos::drag_file(view, &item.path, (size.x, size.y)) }
        }).unwrap_or_else(|| Err("no native window for dragging".into()));
        if let Err(e) = result {
            log(&format!("gallery: can't drag {} out: {e}", item.path.display()));
            self.say(&format!("couldn't drag it out: {e}"), None, true);
        }
    }

    /// `item`'s thumbnail at about the size its tile is on screen, held where the press was on it.
    #[cfg(windows)]
    fn drag_image(&self, item: &Item, press: Press, ppp: f32) -> Option<drag::Image> {
        let size = press.on.size() * ppp;
        let fit = (size.x.clamp(1.0, DRAG_IMAGE) as u32, size.y.clamp(1.0, DRAG_IMAGE) as u32);
        let px = thumbs::cached_within(&self.cache, thumb::key(&item.path, item.size, item.modified), fit)?;
        let along = |at: f32, from: f32, len: f32, px: u32| (((at - from) / len.max(1.0)).clamp(0.0, 1.0) * px as f32) as i32;
        let hold = (along(press.at.x, press.on.left(), press.on.width(), px.w), along(press.at.y, press.on.top(), press.on.height(), px.h));
        Some(drag::Image { w: px.w, h: px.h, bgra: px.bgra, hold })
    }

    fn is_busy(&self, id: u64) -> bool {
        self.busy.iter().any(|b| b.id == id)
    }

    /// One of the app's own menu lines.
    fn pick(&mut self, key: u32, id: u64) {
        let Some(item) = self.item(id).cloned() else { return };
        if self.is_busy(id) && !self.host.can_pick_busy(key) {
            return;
        }
        let owner = Handle {
            #[cfg(windows)]
            hwnd: self.owner(),
        };
        match self.host.pick(key, &item, owner) {
            Ok(Some(work)) => self.busy.push(Busy { id, work: Some(work) }),
            Ok(None) => {}
            Err(e) => self.say(&e, None, true),
        }
    }

    fn poll_busy(&mut self, ctx: &egui::Context) {
        if self.busy.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        let mut i = 0;
        while i < self.busy.len() {
            let Some(work) = self.busy[i].work.take_if(|t| t.is_finished()) else {
                i += 1;
                continue;
            };
            self.busy.remove(i);
            match work.join().unwrap_or_else(|_| Err("it crashed".into())) {
                Ok(Note { text, link, copy }) => {
                    let action = match (link, copy) {
                        (Some(url), _) => Some(("open", Action::Link(url))),
                        (None, Some((label, text))) => Some((label, Action::Copy(text, "copied"))),
                        (None, None) => None,
                    };
                    self.say(&text, action, false);
                }
                Err(e) => self.say(&e, None, true),
            }
        }
    }

    fn delete(&mut self, id: u64) {
        let Some(item) = self.item(id).cloned() else { return };
        let at = self.index(id);
        if self.preview.as_ref().is_some_and(|p| p.id == id) {
            self.close_preview();
        }
        self.pending.add(item, self.now);
        self.refilter();
        if self.focus == Some(id) {
            self.focus = at.and_then(|i| self.shown_item(i.min(self.shown.len().saturating_sub(1)))).map(|i| i.id);
        }
        let n = self.pending.len();
        let text = if n == 1 { "deleted".to_string() } else { format!("deleted {n}") };
        self.say(&text, Some(("undo", Action::Undo)), false);
    }

    fn undo(&mut self) {
        let Some(back) = self.pending.undo() else { return };
        self.refilter();
        self.focus = Some(back);
        self.scroll_to = Some(back);
        self.toast = None;
    }

    /// Sends the deletions to the recycle bin once their undo ran out (or all of them, now).
    fn commit(&mut self, all: bool) {
        if !Entry::Delete.available() {
            return;
        }
        let gone = self.pending.due(self.now, all);
        if gone.is_empty() {
            return;
        }
        // gone from the list now, not only once the folder is read again
        let ids: HashSet<u64> = gone.iter().map(|i| i.id).collect();
        let (items, locals) = (std::mem::take(&mut self.items), std::mem::take(&mut self.locals));
        (self.items, self.locals) = items.into_iter().zip(locals).filter(|(i, _)| !ids.contains(&i.id)).unzip();
        self.refilter();
        let paths: Vec<PathBuf> = gone.into_iter().map(|i| i.path).collect();
        let asker = self.library.asker();
        let recycle = move || {
            for p in &paths {
                if let Err(e) = glint_shell::files::trash(p) {
                    log(&format!("gallery: can't delete {}: {e}", p.display()));
                }
            }
            let _ = asker.send(());
        };
        if all {
            recycle();
        } else {
            std::thread::spawn(recycle);
        }
        if matches!(self.toast, Some(Toast { action: Some((_, Action::Undo)), .. })) {
            self.toast = None;
        }
    }

    fn close_preview(&mut self) {
        if let Some(mut pv) = self.preview.take() {
            // shrinks back from wherever it got to
            pv.grow = (self.now, pv.progress(self.now), 0.0);
            pv.closing = true;
            pv.play = None;
            self.fading = Some(pv);
        }
    }

    /// Grows `id`'s tile into its preview.
    fn open_preview(&mut self, ctx: &egui::Context, id: u64, pinned: bool) {
        self.close_preview();
        let Some(item) = self.item(id).cloned() else { return };
        if cfg!(target_os = "linux") && item.kind.moves() { return; }
        let Some(tile) = self.drawn.get(&id).copied() else { return };
        let grow = (self.now, 0.0, 1.0);
        let pv = Preview { id, pinned, tile, rect: tile, full: None, full_at: 0.0, play: None, grow, closing: false };
        self.preview = Some(pv);
        let meta = self.meta.get(&id).copied().unwrap_or_default();
        let target = view::preview_rect(tile, meta, self.panel, ctx.pixels_per_point());
        let ppp = ctx.pixels_per_point();
        let px = ((target.width() * ppp).round() as u32, (target.height() * ppp).round() as u32);
        // without the thumbnail's size yet, the preview's box is all there is to go by
        let px = if meta.width > 0 { (px.0.min(meta.width), px.1.min(meta.height)) } else { px };
        match item.kind {
            Kind::Shot => self.pool.full(id, self.versions[&id], item.path, px),
            Kind::Recording | Kind::Gif => {
                let size = ((px.0 & !1).max(2), (px.1 & !1).max(2));
                let gif = item.kind == Kind::Gif;
                if let Some(pv) = &mut self.preview {
                    pv.play = Some(Playback::start(item.path, gif, size, meta.duration_ms, ctx));
                }
            }
        }
    }

    /// Hover opens and closes previews; scrolling or a menu holds them off.
    fn hover(&mut self, ctx: &egui::Context, at: Option<Pos2>, over: Option<u64>) {
        let scrolling = ctx.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO);
        if self.menu.is_some() {
            return;
        }
        if let Some(pv) = &self.preview {
            let inside = at.is_some_and(|p| pv.rect.expand(6.0).contains(p) || pv.tile.contains(p));
            if !pv.pinned && (!inside || scrolling) {
                self.close_preview();
                self.hover = over.map(|id| (id, self.now));
            }
            return;
        }
        if cfg!(target_os = "linux") && self.keyboard {
            self.hover = None;
            return;
        }
        match (over, self.hover) {
            (None, _) => self.hover = None,
            (Some(id), Some((h, _))) if h != id || scrolling => self.hover = Some((id, self.now)),
            (Some(id), None) => self.hover = Some((id, self.now)),
            (Some(id), Some((_, since))) => {
                let left = HOVER - (self.now - since);
                if left <= 0.0 {
                    self.open_preview(ctx, id, false);
                } else {
                    ctx.request_repaint_after(Duration::from_secs_f64(left));
                }
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let field = search::field_id();
        let typing = ctx.memory(|m| m.has_focus(field));
        let none = Modifiers::NONE;
        let cmd = Modifiers::COMMAND;
        let (esc, find, undo) = ctx.input_mut(|i| {
            (i.consume_key(none, Key::Escape), i.consume_key(cmd, Key::F), !typing && Entry::Delete.available() && i.consume_key(cmd, Key::Z))
        });
        if find {
            ctx.memory_mut(|m| m.request_focus(field));
        }
        if undo {
            self.undo();
        }
        if esc {
            if self.menu.is_some() {
                self.menu = None;
            } else if self.preview.is_some() {
                self.close_preview();
            } else if self.search.popover {
                self.search.popover = false;
            } else if typing && self.search.offers_shown {
                // the offers go until something else is typed
                self.search.hushed = true;
            } else if typing && !self.search.query.is_empty() {
                self.search.query.clear();
                self.refilter();
            } else if self.search.last_chip().is_some() {
                self.remove_last_chip();
            } else if typing {
                ctx.memory_mut(|m| m.surrender_focus(field));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let widget_focused = ctx.memory(|m| m.focused().is_some());
        if typing {
            let offers = if self.search.offers_shown { self.search.offers.len() } else { 0 };
            let (up, down, enter, tab, back) = ctx.input_mut(|i| {
                let step = |i: &mut egui::InputState, k| offers > 0 && i.consume_key(none, k);
                let back = self.search.query.is_empty() && i.consume_key(none, Key::Backspace);
                (step(i, Key::ArrowUp), i.consume_key(none, Key::ArrowDown), i.consume_key(none, Key::Enter), step(i, Key::Tab), back)
            });
            if back {
                self.remove_last_chip();
            }
            if offers > 0 {
                let n = offers as i32;
                let pick = self.search.pick as i32 + i32::from(down) - i32::from(up);
                self.search.pick = pick.rem_euclid(n) as usize;
                if enter || tab {
                    self.pick_offer(self.search.pick);
                }
                return;
            }
            if (down || enter) && !self.shown.is_empty() {
                ctx.memory_mut(|m| m.surrender_focus(field));
                self.focus = self.shown_item(0).map(|i| i.id);
                self.scroll_to = self.focus;
                self.keyboard = true;
            }
            return;
        }
        if widget_focused || self.shown.is_empty() {
            return;
        }
        let copy_text = Entry::CopyText.available() && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::C));
        let (step, home, end, enter, space, delete, copy) = ctx.input_mut(|i| {
            let step = [(Key::ArrowLeft, Step::Left), (Key::ArrowRight, Step::Right), (Key::ArrowUp, Step::Up), (Key::ArrowDown, Step::Down)]
                .into_iter()
                .find(|(k, _)| i.consume_key(none, *k))
                .map(|(_, s)| s);
            (
                step,
                i.consume_key(none, Key::Home),
                i.consume_key(none, Key::End),
                i.consume_key(none, Key::Enter),
                i.consume_key(none, Key::Space),
                Entry::Delete.available() && i.consume_key(none, Key::Delete),
                Entry::Copy.available() && i.events.iter().any(|e| matches!(e, Event::Copy)),
            )
        });
        let current = self.focus.and_then(|id| self.index(id));
        let target = match (step, current) {
            (Some(_), None) => Some(0),
            (Some(s), Some(i)) => Some(self.grid.step(i, s)),
            _ if home => Some(0),
            _ if end => Some(self.shown.len() - 1),
            _ => None,
        };
        if let Some(t) = target {
            let id = self.shown_item(t).map(|i| i.id);
            self.focus = id;
            self.scroll_to = id;
            self.keyboard = true;
            if self.preview.as_ref().is_some_and(|p| p.pinned) && let Some(id) = id {
                // a pinned preview follows the focus, once its tile is drawn there
                self.close_preview();
                self.follow = Some(id);
            }
        }
        let Some(id) = self.focus.filter(|id| self.index(*id).is_some()) else { return };
        if enter {
            self.open_item(id, false);
        }
        if space {
            if self.preview.as_ref().is_some_and(|p| p.id == id) {
                self.close_preview();
            } else {
                self.scroll_to = Some(id);
                self.close_preview();
                self.follow = Some(id);
            }
        }
        if delete {
            self.dispatch(Entry::Delete, id);
        }
        if copy_text {
            self.dispatch(Entry::CopyText, id);
        } else if copy {
            self.dispatch(Entry::Copy, id);
        }
    }

    /// Drops textures far out of view once there are many.
    fn evict(&mut self, visible: usize) {
        let keep = KEEP_TEXTURES.max(visible * 4);
        if self.tex.len() <= keep {
            return;
        }
        let mut by_age: Vec<(u64, u64)> = self.tex.iter().map(|(id, t)| (t.used, *id)).collect();
        by_age.sort_unstable();
        let drop = self.tex.len() - keep * 4 / 5;
        for (used, id) in by_age.into_iter().take(drop) {
            if used + 2 < self.frame {
                self.tex.remove(&id);
            }
        }
    }

    /// Asks for the thumbnails of what's in view first, then a screen above and below.
    fn want(&mut self, order: impl Iterator<Item = usize>) {
        let jobs = order
            .filter_map(|i| self.shown_item(i))
            .filter(|it| !cfg!(target_os = "linux") || !it.kind.moves())
            .filter(|it| !self.tex.contains_key(&it.id) && !self.failed.contains(&it.id))
            .map(|it| Job { id: it.id, key: self.versions[&it.id], path: it.path.clone(), kind: it.kind })
            .collect();
        self.pool.want(jobs);
    }

    /// The gear: the app's settings window forward, or started.
    fn open_settings(&mut self) {
        #[cfg(windows)]
        if let Some(h) = window::find(self.setup.settings) {
            return window::bring_forward(h);
        }
        if let Err(e) = spawn(SETTINGS_ARG, None) {
            self.say(&format!("can't open settings: {e}"), None, true);
        }
    }
}

impl Drop for Gallery {
    fn drop(&mut self) {
        self.commit(true);
        self.saved.store(&self.saved_at);
    }
}

impl eframe::App for Gallery {
    /// Past the window's painted corners is the desktop.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    #[cfg(windows)]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        crate::window::closing();
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(windows)]
        window::shots(&ctx);
        self.now = ctx.input(|i| i.time);
        self.frame += 1;
        let light = ctx.system_theme() == Some(egui::Theme::Light);
        let p = widgets::palette(light, self.setup.accent);
        if self.light != Some(light) {
            self.light = Some(light);
            crate::theme::visuals(&ctx, &p, light);
        }
        ctx.input(|i| {
            if i.pointer.any_pressed() || (cfg!(target_os = "linux") && i.pointer.delta() != egui::Vec2::ZERO) {
                self.keyboard = false;
            } else if (cfg!(target_os = "linux") && i.key_pressed(Key::Escape))
                || [Key::Tab, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown].into_iter().any(|k| i.key_pressed(k))
            {
                self.keyboard = true;
            }
        });
        #[cfg(windows)]
        if let Some(r) = self.hwnd.and_then(window::placement) {
            self.saved.rect = Some(r);
        }
        #[cfg(target_os = "linux")]
        ctx.input(|i| {
            let viewport = i.viewport();
            if viewport.maximized == Some(true) || viewport.minimized == Some(true) || viewport.fullscreen == Some(true) {
                return;
            }
            let size = i.viewport_rect().size();
            // Wayland exposes the client size but not the window position.
            self.saved.size = Some(size.into());
            self.saved.rect = viewport.outer_rect.map(|r| [r.left() as i32, r.top() as i32, size.x as i32, size.y as i32]);
        });
        #[cfg(target_os = "macos")]
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
            self.saved.rect = Some([rect.left() as i32, rect.top() as i32, rect.width() as i32, rect.height() as i32]);
        }
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        if focused && !self.focused {
            self.library.refresh();
            self.host.refocus();
            self.host.finding().store(&self.finding);
            #[cfg(windows)]
            {
                self.feed_due = true;
            }
        }
        self.focused = focused;
        self.poll(&ctx, frame);
        #[cfg(not(target_os = "linux"))]
        if let Some(press) = self.drag.take() {
            self.drag_out(&ctx, press);
        }
        if self.menu.is_none() {
            self.keys(&ctx);
        } else if cfg!(target_os = "linux") {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.menu = None;
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
                && let Some(menu) = self.menu.take()
            {
                self.dispatch(Entry::Open, menu.id);
            }
        }

        let look = Look { p, keyboard: self.keyboard };
        let radius = window_radius(&ctx);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, radius, p.side);
        #[cfg(windows)]
        let top = {
            let active = widgets::anim(ui, Id::unique("gallery-active"), focused, 0.15);
            let bar = Rect::from_min_size(full.min, vec2(full.width(), BAR_H));
            match widgets::title_bar(ui, &look, bar, self.setup.app, "gallery", active, radius) {
                TitleAction::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                TitleAction::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                TitleAction::None => {}
            }
            bar.bottom()
        };
        #[cfg(not(windows))]
        let top = full.top();
        let tools = Rect::from_min_size(pos2(full.left(), top), vec2(full.width(), TOOL_H));
        self.toolbar(ui, &look, tools);
        let panel = Rect::from_min_max(pos2(full.left(), tools.bottom()), full.max);
        ui.painter().rect_filled(panel, panel_corners(&ctx), p.surf);
        self.panel = panel;
        let mut grid_ui = ui.new_child(UiBuilder::new().max_rect(panel));
        self.grid_view(&mut grid_ui, &look);
        #[cfg(windows)]
        window::border(ui, full, p.line2);
        self.draw_previews(&ctx, &look);
        self.draw_offers(&ctx, &look);
        self.draw_popover(&ctx, &look);
        self.menu_popup(&ctx, &look);
        self.show_toast(&ctx, &look);
    }
}

/// The grid panel's corners: rounded where it meets the bars, and as the window's own below.
pub(super) fn panel_corners(ctx: &egui::Context) -> egui::CornerRadius {
    let radius = window_radius(ctx);
    egui::CornerRadius { nw: 8, ne: 8, sw: radius, se: radius }
}

fn window_radius(_ctx: &egui::Context) -> u8 {
    #[cfg(windows)]
    return window::radius(_ctx);
    #[cfg(not(windows))]
    return 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_state_tolerates_missing_fields() {
        let s: Saved = serde_json::from_str(r#"{"rect":[1,2,3,4]}"#).unwrap();
        assert_eq!(s, Saved { rect: Some([1, 2, 3, 4]), ..Default::default() });
        let s: Saved = serde_json::from_str(r#"{"tile":300,"old":true}"#).unwrap();
        assert_eq!(s.tile, Some(300.0));
    }

    #[test]
    fn one_undo_brings_back_every_deletion_until_the_last_ones_time_runs_out() {
        let files = ["a.png", "b.png", "c.png"].map(|n| gallery::OnDisk { path: PathBuf::from(format!(r"C:\caps\{n}")), size: 1, modified: 0 });
        let source = gallery::Source { maker: Maker::Glint, history: PathBuf::new(), root: PathBuf::from(r"C:\caps"), depth: 1, app_folder: None, accent: [0; 3] };
        let items = gallery::collect(vec![gallery::Shelf { source: &source, history: Vec::new(), found: files.to_vec() }], |_| None);
        let (a, b, c) = (items[0].clone(), items[1].clone(), items[2].clone());
        let mut d = Deletions::default();
        assert_eq!((d.due_at(), d.undo()), (None, None));
        d.add(a.clone(), 10.0);
        d.add(b.clone(), 14.0);
        assert!(d.holds(a.id) && d.holds(b.id) && !d.holds(c.id));
        // a's own six seconds are up, but the toast says "deleted 2" and undo still covers it
        assert_eq!(d.due_at(), Some(14.0 + UNDO));
        assert!(d.due(16.5, false).is_empty());
        assert_eq!(d.undo(), Some(b.id));
        assert!(d.is_empty() && d.due(100.0, false).is_empty());
        d.add(c.clone(), 30.0);
        // hovering the toast keeps it undoable
        d.hold(35.8);
        assert!(d.due(36.2, false).is_empty());
        assert_eq!(d.due(36.3, false), [c]);
        assert!(d.is_empty());
        // closing the window sends what's left at once
        d.add(a.clone(), 50.0);
        assert_eq!(d.due(50.1, true), [a]);
        assert_eq!(d.len(), 0);
    }
}
