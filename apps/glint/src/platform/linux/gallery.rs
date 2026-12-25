use std::path::{Path, PathBuf};
use std::process::Command;

use glint_core::config::Config;
use glint_core::gallery::{Item, Kind};
use glint_ui::gallery::{self, Finding, Host, Note, Setup, Work};

pub fn run(select: Option<PathBuf>) {
    let config = Config::load().unwrap_or_default();
    let accent = config.accent_rgb();
    let setup = Setup { app: "glint", accent, settings: crate::launch::SETTINGS_TITLE, empty: "no screenshots or recordings yet" };
    let select = select.and_then(|path| selection(path, &crate::platform::linux::output_dir(&config)));
    if let Err(error) = gallery::try_run(setup, Glint, select) {
        let message = format!("glint: can't open the gallery: {error}");
        eprintln!("{message}");
        glint_core::log::log(&message);
        std::process::exit(1);
    }
}

fn selection(path: PathBuf, root: &Path) -> Option<PathBuf> {
    let path = std::path::absolute(path).ok()?;
    let mut clean = PathBuf::new();
    let mut crossed_link = false;
    for component in path.components() {
        if component == std::path::Component::ParentDir {
            if clean.is_symlink() {
                clean = clean.canonicalize().ok()?;
                crossed_link = true;
            }
            clean.pop();
        } else {
            clean.push(component);
        }
    }
    // Crossing a link can lose the root alias that read_dir uses for item IDs.
    if crossed_link
        && let Ok(physical) = root.canonicalize()
        && let Ok(relative) = clean.strip_prefix(physical)
    {
        return Some(std::path::absolute(root).ok()?.join(relative));
    }
    Some(clean)
}

#[test]
fn selection_matches_relative_output_and_history_once() {
    use glint_core::gallery::{Maker, Source, path_id};
    use glint_core::history::{self, Entry, Kind};

    let dir = tempfile::tempdir_in(".").unwrap();
    let root = Path::new(dir.path().file_name().unwrap()).join("shots");
    std::fs::create_dir(dir.path().join("glint")).unwrap();
    std::fs::write(dir.path().join("glint/config.toml"), format!("output_dir = '{}'", root.display())).unwrap();
    let source = Source::read(Maker::Glint, dir.path(), || unreachable!());
    std::fs::create_dir(&root).unwrap();
    let shot = root.join("Shot.png");
    std::fs::write(&shot, []).unwrap();
    history::add_to(&source.history, Entry::new(Kind::Shot, Some(&shot), 0));
    let items = gallery::list(&[source]);
    assert_eq!(items.len(), 1);
    for path in [shot.clone(), std::path::absolute(&shot).unwrap()] {
        assert_eq!(items[0].id, path_id(&selection(path, &root).unwrap()));
    }
}

#[test]
fn selection_keeps_aliased_root_when_parent_crosses_a_link() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    use glint_core::gallery::{Maker, Source, path_id};

    let dir = tempfile::tempdir().unwrap();
    let alias = dir.path().join("alias");
    std::fs::create_dir_all(dir.path().join("real/nested/sub")).unwrap();
    symlink("real", &alias).unwrap();
    symlink("nested/sub", alias.join("link")).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"Shot-\xff.png");
    std::fs::write(alias.join("nested").join(name), []).unwrap();
    let source = Source::read(Maker::Glint, dir.path(), || alias.clone());
    let items = gallery::list(&[source]);
    let selected = selection(alias.join("link/..").join(name), &alias).unwrap();
    assert_eq!(selected, alias.join("nested").join(name));
    assert_eq!(items[0].id, path_id(&selected));
}

#[test]
fn selection_resolves_parent_components() {
    let dir = tempfile::tempdir().unwrap();
    let shot = dir.path().join("shot.png");
    std::fs::write(&shot, []).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    assert_eq!(selection(dir.path().join("sub/../shot.png"), dir.path()), Some(shot));
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
    assert_eq!(selection(alias.join("sub/../shot.png"), &alias), Some(alias.join("shot.png")));
}

