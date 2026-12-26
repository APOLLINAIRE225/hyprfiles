//! Core domain types for HyprFiles.
//!
//! This crate is deliberately free of GTK and GIO: it defines the data model
//! (locations, file entries, sorting, formatting) shared by every other crate,
//! so that business rules can be unit-tested without a display server.

pub mod entry;
pub mod format;
pub mod location;
pub mod sorting;
pub mod view;

pub use entry::{FileEntry, FileKind, classify};
pub use format::{format_eta, format_mode, format_size, format_speed};
pub use location::{Breadcrumb, Location, LocationError};
pub use sorting::{SortKey, SortOrder, SortSpec, compare_entries, sort_entries};
pub use view::ViewKind;
