use std::path::{Path, PathBuf};
use std::process::Command;

use glint_core::config::Config;
use glint_core::gallery::Item;
use glint_ui::gallery::{self, Finding, Host, Note, Setup, Work};

pub fn run(select: Option<PathBuf>) {
    let config = Config::load().unwrap_or_default();
    let accent = config.accent_rgb();
    let setup = Setup { app: "glint", accent, settings: crate::launch::SETTINGS_TITLE, empty: "no screenshots yet" };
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
            open(&path, Command::new("gio"))?;
            Ok(Note { text: "opened screenshot".into(), link: None, copy: None })
        }).map_err(|error| error.to_string())
    }
}

fn open(path: &Path, mut command: Command) -> Result<(), String> {
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    if !path.is_file() {
        return Err("screenshot no longer available".into());
    }
    let reader = std::fs::File::open(&path)
        .and_then(|file| image::ImageReader::new(std::io::BufReader::new(file)).with_guessed_format())
        .map_err(|error| format!("can't read screenshot: {error}"))?;
    if !matches!(reader.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
        return Err("expected a png or jpeg".into());
    }
    let status = command.arg("open").arg(path).status().map_err(|error| format!("can't run gio: {error}"))?;
    if !status.success() {
        return Err(format!("can't open screenshot: {status}"));
    }
    Ok(())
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
