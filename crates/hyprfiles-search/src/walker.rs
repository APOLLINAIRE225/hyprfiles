//! Filesystem walker that evaluates a [`SearchQuery`].

use crate::SearchError;
use crate::query::SearchQuery;
use hyprfiles_core::{FileEntry, FileKind, Location, classify};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Progress or result emitted during a search.
#[derive(Clone, Debug)]
pub enum SearchEvent {
    /// A matching file was found (delivered incrementally).
    Match(FileEntry),
    /// A directory is about to be scanned.
    Scanning(PathBuf),
    /// A directory could not be read (permission denied, vanished, ...).
    Error { path: PathBuf, message: String },
}

/// Final summary of a completed (or cancelled) search.
#[derive(Clone, Debug, Default)]
pub struct SearchOutcome {
    pub matches: Vec<FileEntry>,
    pub scanned_entries: u64,
    pub scanned_dirs: u64,
    pub errors: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

/// Cancellation handle usable from another thread.
#[derive(Clone, Debug, Default)]
pub struct SearchCancel(Arc<AtomicBool>);

impl SearchCancel {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl AsRef<AtomicBool> for SearchCancel {
    fn as_ref(&self) -> &AtomicBool {
        &self.0
    }
}

struct Compiled {
    regex: Option<Regex>,
    pattern_lower: String,
    extensions: Vec<String>,
    kind: Option<FileKind>,
    mime: Option<crate::query::MimeFilter>,
    size: Option<crate::query::SizeBound>,
    modified: Option<crate::query::TimeBound>,
    include_directories: bool,
}

impl Compiled {
    fn new(query: &SearchQuery) -> Result<Self, SearchError> {
        let regex = if query.regex && !query.pattern.is_empty() {
            Some(
                Regex::new(&query.pattern)
                    .map_err(|err| SearchError::InvalidPattern(err.to_string()))?,
            )
        } else {
            None
        };
        let mut compiled = Self {
            regex,
            pattern_lower: query.pattern.to_lowercase(),
            extensions: query
                .extensions
                .iter()
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty())
                .collect(),
            kind: query.kind,
            mime: query.mime.clone(),
            size: query.size,
            modified: query.modified,
            include_directories: query.include_directories,
        };
        if !query.case_sensitive
            && let Some(regex) = &compiled.regex
            && regex.as_str() != query.pattern
        {
            compiled.regex = Some(regex.clone());
        }
        Ok(compiled)
    }

    fn matches(&self, entry: &FileEntry) -> bool {
        if entry.is_dir && !self.include_directories {
            return false;
        }
        if !self.matches_pattern(&entry.name) {
            return false;
        }
        if !self.extensions.is_empty() {
            if entry.is_dir {
                return false;
            }
            let Some(ext) = entry.extension_lower() else {
                return false;
            };
            if !self.extensions.contains(&ext) {
                return false;
            }
        }
        if let Some(kind) = self.kind
            && entry.kind != kind
        {
            return false;
        }
        if let Some(mime) = &self.mime {
            let actual = entry
                .content_type
                .clone()
                .or_else(|| {
                    mime_guess::from_path(&entry.name)
                        .first()
                        .map(|m| m.essence_str().to_string())
                })
                .unwrap_or_default();
            if !mime.matches(&actual) {
                return false;
            }
        }
        if let Some(size) = self.size {
            if entry.is_dir {
                return false;
            }
            let Some(actual) = entry.size else {
                return false;
            };
            if !size.matches(actual) {
                return false;
            }
        }
        if let Some(modified) = self.modified
            && !modified.matches(entry.modified)
        {
            return false;
        }
        true
    }

