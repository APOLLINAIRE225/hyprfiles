//! Optional transparent search index stored as a TSV cache file.
//!
//! The index is a disposable performance cache: entries are plain paths, and
//! any failure to load or read it simply falls back to a live filesystem
//! search. Rebuild with [`SearchIndex::build`].

use crate::SearchError;
use crate::query::SearchQuery;
use hyprfiles_core::{FileEntry, FileKind, Location, classify};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const HEADER: &str = "# hyprfiles-index v1";

/// One indexed file system entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: i64,
    pub kind: FileKind,
    pub content_type: String,
}

impl IndexEntry {
    pub fn from_path(path: &Path) -> Option<Self> {
        let link_meta = std::fs::symlink_metadata(path).ok()?;
        if link_meta.file_type().is_symlink() {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        let is_dir = meta.is_dir();
        Some(Self::from_parts(path, name, is_dir, &meta))
    }

    fn from_parts(path: &Path, name: String, is_dir: bool, meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        let content_type = if is_dir {
            "inode/directory".to_string()
        } else {
            mime_guess::from_path(path)
                .first()
                .map(|m| m.essence_str().to_string())
                .unwrap_or_default()
        };
        let is_executable = meta.is_file() && meta.mode() & 0o111 != 0;
        let kind = classify(&name, Some(&content_type), is_dir, is_executable);
        Self {
            path: path.to_path_buf(),
            name,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.mtime(),
            kind,
            content_type,
        }
    }

    /// Convert an indexed entry into the UI model and apply the query filters
    /// that do not need fresh filesystem metadata.
    pub fn to_entry(&self) -> FileEntry {
        let is_executable = !self.is_dir && self.kind == FileKind::Executable;
        FileEntry {
            location: Location::from_path(&self.path),
            name: self.name.clone(),
            is_dir: self.is_dir,
            is_symlink: false,
            symlink_target: None,
            is_broken_symlink: false,
            is_hidden: self.name.starts_with('.'),
            size: if self.is_dir { None } else { Some(self.size) },
            modified: Some(self.modified),
            mode: None,
            kind: self.kind,
            content_type: Some(self.content_type.clone()),
            is_executable,
        }
    }
}

/// Default location of the index cache: `$XDG_CACHE_HOME/hyprfiles/search-index.tsv`.
pub fn index_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("search-index.tsv")
}

/// In-memory search index backed by a cache file.
#[derive(Clone, Debug, Default)]
pub struct SearchIndex {
    pub entries: Vec<IndexEntry>,
    /// Roots covered by the index; set after loading or building.
    pub roots: Vec<PathBuf>,
    pub built_at: u64,
    pub truncated: bool,
}

