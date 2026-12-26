//! UNIX permission helpers: read/write/execute bit editing, octal parsing and
//! recursive changes behind an explicit confirmation gate.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

/// Errors raised by permission operations.
#[derive(Debug, Error)]
pub enum PermissionError {
    #[error("invalid octal mode: {0} (expected 3 or 4 octal digits, e.g. 755 or 0644)")]
    InvalidOctal(String),
    #[error("refusing to change permissions through a symbolic link: {0}")]
    SymlinkNotSupported(String),
    #[error("recursive permission changes require explicit confirmation")]
    ConfirmationRequired,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Read/write/execute bits for one permission class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PermissionBits {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl PermissionBits {
    pub fn to_bits(self) -> u32 {
        (self.read as u32) * 4 + (self.write as u32) * 2 + (self.execute as u32)
    }

    pub fn from_bits(bits: u32) -> Self {
        Self {
            read: bits & 4 != 0,
            write: bits & 2 != 0,
            execute: bits & 1 != 0,
        }
    }

    pub fn rwx(self) -> String {
        [
            if self.read { 'r' } else { '-' },
            if self.write { 'w' } else { '-' },
            if self.execute { 'x' } else { '-' },
        ]
        .iter()
        .collect()
    }
}

/// Full UNIX permission set (owner/group/other plus special bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Permissions {
    pub owner: PermissionBits,
    pub group: PermissionBits,
    pub other: PermissionBits,
    pub setuid: bool,
    pub setgid: bool,
    pub sticky: bool,
}

impl Permissions {
    /// Extract the low 12 bits from a mode.
    pub fn from_mode(mode: u32) -> Self {
        let bits = |shift: u32| PermissionBits::from_bits((mode >> shift) & 0o7);
        Self {
            owner: bits(6),
            group: bits(3),
            other: bits(0),
            setuid: mode & 0o4000 != 0,
            setgid: mode & 0o2000 != 0,
            sticky: mode & 0o1000 != 0,
        }
    }

    /// Assemble the 12 permission bits (no file type bits).
    pub fn to_mode(self) -> u32 {
        (self.owner.to_bits() << 6)
            | (self.group.to_bits() << 3)
            | self.other.to_bits()
            | ((self.setuid as u32) * 0o4000)
            | ((self.setgid as u32) * 0o2000)
            | ((self.sticky as u32) * 0o1000)
    }

    /// Four-digit octal representation, e.g. `0755`.
    pub fn octal(self) -> String {
        format!("{:04o}", self.to_mode())
    }

    /// Nine-character `rwxr-xr-x` string.
    pub fn rwx_string(self) -> String {
        format!(
            "{}{}{}",
            self.owner.rwx(),
            self.group.rwx(),
            self.other.rwx()
        )
    }

    /// Parse an octal mode (3 or 4 digits, optional `0o` prefix).
    pub fn parse_octal(text: &str) -> Result<u32, PermissionError> {
        parse_octal(text)
    }
}

/// Parse an octal permission string into permission bits (0..=0o7777).
pub fn parse_octal(text: &str) -> Result<u32, PermissionError> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
        .unwrap_or(trimmed);
    if !(3..=4).contains(&digits.len()) || !digits.chars().all(|c| ('0'..='7').contains(&c)) {
        return Err(PermissionError::InvalidOctal(text.to_string()));
    }
    u32::from_str_radix(digits, 8).map_err(|_| PermissionError::InvalidOctal(text.to_string()))
}

/// Apply a mode to a single path. Symbolic links are rejected so the target
/// outside the selected tree is never modified.
pub fn set_mode(path: &Path, mode: u32) -> Result<(), PermissionError> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(PermissionError::SymlinkNotSupported(
            path.display().to_string(),
        ));
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777))?;
    Ok(())
}

/// Outcome of a recursive permission change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecursiveReport {
    pub changed: u64,
    pub skipped_symlinks: u64,
    pub errors: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

