//! Search query model and matching rules.

use hyprfiles_core::FileKind;
use serde::{Deserialize, Serialize};

/// Size constraint in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SizeBound {
    AtLeast(u64),
    AtMost(u64),
    Between(u64, u64),
}

impl SizeBound {
    pub fn matches(self, size: u64) -> bool {
        match self {
            Self::AtLeast(min) => size >= min,
            Self::AtMost(max) => size <= max,
            Self::Between(min, max) => size >= min && size <= max,
        }
    }
}

/// Modification-time constraint as seconds since the UNIX epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeBound {
    After(i64),
    Before(i64),
    Between(i64, i64),
}

impl TimeBound {
    pub fn matches(self, modified: Option<i64>) -> bool {
        let Some(ts) = modified else { return false };
        match self {
            Self::After(min) => ts >= min,
            Self::Before(max) => ts <= max,
            Self::Between(min, max) => ts >= min && ts <= max,
        }
    }
}

/// MIME constraint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MimeFilter {
    /// Matches `type/...`, e.g. `image` matches `image/png`.
    Group(String),
    /// Matches an exact type, e.g. `application/pdf`.
    Exact(String),
}

impl MimeFilter {
    pub fn matches(&self, mime: &str) -> bool {
        let mime = mime.to_ascii_lowercase();
        match self {
            Self::Group(group) => {
                let group = group.to_ascii_lowercase();
                let group = group.strip_suffix('/').unwrap_or(&group);
                mime.starts_with(&format!("{group}/")) || mime == group
            }
            Self::Exact(exact) => mime == exact.to_ascii_lowercase(),
        }
    }
}

/// Complete user search request.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchQuery {
    /// Text to find in the file name. Empty matches everything.
    pub pattern: String,
    /// Treat `pattern` as a regular expression (Rust regex syntax).
    pub regex: bool,
    pub case_sensitive: bool,
    /// Recurse into subdirectories.
    pub recursive: bool,
    /// Include dotfiles and dot-directories.
    pub include_hidden: bool,
    /// Restrict to these extensions (lower-case, without dot). Empty = all.
    pub extensions: Vec<String>,
    pub mime: Option<MimeFilter>,
    pub size: Option<SizeBound>,
    pub modified: Option<TimeBound>,
    pub kind: Option<FileKind>,
    /// Include directories in results (they are still traversed).
    pub include_directories: bool,
    /// Skip directories whose absolute path matches one of these prefixes.
    pub excluded_paths: Vec<String>,
}

impl SearchQuery {
    /// Query that matches every file name in one directory.
    pub fn all() -> Self {
        Self {
            recursive: true,
            ..Self::default()
        }
    }

    /// Validate the pattern when regex mode is enabled.
    pub fn validate(&self) -> Result<(), regex::Error> {
        if self.regex && !self.pattern.is_empty() {
            regex::RegexBuilder::new(&self.pattern)
                .case_insensitive(!self.case_sensitive)
                .build()
                .map(|_| ())
        } else {
            Ok(())
        }
    }

    /// True when no filter other than possibly the name pattern is set.
    pub fn is_empty(&self) -> bool {
        self.pattern.trim().is_empty()
            && self.extensions.is_empty()
            && self.mime.is_none()
            && self.size.is_none()
            && self.modified.is_none()
            && self.kind.is_none()
    }
}
