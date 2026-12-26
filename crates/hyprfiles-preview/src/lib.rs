//! Safe preview generation for HyprFiles.
//!
//! The previewer never executes or interprets a file as code. External helpers
//! (`pdfinfo`, `pdftoppm`, `ffprobe`) are invoked with fixed argument vectors
//! through `timeout`, never through a shell, and every operation is
//! cancellable and size limited. Archives are listed with the hardened
//! `hyprfiles-archive` reader; their contents are never extracted for a
//! preview.

mod image;
mod media;
use media::MediaOutcome;
mod pdf;
mod text;

pub use image::{ImageDimensions, image_dimensions};
pub use media::{MediaKind, MediaPreview};
pub use pdf::PdfPreview;

use hyprfiles_archive::{ArchiveEntryInfo, ArchiveFormat};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Limits and switches for preview generation.
#[derive(Clone, Debug)]
pub struct PreviewOptions {
    /// Maximum bytes read from a text file (default 256 KiB).
    pub max_text_bytes: u64,
    /// Maximum image file size accepted for preview (default 64 MiB).
    pub max_image_bytes: u64,
    /// Maximum media file size accepted for metadata extraction (default 8 GiB).
    pub max_media_bytes: u64,
    /// Maximum archive entries listed (default 500).
    pub max_archive_entries: usize,
    /// Render the first PDF page to PNG in the cache directory.
    pub render_pdf: bool,
    /// Optional password used to list encrypted archives.
    pub archive_password: Option<String>,
    /// Number of entries counted for directories (non-recursive, default 1000).
    pub max_directory_entries: usize,
}

impl Default for PreviewOptions {
    fn default() -> Self {
        Self {
            max_text_bytes: 256 * 1024,
            max_image_bytes: 64 * 1024 * 1024,
            max_media_bytes: 8 * 1024 * 1024 * 1024,
            max_archive_entries: 500,
            render_pdf: true,
            archive_password: None,
            max_directory_entries: 1000,
        }
    }
}

/// A text or source-code preview (first `max_text_bytes` of the file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPreview {
    pub text: String,
    pub truncated: bool,
    pub total_bytes: u64,
    pub language: Option<String>,
}

/// An image preview: the file stays untouched and is decoded by the UI from
/// the validated path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePreview {
    pub path: PathBuf,
    pub dimensions: ImageDimensions,
    pub format: String,
    pub bytes: u64,
}

/// Metadata for an audio or video file obtained from `ffprobe`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub is_video: bool,
    pub duration_secs: Option<f64>,
    pub bitrate_bps: Option<u64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// Archive contents listing (never extracted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivePreview {
    pub format: ArchiveFormat,
    pub entries: Vec<ArchiveEntryInfo>,
    pub total_entries: usize,
    pub truncated: bool,
    /// Non-fatal explanation, e.g. a missing password.
    pub note: Option<String>,
}

/// Non-recursive directory summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryPreview {
    pub entries_counted: usize,
    pub directories: usize,
    pub files: usize,
    pub more_entries: bool,
}

/// Generic metadata for files without a richer preview (binary, oversized...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePreview {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub modified: Option<i64>,
    pub is_symlink: bool,
    pub symlink_target: Option<PathBuf>,
    pub binary: bool,
    pub note: Option<String>,
}

/// Result of a preview request.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewContent {
    Text(TextPreview),
    Image(ImagePreview),
    Pdf(PdfPreview),
    Media(MediaPreview),
    Archive(ArchivePreview),
    Directory(DirectoryPreview),
    File(FilePreview),
    Empty,
    Unsupported { reason: String },
    Error { message: String },
    Cancelled,
}

