//! File entry model and file-kind classification.

use crate::location::Location;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Coarse file category used for icons, preview selection and filtering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileKind {
    Directory,
    Image,
    Text,
    Code,
    Audio,
    Video,
    Pdf,
    Archive,
    Document,
    Executable,
    Font,
    Other,
}

impl FileKind {
    /// Human readable label shown in list views and properties.
    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => "Folder",
            Self::Image => "Image",
            Self::Text => "Text",
            Self::Code => "Source code",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Pdf => "PDF document",
            Self::Archive => "Archive",
            Self::Document => "Document",
            Self::Executable => "Executable",
            Self::Font => "Font",
            Self::Other => "File",
        }
    }
}

/// One entry in a directory listing. Paths are kept as [`Location`] so the
/// same model works for local files, trash, recent files and remote GIO mounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub location: Location,
    /// Display name (without directory).
    pub name: String,
    /// True when the entry is a directory, or a symbolic link pointing to one.
    pub is_dir: bool,
    pub is_symlink: bool,
    pub symlink_target: Option<String>,
    pub is_broken_symlink: bool,
    pub is_hidden: bool,
    pub size: Option<u64>,
    /// Modification time in seconds since the UNIX epoch.
    pub modified: Option<i64>,
    /// Full UNIX mode (type bits + permission bits) when available.
    pub mode: Option<u32>,
    pub kind: FileKind,
    /// MIME type reported by GIO or guessed from the extension.
    pub content_type: Option<String>,
    pub is_executable: bool,
}

impl FileEntry {
    /// Lower-case extension without the dot, if any. Dotfiles such as
    /// `.bashrc` have no extension, `archive.tar.gz` has `gz`.
    pub fn extension_lower(&self) -> Option<String> {
        extension_lower(&self.name)
    }

    /// Human-readable type label, using the extension for generic files.
    pub fn type_label(&self) -> String {
        match self.extension_lower() {
            Some(ext) if !self.is_dir && matches!(self.kind, FileKind::Other | FileKind::Text) => {
                format!("{} ({})", self.kind.label(), ext.to_uppercase())
            }
            _ => self.kind.label().to_string(),
        }
    }
}

/// Lower-case extension of a file name, or `None` when there is none.
pub fn extension_lower(name: &str) -> Option<String> {
    let path = Path::new(name);
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    // A leading dot does not make a file an extension (".bashrc").
    let stem = path.file_stem()?.to_string_lossy();
    if stem.is_empty() || name.starts_with('.') && name.matches('.').count() == 1 {
        None
    } else {
        Some(ext)
    }
}

const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "tar", "gz", "tgz", "xz", "txz", "bz2", "tbz2", "zst", "7z", "rar", "jar", "iso", "cab",
];
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "tif", "svg", "ico", "avif", "heic",
];
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "aac", "wma", "aiff",
];
const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "mpg", "mpeg", "ogv",
];
const DOCUMENT_EXTENSIONS: &[&str] = &[
    "doc", "docx", "odt", "rtf", "xls", "xlsx", "ods", "ppt", "pptx", "odp", "epub",
];
const CODE_EXTENSIONS: &[&str] = &[
    "rs",
    "c",
    "h",
    "cpp",
    "hpp",
    "cc",
    "py",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "go",
    "java",
    "kt",
    "swift",
    "rb",
    "php",
    "lua",
    "sh",
    "bash",
    "zsh",
    "fish",
    "css",
    "scss",
    "html",
    "xml",
    "json",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "sql",
    "md",
    "markdown",
    "nix",
    "dart",
    "zig",
    "hs",
    "ex",
    "exs",
    "erl",
    "scala",
    "vue",
    "svelte",
    "cmake",
    "mk",
    "dockerfile",
];
const FONT_EXTENSIONS: &[&str] = &["ttf", "otf", "woff", "woff2"];

