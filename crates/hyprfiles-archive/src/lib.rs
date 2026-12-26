//! Safe archive handling for HyprFiles.
//!
//! Supported containers: ZIP (including AES/ZipCrypto decryption and AES-256
//! encryption on creation), TAR, TAR.GZ, TAR.XZ and 7Z (LZMA2). Extraction is
//! hardened against path traversal, symlink escapes, decompression bombs and
//! permission abuse: entries are confined to the destination directory, symlink
//! and hard-link entries are skipped, setuid/setgid bits are stripped, existing
//! files are never overwritten unless explicitly requested, and entry count,
//! per-entry size, total size and compression ratio limits are enforced.

mod create;
mod extract;
mod list;
mod paths;

pub use create::{CreateOptions, CreateProgress, CreateReport, create_archive};
pub use extract::{ArchiveOptions, EntryError, ExtractReport, extract_archive};
pub use list::list_archive;
pub use paths::{normalize_entry_name, safe_destination, safe_relative_path};

use std::path::Path;
use thiserror::Error;

/// Archive container formats supported by HyprFiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
    TarXz,
    SevenZip,
}

impl ArchiveFormat {
    pub const ALL: [Self; 5] = [
        Self::Zip,
        Self::Tar,
        Self::TarGz,
        Self::TarXz,
        Self::SevenZip,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarXz => "TAR.XZ",
            Self::SevenZip => "7Z",
        }
    }

    /// Conventional file extension (without dot) used when creating.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarXz => "tar.xz",
            Self::SevenZip => "7z",
        }
    }
}

/// Metadata of one archive member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntryInfo {
    pub index: usize,
    /// Normalized name relative to the archive root (no leading slash, no `..`).
    pub name: String,
    /// Original raw name as stored in the archive.
    pub raw_name: String,
    pub size: u64,
    pub compressed_size: Option<u64>,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub encrypted: bool,
    pub mode: Option<u32>,
    pub modified: Option<i64>,
    /// False when the raw name would escape the extraction directory.
    pub safe: bool,
}

/// Errors produced by archive operations.
#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("unsupported or unknown archive format: {0}")]
    UnsupportedFormat(String),
    #[error("password required for encrypted archive")]
    PasswordRequired,
    #[error("invalid password or corrupted encrypted data: {0}")]
    InvalidPassword(String),
    #[error("unsafe archive entry rejected: {0}")]
    UnsafePath(String),
    #[error("archive limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("archive is corrupt: {0}")]
    Corrupt(String),
    #[error("operation was cancelled")]
    Cancelled,
    #[error("destination already exists: {0}")]
    Conflict(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Format(String),
}

impl ArchiveError {
    /// Errors that must abort the whole extraction instead of being recorded
    /// against a single entry.
    pub(crate) fn is_fatal(&self) -> bool {
        matches!(
            self,
            Self::Cancelled | Self::LimitExceeded(_) | Self::UnsafePath(_) | Self::Corrupt(_)
        )
    }
}

/// Detect the archive format from a file name. Only unambiguous suffixes are
/// recognized; unknown names return `None`.
pub fn format_from_name(name: &str) -> Option<ArchiveFormat> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some(ArchiveFormat::TarGz)
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        Some(ArchiveFormat::TarXz)
    } else if lower.ends_with(".tar") {
        Some(ArchiveFormat::Tar)
    } else if lower.ends_with(".zip") {
        Some(ArchiveFormat::Zip)
    } else if lower.ends_with(".7z") {
        Some(ArchiveFormat::SevenZip)
    } else {
        None
    }
}

/// True when the file name looks like an archive supported by HyprFiles.
pub fn is_archive_name(name: &str) -> bool {
    format_from_name(name).is_some()
}

/// Detect format from a path.
pub fn detect_format(path: &Path) -> Option<ArchiveFormat> {
    let name = path.file_name()?.to_string_lossy();
    format_from_name(&name)
}

/// Extract every entry of an archive into `dest`.
pub fn extract_all(
    path: &Path,
    dest: &Path,
    options: &ArchiveOptions,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(extract::ExtractProgress),
) -> Result<ExtractReport, ArchiveError> {
    extract::extract_archive(path, dest, options, cancel, progress)
}