/// Generate a preview for `path`. The function is blocking and intended to be
/// called from a worker thread; `cancel` is polled frequently.
pub fn preview(
    path: &Path,
    options: &PreviewOptions,
    cancel: &AtomicBool,
    cache_dir: &Path,
) -> PreviewContent {
    if cancel.load(Ordering::Relaxed) {
        return PreviewContent::Cancelled;
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            return PreviewContent::Error {
                message: format!("Cannot access {}: {err}", path.display()),
            };
        }
    };
    let is_symlink = meta.file_type().is_symlink();
    let link_target = if is_symlink {
        fs::read_link(path).ok()
    } else {
        None
    };
    let target_meta = if is_symlink {
        match fs::metadata(path) {
            Ok(meta) => meta,
            Err(err) => {
                return PreviewContent::File(FilePreview {
                    path: path.to_path_buf(),
                    name: file_name(path),
                    size: 0,
                    mime: "inode/symlink".to_string(),
                    modified: None,
                    is_symlink: true,
                    symlink_target: link_target,
                    binary: false,
                    note: Some(format!("Broken symbolic link: {err}")),
                });
            }
        }
    } else {
        meta.clone()
    };
    if target_meta.is_dir() {
        return directory_preview(path, options, cancel);
    }
    if !target_meta.is_file() {
        return PreviewContent::File(FilePreview {
            path: path.to_path_buf(),
            name: file_name(path),
            size: target_meta.len(),
            mime: "inode/special".to_string(),
            modified: modified_secs(&target_meta),
            is_symlink,
            symlink_target: link_target,
            binary: false,
            note: Some("Special file; contents are never read".to_string()),
        });
    }
    let size = target_meta.len();
    if size == 0 {
        return PreviewContent::Empty;
    }
    let name = file_name(path);
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let guessed_mime = mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string();

    let generic = |binary: bool, note: Option<String>| {
        PreviewContent::File(FilePreview {
            path: path.to_path_buf(),
            name: name.clone(),
            size,
            mime: guessed_mime.clone(),
            modified: modified_secs(&target_meta),
            is_symlink,
            symlink_target: link_target.clone(),
            binary,
            note,
        })
    };

    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    ) || guessed_mime.starts_with("image/") && ext != "svg"
    {
        if size > options.max_image_bytes {
            return generic(
                false,
                Some(format!("Image is too large to preview ({} bytes)", size)),
            );
        }
        return match image::build_image_preview(path, size, cancel) {
            Ok(Some(preview)) => PreviewContent::Image(preview),
            Ok(None) => generic(true, Some("Unrecognized or corrupt image data".to_string())),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => PreviewContent::Cancelled,
            Err(err) => PreviewContent::Error {
                message: format!("Failed to read image: {err}"),
            },
        };
    }
    if ext == "pdf" || guessed_mime == "application/pdf" {
        return pdf::build_pdf_preview(path, options, cancel, cache_dir);
    }
    if is_media_extension(&ext) {
        if size > options.max_media_bytes {
            return generic(
                false,
                Some(format!(
                    "Media file is too large for metadata extraction ({} bytes)",
                    size
                )),
            );
        }
        return match media::build_media_preview(path, &ext, cancel) {
            MediaOutcome::Ready(preview) => PreviewContent::Media(preview),
            MediaOutcome::Cancelled => PreviewContent::Cancelled,
            MediaOutcome::Unsupported(reason) => generic(false, Some(reason)),
            MediaOutcome::Error(message) => generic(true, Some(message)),
        };
    }
    if hyprfiles_archive::detect_format(path).is_some() {
        return archive_preview(path, options, &generic);
    }
    if let Some(language) = text::language_for_extension(&ext) {
        return match text::build_text_preview(path, size, options.max_text_bytes, language, cancel)
        {
            text::TextOutcome::Text(preview) => PreviewContent::Text(preview),
            text::TextOutcome::Binary => generic(true, None),
            text::TextOutcome::Cancelled => PreviewContent::Cancelled,
            text::TextOutcome::Empty => PreviewContent::Empty,
            text::TextOutcome::Error(message) => PreviewContent::Error { message },
        };
    }
    if guessed_mime.starts_with("text/") {
        return match text::build_text_preview(path, size, options.max_text_bytes, None, cancel) {
            text::TextOutcome::Text(preview) => PreviewContent::Text(preview),
            text::TextOutcome::Binary => generic(true, None),
            text::TextOutcome::Cancelled => PreviewContent::Cancelled,
            text::TextOutcome::Empty => PreviewContent::Empty,
            text::TextOutcome::Error(message) => PreviewContent::Error { message },
        };
    }
    // Unknown extension: sniff a bounded sample for readable text.
    match text::sniff_text(path, size, cancel) {
        text::SniffOutcome::Text(language) => {
            match text::build_text_preview(path, size, options.max_text_bytes, language, cancel) {
                text::TextOutcome::Text(preview) => PreviewContent::Text(preview),
                text::TextOutcome::Binary => generic(true, None),
                text::TextOutcome::Cancelled => PreviewContent::Cancelled,
                text::TextOutcome::Empty => PreviewContent::Empty,
                text::TextOutcome::Error(message) => PreviewContent::Error { message },
            }
        }
        text::SniffOutcome::Binary => generic(true, None),
        text::SniffOutcome::Cancelled => PreviewContent::Cancelled,
        text::SniffOutcome::Error(message) => PreviewContent::Error { message },
    }
}

