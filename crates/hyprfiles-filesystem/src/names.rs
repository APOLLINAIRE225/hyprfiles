//! File name validation and unique-name generation.

use crate::FsError;
use hyprfiles_core::Location;

const MAX_NAME_BYTES: usize = 255;

/// Validate a single file name (no path separators, not empty, not dot entries).
pub fn validate_name(name: &str) -> Result<(), FsError> {
    if name.is_empty() {
        return Err(FsError::InvalidName("name cannot be empty".to_string()));
    }
    if name == "." || name == ".." {
        return Err(FsError::InvalidName(format!("'{name}' is reserved")));
    }
    if name.contains('/') {
        return Err(FsError::InvalidName("name cannot contain '/'".to_string()));
    }
    if name.contains('\0') {
        return Err(FsError::InvalidName(
            "name cannot contain NUL bytes".to_string(),
        ));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(FsError::InvalidName(format!(
            "name is longer than {MAX_NAME_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Split a name into stem and extension. Directories and dotfiles have no
/// extension. `archive.tar.gz` splits into `archive.tar` and `.gz`.
pub fn split_stem(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir || !name.contains('.') || name.starts_with('.') && name.matches('.').count() == 1 {
        return (name, "");
    }
    match name.rfind('.') {
        Some(index) if index > 0 => name.split_at(index),
        _ => (name, ""),
    }
}

/// Insert ` (copy)` before the extension: `note.txt` -> `note (copy).txt`.
pub fn duplicate_name(name: &str, is_dir: bool) -> String {
    let (stem, ext) = split_stem(name, is_dir);
    format!("{stem} (copy){ext}")
}

/// Produce a name that does not exist in `parent`: `name (1).ext`, `name (2).ext`, ...
/// Uses a stat query, so it works for local and remote GIO locations.
pub fn suggest_unique_name(parent: &Location, name: &str, is_dir: bool) -> Result<String, FsError> {
    if !crate::operations::exists(&parent.join(name)) {
        return Ok(name.to_string());
    }
    let (stem, ext) = split_stem(name, is_dir);
    for counter in 1..=10_000u32 {
        let candidate = format!("{stem} ({counter}){ext}");
        if !crate::operations::exists(&parent.join(&candidate)) {
            return Ok(candidate);
        }
    }
    let fallback = format!("{stem} ({}){ext}", glib::real_time());
    Ok(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_validation() {
        assert!(validate_name("report.pdf").is_ok());
        assert!(validate_name(".hidden").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name(".").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a\0b").is_err());
        assert!(validate_name(&"x".repeat(256)).is_err());
    }

    #[test]
    fn stem_splitting() {
        assert_eq!(split_stem("photo.png", false), ("photo", ".png"));
        assert_eq!(split_stem("archive.tar.gz", false), ("archive.tar", ".gz"));
        assert_eq!(split_stem(".bashrc", false), (".bashrc", ""));
        assert_eq!(split_stem(".config.json", false), (".config", ".json"));
        assert_eq!(split_stem("folder.d", true), ("folder.d", ""));
        assert_eq!(split_stem("README", false), ("README", ""));
        assert_eq!(duplicate_name("note.txt", false), "note (copy).txt");
        assert_eq!(duplicate_name("dir", true), "dir (copy)");
    }
}
