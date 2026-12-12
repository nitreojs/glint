use std::fs;

use glint_core::clip::edit::Edit;
use glint_core::clip::info::Info;
use glint_core::clip::math::SECOND;
use glint_core::clip::project::ClipId;
use glint_core::config::AfterTrim;

use super::*;
use crate::clip::Saved;

struct Files(PathBuf);

impl Files {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("glint-project-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        #[cfg(target_os = "macos")]
        let dir = dir.canonicalize().unwrap();

        Self(dir)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn app(opened: Opened) -> ClipApp {
    let mut app = ClipApp::new(
        Some(opened),
        50,
        AfterTrim::Ask,
        String::new(),
        Saved::default(),
        [0; 3],
    );
    app.strip_single = true;
    app.ensure_project();

    app
}

#[test]
fn rejects_device_remote_and_non_media_references() {
    for path in [
        r"\\server\share\file.mp4",
        r"\\?\UNC\server\share\file.mp4",
        r"\\.\PhysicalDrive0.mp4",
        r"C:\clips\..\elsewhere.mp4",
        r"C:\clips\file:payload.mp4",
        r"C:\clips\NUL.mp4",
        r"C:\clips\com1.mp4",
        r"C:\clips\file.exe",
        r"file:///C:/clips/file.mp4",
        r"file.mp4",
    ] {
        assert!(check_source(Path::new(path)).is_err(), "{path}");
    }
}

#[test]
fn project_save_preserves_the_original_and_missing_media_keeps_the_open_timeline() {
    let files = Files::new();
    let video = files.0.join("video.mp4");
    let path = files.0.join("draft.glint");
    let output = files.0.join("export.mp4");
    fs::write(&video, b"original").unwrap();
    fs::write(&output, b"export").unwrap();
    let info = Info {
        duration: 10 * SECOND,
        size: (320, 240),
        fps: 30.0,
        codec: None,
        tracks: vec![],
        clicks: None,
        keys: None,
        snap: None,
    };
    let mut app = app(Opened {
        path: files.0.join(".").join("video.mp4"),
        info: Ok(info),
        index: None,
    });
    app.edit.range.start = SECOND;
    app.remember_trim(&output, app.edit.clone());

    assert!(app.save_project_at(&video).is_err());
    assert!(app.save_project_at(&output).is_err());
    app.save_project_at(&path).unwrap();
    app.edit.add_marker(3 * SECOND, 1);
    app.save_project_at(&path).unwrap();
    app.remember_trim(&output, app.edit.clone());
    let ctx = egui::Context::default();
    app.request_close(&ctx);

    assert!(app.closing && app.confirm_cleanup.is_none());
    assert_eq!(fs::read(&video).unwrap(), b"original");
    assert_eq!(fs::read(&output).unwrap(), b"export");

    fs::rename(&video, files.0.join("moved.mp4")).unwrap();
    let reading = Reading::open(path).unwrap().load().unwrap();
    let clip = &reading.file.project.tracks[0].clips[0];
    assert_eq!(clip.edit, app.edit);

    app.edit.add_marker(5 * SECOND, 1);
    app.install_project(&ctx, reading);

    assert_eq!(app.edit.markers, [3 * SECOND, 5 * SECOND]);
    assert!(matches!(
        app.toast.as_ref().map(|t| &t.note),
        Some(Note::Missing(_))
    ));
}

fn generate(path: &Path, filter: &str, options: &[&str]) {
    let output = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", filter])
        .args(options)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn finish_adding(editor: &mut ClipApp, ctx: &egui::Context) {
    for _ in 0..500 {
        editor.poll_adding(ctx);
        if editor.adding.is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("media probe timed out");
}

#[test]
#[ignore = "needs ffmpeg on PATH and Windows Media Foundation"]
fn silent_project_preview_steps_and_plays_across_a_cut_and_updates_paused_layers() {
    use std::time::{Duration, Instant};

    use egui::Color32;

    let files = Files::new();
    let red = files.0.join("red.mp4");
    let blue = files.0.join("blue.mp4");
    for (path, colour) in [(&red, "red"), (&blue, "blue")] {
        generate(
            path,
            &format!("color={colour}:size=320x240:rate=30:duration=2"),
            &["-c:v", "libx264", "-an"],
        );
    }

    let ctx = egui::Context::default();
    let mut editor = app(probe(red));
    editor.add_video(blue.clone());
    finish_adding(&mut editor, &ctx);
    let canvas = editor.project_canvas().unwrap();
    let centre = |app: &ClipApp| {
        let frame = app.image.as_ref().unwrap();
        let pixel = frame.pixels[frame.pixels.len() / 2 + frame.size[0] / 2];

        match (pixel.r(), pixel.b()) {
            (180.., ..60) => Color32::RED,
            (..60, 180..) => Color32::BLUE,
            _ => pixel,
        }
    };
    let expect = |editor: &mut ClipApp, colour, pending| {
        let start = Instant::now();
        loop {
            editor.render_project(&ctx, canvas);
            assert!(editor.player_error.is_none(), "{:?}", editor.player_error);
            if editor.image.is_some() {
                let shown = centre(editor);
                if shown == colour {
                    break;
                }
                assert_eq!(Some(shown), pending);
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "missing {colour:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    expect(&mut editor, Color32::BLUE, None);
    editor.step_project(&ctx, -1);
    assert_eq!(centre(&editor), Color32::BLUE);
    expect(&mut editor, Color32::RED, Some(Color32::BLUE));
    editor.step_project(&ctx, 1);
    expect(&mut editor, Color32::BLUE, Some(Color32::RED));

    editor.seek_project(&ctx, SECOND);
    expect(&mut editor, Color32::RED, Some(Color32::BLUE));
    editor.toggle_project_play();
    let start = Instant::now();
    let mut seen_blue = false;
    loop {
        editor.tick_project(&ctx);
        let colour = centre(&editor);
        let t = editor.project_time().unwrap();

        assert!(matches!(colour, Color32::RED | Color32::BLUE));
        assert!(!seen_blue || colour == Color32::BLUE);
        seen_blue |= colour == Color32::BLUE;
        if t > 5 * SECOND / 2 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(seen_blue);
    editor.pause_for_project(&ctx);
    assert_eq!(editor.path, blue);
    expect(&mut editor, Color32::BLUE, None);

    editor.change_project(|p| p.move_clip(ClipId { track: 1, clip: 0 }, 1, 0).is_some());
    expect(&mut editor, Color32::RED, Some(Color32::BLUE));
    editor.change_project(|p| p.set_hidden(0, true));
    expect(&mut editor, Color32::BLUE, Some(Color32::RED));
    editor.change_project(|p| p.set_hidden(1, true));
    expect(&mut editor, Color32::BLACK, None);
    editor.project_history(&ctx, true);
    expect(&mut editor, Color32::BLUE, Some(Color32::BLACK));
    editor.project_history(&ctx, true);
    expect(&mut editor, Color32::RED, Some(Color32::BLUE));
    editor.change_project(|p| p.move_track(1, 0));
    expect(&mut editor, Color32::BLUE, Some(Color32::RED));
    assert_eq!(editor.path, blue);
}

#[test]
#[ignore = "needs ffmpeg on PATH and Windows Media Foundation"]
fn relinks_and_reopens_a_real_project_with_clean_undo_and_an_exportable_timeline() {
    let files = Files::new();
    let video = files.0.join("video.mp4");
    let other = files.0.join("other.mp4");
    let path = files.0.join("draft.glint");
    let moved = files.0.join("moved.mp4");
    generate(
        &video,
        "color=red:size=320x240:duration=5",
        &["-c:v", "libx264"],
    );
    fs::copy(&video, &other).unwrap();

    let mut editor = app(probe(video));
    let ctx = egui::Context::default();
    editor.add_video(other.clone());
    finish_adding(&mut editor, &ctx);
    assert!(editor.multi());
    editor.pos = 2 * SECOND;
    editor.edit.range.start = SECOND;
    editor.edit.add_marker(3 * SECOND, 1);
    editor.save_project_at(&path).unwrap();
    let before = editor.compose_job().unwrap();

    fs::rename(other, &moved).unwrap();
    let mut reading = Reading::open(path).unwrap().load().unwrap();
    assert_eq!(reading.sources.len(), 1);
    reading.file.sources[1].path = moved.clone();
    let reading = reading.load().unwrap();
    editor.install_project(&ctx, reading);

    assert_eq!(editor.path, moved);
    assert_eq!(editor.pos, 2 * SECOND);
    assert_eq!(editor.edit.markers, [3 * SECOND]);
    assert_eq!(editor.undo.depth(), (0, 0));
    assert!(!editor.project_history(&ctx, true));
    assert_eq!(editor.compose_job().unwrap(), before);
}

#[test]
fn save_uses_the_paused_frame_and_retains_the_original_canvas_without_deleted_clips() {
    let files = Files::new();
    let info = Info {
        duration: 10 * SECOND,
        size: (320, 240),
        fps: 30.0,
        codec: None,
        tracks: vec![],
        clicks: None,
        keys: None,
        snap: None,
    };
    let original = files.0.join("original.mp4");
    let mut editor = app(Opened {
        path: original.clone(),
        info: Ok(info.clone()),
        index: None,
    });
    let state = editor.project.as_mut().unwrap();
    let info = Info {
        size: (1280, 720),
        fps: 60.0,
        ..info
    };
    for (i, name) in ["deleted.mp4", "second.mp4", "third.mp4"]
        .iter()
        .enumerate()
    {
        state
            .sources
            .push(Media::of(files.0.join(name), info.clone(), None, 1));
        state.project.add_track(i + 1, Edit::new(info.duration, 0));
    }
    editor.after_engine = Some(22 * SECOND);
    editor.pause_for_project(&egui::Context::default());
    assert_eq!(editor.name, "second.mp4");
    assert_eq!(editor.pos, 2 * SECOND);

    let state = editor.project.as_mut().unwrap();
    for _ in 0..2 {
        state
            .project
            .remove_clip(ClipId { track: 0, clip: 0 })
            .unwrap();
    }
    let path = files.0.join("draft.glint");
    editor.save_project_at(&path).unwrap();
    let reading = Reading::open(path).unwrap();

    assert_eq!(reading.file.sources.len(), 3);
    assert_eq!(reading.file.sources[0].path, original);
    assert_eq!(reading.file.sources[1].path, files.0.join("second.mp4"));
    assert_eq!(reading.file.project.tracks[0].clips[0].source, 1);
    assert_eq!(reading.file.pos, 2 * SECOND);
    assert_eq!(
        media_id(Path::new("relative.mp4")),
        media_id(&std::path::absolute("relative.mp4").unwrap())
    );
}

#[test]
#[ignore = "needs ffmpeg on PATH and Windows Media Foundation"]
fn relinks_and_reopens_a_project_with_ordered_mp3_and_wav_clips() {
    use crate::clip::tracks::RowAct;

    let files = Files::new();
    let video = files.0.join("video.mp4");
    let wav = files.0.join("bell.wav");
    let mp3 = files.0.join("music.mp3");
    let moved = files.0.join("moved.mp3");
    let path = files.0.join("draft.glint");
    generate(
        &video,
        "color=red:size=320x240:duration=5",
        &["-c:v", "libx264"],
    );
    for sound in [&wav, &mp3] {
        generate(sound, "anullsrc=r=44100:cl=mono", &["-t", "2"]);
    }

    let ctx = egui::Context::default();
    let mut editor = app(probe(video));
    editor.pos = SECOND;
    editor.add_sound(wav);
    finish_adding(&mut editor, &ctx);
    editor.pos = 4 * SECOND;
    editor.add_sound(mp3.clone());
    finish_adding(&mut editor, &ctx);
    editor.row_action("music".into(), RowAct::Move("bell".into()));
    let state = editor.project.as_mut().unwrap();
    let music = &mut state.project.sounds[1];
    music.edit.range.start = SECOND / 4;
    music.edit.set_volume(0, 65);
    let tail = 5 * SECOND + SECOND / 4;
    editor.seek_project(&ctx, tail);
    editor.save_project_at(&path).unwrap();
    let before = editor.compose_job().unwrap();

    assert_eq!(before.tracks, ["music", "bell"]);
    assert_eq!(before.sounds[1].output, 0);
    assert_eq!(before.sounds[1].at, 4 * SECOND);
    assert!(before.len > tail);
    let reading = Reading::open(path.clone()).unwrap().load().unwrap();
    editor.install_project(&ctx, reading);

    assert_eq!(editor.compose_job().unwrap(), before);
    assert!(editor.play == crate::clip::Play::Paused);
    assert_eq!(editor.project_time(), Some(tail));
    assert!(editor.project_source(&mp3));

    fs::rename(mp3, &moved).unwrap();
    let mut reading = Reading::open(path).unwrap().load().unwrap();
    assert_eq!(reading.sources.len(), 2);
    reading.file.sources[2].path = moved.clone();
    editor.install_project(&ctx, reading.load().unwrap());
    let after = editor.compose_job().unwrap();

    assert_eq!(editor.sound_names(), ["music", "bell"]);
    assert_eq!(after.tracks, before.tracks);
    assert_eq!(after.sounds[1].output, 0);
    assert_eq!(after.sounds[1].range.start, SECOND / 4);
    assert_eq!(after.sounds[1].lane.volume, 65);
    assert_eq!(after.len, before.len);
    assert!(editor.project_source(&moved));

    editor.saved.volume = 0.0;
    editor.toggle_play();
    editor.tick_project(&ctx);
    let engine = editor.engine.as_ref().unwrap();

    assert!(engine.time() >= tail);
    assert!(engine.drawn());
    assert!(engine.image().pixels.iter().all(|&p| p == egui::Color32::BLACK));
    editor.pause_for_project(&ctx);
    assert!(editor.transport_times().0 >= tail);
}