impl SearchIndex {
    /// Build an index of `roots`, excluding directory prefix matches from
    /// `excluded`, bounded to `max_entries`. `cancel` stops early.
    pub fn build(
        roots: &[PathBuf],
        excluded: &[String],
        max_entries: usize,
        include_hidden: bool,
        cancel: &AtomicBool,
        mut progress: impl FnMut(usize),
    ) -> Self {
        let mut index = Self {
            roots: roots.to_vec(),
            built_at: now(),
            ..Self::default()
        };
        let mut stack: Vec<PathBuf> = roots.iter().rev().cloned().collect();
        while let Some(dir) = stack.pop() {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in read {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(dirent) = item else { continue };
                let path = dirent.path();
                let name = dirent.file_name().to_string_lossy().into_owned();
                if !include_hidden && name.starts_with('.') {
                    continue;
                }
                let Ok(link_meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if link_meta.file_type().is_symlink() {
                    continue;
                }
                let is_dir = link_meta.is_dir();
                if is_dir {
                    let text = path.to_string_lossy();
                    if excluded
                        .iter()
                        .any(|prefix| !prefix.is_empty() && text.starts_with(prefix.as_str()))
                    {
                        continue;
                    }
                }
                let Ok(meta) = std::fs::metadata(&path) else {
                    continue;
                };
                index
                    .entries
                    .push(IndexEntry::from_parts(&path, name, is_dir, &meta));
                if index.entries.len() >= max_entries {
                    index.truncated = true;
                    return index;
                }
                if is_dir {
                    stack.push(path);
                }
                if index.entries.len().is_multiple_of(256) {
                    progress(index.entries.len());
                }
            }
        }
        progress(index.entries.len());
        index
    }

    /// Apply a query to the index, returning matching entries. Name, extension,
    /// MIME, size, time and kind filters are supported; hidden files are checked
    /// from the stored name. Callers may verify existence lazily.
    pub fn search(&self, query: &SearchQuery) -> Result<Vec<IndexEntry>, SearchError> {
        let regex = if query.regex && !query.pattern.is_empty() {
            Some(
                regex::RegexBuilder::new(&query.pattern)
                    .case_insensitive(!query.case_sensitive)
                    .build()
                    .map_err(|e| SearchError::InvalidPattern(e.to_string()))?,
            )
        } else {
            None
        };
        let pattern = query.pattern.to_lowercase();
        let extensions: Vec<String> = query
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        let mut out = Vec::new();
        for entry in &self.entries {
            if entry.is_dir && !query.include_directories {
                continue;
            }
            if !query.include_hidden && entry.name.starts_with('.') {
                continue;
            }
            if let Some(regex) = &regex {
                if !regex.is_match(&entry.name) {
                    continue;
                }
            } else if !pattern.is_empty() && !entry.name.to_lowercase().contains(&pattern) {
                continue;
            }
            if !extensions.is_empty() {
                if entry.is_dir {
                    continue;
                }
                let ext = hyprfiles_core::entry::extension_lower(&entry.name).unwrap_or_default();
                if !extensions.contains(&ext) {
                    continue;
                }
            }
            if let Some(kind) = query.kind
                && entry.kind != kind
            {
                continue;
            }
            if let Some(mime) = &query.mime
                && !mime.matches(&entry.content_type)
            {
                continue;
            }
            if let Some(size) = query.size
                && (entry.is_dir || !size.matches(entry.size))
            {
                continue;
            }
            if let Some(modified) = query.modified
                && !modified.matches(Some(entry.modified))
            {
                continue;
            }
            out.push(entry.clone());
        }
        Ok(out)
    }

    /// Persist atomically. The file is a transparent cache and can be deleted.
    pub fn save(&self, path: &Path) -> Result<(), SearchError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tsv.tmp");
        let file = std::fs::File::create(&tmp)?;
        let mut writer = BufWriter::new(file);
        writeln!(writer, "{HEADER}")?;
        writeln!(
            writer,
            "# roots\t{}",
            self.roots
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\u{1f}")
        )?;
        writeln!(
            writer,
            "# built\t{}\ttruncated\t{}",
            self.built_at, self.truncated
        )?;
        for entry in &self.entries {
            writeln!(
                writer,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                sanitize(&entry.path.to_string_lossy()),
                sanitize(&entry.name),
                u8::from(entry.is_dir),
                entry.size,
                entry.modified,
                kind_code(entry.kind),
                sanitize(&entry.content_type),
            )?;
        }
        writer.flush()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Load a previously saved index. Returns `None` when the file is missing,
    /// has an unknown format or is corrupted (the caller then rebuilds).
    pub fn load(path: &Path) -> Option<Self> {
        let file = std::fs::File::open(path).ok()?;
        let reader = BufReader::new(file);
        let mut lines = reader.lines();
        if lines.next()?.ok()? != HEADER {
            return None;
        }
        let roots_line = lines.next()?.ok()?;
        let roots = roots_line
            .strip_prefix("# roots\t")
            .unwrap_or("")
            .split('\u{1f}')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
        let built_line = lines.next()?.ok()?;
        let mut fields = built_line.split('\t').skip(1);
        let built_at = fields.next()?.parse().ok()?;
        let truncated = fields.nth(1).map(|v| v == "true").unwrap_or(false);
        let mut entries = Vec::new();
        for line in lines {
            let Ok(line) = line else { continue };
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 7 {
                return None;
            }
            let is_dir = fields[2] == "1";
            let size = fields[3].parse().ok()?;
            let modified = fields[4].parse().ok()?;
            let kind = kind_from_code(fields[5])?;
            entries.push(IndexEntry {
                path: PathBuf::from(fields[0]),
                name: fields[1].to_string(),
                is_dir,
                size,
                modified,
                kind,
                content_type: fields[6].to_string(),
            });
        }
        Some(Self {
            entries,
            roots,
            built_at,
            truncated,
        })
    }
}

fn sanitize(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

fn kind_code(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Directory => "d",
        FileKind::Image => "i",
        FileKind::Text => "t",
        FileKind::Code => "c",
        FileKind::Audio => "a",
        FileKind::Video => "v",
        FileKind::Pdf => "p",
        FileKind::Archive => "z",
        FileKind::Document => "o",
        FileKind::Executable => "x",
        FileKind::Font => "f",
        FileKind::Other => "u",
    }
}

fn kind_from_code(code: &str) -> Option<FileKind> {
    Some(match code {
        "d" => FileKind::Directory,
        "i" => FileKind::Image,
        "t" => FileKind::Text,
        "c" => FileKind::Code,
        "a" => FileKind::Audio,
        "v" => FileKind::Video,
        "p" => FileKind::Pdf,
        "z" => FileKind::Archive,
        "o" => FileKind::Document,
        "x" => FileKind::Executable,
        "f" => FileKind::Font,
        "u" => FileKind::Other,
        _ => return None,
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{MimeFilter, SizeBound};

    #[test]
    fn build_search_save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("alpha.txt"), b"aaaa").unwrap();
        std::fs::write(root.join("photo.png"), b"12345").unwrap();
        std::fs::write(root.join("sub/beta.txt"), b"bb").unwrap();
        std::fs::write(root.join(".hidden"), b"h").unwrap();

        let cancel = AtomicBool::new(false);
        let index = SearchIndex::build(
            std::slice::from_ref(&root),
            &[],
            1000,
            false,
            &cancel,
            |_| {},
        );
        assert!(!index.truncated);
        assert_eq!(
            index.entries.len(),
            4,
            "sub, alpha, photo and beta; hidden excluded"
        );
        assert!(index.entries.iter().all(|e| e.name != ".hidden"));

        let by_name = index
            .search(&SearchQuery {
                pattern: "ALPHA".into(),
                recursive: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].name, "alpha.txt");

        let txt = index
            .search(&SearchQuery {
                pattern: "txt".into(),
                recursive: true,
                size: Some(SizeBound::AtLeast(3)),
                include_hidden: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(txt.len(), 1);
        assert_eq!(txt[0].name, "alpha.txt");

        let mime = index
            .search(&SearchQuery {
                mime: Some(MimeFilter::Group("image".into())),
                recursive: true,
                ..Default::default()
            })
            .unwrap();
        assert!(mime.iter().any(|e| e.path.ends_with("photo.png")));

        let path = index_path(dir.path());
        index.save(&path).unwrap();
        let loaded = SearchIndex::load(&path).unwrap();
        assert_eq!(loaded.entries.len(), index.entries.len());
        assert_eq!(loaded.roots, vec![root]);
        assert_eq!(loaded.built_at, index.built_at);
        assert_eq!(loaded.entries[0].kind, index.entries[0].kind);
        let _ = Location::root();
    }

    #[test]
    fn truncated_index_and_corruption_handling() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("r");
        std::fs::create_dir(&root).unwrap();
        for i in 0..10 {
            std::fs::write(root.join(format!("f{i}")), b"x").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let index = SearchIndex::build(&[root], &[], 3, true, &cancel, |_| {});
        assert!(index.truncated);
        assert_eq!(index.entries.len(), 3);
        let bad = dir.path().join("bad.tsv");
        std::fs::write(&bad, "not an index").unwrap();
        assert!(SearchIndex::load(&bad).is_none());
        assert!(SearchIndex::load(&dir.path().join("missing.tsv")).is_none());
    }
}