struct Glint;

impl Host for Glint {
    fn finding(&self) -> Finding {
        Finding::Off
    }

    fn open(&mut self, item: &Item, _: bool) -> Result<Work, String> {
        let path = item.path.clone();
        std::thread::Builder::new().spawn(move || {
            let media = open(&path, Command::new("gio"))?;
            Ok(Note { text: format!("opened {media}"), link: None, copy: None })
        }).map_err(|error| error.to_string())
    }
}

fn open(path: &Path, mut command: Command) -> Result<&'static str, String> {
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let recording = Kind::of(&path) == Some(Kind::Recording);
    let media = if recording { "recording" } else { "screenshot" };
    if !path.is_file() {
        return Err(format!("{media} no longer available"));
    }
    if recording {
        if !glint_core::record::mp4::has_media(&path) {
            return Err("expected an mp4 recording".into());
        }
    } else {
        let reader = std::fs::File::open(&path)
            .and_then(|file| image::ImageReader::new(std::io::BufReader::new(file)).with_guessed_format())
            .map_err(|error| format!("can't read screenshot: {error}"))?;
        if !matches!(reader.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
            return Err("expected a png or jpeg".into());
        }
    }
    let status = command.arg("open").arg(path).status().map_err(|error| format!("can't run gio: {error}"))?;
    if !status.success() {
        return Err(format!("can't open {media}: {status}"));
    }
    Ok(media)
}

#[test]
fn opens_recordings_and_reports_opener_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my clip.MP4");
    // Movie header with a 1000 Hz timescale and a two-second duration.
    let movie = b"\0\0\0\x14ftypisom\0\0\0\0mp42\
                  \0\0\0\x24moov\0\0\0\x1cmvhd\
                  \0\0\0\0\0\0\0\0\0\0\0\0\0\0\x03\xe8\0\0\x07\xd0";
    std::fs::write(&path, movie).unwrap();
    assert!(open(&path, Command::new("true")).is_err());
    let mut data = movie.to_vec();
    data.extend_from_slice(b"\0\0\0\x08mdat");
    std::fs::write(&path, &data).unwrap();
    assert!(open(&path, Command::new("true")).is_err());
    data.extend_from_slice(b"\0\0\0\x09mdatx");
    std::fs::write(&path, &data).unwrap();
    let mut check = Command::new("sh");
    check.args(["-c", r#"test "$#" = 2 && test "$1" = open && test "$2" = "$0""#]).arg(&path);
    assert_eq!(open(&path, check).unwrap(), "recording");
    assert!(open(&path, Command::new("false")).unwrap_err().starts_with("can't open recording:"));
    // Fragmented files can have zero duration in the movie header.
    data[movie.len() - 4..movie.len()].fill(0);
    std::fs::write(&path, data).unwrap();
    assert_eq!(open(&path, Command::new("true")).unwrap(), "recording");
}

#[test]
fn rejects_missing_and_disguised_recordings_before_launch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.mp4");
    assert_eq!(open(&path, Command::new("true")).unwrap_err(), "recording no longer available");
    image::RgbImage::new(1, 1).save_with_format(&path, image::ImageFormat::Png).unwrap();
    assert_eq!(open(&path, Command::new("true")).unwrap_err(), "expected an mp4 recording");
    std::fs::write(&path, b"\0\0\0\x14ftypisom").unwrap();
    assert_eq!(open(&path, Command::new("true")).unwrap_err(), "expected an mp4 recording");
}

#[test]
fn rejects_missing_or_disguised_files_and_reports_opener_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shot.png");
    assert!(open(&path, Command::new("true")).is_err());
    std::fs::write(&path, b"not an image").unwrap();
    assert!(open(&path, Command::new("true")).is_err());
    image::RgbImage::new(1, 1).save(&path).unwrap();
    assert!(open(&path, Command::new("false")).is_err());
    open(&path, Command::new("true")).unwrap();
}