fn archive_preview(
    path: &Path,
    options: &PreviewOptions,
    generic: &dyn Fn(bool, Option<String>) -> PreviewContent,
) -> PreviewContent {
    let Some(format) = hyprfiles_archive::detect_format(path) else {
        return generic(true, Some("Unrecognized archive format".to_string()));
    };
    match hyprfiles_archive::list_archive(path, options.archive_password.as_deref()) {
        Ok(entries) => {
            let total_entries = entries.len();
            let truncated = total_entries > options.max_archive_entries;
            let entries = entries
                .into_iter()
                .take(options.max_archive_entries)
                .collect::<Vec<_>>();
            PreviewContent::Archive(ArchivePreview {
                format,
                entries,
                total_entries,
                truncated,
                note: None,
            })
        }
        Err(hyprfiles_archive::ArchiveError::PasswordRequired) => {
            PreviewContent::Archive(ArchivePreview {
                format,
                entries: Vec::new(),
                total_entries: 0,
                truncated: false,
                note: Some("This archive is password protected".to_string()),
            })
        }
        Err(err) => generic(true, Some(format!("Cannot list archive: {err}"))),
    }
}

fn directory_preview(path: &Path, options: &PreviewOptions, cancel: &AtomicBool) -> PreviewContent {
    let mut entries_counted = 0usize;
    let mut directories = 0usize;
    let mut files = 0usize;
    let mut more_entries = false;
    let iterator = match fs::read_dir(path) {
        Ok(iter) => iter,
        Err(err) => {
            return PreviewContent::Error {
                message: format!("Cannot read directory: {err}"),
            };
        }
    };
    for entry in iterator {
        if cancel.load(Ordering::Relaxed) {
            return PreviewContent::Cancelled;
        }
        let Ok(entry) = entry else { continue };
        if entries_counted >= options.max_directory_entries {
            more_entries = true;
            break;
        }
        entries_counted += 1;
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            directories += 1;
        } else {
            files += 1;
        }
    }
    PreviewContent::Directory(DirectoryPreview {
        entries_counted,
        directories,
        files,
        more_entries,
    })
}

fn is_media_extension(ext: &str) -> bool {
    matches!(
        ext,
        "mp3"
            | "flac"
            | "ogg"
            | "oga"
            | "opus"
            | "wav"
            | "m4a"
            | "aac"
            | "wma"
            | "mp4"
            | "m4v"
            | "mkv"
            | "webm"
            | "avi"
            | "mov"
            | "mpg"
            | "mpeg"
            | "ts"
            | "m2ts"
            | "3gp"
            | "ogv"
            | "flv"
    )
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn modified_secs(meta: &fs::Metadata) -> Option<i64> {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
}

/// Modification time usable as a cache key component.
pub fn mtime_key(path: &Path) -> Option<(u64, i64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), modified_secs(&meta).unwrap_or(0)))
}

/// Current UNIX time in seconds; helper for cache expiry decisions.
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
