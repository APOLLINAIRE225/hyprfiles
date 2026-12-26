//! Icon selection resolved against the active system icon theme.
//!
//! File and folder icons are chosen from GIO's content-type icon names and
//! looked up in `GtkIconTheme`, so they follow the user's desktop icon theme
//! and colour palette. Symbolic variants are only used when a theme does not
//! provide a full-colour icon.

use gtk::gio;
use gtk::prelude::*;
use hyprfiles_core::{FileEntry, FileKind};
use hyprfiles_devices::VolumeItem;

fn theme() -> Option<gtk::IconTheme> {
    gtk::gdk::Display::default().map(|display| gtk::IconTheme::for_display(&display))
}

/// Generic full-colour icon name for a file kind.
pub fn kind_icon(kind: FileKind, is_dir: bool) -> &'static str {
    if is_dir {
        return "folder";
    }
    match kind {
        FileKind::Directory => "folder",
        FileKind::Image => "image-x-generic",
        FileKind::Text | FileKind::Code => "text-x-generic",
        FileKind::Audio => "audio-x-generic",
        FileKind::Video => "video-x-generic",
        FileKind::Pdf | FileKind::Document => "x-office-document",
        FileKind::Archive => "package-x-generic",
        FileKind::Executable => "application-x-executable",
        FileKind::Font => "font-x-generic",
        FileKind::Other => "text-x-generic",
    }
}

/// Symbolic variant used when a theme has no full-colour generic icon.
pub fn symbolic_kind_icon(kind: FileKind, is_dir: bool) -> &'static str {
    if is_dir {
        return "folder-symbolic";
    }
    match kind {
        FileKind::Directory => "folder-symbolic",
        FileKind::Image => "image-x-generic-symbolic",
        FileKind::Text | FileKind::Code => "text-x-generic-symbolic",
        FileKind::Audio => "audio-x-generic-symbolic",
        FileKind::Video => "video-x-generic-symbolic",
        FileKind::Pdf | FileKind::Document => "x-office-document-symbolic",
        FileKind::Archive => "package-x-generic-symbolic",
        FileKind::Executable => "application-x-executable-symbolic",
        FileKind::Font => "font-x-generic-symbolic",
        FileKind::Other => "text-x-generic-symbolic",
    }
}

/// Resolve a preferred icon name with fallbacks against the system theme.
/// Full-colour names are preferred; the `-symbolic` variant is tried next.
pub fn resolve_icon(preferred: &str, fallbacks: &[&str]) -> String {
    let mut names: Vec<String> = Vec::with_capacity(fallbacks.len() + 2);
    names.push(preferred.to_string());
    if !preferred.ends_with("-symbolic") {
        names.push(format!("{preferred}-symbolic"));
    }
    names.extend(fallbacks.iter().map(|name| (*name).to_string()));
    if let Some(theme) = theme() {
        for name in &names {
            if theme.has_icon(name) {
                return name.clone();
            }
        }
    }
    names
        .into_iter()
        .next()
        .unwrap_or_else(|| "text-x-generic".to_string())
}

/// Icon name for a listing entry, chosen from the system icon theme.
/// Symbolic links keep the target kind's icon; unknown MIME types fall back to
/// the generic icon for their kind.
pub fn entry_icon(entry: &FileEntry) -> String {
    let mut names: Vec<String> = Vec::new();
    if entry.is_dir {
        names.push("folder".to_string());
        names.push("folder-symbolic".to_string());
    } else {
        if let Some(mime) = entry
            .content_type
            .as_deref()
            .filter(|mime| !mime.is_empty())
        {
            let icon = gio::content_type_get_icon(mime);
            if let Some(themed) = icon.downcast_ref::<gio::ThemedIcon>() {
                names.extend(themed.names().iter().map(|name| name.to_string()));
            }
        }
        names.push(kind_icon(entry.kind, false).to_string());
        names.push(symbolic_kind_icon(entry.kind, false).to_string());
    }
    // Final safety net for themes that use different generic names.
    names.push("folder".to_string());
    names.push("text-x-generic".to_string());
    names.push("text-x-generic-symbolic".to_string());
    if let Some(theme) = theme() {
        for name in &names {
            if theme.has_icon(name) {
                return name.clone();
            }
        }
    }
    names
        .into_iter()
        .next()
        .unwrap_or_else(|| "text-x-generic-symbolic".to_string())
}

