use std::fs;
use std::path::{Path, PathBuf};

use glint_core::config::{Config, ShotFormat};
use glint_core::history::{self, Entry, Kind};
use glint_core::log::log;
use glint_core::naming::{self, Naming, Source, Subject};
use glint_shell::time::date_time;

use crate::platform::Clipboard;

#[cfg(target_os = "macos")]
pub(crate) mod staged;

pub(crate) trait ScreenshotImage {
    fn encode(&self, format: ShotFormat, quality: u32) -> Result<Vec<u8>, String>;
}

pub(crate) struct ShotActions {
    pub copy: bool,
    pub save: bool,
}

impl ShotActions {
    pub fn from_settings(cfg: &Config, upload: bool) -> Self {
        Self {
            copy: cfg.screenshot_copy || !(cfg.screenshot_save || upload),
            save: cfg.screenshot_save,
        }
    }
}

pub(crate) struct Delivered {
    pub copied: bool,
    pub saved: Option<(PathBuf, u64)>,
}

pub(crate) type UploadScreenshot<'a> = &'a dyn Fn(Option<PathBuf>, String, Vec<u8>) -> Result<(), String>;

/// Copies, saves and / or uploads a finished screenshot as the editor or settings say.
pub(crate) fn deliver<I: ScreenshotImage>(
    image: &I,
    clipboard: &impl Clipboard<I>,
    cfg: &Config,
    save: impl FnOnce(&[u8], &str) -> Result<(PathBuf, u64), String>,
    subject: Subject<'_>,
    actions: ShotActions,
    upload: Option<UploadScreenshot<'_>>,
) -> Result<Delivered, String> {
    let mut errors = Vec::new();
    if actions.copy
        && let Err(error) = clipboard.copy_image(image)
    {
        errors.push(format!("couldn't copy: {error}"));
    }

    let mut saved = None;
    if actions.save || upload.is_some() {
        let ext = match cfg.screenshot_format {
            ShotFormat::Png => "png",
            ShotFormat::Jpg => "jpg",
        };
        match image.encode(cfg.screenshot_format, cfg.screenshot_quality) {
            Ok(bytes) => {
                if actions.save {
                    match save(&bytes, ext) {
                        Ok(file) => saved = Some(file),
                        Err(error) => errors.push(error),
                    }
                }
                if let Some(upload) = upload {
                    let (path, name) = match &saved {
                        Some((path, _)) => (Some(path.clone()), path.file_name().unwrap_or_default().to_string_lossy().into_owned()),
                        None => (None, file_name(cfg, Kind::Shot, subject, ext)),
                    };
                    if let Err(error) = upload(path, name, bytes) {
                        errors.push(format!("couldn't upload: {error}"));
                    }
                }
            }
            Err(error) => errors.push(format!("couldn't encode: {error}")),
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(Delivered { copied: actions.copy, saved })
}

#[cfg_attr(target_os = "macos", expect(dead_code, reason = "macOS stages screenshots before publishing them"))]
pub(crate) fn save_shot(
    bytes: &[u8],
    cfg: &Config,
    folder: impl FnOnce() -> PathBuf,
    subject: Subject<'_>,
    ext: &str,
) -> Result<(PathBuf, u64), String> {
    let path = unique_path(folder, cfg, Kind::Shot, subject, ext);
    fs::write(&path, bytes).map_err(|error| format!("couldn't save: {}: {error}", path.display()))?;
    let size = bytes.len() as u64;
    remember(Kind::Shot, &path, size, subject.source(), None);
    #[cfg(windows)]
    find_text(&path, cfg);
    Ok((path, size))
}

/// Reads the text in the screenshot just saved into the index, in the background.
#[cfg(windows)]
fn find_text(path: &Path, cfg: &Config) {
    use std::sync::atomic::{AtomicBool, Ordering};

    use glint_core::gallery::text::Store;
    use glint_shell::indexing;
    use glint_shell::ocr::Error;

    static NO_LANGUAGE: AtomicBool = AtomicBool::new(false);

    if !cfg.find_text || !indexing::indexable(path) {
        return;
    }
    let path = path.to_path_buf();
    let spawned = std::thread::Builder::new().name("find-text".into()).spawn(move || {
        let wanted = || Config::load().is_ok_and(|cfg| cfg.find_text);
        match indexing::index(&Store::glint(), &path, wanted) {
            Ok(()) => {}
            Err(Error::NoLanguage) => {
                if !NO_LANGUAGE.swap(true, Ordering::Relaxed) {
                    log(&format!("find text: {}", Error::NoLanguage.message()));
                }
            }
            Err(error) => log(&format!("find text: {}: {}", path.display(), error.message())),
        }
    });
    if let Err(error) = spawned {
        log(&format!("find text: {error}"));
    }
}

/// The capture's file name for the settings' pattern, without its folders.
fn file_name(cfg: &Config, kind: Kind, subject: Subject, ext: &str) -> String {
    let (date, time) = date_time();
    let path = naming::GLINT.expand(&cfg.file_name, &Naming { date: &date, time: &time, kind, subject });
    format!("{}.{ext}", path.file_name().unwrap_or_default().to_string_lossy())
}

/// A new file in the output folder named by the settings' pattern, never overwriting; the
/// folders the pattern makes are created.
pub(crate) fn unique_path(folder: impl FnOnce() -> PathBuf, cfg: &Config, kind: Kind, subject: Subject<'_>, ext: &str) -> PathBuf {
    let (date, time) = date_time();
    let named = naming::GLINT.expand(&cfg.file_name, &Naming { date: &date, time: &time, kind, subject });
    let path = folder().join(format!("{}.{ext}", named.display()));
    if let Some(dir) = path.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        log(&format!("can't create {}: {e}", dir.display()));
    }
    unused(path)
}

/// `path`, or `name_2.ext`, `name_3.ext`… next to it if it's taken.
pub(crate) fn unused(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    (2..).map(|n| dir.join(format!("{stem}_{n}{ext}"))).find(|p| !p.exists()).expect("some number is free")
}

pub(crate) fn remember(kind: Kind, path: &Path, size: u64, source: Option<&Source>, duration: Option<u32>) {
    history::add(Entry::new(kind, Some(path), size).with_source(source).with_duration(duration));
}