/// Recursively apply `mode` below `root` (including `root`). Symbolic links
/// are skipped, never followed. Requires `confirmed == true`; without it the
/// function refuses before touching anything. Per-entry errors are collected
/// so one unreadable file does not abort the rest.
pub fn set_mode_recursive(
    root: &Path,
    mode: u32,
    confirmed: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<RecursiveReport, PermissionError> {
    if !confirmed {
        return Err(PermissionError::ConfirmationRequired);
    }
    let mut report = RecursiveReport::default();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) => {
                report.errors.push((path, err.to_string()));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            report.skipped_symlinks += 1;
            continue;
        }
        match std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o7777)) {
            Ok(()) => {
                report.changed += 1;
                progress(report.changed);
            }
            Err(err) => report.errors.push((path.clone(), err.to_string())),
        }
        if meta.is_dir() {
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => stack.push(entry.path()),
                            Err(err) => report.errors.push((path.clone(), err.to_string())),
                        }
                    }
                }
                Err(err) => report.errors.push((path.clone(), err.to_string())),
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode_of(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    fn octal_parsing() {
        assert_eq!(parse_octal("755").unwrap(), 0o755);
        assert_eq!(parse_octal("0o644").unwrap(), 0o644);
        assert_eq!(parse_octal(" 4755 ").unwrap(), 0o4755);
        assert_eq!(parse_octal("1777").unwrap(), 0o1777);
        assert!(parse_octal("888").is_err());
        assert!(parse_octal("75").is_err());
        assert!(parse_octal("07555").is_err());
        assert!(parse_octal("rwx").is_err());
        assert!(parse_octal("").is_err());
    }

    #[test]
    fn bits_roundtrip_and_formatting() {
        let perms = Permissions::from_mode(0o4755);
        assert_eq!(perms.octal(), "4755");
        assert_eq!(perms.rwx_string(), "rwxr-xr-x");
        assert!(perms.setuid && !perms.setgid && !perms.sticky);
        assert_eq!(perms.to_mode(), 0o4755);
        let restored = Permissions::from_mode(perms.to_mode());
        assert_eq!(restored, perms);
        let bits = PermissionBits::from_bits(0b101);
        assert_eq!((bits.read, bits.write, bits.execute), (true, false, true));
        assert_eq!(bits.to_bits(), 0b101);
    }

    #[test]
    fn set_mode_refuses_symlinks_and_updates_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file.txt");
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        set_mode(&file, 0o640).unwrap();
        assert_eq!(mode_of(&file), 0o640);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(matches!(
            set_mode(&link, 0o777),
            Err(PermissionError::SymlinkNotSupported(_))
        ));
        assert_eq!(mode_of(&file), 0o640, "link target must stay untouched");
    }

    #[test]
    fn recursive_change_requires_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let cancel = AtomicBool::new(false);
        let result = set_mode_recursive(dir.path(), 0o755, false, &cancel, |_| {});
        assert!(matches!(result, Err(PermissionError::ConfirmationRequired)));
        assert_eq!(mode_of(&file), 0o600);
    }

    #[test]
    fn recursive_change_skips_symlinks_and_applies_everywhere() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("victim.txt");
        std::fs::write(&outside_file, b"v").unwrap();
        std::fs::set_permissions(&outside_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let inner = sub.join("inner.txt");
        std::fs::write(&inner, b"i").unwrap();
        let link = sub.join("link");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();

        let cancel = AtomicBool::new(false);
        let mut ticks = 0;
        let report = set_mode_recursive(dir.path(), 0o750, true, &cancel, |_| ticks += 1).unwrap();
        assert!(!report.cancelled);
        assert!(report.errors.is_empty());
        assert_eq!(report.skipped_symlinks, 1);
        assert_eq!(report.changed, 3, "root, sub and inner file");
        assert_eq!(ticks, 3);
        assert_eq!(mode_of(dir.path()), 0o750);
        assert_eq!(mode_of(&sub), 0o750);
        assert_eq!(mode_of(&inner), 0o750);
        assert_eq!(
            mode_of(&outside_file),
            0o600,
            "symlink target must not change"
        );
    }
}
