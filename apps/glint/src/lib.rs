#[cfg(windows)]
pub mod app;
#[cfg(any(windows, target_os = "macos"))]
pub mod clip;
#[cfg(any(windows, target_os = "macos"))]
pub mod gallery;
#[cfg(windows)]
mod indicator;
#[cfg(windows)]
mod picker;
#[cfg(windows)]
mod scroll;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod menu;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod output;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod session;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub mod platform;
#[cfg(any(windows, target_os = "macos"))]
pub mod settings;
#[cfg(any(windows, target_os = "macos"))]
mod shot;
#[cfg(any(windows, target_os = "macos"))]
mod upload;

#[cfg(target_os = "macos")]
#[path = "platform/macos/mod.rs"]
pub mod macos;

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod launch;

#[cfg(any(windows, target_os = "macos"))]
pub fn run() {
    use glint_core::gallery::Maker;
    use launch::Launch;

    glint_shell::log::install("glint");
    let mode = Launch::from_args(std::env::args_os().skip(1));
    #[cfg(target_os = "macos")]
    let _instance = match macos::instance(&mode) {
        Ok(lock) => lock,
        Err(error) => {
            glint_core::log::log(&format!("couldn't start glint: {error}"));
            return;
        }
    };
    match mode {
        Launch::Tray => {
            #[cfg(windows)]
            app::run();
            #[cfg(target_os = "macos")]
            macos::run();
        }
        Launch::Settings => settings::run(),
        Launch::Diagnostics => glint_ui::diagnostics::run(Maker::Glint),
        Launch::Gallery(path) => gallery::run(path),
        Launch::Clip(path) => clip::run(path),
        #[cfg(windows)]
        Launch::CaptureKeys => settings::capture_keys(),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn run() {
    eprintln!("glint has no runtime for this platform yet");
    std::process::exit(1);
}
