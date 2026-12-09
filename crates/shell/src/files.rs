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

#[cfg(target_os = "macos")]
fn open(target: &OsStr) -> Result<(), String> {
    run_open([target])
}

#[cfg(target_os = "macos")]
fn run_open(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/open").args(args).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

pub fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::explorer::reveal(path);
        Ok(())
    }
    #[cfg(target_os = "macos")]
    run_open([OsStr::new("-R"), path.as_os_str()])
}

pub fn trash(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return crate::explorer::recycle(windows::Win32::Foundation::HWND::default(), path);
    #[cfg(target_os = "macos")]
    return crate::macos::media::trash(path);
}
