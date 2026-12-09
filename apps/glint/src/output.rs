use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use glint_core::config::{Config, ShotFormat};
use glint_core::history::{self, Entry, Kind};
use glint_core::naming::{GLINT, Naming, Source, Subject};
use glint_shell::time::date_time;
use tempfile::{TempDir, TempPath};

use crate::platform::Clipboard;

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

pub(crate) fn deliver<I: ScreenshotImage>(
    image: &I,
    clipboard: &impl Clipboard<I>,
    cfg: &Config,
    folder: &Path,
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
        let name = capture_name(cfg, Kind::Shot, subject, ext);
        match image.encode(cfg.screenshot_format, cfg.screenshot_quality) {
            Ok(bytes) => {
                if actions.save {
                    let result = StagedCapture::new(folder.join(&name), Kind::Shot).and_then(|capture| {
                        fs::write(capture.staged(), &bytes)
                            .map_err(|error| format!("couldn't write {}: {error}", capture.dest.display()))?;
                        capture.publish(subject.source(), None)
                    });
                    match result {
                        Ok(file) => saved = Some(file),
                        Err(error) => errors.push(error),
                    }
                }
                if let Some(upload) = upload {
                    let path = saved.as_ref().map(|(path, _)| path);
                    let name = path
                        .map_or(name.as_path(), PathBuf::as_path)
                        .file_name()
                        .unwrap_or_default();
                    if let Err(error) = upload(path.cloned(), name.to_string_lossy().into_owned(), bytes) {
                        errors.push(format!("couldn't upload: {error}"));
                    }
                }
            }
            Err(error) => errors.push(format!("couldn't encode: {error}")),
        }
    }

    if errors.is_empty() {
        Ok(Delivered {
            copied: actions.copy,
            saved,
        })
    } else {
        Err(errors.join("\n"))
    }
}

pub(crate) fn capture_name(cfg: &Config, kind: Kind, subject: Subject<'_>, ext: &str) -> PathBuf {
    let (date, time) = date_time();
    let name = GLINT.expand(
        &cfg.file_name,
        &Naming {
            date: &date,
            time: &time,
            kind,
            subject,
        },
    );
    let mut name = name.into_os_string();
    name.push(".");
    name.push(ext);
    PathBuf::from(name)
}

fn capture_names(path: PathBuf) -> impl Iterator<Item = PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_owned();
    let ext = path.extension().map(ToOwned::to_owned);
    std::iter::once(path.clone()).chain((2..).map(move |suffix| {
        let mut name = stem.clone();
        name.push(format!("_{suffix}"));
        if let Some(ext) = &ext {
            name.push(".");
            name.push(ext);
        }
        path.with_file_name(name)
    }))
}

#[cfg(windows)]
pub(crate) fn unused(path: PathBuf) -> PathBuf {
    capture_names(path)
        .find(|path| !path.exists())
        .expect("some number is free")
}

pub(crate) fn remember(kind: Kind, path: &Path, size: u64, source: Option<&Source>, duration: Option<u32>) {
    history::add(
        Entry::new(kind, Some(path), size)
            .with_source(source)
            .with_duration(duration),
    );
}

pub(crate) struct StagedCapture {
    temp: TempDir,
    dest: PathBuf,
    kind: Kind,
}

impl StagedCapture {
    pub fn new(dest: PathBuf, kind: Kind) -> Result<Self, String> {
        let parent = dest
            .parent()
            .ok_or_else(|| format!("invalid output path {}", dest.display()))?;
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        let temp = tempfile::Builder::new()
            .prefix(".glint-")
            .tempdir_in(parent)
            .map_err(|error| format!("couldn't stage {}: {error}", dest.display()))?;
        Ok(Self { temp, dest, kind })
    }

    pub fn staged(&self) -> PathBuf {
        self.temp
            .path()
            .join("capture")
            .with_extension(self.dest.extension().unwrap_or_default())
    }

    pub fn publish(self, source: Option<&Source>, duration: Option<u32>) -> Result<(PathBuf, u64), String> {
        let staged = self.staged();
        let size = fs::metadata(&staged)
            .map_err(|error| format!("couldn't read the capture: {error}"))?
            .len();
        if size == 0 {
            return Err("the capture is empty".into());
        }
        let mut file = TempPath::try_from_path(&staged).map_err(|error| error.to_string())?;
        for path in capture_names(self.dest) {
            match file.persist_noclobber(&path) {
                Ok(()) => {
                    remember(self.kind, &path, size, source, duration);
                    return Ok((path, size));
                }
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => file = error.path,
                Err(mut error) => {
                    error.path.disable_cleanup(true);
                    let folder = self.temp.keep();
                    let preserved = folder.join(staged.file_name().unwrap_or_default());
                    return Err(format!(
                        "couldn't save {}: {}\nthe capture is at {}",
                        path.display(),
                        error.error,
                        preserved.display()
                    ));
                }
            }
        }
        Err("couldn't name the capture".into())
    }
}
