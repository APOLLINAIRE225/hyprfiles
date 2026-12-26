//! Mutating file operations built on GIO/GFile.

use crate::listing::check_cancelled;
use crate::names::{duplicate_name, suggest_unique_name, validate_name};
use crate::{FsError, gfile};
use gio::prelude::*;
use hyprfiles_core::Location;

/// Check whether a location exists (a broken symlink counts as existing).
pub fn exists(location: &Location) -> bool {
    gfile(location)
        .query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            gio::Cancellable::NONE,
        )
        .is_ok()
}

/// Return a location in `parent` whose name does not exist yet.
pub fn unique_location(parent: &Location, name: &str, is_dir: bool) -> Result<Location, FsError> {
    validate_name(name)?;
    let unique = suggest_unique_name(parent, name, is_dir)?;
    Ok(parent.join(&unique))
}

/// Create an empty file. Fails if the destination already exists.
pub fn create_file(parent: &Location, name: &str) -> Result<Location, FsError> {
    validate_name(name)?;
    let location = parent.join(name);
    if exists(&location) {
        return Err(FsError::AlreadyExists(location.display_path()));
    }
    let stream = gfile(&location).create(gio::FileCreateFlags::NONE, gio::Cancellable::NONE)?;
    stream.close(gio::Cancellable::NONE)?;
    Ok(location)
}

/// Create a directory. Fails if the destination already exists.
pub fn create_directory(parent: &Location, name: &str) -> Result<Location, FsError> {
    validate_name(name)?;
    let location = parent.join(name);
    if exists(&location) {
        return Err(FsError::AlreadyExists(location.display_path()));
    }
    gfile(&location).make_directory(gio::Cancellable::NONE)?;
    Ok(location)
}

/// Rename an entry inside its parent directory. Never overwrites.
pub fn rename(location: &Location, new_name: &str) -> Result<Location, FsError> {
    validate_name(new_name)?;
    let parent = location
        .parent()
        .ok_or_else(|| FsError::Unsupported("cannot rename a root location".to_string()))?;
    if location.basename().as_deref() == Some(new_name) {
        return Ok(location.clone());
    }
    let destination = parent.join(new_name);
    if destination != *location && exists(&destination) {
        return Err(FsError::AlreadyExists(destination.display_path()));
    }
    let renamed = gfile(location).set_display_name(new_name, gio::Cancellable::NONE)?;
    Ok(Location::from_uri(renamed.uri().as_str()))
}

/// Duplicate a regular file (or symlink) next to itself, picking a unique
/// `name (copy).ext` style name. Directories are not supported.
pub fn duplicate(location: &Location) -> Result<Location, FsError> {
    let file = gfile(location);
    let info = file.query_info(
        "standard::type",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    )?;
    if info.file_type() == gio::FileType::Directory {
        return Err(FsError::Unsupported(
            "duplicating folders is not supported".to_string(),
        ));
    }
    let parent = location
        .parent()
        .ok_or_else(|| FsError::Unsupported("cannot duplicate a root location".to_string()))?;
    let name = location
        .basename()
        .ok_or_else(|| FsError::Unsupported("location has no file name".to_string()))?;
    let base = duplicate_name(&name, false);
    let unique = suggest_unique_name(&parent, &base, false)?;
    let destination = parent.join(&unique);
    file.copy(
        &gfile(&destination),
        gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
        None,
    )?;
    Ok(destination)
}

/// Create a symbolic link in `parent` pointing at `target`.
/// For local targets the link stores the absolute path; for remote targets
/// the target URI is used. The link name defaults to the target basename.
pub fn create_symlink(
    target: &Location,
    parent: &Location,
    name: Option<&str>,
) -> Result<Location, FsError> {
    let default_name = target.basename().unwrap_or_else(|| target.display_name());
    let link_name = name.unwrap_or(&default_name);
    validate_name(link_name)?;
    let link = parent.join(link_name);
    if exists(&link) {
        return Err(FsError::AlreadyExists(link.display_path()));
    }
    let value = match (target.to_file_path(), parent.to_file_path()) {
        (Some(path), Some(_)) => path.to_string_lossy().into_owned(),
        _ => target.uri().to_string(),
    };
    gfile(&link).make_symbolic_link(std::path::Path::new(&value), gio::Cancellable::NONE)?;
    Ok(link)
}

