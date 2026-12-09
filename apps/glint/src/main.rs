#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(not(any(windows, target_os = "macos")))]
    compile_error!("glint supports Windows and macOS");
    glint::run();
}
