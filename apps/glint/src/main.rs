#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    glint_shell::log::install("glint");
    #[cfg(windows)]
    run_windows();
    #[cfg(target_os = "macos")]
    glint::macos::run();
    #[cfg(not(any(windows, target_os = "macos")))]
    compile_error!("glint supports Windows and macOS");
}

#[cfg(windows)]
fn run_windows() {
    if std::env::args().any(|a| a == glint::settings::CAPTURE_ARG) {
        glint::settings::capture_keys();
        return;
    }
    if std::env::args().any(|a| a == glint::app::SETTINGS_ARG) {
        glint::settings::run();
        return;
    }
    let args: Vec<_> = std::env::args_os().collect();
    if args.iter().any(|arg| arg == glint_ui::diagnostics::ARG) {
        glint_ui::diagnostics::run(glint_core::gallery::Maker::Glint);
        return;
    }
    if let Some(i) = args.iter().position(|a| a == glint::clip::CLIP_ARG) {
        glint::clip::run(args.get(i + 1).map(Into::into));
        return;
    }
    if let Some(i) = args.iter().position(|a| a == glint_ui::gallery::GALLERY_ARG) {
        glint::gallery::run(args.get(i + 1).map(Into::into));
        return;
    }
    glint::app::run();
}
