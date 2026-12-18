use std::path::PathBuf;

/// The platform's glint config directory, created on demand.
pub fn app_dir() -> PathBuf {
    app_dir_for("glint")
}

/// The platform's config directory for `<app>`, created on demand.
pub fn app_dir_for(app: &str) -> PathBuf {
    let dir = appdata().join(app);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `%APPDATA%` on Windows, `XDG_CONFIG_HOME` (or `~/.config`) on Linux, and
/// `~/Library/Application Support` on macOS.
pub fn appdata() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        linux_dir("XDG_CONFIG_HOME", ".config")
    }

    #[cfg(not(target_os = "linux"))]
    {
        if let Some(dir) = std::env::var_os("APPDATA") {
            return PathBuf::from(dir);
        }
        #[cfg(target_os = "macos")]
        if let Some(home) = std::env::home_dir() {
            return home.join("Library/Application Support");
        }
        std::env::temp_dir()
    }
}

#[cfg(target_os = "linux")]
pub fn pictures_dir() -> PathBuf {
    std::env::var_os("XDG_PICTURES_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| dirs::picture_dir().filter(|dir| dir.is_absolute()))
        .unwrap_or_else(|| xdg_home(None, std::env::home_dir(), "Pictures"))
}

#[cfg(target_os = "linux")]
fn linux_dir(variable: &str, fallback: &str) -> PathBuf {
    xdg_home(
        std::env::var_os(variable).map(PathBuf::from),
        std::env::home_dir(),
        fallback,
    )
}

#[cfg(target_os = "linux")]
fn xdg_home(xdg: Option<PathBuf>, home: Option<PathBuf>, fallback: &str) -> PathBuf {
    xdg.filter(|dir| dir.is_absolute())
        .or_else(|| {
            home.filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(fallback))
        })
        // These path APIs are infallible. A child of a non-directory fails with
        // ENOTDIR instead of reading or creating files in the caller's cwd.
        .unwrap_or_else(|| PathBuf::from("/dev/null").join(fallback))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn xdg_config_home_must_be_absolute_and_falls_back_to_home() {
        assert_eq!(
            xdg_home(
                Some(PathBuf::from("/tmp/config")),
                Some(PathBuf::from("/home/user")),
                ".config"
            ),
            PathBuf::from("/tmp/config")
        );
        assert_eq!(
            xdg_home(
                Some(PathBuf::from("relative")),
                Some(PathBuf::from("/home/user")),
                ".config"
            ),
            PathBuf::from("/home/user/.config")
        );
        assert_eq!(
            xdg_home(None, Some(PathBuf::from("/home/user")), ".config"),
            PathBuf::from("/home/user/.config")
        );
        assert_eq!(
            xdg_home(None, None, ".config"),
            PathBuf::from("/dev/null/.config")
        );
        assert_eq!(
            xdg_home(Some("relative".into()), Some(".".into()), "Pictures"),
            PathBuf::from("/dev/null/Pictures")
        );
    }

    #[test]
    fn pictures_dir_uses_xdg_config_user_dirs() {
        const CHILD: &str = "GLINT_PICTURES_DIR_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(
                pictures_dir(),
                PathBuf::from(std::env::var_os("GLINT_TEST_EXPECTED_PICTURES_DIR").unwrap())
            );
            return;
        }

        let root = std::env::temp_dir().join(format!(
            "glint-user-dirs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let home = root.join("home");
        let config = root.join("config");
        let pictures = home.join("Photographs");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("user-dirs.dirs"),
            b"XDG_PICTURES_DIR=\"$HOME/Photographs\"\n",
        )
        .unwrap();

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "paths::tests::pictures_dir_uses_xdg_config_user_dirs",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &config)
            .env("GLINT_TEST_EXPECTED_PICTURES_DIR", &pictures)
            .env_remove("XDG_PICTURES_DIR")
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert!(
            output.status.success(),
            "child test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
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
