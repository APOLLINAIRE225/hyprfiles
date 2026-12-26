//! Undo/redo support for common file operations.
//!
//! Each [`UndoAction`] stores the exact paths affected by an operation and can
//! execute both its inverse (`undo`) and forward operation (`redo`). Entries are
//! updated in place when a trash/restore cycle produces a new trash location.
//! Operations never overwrite an existing path unless the original operation
//! explicitly replaced it; such non-reversible transfers are not recorded by
//! the UI.

use crate::listing::list_directory;
use crate::operations::{
    create_directory, create_file, create_symlink, delete_permanently, exists, rename,
    restore_from_trash, trash,
};
use crate::{FsError, gfile};
use gio::prelude::*;
use hyprfiles_core::Location;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// A pair of locations affected by rename/copy/move operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePair {
    pub from: Location,
    pub to: Location,
}

/// A trashed item and the trash location currently holding it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashPair {
    /// Restored/original path where the item lives when it is not in Trash.
    pub original: Location,
    pub trash: Location,
}

/// An entry created by a create-file/folder/symlink operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreatedEntry {
    File(Location),
    Directory(Location),
    Symlink { link: Location, target: Location },
}

/// Reversible file-system action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoAction {
    Create { entries: Vec<CreatedEntry> },
    Rename { pairs: Vec<FilePair> },
    Copy { pairs: Vec<FilePair> },
    Move { pairs: Vec<FilePair> },
    Trash { pairs: Vec<TrashPair> },
    RestoreTrash { pairs: Vec<TrashPair> },
}

/// A labelled undo-stack entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoEntry {
    pub label: String,
    pub action: UndoAction,
}

impl UndoEntry {
    pub fn new(label: impl Into<String>, action: UndoAction) -> Self {
        Self {
            label: label.into(),
            action,
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), FsError> {
    if cancel.load(Ordering::SeqCst) {
        Err(FsError::Cancelled)
    } else {
        Ok(())
    }
}

fn remove_path(location: &Location) -> Result<(), FsError> {
    if !exists(location) {
        return Err(FsError::NotFound(location.display_path()));
    }
    delete_permanently(location)
}

fn copy_local_recursive(source: &Path, destination: &Path) -> Result<(), FsError> {
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(source)?;
        std::os::unix::fs::symlink(target, destination)?;
    } else if meta.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_local_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
        let _ = fs::set_permissions(
            destination,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o7777),
        );
    } else if meta.is_file() {
        fs::copy(source, destination)?;
        let _ = fs::set_permissions(
            destination,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o7777),
        );
    } else {
        return Err(FsError::Unsupported(format!(
            "cannot copy special file {}",
            source.display()
        )));
    }
    Ok(())
}

fn move_local(source: &Path, destination: &Path) -> Result<(), FsError> {
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(18) => {
            // EXDEV: cross-filesystem move falls back to recursive copy+delete.
            copy_local_recursive(source, destination)?;
            let meta = fs::symlink_metadata(source)?;
            if meta.is_dir() {
                fs::remove_dir_all(source)?;
            } else {
                fs::remove_file(source)?;
            }
            Ok(())
        }
        Err(err) => Err(FsError::Io(err)),
    }
}

fn copy_path(source: &Location, destination: &Location) -> Result<(), FsError> {
    if !exists(source) {
        return Err(FsError::NotFound(source.display_path()));
    }
    if exists(destination) {
        return Err(FsError::AlreadyExists(destination.display_path()));
    }
    if let Some(parent) = destination.parent()
        && !exists(&parent)
    {
        return Err(FsError::NotFound(parent.display_path()));
    }
    if let (Some(source_path), Some(destination_path)) =
        (source.to_file_path(), destination.to_file_path())
    {
        return copy_local_recursive(&source_path, &destination_path);
    }
    gfile(source)
        .copy(
            &gfile(destination),
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
            gio::Cancellable::NONE,
            None,
        )
        .map_err(FsError::Gio)
}

fn move_path(source: &Location, destination: &Location) -> Result<(), FsError> {
    if !exists(source) {
        return Err(FsError::NotFound(source.display_path()));
    }
    if exists(destination) {
        return Err(FsError::AlreadyExists(destination.display_path()));
    }
    if let Some(parent) = destination.parent()
        && !exists(&parent)
    {
        return Err(FsError::NotFound(parent.display_path()));
    }
    if let (Some(source_path), Some(destination_path)) =
        (source.to_file_path(), destination.to_file_path())
    {
        return move_local(&source_path, &destination_path);
    }
    gfile(source)
        .move_(
            &gfile(destination),
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
            gio::Cancellable::NONE,
            None,
        )
        .map_err(FsError::Gio)
}

fn trash_matches(original_path: &Path) -> Vec<Location> {
    let trash_root = gio::File::for_uri("trash:///");
    let Ok(enumerator) = trash_root.enumerate_children(
        "standard::name,trash::orig-path",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    ) else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for info in enumerator.flatten() {
        let Some(original) = info
            .attribute_as_string("trash::orig-path")
            .or_else(|| info.attribute_byte_string("trash::orig-path"))
        else {
            continue;
        };
        if Path::new(original.as_str()) == original_path {
            let child = trash_root.child(info.name());
            matches.push(Location::from_uri(child.uri().as_str()));
        }
    }
    matches
}