/// Icon name for a removable volume, preferring the full-colour device icon
/// advertised by GIO and falling back to symbolic/generic drive icons.
pub fn device_icon(device: &VolumeItem) -> String {
    let mut fallbacks: Vec<&str> = Vec::new();
    if let Some(symbolic) = device
        .symbolic_icon
        .as_deref()
        .filter(|name| !name.is_empty())
    {
        fallbacks.push(symbolic);
    }
    fallbacks.push("drive-harddisk");
    fallbacks.push("drive-harddisk-symbolic");
    let preferred = device
        .icon
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or("drive-harddisk");
    resolve_icon(preferred, &fallbacks)
}

/// Whether the entry can have a generated image or video thumbnail.
pub fn is_thumbnailable(entry: &FileEntry) -> bool {
    if entry.is_dir || entry.is_broken_symlink || !entry.location.is_local() {
        return false;
    }
    let size = entry.size.unwrap_or(0);
    match entry.kind {
        FileKind::Image => {
            if size > 64 * 1024 * 1024 {
                return false;
            }
            matches!(
                entry.extension_lower().as_deref(),
                Some(
                    "png"
                        | "jpg"
                        | "jpeg"
                        | "gif"
                        | "webp"
                        | "bmp"
                        | "tif"
                        | "tiff"
                        | "ico"
                        | "svg"
                )
            )
        }
        FileKind::Video => {
            // Large video files are normal; ffmpeg only decodes a single frame
            // for the thumbnail, it never reads the whole file into memory.
            if size > 8 * 1024 * 1024 * 1024 {
                return false;
            }
            matches!(
                entry.extension_lower().as_deref(),
                Some(
                    "mp4"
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
                        | "wmv"
                )
            )
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(uri: &str, name: &str, kind: FileKind, size: Option<u64>) -> FileEntry {
        FileEntry {
            location: hyprfiles_core::Location::parse(uri).unwrap(),
            name: name.to_string(),
            is_dir: false,
            is_symlink: false,
            symlink_target: None,
            is_broken_symlink: false,
            is_hidden: false,
            size,
            modified: None,
            mode: None,
            kind,
            content_type: None,
            is_executable: false,
        }
    }

    #[test]
    fn images_and_videos_are_thumbnailable_with_kind_limits() {
        assert!(is_thumbnailable(&sample_entry(
            "file:///tmp/clip.mp4",
            "clip.mp4",
            FileKind::Video,
            Some(100 * 1024 * 1024),
        )));
        assert!(is_thumbnailable(&sample_entry(
            "file:///tmp/movie.mkv",
            "movie.mkv",
            FileKind::Video,
            Some(2 * 1024 * 1024 * 1024),
        )));
        assert!(!is_thumbnailable(&sample_entry(
            "file:///tmp/huge.mp4",
            "huge.mp4",
            FileKind::Video,
            Some(9 * 1024 * 1024 * 1024),
        )));
        assert!(!is_thumbnailable(&sample_entry(
            "sftp://host/tmp/clip.mp4",
            "clip.mp4",
            FileKind::Video,
            Some(1024),
        )));
        assert!(!is_thumbnailable(&sample_entry(
            "file:///tmp/not-a-video.mp4",
            "not-a-video.mp4",
            FileKind::Other,
            Some(1024),
        )));
        assert!(is_thumbnailable(&sample_entry(
            "file:///tmp/photo.png",
            "photo.png",
            FileKind::Image,
            Some(1024),
        )));
        assert!(!is_thumbnailable(&sample_entry(
            "file:///tmp/huge.png",
            "huge.png",
            FileKind::Image,
            Some(65 * 1024 * 1024),
        )));
    }

    #[test]
    fn full_colour_kind_icons_are_preferred_over_symbolic() {
        assert_eq!(kind_icon(FileKind::Text, false), "text-x-generic");
        assert_eq!(
            symbolic_kind_icon(FileKind::Text, false),
            "text-x-generic-symbolic"
        );
        assert_eq!(kind_icon(FileKind::Directory, true), "folder");
        assert_eq!(
            symbolic_kind_icon(FileKind::Directory, true),
            "folder-symbolic"
        );
        for kind in [
            FileKind::Directory,
            FileKind::Image,
            FileKind::Text,
            FileKind::Code,
            FileKind::Audio,
            FileKind::Video,
            FileKind::Pdf,
            FileKind::Archive,
            FileKind::Document,
            FileKind::Executable,
            FileKind::Font,
            FileKind::Other,
        ] {
            assert!(!kind_icon(kind, false).ends_with("-symbolic"));
            assert!(symbolic_kind_icon(kind, false).ends_with("-symbolic"));
        }
    }
}
