//! Streaming checksum computation (SHA-256, SHA-512, BLAKE3).

use crate::MetadataError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK_SIZE: usize = 1024 * 1024;

/// Supported checksum algorithms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChecksumAlgorithm {
    Sha256,
    Sha512,
    Blake3,
}

impl ChecksumAlgorithm {
    pub const ALL: [Self; 3] = [Self::Sha256, Self::Sha512, Self::Blake3];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sha256 => "SHA-256",
            Self::Sha512 => "SHA-512",
            Self::Blake3 => "BLAKE3",
        }
    }
}

/// Result of hashing one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecksumOutcome {
    pub algorithm: ChecksumAlgorithm,
    pub hex: String,
    pub bytes: u64,
}

/// Hash a regular file in streaming fashion. `progress` receives the number
/// of bytes processed so far; `cancel` is checked between chunks.
pub fn hash_file(
    path: &Path,
    algorithm: ChecksumAlgorithm,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<ChecksumOutcome, MetadataError> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; CHUNK_SIZE];
    let mut bytes = 0u64;
    match algorithm {
        ChecksumAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            read_into(
                &mut file,
                &mut buffer,
                cancel,
                &mut progress,
                &mut bytes,
                |chunk| {
                    hasher.update(chunk);
                },
            )?;
            Ok(ChecksumOutcome {
                algorithm,
                hex: hex::encode(hasher.finalize()),
                bytes,
            })
        }
        ChecksumAlgorithm::Sha512 => {
            let mut hasher = Sha512::new();
            read_into(
                &mut file,
                &mut buffer,
                cancel,
                &mut progress,
                &mut bytes,
                |chunk| {
                    hasher.update(chunk);
                },
            )?;
            Ok(ChecksumOutcome {
                algorithm,
                hex: hex::encode(hasher.finalize()),
                bytes,
            })
        }
        ChecksumAlgorithm::Blake3 => {
            let mut hasher = blake3::Hasher::new();
            read_into(
                &mut file,
                &mut buffer,
                cancel,
                &mut progress,
                &mut bytes,
                |chunk| {
                    hasher.update(chunk);
                },
            )?;
            Ok(ChecksumOutcome {
                algorithm,
                hex: hasher.finalize().to_hex().to_string(),
                bytes,
            })
        }
    }
}

fn read_into(
    file: &mut File,
    buffer: &mut [u8],
    cancel: &AtomicBool,
    progress: &mut impl FnMut(u64),
    bytes: &mut u64,
    mut consume: impl FnMut(&[u8]),
) -> Result<(), MetadataError> {
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(MetadataError::Cancelled);
        }
        let read = file.read(buffer)?;
        if read == 0 {
            break;
        }
        consume(&buffer[..read]);
        *bytes += read as u64;
        progress(*bytes);
    }
    progress(*bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn known_vectors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc.txt");
        std::fs::write(&path, b"abc").unwrap();
        let cancel = AtomicBool::new(false);

        let sha256 = hash_file(&path, ChecksumAlgorithm::Sha256, &cancel, |_| {}).unwrap();
        assert_eq!(
            sha256.hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256.bytes, 3);

        let sha512 = hash_file(&path, ChecksumAlgorithm::Sha512, &cancel, |_| {}).unwrap();
        assert_eq!(
            sha512.hex,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );

        let blake3 = hash_file(&path, ChecksumAlgorithm::Blake3, &cancel, |_| {}).unwrap();
        assert_eq!(
            blake3.hex,
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
    }

    #[test]
    fn empty_file_and_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty");
        std::fs::write(&path, b"").unwrap();
        let cancel = AtomicBool::new(false);
        let mut last = 0;
        let outcome = hash_file(&path, ChecksumAlgorithm::Sha256, &cancel, |done| {
            last = done
        })
        .unwrap();
        assert_eq!(
            outcome.hex,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(last, 0);
    }

    #[test]
    fn cancellation_stops_hashing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big");
        std::fs::write(&path, vec![7u8; 2 * 1024 * 1024 + 10]).unwrap();
        let cancel = AtomicBool::new(false);
        let result = hash_file(&path, ChecksumAlgorithm::Sha256, &cancel, |done| {
            if done > 0 {
                cancel.store(true, Ordering::SeqCst);
            }
        });
        assert!(matches!(result, Err(MetadataError::Cancelled)));
    }
}
