use std::ffi::OsStr;
use std::path::Path;

pub fn open_path(path: &Path) -> Result<(), String> {
    open(path.as_os_str())
}

pub fn open_url(url: &str) -> Result<(), String> {
    open(OsStr::new(url))
}

#[cfg(windows)]
fn open(target: &OsStr) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, w};

    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) }.0 as isize;
    if result > 32 { Ok(()) } else { Err(format!("couldn't open {} ({result})", target.to_string_lossy())) }
}

pub fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::explorer::reveal(path);
        Ok(())
    }
}

pub fn trash(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return crate::explorer::recycle(windows::Win32::Foundation::HWND::default(), path);
}
