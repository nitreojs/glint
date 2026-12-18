#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn pause_requires_a_live_owner_and_no_trailing_arguments() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    for (extra, code, message) in [
        (None, 1, "no recording in progress"),
        (Some("extra"), 2, "unexpected argument: extra"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_glint"))
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .arg("--pause-recording")
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code));
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    }
}