/// Classify a file from its name, MIME type, directory flag and executable bit.
pub fn classify(
    name: &str,
    content_type: Option<&str>,
    is_dir: bool,
    is_executable: bool,
) -> FileKind {
    if is_dir {
        return FileKind::Directory;
    }
    let ext = extension_lower(name).unwrap_or_default();
    let mime = content_type.unwrap_or("");
    if mime == "application/pdf" || ext == "pdf" {
        return FileKind::Pdf;
    }
    if IMAGE_EXTENSIONS.contains(&ext.as_str()) || mime.starts_with("image/") {
        return FileKind::Image;
    }
    if AUDIO_EXTENSIONS.contains(&ext.as_str()) || mime.starts_with("audio/") {
        return FileKind::Audio;
    }
    if VIDEO_EXTENSIONS.contains(&ext.as_str()) || mime.starts_with("video/") {
        return FileKind::Video;
    }
    if ARCHIVE_EXTENSIONS.contains(&ext.as_str())
        || mime.contains("zip")
        || mime.contains("compressed")
        || mime.contains("x-tar")
    {
        return FileKind::Archive;
    }
    if DOCUMENT_EXTENSIONS.contains(&ext.as_str())
        || mime.starts_with("application/vnd.openxmlformats")
        || mime.starts_with("application/vnd.oasis")
    {
        return FileKind::Document;
    }
    if FONT_EXTENSIONS.contains(&ext.as_str()) || mime.starts_with("font/") {
        return FileKind::Font;
    }
    if CODE_EXTENSIONS.contains(&ext.as_str()) || mime == "text/x-shellscript" {
        return FileKind::Code;
    }
    if mime.starts_with("text/") || ext == "txt" || ext == "log" {
        return FileKind::Text;
    }
    if is_executable
        || mime == "application/x-executable"
        || mime == "application/x-sharedlib"
        || mime == "application/x-executable-binary"
    {
        return FileKind::Executable;
    }
    if let Some(guessed) = mime_guess_kind(&ext) {
        return guessed;
    }
    FileKind::Other
}

fn mime_guess_kind(ext: &str) -> Option<FileKind> {
    match ext {
        "csv" | "tsv" => Some(FileKind::Text),
        "sqlite" | "db" | "bin" | "dat" => Some(FileKind::Other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_rules() {
        let entry = |name: &str| FileEntry {
            location: Location::from_path("/tmp").join(name),
            name: name.to_string(),
            is_dir: false,
            is_symlink: false,
            symlink_target: None,
            is_broken_symlink: false,
            is_hidden: false,
            size: None,
            modified: None,
            mode: None,
            kind: FileKind::Other,
            content_type: None,
            is_executable: false,
        };
        assert_eq!(entry("photo.JPG").extension_lower().as_deref(), Some("jpg"));
        assert_eq!(entry(".bashrc").extension_lower(), None);
        assert_eq!(entry("folder.d").extension_lower().as_deref(), Some("d"));
        assert_eq!(entry("README").extension_lower(), None);
        assert_eq!(extension_lower("archive.tar.gz").as_deref(), Some("gz"));
    }

    #[test]
    fn classification() {
        assert_eq!(classify("src", None, true, false), FileKind::Directory);
        assert_eq!(
            classify("a.png", Some("application/octet-stream"), false, false),
            FileKind::Image
        );
        assert_eq!(classify("song.flac", None, false, false), FileKind::Audio);
        assert_eq!(classify("clip.mkv", None, false, false), FileKind::Video);
        assert_eq!(classify("doc.pdf", None, false, false), FileKind::Pdf);
        assert_eq!(
            classify("bundle.tar.xz", None, false, false),
            FileKind::Archive
        );
        assert_eq!(
            classify("report.docx", None, false, false),
            FileKind::Document
        );
        assert_eq!(
            classify("main.rs", Some("text/x-rust"), false, false),
            FileKind::Code
        );
        assert_eq!(
            classify("notes", Some("text/plain"), false, false),
            FileKind::Text
        );
        assert_eq!(classify("tool", None, false, true), FileKind::Executable);
        assert_eq!(
            classify("blob.xyz", Some("application/octet-stream"), false, false),
            FileKind::Other
        );
    }
}
