//! Directory enumeration, entry metadata and opening files.

use crate::{FsError, gfile};
use gio::prelude::*;
use hyprfiles_core::{FileEntry, Location, classify};

const LIST_ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,standard::size,\
standard::is-hidden,standard::is-symlink,standard::is-backup,standard::content-type,\
access::can-execute,standard::symlink-target,unix::mode,time::modified,time::accessed";
const TARGET_ATTRIBUTES: &str = "standard::type,standard::size,standard::content-type,standard::is-hidden,unix::mode,time::modified";

/// Result of activating an entry (double-click / Enter).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenOutcome {
    /// The entry is a directory (or a symlink to one); navigate into it.
    Directory,
    /// The entry was handed to the default application.
    Launched,
}

/// List a directory using GIO. Hidden entries are filtered unless requested.
/// Symbolic links are never followed during enumeration; for each link an
/// extra metadata query resolves the target so directories are recognized.
pub fn list_directory(
    location: &Location,
    show_hidden: bool,
    cancellable: Option<&gio::Cancellable>,
) -> Result<Vec<FileEntry>, FsError> {
    let file = gfile(location);
    let enumerator = file.enumerate_children(
        LIST_ATTRIBUTES,
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        cancellable,
    )?;
    let mut entries = Vec::new();
    for item in enumerator {
        check_cancelled(cancellable)?;
        let info = item?;
        let name = info.name().to_string_lossy().into_owned();
        let hidden = info.is_hidden() || name.starts_with('.');
        if hidden && !show_hidden {
            continue;
        }
        let child = gfile(location).child(&name);
        entries.push(build_entry(location, &name, &child, &info, cancellable)?);
    }
    Ok(entries)
}

/// Query metadata for a single location (used after operations and for
/// details). Symbolic links are resolved for display but remain marked as links.
pub fn query_entry(location: &Location) -> Result<FileEntry, FsError> {
    let file = gfile(location);
    let info = file.query_info(
        LIST_ATTRIBUTES,
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    )?;
    let raw_name = info.name().to_string_lossy().into_owned();
    let name = if raw_name.is_empty() || raw_name == "/" {
        location.display_name()
    } else {
        raw_name
    };
    build_entry(location, &name, &file, &info, gio::Cancellable::NONE)
}

/// True when the location resolves to a directory (following symlinks).
pub fn is_directory(location: &Location) -> Result<bool, FsError> {
    let info = gfile(location).query_info(
        "standard::type",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    )?;
    Ok(info.file_type() == gio::FileType::Directory)
}

/// Resolve an entry and either report it as a directory or launch it with the
/// default application. Blocking: call from a worker thread. Never executes
/// the file directly, only asks the desktop's registered handler.
pub fn open_entry(location: &Location) -> Result<OpenOutcome, FsError> {
    if is_directory(location)? {
        return Ok(OpenOutcome::Directory);
    }
    gio::AppInfo::launch_default_for_uri(location.uri(), gio::AppLaunchContext::NONE)?;
    Ok(OpenOutcome::Launched)
}

/// Recursively compute the size of a directory (without following symlinks).
/// Returns the total number of bytes in regular files below `location`.
pub fn directory_size(
    location: &Location,
    cancellable: Option<&gio::Cancellable>,
) -> Result<u64, FsError> {
    let mut total = 0u64;
    accumulate_size(location, cancellable, &mut total)?;
    Ok(total)
}

fn accumulate_size(
    location: &Location,
    cancellable: Option<&gio::Cancellable>,
    total: &mut u64,
) -> Result<(), FsError> {
    check_cancelled(cancellable)?;
    let file = gfile(location);
    let info = file.query_info(
        "standard::type,standard::size",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        cancellable,
    )?;
    match info.file_type() {
        gio::FileType::Directory => {
            let enumerator = file.enumerate_children(
                "standard::name,standard::type,standard::size",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                cancellable,
            )?;
            for item in enumerator {
                check_cancelled(cancellable)?;
                let child_info = item?;
                let child_name = child_info.name().to_string_lossy().into_owned();
                let child_loc = location.join(&child_name);
                accumulate_size(&child_loc, cancellable, total)?;
            }
        }
        gio::FileType::Regular => {
            *total = total.saturating_add(info.size().max(0) as u64);
        }
        _ => {}
    }
    Ok(())
}

/// Build a `FileEntry` from a GIO `FileInfo`. For symlinks, a second query
/// (following the link) resolves target type and size; failures mark the link
/// as broken instead of aborting the whole listing.
fn build_entry(
    parent: &Location,
    name: &str,
    child: &gio::File,
    info: &gio::FileInfo,
    cancellable: Option<&gio::Cancellable>,
) -> Result<FileEntry, FsError> {
    let is_symlink = info.is_symlink() || info.file_type() == gio::FileType::SymbolicLink;
    let mut target_info: Option<gio::FileInfo> = None;
    if is_symlink {
        target_info = child
            .query_info(
                TARGET_ATTRIBUTES,
                gio::FileQueryInfoFlags::NONE,
                cancellable,
            )
            .ok();
    }
    let effective = target_info.as_ref().unwrap_or(info);
    let is_dir = effective.file_type() == gio::FileType::Directory
        || info.file_type() == gio::FileType::Directory;
    let broken = is_symlink
        && target_info
            .as_ref()
            .is_none_or(|t| t.file_type() == gio::FileType::SymbolicLink);
    let content_type = effective.content_type().map(|s| s.to_string()).or_else(|| {
        mime_guess::from_path(name)
            .first()
            .map(|mime| mime.essence_str().to_string())
    });
    let mode = effective
        .has_attribute("unix::mode")
        .then(|| effective.attribute_uint32("unix::mode"));
    let is_executable = (effective.has_attribute("access::can-execute")
        && effective.boolean("access::can-execute"))
        || (!is_dir && mode.is_some_and(|m| m & 0o111 != 0));
    let size = if is_dir || broken {
        None
    } else if info.file_type() == gio::FileType::Regular || target_info.is_some() {
        Some(effective.size().max(0) as u64)
    } else {
        None
    };
    let modified = effective
        .modification_date_time()
        .map(|dt| dt.to_unix())
        .or_else(|| {
            effective
                .has_attribute("time::modified")
                .then(|| effective.attribute_uint64("time::modified") as i64)
        });
    let location = Location::from_uri(child.uri().as_str());
    let kind = classify(name, content_type.as_deref(), is_dir, is_executable);
    let _ = parent;
    Ok(FileEntry {
        location,
        name: name.to_string(),
        is_dir,
        is_symlink,
        symlink_target: if is_symlink && info.has_attribute("standard::symlink-target") {
            info.symlink_target()
                .map(|path| path.to_string_lossy().into_owned())
        } else {
            None
        },
        is_broken_symlink: broken,
        is_hidden: info.is_hidden() || name.starts_with('.'),
        size,
        modified,
        mode,
        kind,
        content_type,
        is_executable,
    })
}

pub(crate) fn check_cancelled(cancellable: Option<&gio::Cancellable>) -> Result<(), FsError> {
    if cancellable.is_some_and(|c| c.is_cancelled()) {
        return Err(FsError::Cancelled);
    }
    Ok(())
}
