#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod clip;
#[cfg(windows)]
pub mod gallery;
#[cfg(windows)]
mod indicator;
#[cfg(windows)]
mod picker;
#[cfg_attr(not(windows), allow(dead_code))]
mod menu;
#[cfg_attr(not(windows), allow(dead_code))]
mod output;
#[cfg_attr(not(windows), allow(dead_code))]
mod session;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod platform;
#[cfg(windows)]
pub mod settings;
#[cfg(windows)]
mod shot;
#[cfg(windows)]
mod upload;

#[cfg_attr(not(windows), allow(dead_code))]
mod launch;

#[cfg(windows)]
pub fn run() {
    use glint_core::gallery::Maker;
    use launch::Launch;

    glint_shell::log::install("glint");
    let mode = Launch::from_args(std::env::args_os().skip(1));
    match mode {
        Launch::Tray => {
            #[cfg(windows)]
            app::run();
        }
        Launch::Settings => settings::run(),
        Launch::Diagnostics => glint_ui::diagnostics::run(Maker::Glint),
        Launch::Gallery(path) => gallery::run(path),
        Launch::Clip(path) => clip::run(path),
        #[cfg(windows)]
        Launch::CaptureKeys => settings::capture_keys(),
    }
}

#[cfg(not(windows))]
pub fn run() {
    eprintln!("glint has no runtime for this platform yet");
    std::process::exit(1);
}
