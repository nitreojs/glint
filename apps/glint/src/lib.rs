#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod clip;
pub mod gallery;
#[cfg(windows)]
mod indicator;
#[cfg(windows)]
mod picker;
mod menu;
mod output;
mod session;
pub mod platform;
pub mod settings;
#[cfg(windows)]
mod shot;
mod upload;

#[cfg(target_os = "macos")]
#[path = "platform/macos/mod.rs"]
pub mod macos;

mod launch;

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
        #[cfg(windows)]
        Launch::Clip(path) => clip::run(path),
        #[cfg(windows)]
        Launch::CaptureKeys => settings::capture_keys(),
    }
}
