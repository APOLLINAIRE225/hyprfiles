//! Archive listing for every supported format.

use crate::paths::{normalize_entry_name, safe_relative_path};
use crate::{ArchiveEntryInfo, ArchiveError, ArchiveFormat, detect_format};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// List archive members without extracting data.
pub fn list_archive(
    path: &Path,
    password: Option<&str>,
) -> Result<Vec<ArchiveEntryInfo>, ArchiveError> {
    let format = detect_format(path)
        .ok_or_else(|| ArchiveError::UnsupportedFormat(path.display().to_string()))?;
    match format {
        ArchiveFormat::Zip => list_zip(path),
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz => list_tar(path, format),
        ArchiveFormat::SevenZip => list_7z(path, password),
    }
}

// Archive metadata comes from a flat record of independent attributes; a
// struct would only duplicate the field list of `ArchiveEntryInfo`.
#[allow(clippy::too_many_arguments)]
fn entry_from_raw(
    index: usize,
    raw_name: String,
    size: u64,
    compressed_size: Option<u64>,
    is_dir: bool,
    is_symlink: bool,
    encrypted: bool,
    mode: Option<u32>,
    modified: Option<i64>,
) -> ArchiveEntryInfo {
    let safe = safe_relative_path(&raw_name).is_ok();
    let normalized = normalize_entry_name(&raw_name);
    ArchiveEntryInfo {
        index,
        name: normalized,
        raw_name,
        size,
        compressed_size,
        is_dir,
        is_symlink,
        encrypted,
        mode,
        modified,
        safe,
    }
}

fn list_zip(path: &Path) -> Result<Vec<ArchiveEntryInfo>, ArchiveError> {
    let file = File::open(path)?;
    let archive = zip::ZipArchive::new(file).map_err(map_zip)?;
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let meta = archive.by_index_data(index).map_err(map_zip)?;
        let raw_name = meta.name().map_err(map_zip)?.into_owned();
        let is_dir = meta.is_dir();
        let mode = meta.unix_mode();
        let is_symlink = meta.is_symlink() || mode.is_some_and(|m| m & 0o170000 == 0o120000);
        let compressed = meta.compressed_size();
        entries.push(entry_from_raw(
            index,
            raw_name,
            meta.size(),
            Some(compressed),
            is_dir,
            is_symlink,
            meta.encrypted(),
            mode,
            None,
        ));
    }
    Ok(entries)
}

pub(crate) fn open_tar_reader(
    path: &Path,
    format: ArchiveFormat,
) -> Result<Box<dyn Read>, ArchiveError> {
    let file = File::open(path)?;
    Ok(match format {
        ArchiveFormat::Tar => Box::new(file),
        ArchiveFormat::TarGz => Box::new(flate2::read::MultiGzDecoder::new(file)),
        ArchiveFormat::TarXz => Box::new(xz2::read::XzDecoder::new(file)),
        other => return Err(ArchiveError::UnsupportedFormat(other.label().to_string())),
    })
}

fn tar_is_dir(kind: tar::EntryType) -> bool {
    matches!(kind, tar::EntryType::Directory)
}

fn tar_is_link(kind: tar::EntryType) -> bool {
    matches!(kind, tar::EntryType::Symlink | tar::EntryType::Link)
}

fn list_tar(path: &Path, format: ArchiveFormat) -> Result<Vec<ArchiveEntryInfo>, ArchiveError> {
    let mut archive = tar::Archive::new(open_tar_reader(path, format)?);
    let mut entries = Vec::new();
    for (index, entry) in archive.entries().map_err(map_tar)?.enumerate() {
        let entry = entry.map_err(map_tar)?;
        let raw_name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let kind = entry.header().entry_type();
        let size = entry.size();
        let mode = entry.header().mode().ok();
        let modified = entry.header().mtime().ok().map(|value| value as i64);
        entries.push(entry_from_raw(
            index,
            raw_name,
            size,
            None,
            tar_is_dir(kind),
            tar_is_link(kind),
            false,
            mode,
            modified,
        ));
    }
    Ok(entries)
}

pub(crate) fn list_7z_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<(sevenz_rust2::Archive, sevenz_rust2::Password), ArchiveError> {
    use sevenz_rust2::{ArchiveReader, Password};
    let password = password
        .filter(|p| !p.is_empty())
        .map(Password::new)
        .unwrap_or_else(Password::empty);
    let reader = ArchiveReader::open(path, password.clone()).map_err(map_7z)?;
    Ok((reader.archive().clone(), password))
}

fn list_7z(path: &Path, password: Option<&str>) -> Result<Vec<ArchiveEntryInfo>, ArchiveError> {
    let (archive, _password) = list_7z_with_password(path, password)?;
    Ok(archive
        .files
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let raw_name = entry.name().to_string();
            let ticks = u64::from(entry.last_modified_date());
            let modified = (ticks > 0).then(|| (ticks / 10_000_000) as i64 - 11_644_473_600);
            entry_from_raw(
                index,
                raw_name,
                entry.size(),
                None,
                entry.is_directory(),
                false,
                archive.is_file_encrypted(index),
                None,
                modified,
            )
        })
        .collect())
}

pub(crate) fn map_zip(err: zip::result::ZipError) -> ArchiveError {
    let message = err.to_string();
    let lower = message.to_ascii_lowercase();
    if lower.contains("password") {
        if lower.contains("required") || lower.contains("unsupported") && lower.contains("encrypt")
        {
            ArchiveError::PasswordRequired
        } else {
            ArchiveError::InvalidPassword(message)
        }
    } else if lower.contains("invalid archive")
        || lower.contains("corrupt")
        || lower.contains("crc")
        || lower.contains("invalid checksum")
        || lower.contains("unexpected eof")
    {
        ArchiveError::Corrupt(message)
    } else {
        ArchiveError::Format(format!("zip: {message}"))
    }
}

pub(crate) fn map_tar(err: std::io::Error) -> ArchiveError {
    let message = err.to_string();
    let lower = message.to_ascii_lowercase();
    // Truncated or damaged compressed streams and tar headers.
    if lower.contains("unexpected eof")
        || lower.contains("corrupt")
        || lower.contains("invalid")
        || lower.contains("checksum")
        || lower.contains("truncated")
    {
        ArchiveError::Corrupt(message)
    } else {
        ArchiveError::Io(err)
    }
}

pub(crate) fn map_7z(err: sevenz_rust2::Error) -> ArchiveError {
    use sevenz_rust2::Error as E;
    match err {
        E::PasswordRequired => ArchiveError::PasswordRequired,
        E::MaybeBadPassword(inner) => ArchiveError::InvalidPassword(inner.to_string()),
        E::BadSignature(_) | E::ChecksumVerificationFailed | E::NextHeaderCrcMismatch => {
            ArchiveError::Corrupt(err.to_string())
        }
        E::EntryLimitExceeded { .. }
        | E::TotalSizeLimitExceeded { .. }
        | E::MaxMemLimited { .. } => ArchiveError::LimitExceeded(err.to_string()),
        E::Io(inner, _) | E::FileOpen(inner, _) => ArchiveError::Io(inner),
        other => ArchiveError::Format(format!("7z: {other}")),
    }
}
