//! Byte-level file comparison and on-demand duplicate detection.

use crate::checksum::hash_file;
use crate::{ChecksumAlgorithm, MetadataError};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const COMPARE_CHUNK: usize = 1024 * 1024;

/// Result of comparing two files byte by byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub equal: bool,
    pub first_difference: Option<u64>,
    pub len_a: u64,
    pub len_b: u64,
}

/// Compare two files. The comparison stops at the first differing byte.
pub fn compare_files(a: &Path, b: &Path, cancel: &AtomicBool) -> Result<Comparison, MetadataError> {
    let meta_a = std::fs::metadata(a)?;
    let meta_b = std::fs::metadata(b)?;
    if !meta_a.is_file() || !meta_b.is_file() {
        return Err(MetadataError::NotRegularFile(format!(
            "{} or {}",
            a.display(),
            b.display()
        )));
    }
    let len_a = meta_a.len();
    let len_b = meta_b.len();
    if len_a != len_b {
        // Find the first difference within the common prefix.
        let common = len_a.min(len_b);
        let mut file_a = std::fs::File::open(a)?;
        let mut file_b = std::fs::File::open(b)?;
        let mut buf_a = vec![0u8; COMPARE_CHUNK];
        let mut buf_b = vec![0u8; COMPARE_CHUNK];
        let mut offset = 0u64;
        while offset < common {
            if cancel.load(Ordering::SeqCst) {
                return Err(MetadataError::Cancelled);
            }
            let want = ((common - offset) as usize).min(COMPARE_CHUNK);
            let read_a = read_full(&mut file_a, &mut buf_a[..want])?;
            let read_b = read_full(&mut file_b, &mut buf_b[..want])?;
            let compared = read_a.min(read_b);
            if let Some(pos) = (0..compared).find(|&i| buf_a[i] != buf_b[i]) {
                return Ok(Comparison {
                    equal: false,
                    first_difference: Some(offset + pos as u64),
                    len_a,
                    len_b,
                });
            }
            if read_a != read_b {
                return Ok(Comparison {
                    equal: false,
                    first_difference: Some(offset + compared as u64),
                    len_a,
                    len_b,
                });
            }
            offset += compared as u64;
        }
        return Ok(Comparison {
            equal: false,
            first_difference: Some(common),
            len_a,
            len_b,
        });
    }
    let mut file_a = std::fs::File::open(a)?;
    let mut file_b = std::fs::File::open(b)?;
    let mut buf_a = vec![0u8; COMPARE_CHUNK];
    let mut buf_b = vec![0u8; COMPARE_CHUNK];
    let mut offset = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(MetadataError::Cancelled);
        }
        let read_a = read_full(&mut file_a, &mut buf_a)?;
        let read_b = read_full(&mut file_b, &mut buf_b)?;
        let compared = read_a.min(read_b);
        if let Some(pos) = (0..compared).find(|&i| buf_a[i] != buf_b[i]) {
            return Ok(Comparison {
                equal: false,
                first_difference: Some(offset + pos as u64),
                len_a,
                len_b,
            });
        }
        if read_a != read_b {
            return Ok(Comparison {
                equal: false,
                first_difference: Some(offset + compared as u64),
                len_a,
                len_b,
            });
        }
        offset += compared as u64;
        if compared == 0 {
            break;
        }
    }
    Ok(Comparison {
        equal: true,
        first_difference: None,
        len_a,
        len_b,
    })
}

fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let read = file.read(&mut buf[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

/// A group of byte-identical files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub size: u64,
    pub hash: String,
    pub files: Vec<PathBuf>,
}

/// Summary of a duplicate scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub scanned_files: u64,
    pub hashed_files: u64,
    pub wasted_bytes: u64,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

/// Walk `root` (without following symlinks), group files by size, then hash
/// candidates with SHA-256 to find byte-identical groups. Files smaller than
/// `min_size` are ignored. The root itself may be a file.
pub fn find_duplicates(
    root: &Path,
    min_size: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<DuplicateReport, MetadataError> {
    let mut report = DuplicateReport::default();
    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    collect_files(root, min_size, cancel, &mut files, &mut report.errors)?;
    if cancel.load(Ordering::SeqCst) {
        report.cancelled = true;
        return Ok(report);
    }
    report.scanned_files = files.len() as u64;

    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for (path, size) in files {
        by_size.entry(size).or_default().push(path);
    }
    let mut candidates: Vec<(u64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .collect();
    candidates.sort_by_key(|(size, _)| *size);
    let total_candidates: u64 = candidates.iter().map(|(_, paths)| paths.len() as u64).sum();

    let mut hashed = 0u64;
    let mut by_hash: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
    for (size, paths) in candidates {
        for path in paths {
            if cancel.load(Ordering::SeqCst) {
                report.cancelled = true;
                report.hashed_files = hashed;
                return Ok(report);
            }
            match hash_file(&path, ChecksumAlgorithm::Sha256, cancel, |_| {}) {
                Ok(outcome) => {
                    by_hash.entry((size, outcome.hex)).or_default().push(path);
                }
                Err(MetadataError::Cancelled) => {
                    report.cancelled = true;
                    report.hashed_files = hashed;
                    return Ok(report);
                }
                Err(err) => report.errors.push(format!("{}: {err}", path.display())),
            }
            hashed += 1;
            progress(hashed, total_candidates);
        }
    }
    report.hashed_files = hashed;
    let mut groups: Vec<DuplicateGroup> = by_hash
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|((size, hash), mut files)| {
            files.sort();
            DuplicateGroup { size, hash, files }
        })
        .collect();
    groups.sort_by(|a, b| {
        let waste_a = a.size.saturating_mul(a.files.len() as u64 - 1);
        let waste_b = b.size.saturating_mul(b.files.len() as u64 - 1);
        waste_b.cmp(&waste_a).then_with(|| a.hash.cmp(&b.hash))
    });
    report.wasted_bytes = groups
        .iter()
        .map(|g| g.size.saturating_mul(g.files.len() as u64 - 1))
        .sum();
    report.groups = groups;
    Ok(report)
}

fn collect_files(
    root: &Path,
    min_size: u64,
    cancel: &AtomicBool,
    out: &mut Vec<(PathBuf, u64)>,
    errors: &mut Vec<String>,
) -> Result<(), MetadataError> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) => {
                errors.push(format!("{}: {err}", path.display()));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => stack.push(entry.path()),
                            Err(err) => errors.push(format!("{}: {err}", path.display())),
                        }
                    }
                }
                Err(err) => errors.push(format!("{}: {err}", path.display())),
            }
        } else if meta.is_file() && meta.len() >= min_size {
            out.push((path, meta.len()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_identical_and_different() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        let b = dir.path().join("b.bin");
        std::fs::write(&a, b"hello world").unwrap();
        std::fs::write(&b, b"hello world").unwrap();
        let cancel = AtomicBool::new(false);
        let same = compare_files(&a, &b, &cancel).unwrap();
        assert!(same.equal);
        assert_eq!(same.first_difference, None);

        std::fs::write(&b, b"helloWorld").unwrap();
        let diff = compare_files(&a, &b, &cancel).unwrap();
        assert!(!diff.equal);
        assert_eq!(diff.first_difference, Some(5));

        std::fs::write(&b, b"hi").unwrap();
        let shorter = compare_files(&a, &b, &cancel).unwrap();
        assert!(!shorter.equal);
        assert_eq!(shorter.first_difference, Some(1));
        assert_eq!((shorter.len_a, shorter.len_b), (11, 2));
    }

    #[test]
    fn find_duplicates_by_content() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub/deep")).unwrap();
        std::fs::write(dir.path().join("one.txt"), b"same-content").unwrap();
        std::fs::write(dir.path().join("sub/two.txt"), b"same-content").unwrap();
        std::fs::write(dir.path().join("sub/deep/three.txt"), b"same-content").unwrap();
        std::fs::write(dir.path().join("unique.txt"), b"different").unwrap();
        std::fs::write(dir.path().join("tiny1"), b"x").unwrap();
        std::fs::write(dir.path().join("tiny2"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("one.txt"), dir.path().join("link.txt"))
            .unwrap();

        let cancel = AtomicBool::new(false);
        let report = find_duplicates(dir.path(), 2, &cancel, |_, _| {}).unwrap();
        assert!(!report.cancelled);
        assert_eq!(report.groups.len(), 1);
        let group = &report.groups[0];
        assert_eq!(group.files.len(), 3);
        assert!(
            group
                .files
                .iter()
                .all(|p| p.file_name().unwrap() != "link.txt")
        );
        assert_eq!(report.wasted_bytes, 12 * 2);
        assert_eq!(report.scanned_files, 4);
    }

    #[test]
    fn duplicate_scan_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..4 {
            std::fs::write(dir.path().join(format!("f{i}.txt")), b"duplicate").unwrap();
        }
        let cancel = AtomicBool::new(true);
        let report = find_duplicates(dir.path(), 1, &cancel, |_, _| {}).unwrap();
        assert!(report.cancelled);
        assert!(report.groups.is_empty());
    }
}
