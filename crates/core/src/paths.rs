use std::path::PathBuf;

/// `%APPDATA%\glint`, created on demand.
pub fn app_dir() -> PathBuf {
    app_dir_for("glint")
}

/// `%APPDATA%\<app>`, created on demand.
pub fn app_dir_for(app: &str) -> PathBuf {
    let dir = appdata().join(app);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `%APPDATA%` on Windows or `~/Library/Application Support` on macOS, where each app keeps its folder.
pub fn appdata() -> PathBuf {
    if let Some(dir) = std::env::var_os("APPDATA") {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::home_dir() {
        return home.join("Library/Application Support");
    }
    std::env::temp_dir()
}

/// `%LOCALAPPDATA%\<app>` on Windows or `~/Library/Caches/<app>` on macOS, where an app keeps what
/// can be made again.
pub fn local_dir_for(app: &str) -> PathBuf {
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|home| home.join("Library/Caches"));
    #[cfg(not(target_os = "macos"))]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    base.unwrap_or_else(std::env::temp_dir).join(app)
}
