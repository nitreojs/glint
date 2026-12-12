use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, Prefix};

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};
use windows::core::HSTRING;

fn reserved(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();

    matches!(
        stem.as_str(),
        "AUX" | "NUL" | "CON" | "PRN" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
}

pub(crate) fn local_file(path: &Path) -> bool {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };

    if components.next() != Some(Component::RootDir) {
        return false;
    }

    let mut full = std::path::PathBuf::from(format!("{}:\\", char::from(letter)));
    const DRIVE_REMOTE: u32 = 4;
    if unsafe { GetDriveTypeW(&HSTRING::from(full.as_os_str())) } == DRIVE_REMOTE {
        return false;
    }

    for component in components {
        let Component::Normal(part) = component else {
            return false;
        };
        let Some(part) = part.to_str() else {
            return false;
        };
        if part.contains([':', '\0']) || part.ends_with(['.', ' ']) || reserved(part) {
            return false;
        }

        full.push(part);
        if full
            .symlink_metadata()
            .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
        {
            return false;
        }
    }

    true
}