/// Move an entry to the desktop trash (restorable). Uses the GIO trash backend.
pub fn trash(location: &Location) -> Result<(), FsError> {
    guard_not_root(location)?;
    let cancellable = gio::Cancellable::new();
    gfile(location).trash(Some(&cancellable))?;
    Ok(())
}

/// Restore an item from the desktop trash to its recorded original path.
/// Never overwrites an existing file at the original location.
pub fn restore_from_trash(location: &Location) -> Result<Location, FsError> {
    if !location.is_trash() {
        return Err(FsError::Unsupported(
            "only items inside Trash can be restored".to_string(),
        ));
    }
    let file = gfile(location);
    let info = file.query_info(
        "trash::orig-path",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    )?;
    let original = info
        .attribute_byte_string("trash::orig-path")
        .or_else(|| info.attribute_as_string("trash::orig-path"))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            FsError::Unsupported("the trash item has no recorded original path".to_string())
        })?;
    let original_path = std::path::PathBuf::from(original.as_str());
    let destination = gio::File::for_path(&original_path);
    if destination
        .query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            gio::Cancellable::NONE,
        )
        .is_ok()
    {
        return Err(FsError::AlreadyExists(original_path.display().to_string()));
    }
    match file.move_(
        &destination,
        gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
        None,
    ) {
        Ok(()) => {}
        Err(move_err) => {
            // Some trash backends do not implement a direct move; copy out and
            // delete the trash entry. The destination was verified to be free.
            file.copy(
                &destination,
                gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
                gio::Cancellable::NONE,
                None,
            )
            .map_err(|_| move_err)?;
            file.delete(gio::Cancellable::NONE)?;
        }
    }
    Ok(Location::from_path(&original_path))
}

/// Recursively delete an entry permanently. Symbolic links are removed
/// without following them, so targets outside the tree are never touched.
pub fn delete_permanently(location: &Location) -> Result<(), FsError> {
    guard_not_root(location)?;
    delete_recursive(location, gio::Cancellable::NONE)
}

fn delete_recursive(
    location: &Location,
    cancellable: Option<&gio::Cancellable>,
) -> Result<(), FsError> {
    check_cancelled(cancellable)?;
    let file = gfile(location);
    let info = file.query_info(
        "standard::type",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        cancellable,
    )?;
    match info.file_type() {
        gio::FileType::Directory => {
            {
                let enumerator = file.enumerate_children(
                    "standard::name",
                    gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    cancellable,
                )?;
                for item in enumerator {
                    check_cancelled(cancellable)?;
                    let child_name = item?.name().to_string_lossy().into_owned();
                    delete_recursive(&location.join(&child_name), cancellable)?;
                }
            }
            file.delete(cancellable)?;
        }
        gio::FileType::SymbolicLink => file.delete(cancellable)?,
        _ => file.delete(cancellable)?,
    }
    Ok(())
}

fn guard_not_root(location: &Location) -> Result<(), FsError> {
    if *location == Location::root()
        || *location == Location::home()
        || *location == Location::trash()
        || location.basename().is_none()
    {
        return Err(FsError::Protected(location.uri().to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_locations_are_rejected() {
        assert!(matches!(
            delete_permanently(&Location::root()),
            Err(FsError::Protected(_))
        ));
        assert!(matches!(
            trash(&Location::home()),
            Err(FsError::Protected(_))
        ));
        assert!(matches!(
            delete_permanently(&Location::trash()),
            Err(FsError::Protected(_))
        ));
    }
}
