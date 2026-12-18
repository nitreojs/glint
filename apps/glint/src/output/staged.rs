use std::fs;
use std::io;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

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
    #[cfg(target_os = "linux")]
    {
        let mut file = create_staged_file(capture.staged())
            .map_err(|error| format!("couldn't write {}: {error}", capture.dest.display()))?;
        file.write_all(bytes)
            .map_err(|error| format!("couldn't write {}: {error}", capture.dest.display()))?;
    }
    #[cfg(not(target_os = "linux"))]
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
        #[cfg(target_os = "linux")]
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).map_err(|error| {
            format!(
                "couldn't secure staging directory {}: {error}",
                temp.path().display()
            )
        })?;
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
        let Self {
            temp,
            dest: default_dest,
            kind,
        } = self;
        let (path, size) = publish_noclobber(temp, staged, dest.unwrap_or(default_dest))?;
        remember(kind, &path, size, source, duration);
        Ok((path, size))
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn create_staged_file(path: PathBuf) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

fn publish_noclobber(
    temp: TempDir,
    staged: PathBuf,
    dest: PathBuf,
) -> Result<(PathBuf, u64), String> {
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
        return Err(format!(
            "couldn't create {}: {error}\nthe capture is at {}",
            parent.display(),
            preserved.display()
        ));
    }
    // Sample normal creation permissions without changing the process-wide umask.
    #[cfg(target_os = "linux")]
    if let Err(error) = fs::File::create_new(temp.path().join("publish-mode"))
        .and_then(|probe| probe.metadata())
        .and_then(|meta| fs::set_permissions(&staged, meta.permissions()))
    {
        let _ = temp.keep();
        return Err(format!("couldn't set capture permissions: {error}\nthe capture is at {}", staged.display()));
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

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn no_clobber_publish_keeps_existing_capture_and_uses_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("shot.png");
        fs::write(&dest, b"existing").unwrap();

        let capture = StagedCapture::new(dest.clone(), Kind::Shot).unwrap();
        let staged = capture.staged();
        fs::write(&staged, b"new capture").unwrap();
        let (saved, size) = publish_noclobber(capture.temp, staged, dest).unwrap();

        assert_eq!(saved.file_name().unwrap(), "shot_2.png");
        assert_eq!(size, 11);
        assert_eq!(fs::read(dir.path().join("shot.png")).unwrap(), b"existing");
        assert_eq!(fs::read(saved).unwrap(), b"new capture");
    }

    #[test]
    fn staging_is_private_and_publication_respects_umask() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("shot.png");
        let capture = StagedCapture::new(dest.clone(), Kind::Shot).unwrap();
        let staged = capture.staged();

        assert_eq!(
            fs::metadata(capture.temp.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let mut file = create_staged_file(staged.clone()).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        file.write_all(b"private capture").unwrap();
        drop(file);
        let (saved, _) = publish_noclobber(capture.temp, staged, dest).unwrap();

        assert_eq!(
            fs::metadata(saved).unwrap().permissions().mode() & 0o777,
            fs::File::create(dir.path().join("normal")).unwrap().metadata().unwrap().permissions().mode() & 0o777
        );
    }
}
