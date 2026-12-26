//! Entry name normalization and path confinement helpers.

use crate::ArchiveError;
use std::path::{Component, Path, PathBuf};

/// Normalize an archive entry name for display and selection matching:
/// backslashes become slashes, empty and `.` components are dropped.
pub fn normalize_entry_name(raw: &str) -> String {
    raw.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Convert a raw entry name into a safe relative path.
///
/// Rejected: absolute names, Windows drive prefixes (`C:`), NUL bytes and any
/// `..` component. Backslashes are treated as path separators so that Windows
/// archives cannot smuggle traversal sequences past the check.
pub fn safe_relative_path(raw: &str) -> Result<PathBuf, ArchiveError> {
    if raw.contains('\0') {
        return Err(ArchiveError::UnsafePath(raw.to_string()));
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err(ArchiveError::UnsafePath(raw.to_string()));
    }
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(ArchiveError::UnsafePath(raw.to_string()));
    }
    let mut out = PathBuf::new();
    for part in replaced.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(ArchiveError::UnsafePath(raw.to_string()));
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return Err(ArchiveError::UnsafePath(raw.to_string()));
    }
    Ok(out)
}

/// Validate a symlink target relative to the symlink's own relative path and
/// resolve it lexically inside the extraction root. Absolute targets, drive
/// prefixes, NUL bytes and targets that escape or resolve to the root itself
/// are rejected. The returned path is the normalized target path relative to
/// the extraction root, used for additional checks against existing symlinks.
pub fn safe_symlink_target(link_rel: &Path, target: &str) -> Result<PathBuf, ArchiveError> {
    if target.is_empty() || target.contains('\0') {
        return Err(ArchiveError::UnsafePath(format!(
            "{}: invalid symbolic link target",
            link_rel.display()
        )));
    }
    let replaced = target.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err(ArchiveError::UnsafePath(format!(
            "{}: absolute symbolic link target",
            link_rel.display()
        )));
    }
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(ArchiveError::UnsafePath(format!(
            "{}: symbolic link target has a drive prefix",
            link_rel.display()
        )));
    }
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    if let Some(parent) = link_rel.parent() {
        for component in parent.components() {
            match component {
                Component::Normal(name) => parts.push(name.to_os_string()),
                _ => {
                    return Err(ArchiveError::UnsafePath(format!(
                        "{}: unsafe symbolic link location",
                        link_rel.display()
                    )));
                }
            }
        }
    }
    for part in replaced.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if parts.pop().is_none() {
                return Err(ArchiveError::UnsafePath(format!(
                    "{}: symbolic link target escapes the destination",
                    link_rel.display()
                )));
            }
        } else {
            parts.push(part.into());
        }
    }
    if parts.is_empty() {
        return Err(ArchiveError::UnsafePath(format!(
            "{}: symbolic link target resolves to the destination root",
            link_rel.display()
        )));
    }
    let mut resolved = PathBuf::new();
    for part in parts {
        resolved.push(part);
    }
    Ok(resolved)
}

/// Join a validated relative path to the canonical destination root and make
/// sure no existing ancestor below the root is a symbolic link or a
/// non-directory. The final component may be an existing regular file (the
/// caller decides whether overwriting is allowed).
pub fn safe_destination(root: &Path, rel: &Path) -> Result<PathBuf, ArchiveError> {
    let components: Vec<Component<'_>> = rel.components().collect();
    if components.is_empty() {
        return Err(ArchiveError::UnsafePath(rel.display().to_string()));
    }
    let mut current = root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(name) = component else {
            return Err(ArchiveError::UnsafePath(rel.display().to_string()));
        };
        current.push(name);
        if index + 1 < components.len() {
            match std::fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(ArchiveError::UnsafePath(format!(
                        "{} would be written through a symbolic link",
                        rel.display()
                    )));
                }
                Ok(meta) if !meta.is_dir() => {
                    return Err(ArchiveError::Conflict(format!(
                        "{}: {} is not a directory",
                        rel.display(),
                        current.display()
                    )));
                }
                _ => {}
            }
        }
    }
    Ok(root.join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_names_are_rejected() {
        for bad in [
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "\\\\server\\share",
            "a\\..\\..\\evil",
            "C:\\Windows\\evil",
            "C:/evil",
            "a\0b",
            ".",
        ] {
            assert!(safe_relative_path(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn symlink_targets_are_confined_to_the_root() {
        assert_eq!(
            safe_symlink_target(Path::new("dir/link"), "target.txt").unwrap(),
            PathBuf::from("dir/target.txt")
        );
        assert_eq!(
            safe_symlink_target(Path::new("128x128/apps"), "../64x64/apps").unwrap(),
            PathBuf::from("64x64/apps")
        );
        assert_eq!(
            safe_symlink_target(Path::new("dir/a/link"), "../b/file").unwrap(),
            PathBuf::from("dir/b/file")
        );
        for (link, target) in [
            ("link", "/etc/passwd"),
            ("link", "../../etc/passwd"),
            ("dir/link", "../../etc/passwd"),
            ("dir/link", ".."),
            ("link", ""),
            ("link", "bad\0target"),
            ("link", "C:/Windows/system32"),
        ] {
            assert!(
                safe_symlink_target(Path::new(link), target).is_err(),
                "target {target:?} for {link} should be rejected"
            );
        }
    }

    #[test]
    fn normal_names_are_sanitized() {
        assert_eq!(
            safe_relative_path("dir/file.txt").unwrap(),
            PathBuf::from("dir/file.txt")
        );
        assert_eq!(
            safe_relative_path("./dir//file.txt").unwrap(),
            PathBuf::from("dir/file.txt")
        );
        assert_eq!(
            safe_relative_path("dir\\sub\\file.txt").unwrap(),
            PathBuf::from("dir/sub/file.txt")
        );
        assert_eq!(normalize_entry_name("./a//b/").as_str(), "a/b");
        assert_eq!(normalize_entry_name("a\\b").as_str(), "a/b");
    }
}
