#[cfg(windows)]
pub mod app;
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
mod shot;
mod upload;


mod launch;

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
