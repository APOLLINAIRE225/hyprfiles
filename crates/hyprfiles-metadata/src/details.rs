//! Detailed UNIX metadata for the properties dialog.

use crate::MetadataError;
use hyprfiles_core::format_mode;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Complete metadata snapshot of one local path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDetails {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub symlink_target: Option<PathBuf>,
    pub size: u64,
    pub target_size: Option<u64>,
    pub mode: u32,
    pub permissions: String,
    pub uid: u32,
    pub gid: u32,
    pub owner: String,
    pub group: String,
    pub mime: String,
    /// Modification time (seconds since epoch).
    pub modified: Option<i64>,
    /// Last access time (seconds since epoch).
    pub accessed: Option<i64>,
    /// Inode change time (seconds since epoch).
    pub changed: Option<i64>,
    pub inode: u64,
    pub hard_links: u64,
    pub blocks: u64,
    pub readonly: bool,
    pub executable: bool,
}

/// Resolves numeric user/group ids to names.
pub trait OwnerResolver {
    fn user(&self, uid: u32) -> Option<String>;
    fn group(&self, gid: u32) -> Option<String>;
}

/// Resolver backed by `/etc/passwd` and `/etc/group`.
#[derive(Clone, Debug, Default)]
pub struct SystemOwners;

impl OwnerResolver for SystemOwners {
    fn user(&self, uid: u32) -> Option<String> {
        lookup_colon_file("/etc/passwd", uid)
    }

    fn group(&self, gid: u32) -> Option<String> {
        lookup_colon_file("/etc/group", gid)
    }
}

fn lookup_colon_file(path: &str, id: u32) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let _password = fields.next()?;
        let id_field = fields.next()?;
        if id_field.parse::<u32>().ok() == Some(id) {
            return Some(name.to_string());
        }
    }
    None
}

/// Inspect a local path using the system user/group database.
pub fn inspect(path: &Path) -> Result<FileDetails, MetadataError> {
    inspect_with(path, &SystemOwners)
}

/// Inspect a local path with a custom owner/group resolver (used in tests).
pub fn inspect_with(
    path: &Path,
    owners: &impl OwnerResolver,
) -> Result<FileDetails, MetadataError> {
    let link_meta = std::fs::symlink_metadata(path)?;
    let is_symlink = link_meta.file_type().is_symlink();
    let symlink_target = if is_symlink {
        std::fs::read_link(path).ok()
    } else {
        None
    };
    let target_meta = if is_symlink {
        std::fs::metadata(path).ok()
    } else {
        None
    };
    let effective: &Metadata = target_meta.as_ref().unwrap_or(&link_meta);
    let is_dir = effective.is_dir();
    let uid = link_meta.uid();
    let gid = link_meta.gid();
    let mode = link_meta.mode();
    let mime = if is_dir {
        "inode/directory".to_string()
    } else {
        mime_guess::from_path(path)
            .first()
            .map(|m| m.essence_str().to_string())
            .unwrap_or_default()
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".to_string());
    let target_size = target_meta.as_ref().map(|m| m.len());
    Ok(FileDetails {
        path: path.to_path_buf(),
        name,
        is_dir,
        is_symlink,
        symlink_target,
        size: if is_dir {
            0
        } else {
            target_meta.as_ref().map_or(link_meta.len(), |m| m.len())
        },
        target_size: target_size.filter(|_| is_symlink && !is_dir),
        mode,
        permissions: format_mode(mode),
        uid,
        gid,
        owner: owners.user(uid).unwrap_or_else(|| uid.to_string()),
        group: owners.group(gid).unwrap_or_else(|| gid.to_string()),
        mime,
        modified: Some(link_meta.mtime()),
        accessed: Some(link_meta.atime()),
        changed: Some(link_meta.ctime()),
        inode: link_meta.ino(),
        hard_links: link_meta.nlink(),
        blocks: link_meta.blocks(),
        readonly: effective.permissions().readonly() || mode & 0o222 == 0,
        executable: effective.is_file() && mode & 0o111 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct FixedOwners;

    impl OwnerResolver for FixedOwners {
        fn user(&self, uid: u32) -> Option<String> {
            (uid == 1000).then(|| "alice".to_string())
        }
        fn group(&self, gid: u32) -> Option<String> {
            (gid == 100).then(|| "users".to_string())
        }
    }

    #[test]
    fn inspect_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.sh");
        std::fs::write(&path, b"#!/bin/sh\necho hi\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let details = inspect_with(&path, &FixedOwners).unwrap();
        assert_eq!(details.name, "script.sh");
        assert!(!details.is_dir && !details.is_symlink);
        assert_eq!(details.permissions, "-rwxr-xr-x");
        assert!(details.executable);
        assert!(!details.readonly);
        assert_eq!(details.size, 18);
        assert_eq!(details.mode & 0o777, 0o755);
        assert!(details.modified.is_some());
        let expected = if details.uid == 1000 {
            "alice".to_string()
        } else {
            details.uid.to_string()
        };
        assert_eq!(details.owner, expected);
    }

    #[test]
    fn inspect_symlink_keeps_link_mode_and_reports_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.txt");
        std::fs::write(&target, b"12345").unwrap();
        let link = dir.path().join("link.txt");
        symlink(&target, &link).unwrap();
        let details = inspect_with(&link, &FixedOwners).unwrap();
        assert!(details.is_symlink);
        assert!(!details.is_dir);
        assert_eq!(details.symlink_target.as_deref(), Some(target.as_path()));
        assert_eq!(details.size, 5);
        assert_eq!(details.target_size, Some(5));
        assert!(details.permissions.starts_with('l'));
        assert_eq!(details.mime, "text/plain");
    }

    #[test]
    fn inspect_directory_and_system_resolver() {
        let dir = tempfile::tempdir().unwrap();
        let details = inspect(dir.path()).unwrap();
        assert!(details.is_dir);
        assert_eq!(details.mime, "inode/directory");
        assert_eq!(details.permissions.chars().next(), Some('d'));
        // The current process user must resolve to a non-empty name.
        assert!(!details.owner.is_empty());
        assert!(!details.group.is_empty());
    }
}
