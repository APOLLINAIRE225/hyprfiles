//! File system integration built on GIO/GFile.
//!
//! All functions here are synchronous and cancellable so they can be called
//! from worker threads without blocking the GTK main loop. Remote GIO schemes
//! (SFTP, SMB, trash, recent, ...) go through the same code path as local
//! files whenever GIO supports the operation.

pub mod listing;
pub mod names;
pub mod operations;
pub mod undo;

pub use listing::{
    OpenOutcome, directory_size, is_directory, list_directory, open_entry, query_entry,
};
pub use names::{split_stem, suggest_unique_name, validate_name};
pub use operations::{
    create_directory, create_file, create_symlink, delete_permanently, duplicate, exists, rename,
    restore_from_trash, trash, unique_location,
};
pub use undo::{CreatedEntry, FilePair, TrashPair, UndoAction, UndoEntry, trash_with_record};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

/// Errors returned by file system operations.
#[derive(Debug, Error)]
pub enum FsError {
    #[error("{0}")]
    Gio(#[from] glib::Error),
    #[error("invalid name: {0}")]
    InvalidName(String),
    #[error("operation was cancelled")]
    Cancelled,
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("already exists: {0}")]
    AlreadyExists(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("refusing to operate on a protected location: {0}")]
    Protected(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Convert a user-facing location into a `GFile`.
pub(crate) fn gfile(location: &hyprfiles_core::Location) -> gio::File {
    gio::File::for_uri(location.uri())
}

/// A cancel token shared with worker threads. Wrapping an `AtomicBool` keeps
/// cancellation cheap for pure-Rust loops while GIO calls use `Cancellable`.
#[derive(Clone, Debug, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
