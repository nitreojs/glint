use std::ffi::{CString, c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;

use super::path_string;

unsafe extern "C" {
    fn glint_mac_video_reader(path: *const c_char, width: u32, height: u32) -> *mut c_void;
    fn glint_mac_video_frame(
        reader: *mut c_void, time_millis: u64, exact: bool,
        handler: unsafe extern "C" fn(*mut c_void, u32, u32, *const u8, usize), context: *mut c_void,
    ) -> bool;
    fn glint_mac_release_video_reader(reader: *mut c_void);
    fn glint_mac_copy_gallery_file(path: *const c_char, image: bool) -> bool;
    fn glint_mac_copy_gallery_link(link: *const c_char) -> bool;
    fn glint_mac_trash_gallery_file(path: *const c_char) -> bool;
}

pub struct VideoReader(NonNull<c_void>);

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl VideoReader {
    pub fn new(path: &Path, (width, height): (u32, u32)) -> Result<Self, String> {
        let path = path_string(path)?;
        NonNull::new(unsafe { glint_mac_video_reader(path.as_ptr(), width, height) })
            .map(Self).ok_or_else(|| "couldn't open the video".into())
    }

    pub fn frame(&self, ms: u64, exact: bool) -> Result<Frame, String> {
        unsafe extern "C" fn copy(context: *mut c_void, width: u32, height: u32, bytes: *const u8, stride: usize) {
            let rgba = unsafe { std::slice::from_raw_parts(bytes, stride * height as usize) };
            let bgra = rgba.chunks_exact(stride).flat_map(|row| {
                row[..width as usize * 4].chunks_exact(4).flat_map(|px| [px[2], px[1], px[0], 255])
            }).collect();
            unsafe { *context.cast::<Option<Frame>>() = Some(Frame { width, height, bgra }) };
        }
        let mut frame = None;
        unsafe { glint_mac_video_frame(self.0.as_ptr(), ms, exact, copy, (&mut frame as *mut Option<Frame>).cast()) };
        frame.ok_or_else(|| "couldn't read a video frame".into())
    }
}

impl Drop for VideoReader {
    fn drop(&mut self) {
        unsafe { glint_mac_release_video_reader(self.0.as_ptr()) };
    }
}

pub fn copy_file(path: &Path, image: bool) -> Result<(), String> {
    let path = path_string(path)?;
    unsafe { glint_mac_copy_gallery_file(path.as_ptr(), image) }.then_some(()).ok_or_else(|| "pasteboard refused the file".into())
}

pub fn copy_link(link: &str) -> Result<(), String> {
    let link = CString::new(link).map_err(|error| error.to_string())?;
    unsafe { glint_mac_copy_gallery_link(link.as_ptr()) }.then_some(()).ok_or_else(|| "pasteboard refused the link".into())
}

pub fn trash(path: &Path) -> Result<(), String> {
    let path = path_string(path)?;
    unsafe { glint_mac_trash_gallery_file(path.as_ptr()) }.then_some(()).ok_or_else(|| "couldn't move the file to the trash".into())
}
