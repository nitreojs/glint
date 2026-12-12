use std::path::{Path, PathBuf};

use eframe::egui::Context;
use glint_core::clip::edit::Edit;
use glint_core::clip::export::{Job, Reencode, Settings, Sound, Source, VideoJob};
use glint_core::clip::info::Info;
use glint_media::clip::media::{self, Com};
use raw_window_handle::RawWindowHandle;
use windows::Win32::Media::MediaFoundation::{IMFSourceReader, MFVideoFormat_HEVC};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::{Progress, Rows};

pub(crate) use glint_media::clip::audio::{Audio, Clock};
pub(crate) use glint_media::clip::media::Decoded;
pub(crate) use glint_ui::window;
pub(crate) use glint_shell::drag::Image as DragImage;
pub(crate) use windows::Win32::Foundation::HWND as Handle;


pub(crate) const SAVE_AS_KEY: &str = "ctrl+shift+s";
pub(crate) const COPY_KEY: &str = "ctrl+c";
pub(crate) const UPLOAD_KEY: &str = "ctrl+u";
pub(crate) const OPEN_KEY: &str = "ctrl+o";
pub(crate) const UNDO_KEY: &str = "ctrl+z";
pub(crate) const UNDO_HINT: &str = "undo (ctrl+y redoes)";

pub(crate) fn handle(raw: RawWindowHandle) -> Option<Handle> {
    match raw {
        RawWindowHandle::Win32(h) => Some(Handle(h.hwnd.get() as _)),
        _ => None,
    }
}

pub(crate) fn placement(handle: Handle, _: &Context) -> Option<[i32; 4]> {
    window::placement(handle)
}

pub(crate) fn probe(path: &Path) -> Result<Info, String> {
    let _com = Com::init();
    media::probe(path)
}

pub(crate) fn probe_sound(path: &Path) -> Result<Info, String> {
    let _com = Com::init();

    media::probe_sound(path)
}

pub(crate) fn hevc() -> bool {
    let _com = Com::init();
    media::has_encoder(MFVideoFormat_HEVC)
}

pub(crate) fn plan(edit: &Edit, settings: &Settings, src: &Source<'_>) -> (Job, Vec<Reencode>) {
    glint_core::clip::export::plan_why(edit, settings, src)
}

pub(crate) fn copies_audio(video: &VideoJob, track: &Sound) -> bool {
    video.copies(track)
}

pub(crate) fn can_copy(_: &Path, _: &VideoJob) -> bool {
    true
}

pub(crate) fn export(
    src: &Path, info: &Info, job: &Job, dst: &Path, effort: u32, progress: &Progress<'_>,
) -> Result<bool, String> {
    let _com = Com::init();
    let progress = glint_media::clip::trim::Progress { permille: progress.permille, cancel: progress.cancel };
    glint_media::clip::trim::export(src, info, job, dst, effort, &progress)
}

pub(crate) fn export_project(
    paths: &[PathBuf], infos: &[Info], job: &glint_core::clip::compose::ComposeJob, dst: &Path, effort: u32, progress: &Progress<'_>,
) -> Result<bool, String> {
    let _com = Com::init();
    let progress = glint_media::clip::trim::Progress { permille: progress.permille, cancel: progress.cancel };
    glint_media::clip::compose::export(paths, infos, job, dst, effort, &progress)
}

pub(crate) fn recycle(owner: Handle, path: &Path) -> Result<(), String> {
    glint_shell::explorer::recycle(owner, path)
}

pub(crate) fn copy_text(owner: Option<Handle>, text: &str) -> Result<(), String> {
    glint_shell::clipboard::copy_text(owner, text)
}

pub(crate) fn copy_file(owner: Option<Handle>, path: &Path) -> Result<(), String> {
    glint_shell::clipboard::copy_files(owner, &[path.to_path_buf()])
}

pub(crate) fn drag_file(owner: Option<Handle>, path: &Path, image: Option<&DragImage>) -> Result<(), String> {
    glint_shell::drag::files(owner, &[path.to_path_buf()], image).map(|_| ())
}

pub(crate) struct Decoder {
    reader: IMFSourceReader,
    width: u32,
    _com: Com,
}

impl Decoder {
    pub(crate) fn new(path: &Path, size: (u32, u32)) -> Result<Self, String> {
        let com = Com::init();
        Ok(Self { reader: media::rgb_reader(path, size)?, width: size.0, _com: com })
    }

    pub(crate) fn seek(&self, at: i64) -> Result<(), String> {
        media::seek(&self.reader, at)
    }

    pub(crate) fn next(&self) -> Result<Option<Decoded>, String> {
        media::next_video(&self.reader)
    }

    pub(crate) fn pixels<R>(&self, decoded: &Decoded, f: impl FnOnce(&dyn Rows) -> R) -> Result<R, String> {
        media::with_pixels(&decoded.sample, self.width, |rows| f(rows))
    }
}

impl Rows for media::Rows {
    fn row(&self, y: usize) -> &[u8] {
        self.row(y)
    }
}

pub(crate) fn save_dialog(owner: Handle, suggested: &Path, ext: &str) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (name, spec) = match ext {
            "gif" => (w!("GIF animation"), w!("*.gif")),
            "glint" => (w!("glint project"), w!("*.glint")),
            _ => (w!("MP4 video"), w!("*.mp4")),
        };
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: name, pszSpec: spec }]).ok()?;
        dialog.SetDefaultExtension(&HSTRING::from(ext)).ok()?;
        if let Some(file) = suggested.file_name() {
            let _ = dialog.SetFileName(&HSTRING::from(file));
        }
        if let Some(dir) = suggested.parent()
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_os_str()), None)
        {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(owner)).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as _));
        s.map(PathBuf::from)
    }
}

/// Asks for a video to open, starting in `folder` when given.
pub(crate) fn open_dialog(owner: Handle, folder: Option<&Path>) -> Option<PathBuf> {
    pick_file(owner, folder, w!("videos"), &super::super::VIDEO_EXTS)
}

pub(crate) fn open_sound_dialog(owner: Handle, folder: Option<&Path>) -> Option<PathBuf> {
    pick_file(owner, folder, w!("sounds"), &super::super::SOUND_EXTS)
}

pub(crate) fn open_file_dialog(owner: Handle, folder: Option<&Path>) -> Option<PathBuf> {
    let mut extensions = super::super::VIDEO_EXTS.to_vec();
    extensions.push("glint");

    pick_file(owner, folder, w!("videos and projects"), &extensions)
}

fn pick_file(
    owner: Handle,
    folder: Option<&Path>,
    name: PCWSTR,
    extensions: &[&str],
) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let spec = HSTRING::from(extensions.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";"));
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: name, pszSpec: PCWSTR(spec.as_ptr()) }]).ok()?;
        if let Some(dir) = folder.filter(|d| d.is_dir())
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_os_str()), None)
        {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(owner)).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as _));
        s.map(PathBuf::from)
    }
}


pub(crate) fn drag_preview(path: &Path, size: (u32, u32)) -> Result<(eframe::egui::ColorImage, DragImage), String> {
    let _com = Com::init();
    glint_ui::gallery::drag_preview(path, size)
}

pub(crate) fn drag_started(dx: f32, dy: f32) -> bool {
    glint_shell::drag::started(dx, dy, glint_shell::drag::threshold())
}
