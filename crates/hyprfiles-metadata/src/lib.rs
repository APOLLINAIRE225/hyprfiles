//! Metadata, checksums and file analysis for HyprFiles.
//!
//! This crate only reads local files and never executes them. Long-running
//! functions accept an `AtomicBool` cancel flag and report progress through
//! callbacks so callers can keep the GTK main loop responsive.

pub mod analysis;
pub mod checksum;
pub mod details;

pub use analysis::{Comparison, DuplicateGroup, DuplicateReport, compare_files, find_duplicates};
pub use checksum::{ChecksumAlgorithm, ChecksumOutcome, hash_file};
pub use details::{FileDetails, OwnerResolver, inspect, inspect_with};

use thiserror::Error;

/// Errors produced by metadata analysis.
#[derive(Debug, Error)]
pub enum MetadataError {
    #[error("operation was cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a regular file: {0}")]
    NotRegularFile(String),
    #[error("{0}")]
    Invalid(String),
}