/// Trash `location` and return the new trash URI when it can be identified.
/// The move itself succeeds even if the trash backend cannot enumerate the
/// item afterwards (the caller simply cannot record an undo entry).
pub fn trash_with_record(location: &Location) -> Result<Option<TrashPair>, FsError> {
    let original_path = location.to_file_path();
    let before: HashSet<String> = original_path
        .as_ref()
        .map(|path| {
            trash_matches(path)
                .into_iter()
                .map(|item| item.uri().to_string())
                .collect()
        })
        .unwrap_or_default();
    trash(location)?;
    let Some(path) = original_path else {
        return Ok(None);
    };
    for item in trash_matches(&path) {
        if !before.contains(item.uri()) {
            return Ok(Some(TrashPair {
                original: location.clone(),
                trash: item,
            }));
        }
    }
    Ok(None)
}

impl UndoAction {
    /// Execute the inverse operation.
    pub fn undo(&mut self, cancel: &AtomicBool) -> Result<(), FsError> {
        check_cancel(cancel)?;
        match self {
            Self::Create { entries } => {
                for entry in entries.iter().rev() {
                    check_cancel(cancel)?;
                    match entry {
                        CreatedEntry::File(location)
                        | CreatedEntry::Symlink { link: location, .. } => {
                            remove_path(location)?;
                        }
                        CreatedEntry::Directory(location) => {
                            if !exists(location) {
                                return Err(FsError::NotFound(location.display_path()));
                            }
                            let children = list_directory(location, true, None)?;
                            if !children.is_empty() {
                                return Err(FsError::Unsupported(format!(
                                    "{} is no longer empty",
                                    location.display_path()
                                )));
                            }
                            delete_permanently(location)?;
                        }
                    }
                }
            }
            Self::Rename { pairs } => {
                for pair in pairs.iter_mut().rev() {
                    check_cancel(cancel)?;
                    let name = pair.from.basename().ok_or_else(|| {
                        FsError::Unsupported("cannot restore a root location".to_string())
                    })?;
                    let restored = rename(&pair.to, &name)?;
                    pair.from = restored;
                }
            }
            Self::Copy { pairs } => {
                for pair in pairs.iter().rev() {
                    check_cancel(cancel)?;
                    remove_path(&pair.to)?;
                }
            }
            Self::Move { pairs } => {
                for pair in pairs.iter().rev() {
                    check_cancel(cancel)?;
                    move_path(&pair.to, &pair.from)?;
                }
            }
            Self::Trash { pairs } => {
                for pair in pairs.iter_mut().rev() {
                    check_cancel(cancel)?;
                    let restored = restore_from_trash(&pair.trash)?;
                    pair.original = restored;
                }
            }
            Self::RestoreTrash { pairs } => {
                for pair in pairs.iter_mut().rev() {
                    check_cancel(cancel)?;
                    let Some(new_pair) = trash_with_record(&pair.original)? else {
                        return Err(FsError::Unsupported(
                            "could not track the trashed item for undo".to_string(),
                        ));
                    };
                    pair.trash = new_pair.trash;
                }
            }
        }
        Ok(())
    }

    /// Execute the original forward operation again.
    pub fn redo(&mut self, cancel: &AtomicBool) -> Result<(), FsError> {
        check_cancel(cancel)?;
        match self {
            Self::Create { entries } => {
                for entry in entries.iter_mut() {
                    check_cancel(cancel)?;
                    match entry {
                        CreatedEntry::File(location) => {
                            let parent = location.parent().ok_or_else(|| {
                                FsError::Unsupported("cannot create a root location".to_string())
                            })?;
                            let name = location.basename().ok_or_else(|| {
                                FsError::Unsupported("location has no file name".to_string())
                            })?;
                            *location = create_file(&parent, &name)?;
                        }
                        CreatedEntry::Directory(location) => {
                            let parent = location.parent().ok_or_else(|| {
                                FsError::Unsupported("cannot create a root location".to_string())
                            })?;
                            let name = location.basename().ok_or_else(|| {
                                FsError::Unsupported("location has no file name".to_string())
                            })?;
                            *location = create_directory(&parent, &name)?;
                        }
                        CreatedEntry::Symlink { link, target } => {
                            let parent = link.parent().ok_or_else(|| {
                                FsError::Unsupported("cannot create a root location".to_string())
                            })?;
                            let name = link.basename().ok_or_else(|| {
                                FsError::Unsupported("location has no file name".to_string())
                            })?;
                            *link = create_symlink(target, &parent, Some(&name))?;
                        }
                    }
                }
            }
            Self::Rename { pairs } => {
                for pair in pairs.iter_mut() {
                    check_cancel(cancel)?;
                    let name = pair.to.basename().ok_or_else(|| {
                        FsError::Unsupported("cannot rename a root location".to_string())
                    })?;
                    pair.to = rename(&pair.from, &name)?;
                }
            }
            Self::Copy { pairs } => {
                for pair in pairs.iter() {
                    check_cancel(cancel)?;
                    copy_path(&pair.from, &pair.to)?;
                }
            }
            Self::Move { pairs } => {
                for pair in pairs.iter() {
                    check_cancel(cancel)?;
                    move_path(&pair.from, &pair.to)?;
                }
            }
            Self::Trash { pairs } => {
                for pair in pairs.iter_mut() {
                    check_cancel(cancel)?;
                    let Some(new_pair) = trash_with_record(&pair.original)? else {
                        return Err(FsError::Unsupported(
                            "could not track the trashed item for redo".to_string(),
                        ));
                    };
                    pair.trash = new_pair.trash;
                }
            }
            Self::RestoreTrash { pairs } => {
                for pair in pairs.iter_mut() {
                    check_cancel(cancel)?;
                    let restored = restore_from_trash(&pair.trash)?;
                    pair.original = restored;
                }
            }
        }
        Ok(())
    }
}