    fn matches_pattern(&self, name: &str) -> bool {
        if self.regex.is_some() || self.pattern_lower.is_empty() {
            return match &self.regex {
                Some(regex) => regex.is_match(name),
                None => true,
            };
        }
        name.to_lowercase().contains(&self.pattern_lower)
    }
}

/// Search below `root`. Matches are streamed through `on_event` and also
/// returned in the outcome. `cancel` is polled between entries.
pub fn search(
    root: &Path,
    query: &SearchQuery,
    cancel: &AtomicBool,
    mut on_event: impl FnMut(SearchEvent),
) -> Result<SearchOutcome, SearchError> {
    let compiled = Compiled::new(query)?;
    let mut outcome = SearchOutcome::default();
    let trimmed_pattern = query.pattern.trim();
    let effective_regex = if query.regex && !query.pattern.is_empty() {
        let mut builder = regex::RegexBuilder::new(trimmed_pattern_or(&query.pattern));
        builder.case_insensitive(!query.case_sensitive);
        let regex = builder
            .build()
            .map_err(|err| SearchError::InvalidPattern(err.to_string()))?;
        Some(regex)
    } else {
        let _ = trimmed_pattern;
        None
    };
    let effective = Compiled {
        regex: effective_regex.or(compiled.regex),
        ..compiled
    };
    walk_dir(
        root,
        root,
        query,
        &effective,
        cancel,
        &mut outcome,
        &mut on_event,
    )?;
    Ok(outcome)
}

fn trimmed_pattern_or(pattern: &str) -> &str {
    pattern
}

#[allow(clippy::too_many_arguments)]
fn walk_dir(
    root: &Path,
    dir: &Path,
    query: &SearchQuery,
    compiled: &Compiled,
    cancel: &AtomicBool,
    outcome: &mut SearchOutcome,
    on_event: &mut impl FnMut(SearchEvent),
) -> Result<(), SearchError> {
    if cancel.load(Ordering::SeqCst) {
        outcome.cancelled = true;
        return Ok(());
    }
    on_event(SearchEvent::Scanning(dir.to_path_buf()));
    outcome.scanned_dirs += 1;
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(err) => {
            let message = err.to_string();
            outcome.errors.push((dir.to_path_buf(), message.clone()));
            on_event(SearchEvent::Error {
                path: dir.to_path_buf(),
                message,
            });
            return Ok(());
        }
    };
    let mut subdirs = Vec::new();
    for item in read {
        if cancel.load(Ordering::SeqCst) {
            outcome.cancelled = true;
            return Ok(());
        }
        let dirent = match item {
            Ok(dirent) => dirent,
            Err(err) => {
                let message = err.to_string();
                outcome.errors.push((dir.to_path_buf(), message.clone()));
                on_event(SearchEvent::Error {
                    path: dir.to_path_buf(),
                    message,
                });
                continue;
            }
        };
        let name = dirent.file_name().to_string_lossy().into_owned();
        let hidden = name.starts_with('.');
        let path = dirent.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = meta.file_type().is_symlink();
        let target = if is_symlink {
            std::fs::metadata(&path).ok()
        } else {
            None
        };
        let effective = target.as_ref().unwrap_or(&meta);
        let is_dir = effective.is_dir();
        if hidden && !query.include_hidden {
            continue;
        }
        if is_dir && excluded(&path, &query.excluded_paths) {
            continue;
        }
        outcome.scanned_entries += 1;
        let entry = build_entry(
            root,
            &path,
            &name,
            &meta,
            target.as_ref(),
            is_dir,
            is_symlink,
        );
        if compiled.matches(&entry) {
            on_event(SearchEvent::Match(entry.clone()));
            outcome.matches.push(entry);
        }
        if is_dir && !is_symlink && query.recursive {
            subdirs.push(path);
        }
    }
    for sub in subdirs {
        if cancel.load(Ordering::SeqCst) {
            outcome.cancelled = true;
            break;
        }
        walk_dir(root, &sub, query, compiled, cancel, outcome, on_event)?;
    }
    Ok(())
}

fn excluded(path: &Path, prefixes: &[String]) -> bool {
    let text = path.to_string_lossy();
    prefixes
        .iter()
        .any(|prefix| !prefix.is_empty() && text.starts_with(prefix.as_str()))
}

fn build_entry(
    _root: &Path,
    path: &Path,
    name: &str,
    link_meta: &std::fs::Metadata,
    target_meta: Option<&std::fs::Metadata>,
    is_dir: bool,
    is_symlink: bool,
) -> FileEntry {
    use std::os::unix::fs::MetadataExt;
    let effective = target_meta.unwrap_or(link_meta);
    let mode = Some(effective.mode());
    let is_executable = effective.is_file() && (effective.mode() & 0o111 != 0);
    let content_type = if is_dir {
        Some("inode/directory".to_string())
    } else {
        mime_guess::from_path(path)
            .first()
            .map(|m| m.essence_str().to_string())
    };
    let kind = classify(name, content_type.as_deref(), is_dir, is_executable);
    let broken = is_symlink && target_meta.is_none();
    let modified = effective.mtime().into();
    FileEntry {
        location: Location::from_path(path),
        name: name.to_string(),
        is_dir,
        is_symlink,
        symlink_target: is_symlink
            .then(|| {
                std::fs::read_link(path)
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .flatten(),
        is_broken_symlink: broken,
        is_hidden: name.starts_with('.'),
        size: if is_dir || broken {
            None
        } else {
            Some(effective.len())
        },
        modified,
        mode,
        kind,
        content_type,
        is_executable,
    }
}
