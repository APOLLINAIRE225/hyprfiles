//! Search engine for HyprFiles.
//!
//! The reliable path walks the filesystem directly. An optional, transparently
//! rebuildable cache (a TSV file under the user's cache directory) accelerates
//! repeated searches; it is never required and can be deleted at any time.

pub mod index;
pub mod query;
pub mod walker;

pub use index::{IndexEntry, SearchIndex, index_path};
pub use query::{MimeFilter, SearchQuery, SizeBound, TimeBound};
pub use walker::{SearchCancel, SearchEvent, SearchOutcome, search};

use thiserror::Error;

/// Errors returned by search and indexing.
#[derive(Debug, Error)]
pub enum SearchError {
    #[error("invalid search pattern: {0}")]
    InvalidPattern(String),
    #[error("operation was cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
