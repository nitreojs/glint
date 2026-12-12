use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;

use super::*;

#[test]
fn save_as_protects_every_source_and_its_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.mp4");
    let second = dir.path().join("second.mp4");
    let alias = dir.path().join("alias.mp4");
    for path in [&first, &second] {
        fs::write(path, "source").unwrap();
    }
    symlink(&second, &alias).unwrap();

    let mut app = ClipApp::new(
        None,
        1,
        AfterTrim::KeepBoth,
        String::new(),
        Saved::default(),
        [0; 3],
    );
    app.path = first.clone();
    app.protect_project_media(std::iter::once(closing::media_id(&second)));

    assert!(app.project_source(&first));
    assert!(app.project_source(&second));
    assert!(app.project_source(&alias));
    assert!(!app.project_source(&dir.path().join("export.mp4")));
}

#[test]
fn export_names_preserve_native_filename_bytes() {
    let path = Path::new(std::ffi::OsStr::from_bytes(b"clip\xff.mov"));

    let suggested = suggested_export(path, "_edit.mp4");

    assert_eq!(suggested.as_os_str().as_bytes(), b"clip\xff_edit.mp4");
}

#[test]
fn a_dangling_symlink_does_not_repeat_the_same_export_name() {
    let dir = tempfile::tempdir().unwrap();
    let suggested = dir.path().join("clip_trim.mp4");
    let staged = dir.path().join("staged.mp4");
    symlink(dir.path().join("missing.mp4"), &suggested).unwrap();
    fs::write(&staged, "export").unwrap();

    let saved = publish_export(&staged, suggested.clone()).unwrap();

    assert_eq!(saved, dir.path().join("clip_trim_2.mp4"));
    assert_eq!(fs::read_to_string(saved).unwrap(), "export");
    assert!(fs::symlink_metadata(suggested).unwrap().is_symlink());
}

#[test]
fn failed_staging_after_a_successful_trim_keeps_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.mp4");
    let previous = dir.path().join("trimmed.mp4");
    fs::write(&original, "original").unwrap();
    fs::write(&previous, "trimmed").unwrap();

    let file = Opened {
        path: original.clone(),
        info: Ok(Info {
            duration: 2 * math::SECOND,
            size: (1280, 720),
            fps: 30.0,
            codec: None,
            tracks: Vec::new(),
            clicks: None,
            keys: None,
            snap: None,
        }),
        index: None,
    };
    let mut app = ClipApp::new(
        Some(file),
        1,
        AfterTrim::Ask,
        String::new(),
        Saved::default(),
        [0; 3],
    );
    app.edit.range.end = math::SECOND;
    app.remember_trim(&previous, app.edit.clone());

    app.export(Some(original.join("retry.mp4")), Then::Nothing);

    assert!(matches!(
        &app.toast,
        Some(Toast { note: Note::Failed(error), .. }) if error.starts_with("couldn't stage ")
    ));
    assert!(app.task.is_none());

    app.request_close(&egui::Context::default());

    assert!(app.closing && app.confirm_cleanup.is_none());
    assert_eq!(fs::read_to_string(original).unwrap(), "original");
    assert_eq!(fs::read_to_string(previous).unwrap(), "trimmed");
}
