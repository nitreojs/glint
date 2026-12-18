use std::fs;
use std::io;
use std::path::PathBuf;

use glint_core::config::Config;
use glint_core::history::Kind;
use glint_core::naming::{GLINT, Naming, Source, Subject};
use glint_shell::time::date_time;
use tempfile::{TempDir, TempPath};

use super::remember;

pub(crate) fn save_shot(
    bytes: &[u8],
    cfg: &Config,
    folder: PathBuf,
    subject: Subject<'_>,
    ext: &str,
) -> Result<(PathBuf, u64), String> {
    let capture = StagedCapture::new(folder.join(capture_name(&cfg.file_name, Kind::Shot, subject, ext)), Kind::Shot)?;
    fs::write(capture.staged(), bytes)
        .map_err(|error| format!("couldn't write {}: {error}", capture.dest.display()))?;
    capture.publish(subject.source(), None)
}

pub(crate) fn capture_name(pattern: &str, kind: Kind, subject: Subject<'_>, ext: &str) -> PathBuf {
    let (date, time) = date_time();
    let name = GLINT.expand(
        pattern,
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

pub(crate) fn capture_names(path: PathBuf) -> impl Iterator<Item = PathBuf> {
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
        self.publish_as(None, source, duration)
    }

    pub fn publish_as(self, dest: Option<PathBuf>, source: Option<&Source>, duration: Option<u32>) -> Result<(PathBuf, u64), String> {
        let staged = self.staged();
        let Self { temp, dest: default_dest, kind } = self;
        let (path, size) = publish_noclobber(temp, staged, dest.unwrap_or(default_dest))?;
        remember(kind, &path, size, source, duration);
        Ok((path, size))
    }
}

fn publish_noclobber(temp: TempDir, staged: PathBuf, dest: PathBuf) -> Result<(PathBuf, u64), String> {
    let size = fs::metadata(&staged)
        .map_err(|error| format!("couldn't read the capture: {error}"))?
        .len();
    if size == 0 {
        return Err("the capture is empty".into());
    }
    if let Some(parent) = dest.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        let folder = temp.keep();
        let preserved = folder.join(staged.file_name().unwrap_or_default());
        return Err(format!("couldn't create {}: {error}\nthe capture is at {}", parent.display(), preserved.display()));
    }
    let mut file = TempPath::try_from_path(&staged).map_err(|error| error.to_string())?;
    for path in capture_names(dest) {
        match file.persist_noclobber(&path) {
            Ok(()) => return Ok((path, size)),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => file = error.path,
            Err(mut error) => {
                error.path.disable_cleanup(true);
                let folder = temp.keep();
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
