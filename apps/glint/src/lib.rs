#[cfg(windows)]
pub mod app;
#[cfg(any(windows, target_os = "macos"))]
pub mod clip;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[cfg_attr(target_os = "linux", path = "platform/linux/gallery.rs")]
pub mod gallery;
#[cfg(windows)]
mod indicator;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod menu;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod output;
#[cfg(windows)]
mod picker;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub mod platform;
#[cfg(windows)]
mod scroll;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod session;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod settings;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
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

#[cfg(target_os = "linux")]
pub fn run() {
    use launch::Launch;
    use platform::linux::clipboard_owner;

    if std::env::args_os().skip(1).eq([clipboard_owner::ARG]) {
        return clipboard_owner::run();
    }

    glint_shell::log::install("glint");
    match Launch::from_args(std::env::args_os().skip(1)) {
        Launch::Tray => {
            if let Err(error) = platform::linux::tray::run() {
                eprintln!("glint: {error}");
                glint_core::log::log(&format!("glint: {error}"));
                std::process::exit(1);
            }
        }
        Launch::Settings => settings::run(),
        Launch::Gallery(path) => gallery::run(path),
        Launch::Screenshot => {
            if let Err(error) = platform::linux::screenshot() {
                eprintln!("glint: {error}");
                glint_core::log::log(&format!("glint: {error}"));
                std::process::exit(1);
            }
        }
        Launch::Record => finish_recording(platform::linux::record::run()),
        Launch::PauseRecording => match platform::linux::record::control::toggle_current() {
            Ok(state) => println!("{state}"),
            Err(error) => finish_recording(Err(error)),
        },
        Launch::StopRecording(id) => {
            finish_recording(platform::linux::record::control::stop(id.as_deref()))
        }
        Launch::Invalid(error) => {
            eprintln!("glint: {error}");
            std::process::exit(2);
        }
        _ => unreachable!("Linux launch parsing only produces Linux modes"),
    }
}

#[cfg(target_os = "linux")]
fn finish_recording(result: Result<Option<std::path::PathBuf>, String>) {
    use platform::linux::record::{PARTIAL, PARTIAL_EXIT};
    match result {
        Ok(Some(path)) => println!("saved {}", path.display()),
        Ok(None) => println!("cancelled"),
        Err(error) => {
            eprintln!("{error}");
            glint_core::log::log(&format!("glint: {error}"));
            std::process::exit(if error.starts_with(PARTIAL) { PARTIAL_EXIT } else { 1 });
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn run() {
    eprintln!("glint has no runtime for this platform yet");
    std::process::exit(1);
}
