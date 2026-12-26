//! Locations are normalized URIs. Local paths are stored as `file://` URIs,
//! remote locations (SFTP, SMB, trash, recent, ...) keep their native scheme.

use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;
use url::Url;

/// Errors produced while interpreting a user supplied location.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum LocationError {
    #[error("empty location")]
    Empty,
    #[error("invalid location: {0}")]
    Invalid(String),
    #[error("unsupported relative path for non-hierarchical location")]
    UnsupportedRelative,
}

/// A single breadcrumb segment and the location it points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breadcrumb {
    pub label: String,
    pub location: Location,
}

/// A normalized URI pointing to a local or remote file system object.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Location(String);

impl Location {
    /// Build a location from an already normalized URI (or raw URI).
    pub fn from_uri(uri: &str) -> Self {
        Self(normalize_uri(uri))
    }

    /// Build a `file://` location from a local path. Relative paths are made
    /// absolute against the current working directory without resolving links.
    pub fn from_path(path: impl AsRef<Path>) -> Self {
        let absolute = absolute_path(path.as_ref());
        match Url::from_file_path(&absolute) {
            Ok(url) => Self(strip_trailing_slash(url.as_str())),
            Err(()) => Self("file:///".to_string()),
        }
    }

    /// The raw normalized URI.
    pub fn uri(&self) -> &str {
        &self.0
    }

    /// URI scheme, e.g. `file`, `sftp`, `trash`.
    pub fn scheme(&self) -> &str {
        self.0.split(':').next().unwrap_or("")
    }

    pub fn is_local(&self) -> bool {
        self.scheme() == "file"
    }

    pub fn is_trash(&self) -> bool {
        self.scheme() == "trash"
    }

    pub fn is_recent(&self) -> bool {
        self.scheme() == "recent"
    }

    /// Local file system path, if this is a `file://` location.
    pub fn to_file_path(&self) -> Option<PathBuf> {
        if !self.is_local() {
            return None;
        }
        Url::parse(&self.0).ok()?.to_file_path().ok()
    }

    /// Local path when applicable, otherwise the raw URI.
    pub fn display_path(&self) -> String {
        match self.to_file_path() {
            Some(path) => path.to_string_lossy().into_owned(),
            None => self.0.clone(),
        }
    }

    pub fn root() -> Self {
        Self("file:///".to_string())
    }

    pub fn home() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self::from_path(home)
    }

    pub fn trash() -> Self {
        Self("trash:///".to_string())
    }

    pub fn recent() -> Self {
        Self("recent:///".to_string())
    }

    /// Parse a URI or an absolute path, expanding a leading `~`.
    pub fn parse(input: &str) -> Result<Self, LocationError> {
        Self::home().resolve_input(input)
    }

    /// Interpret user input (URI, `~`, absolute or relative path) relative to
    /// this location. Remote locations support relative joins as well.
    pub fn resolve_input(&self, input: &str) -> Result<Self, LocationError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(LocationError::Empty);
        }
        if let Some(rest) = trimmed.strip_prefix('~') {
            let rest = rest.strip_prefix('/').unwrap_or(rest);
            return Ok(Self::from_path(
                Path::new(&std::env::var("HOME").unwrap_or_default()).join(rest),
            ));
        }
        if trimmed.contains("://")
            || trimmed.starts_with("recent:")
            || trimmed.starts_with("trash:")
        {
            let url = Url::parse(trimmed).map_err(|e| LocationError::Invalid(e.to_string()))?;
            if url.scheme().is_empty() {
                return Err(LocationError::Invalid("missing scheme".to_string()));
            }
            return Ok(Self(normalize_uri(&strip_trailing_slash(url.as_str()))));
        }
        let input_path = Path::new(trimmed);
        if input_path.is_absolute() {
            return Ok(Self::from_path(input_path));
        }
        if let Some(base) = self.to_file_path() {
            return Ok(Self::from_path(base.join(input_path)));
        }
        self.join_relative(input_path)
    }

    fn join_relative(&self, path: &Path) -> Result<Self, LocationError> {
        let mut url = Url::parse(&self.0).map_err(|e| LocationError::Invalid(e.to_string()))?;
        let segments: Vec<String> = path
            .components()
            .map(|component| match component {
                Component::Normal(name) => name.to_string_lossy().into_owned(),
                Component::CurDir => ".".to_string(),
                Component::ParentDir => "..".to_string(),
                _ => String::new(),
            })
            .collect();
        if segments.iter().any(|segment| segment.is_empty()) {
            return Err(LocationError::UnsupportedRelative);
        }
        {
            let mut path_segments = url
                .path_segments_mut()
                .map_err(|_| LocationError::UnsupportedRelative)?;
            for segment in &segments {
                path_segments.push(segment);
            }
        }
        Ok(Self(normalize_uri(&strip_trailing_slash(url.as_str()))))
    }

    /// Child location for a single file name.
    pub fn join(&self, name: &str) -> Self {
        if let Some(base) = self.to_file_path() {
            return Self::from_path(base.join(name));
        }
        let mut url = match Url::parse(&self.0) {
            Ok(url) => url,
            Err(_) => return self.clone(),
        };
        if let Ok(mut segments) = url.path_segments_mut() {
            for part in name.split('/').filter(|part| !part.is_empty()) {
                segments.push(part);
            }
        }
        Self(normalize_uri(&strip_trailing_slash(url.as_str())))
    }

    /// Parent location, or `None` at the file system root / non-hierarchical URIs.
    pub fn parent(&self) -> Option<Self> {
        if let Some(path) = self.to_file_path() {
            return path.parent().map(Self::from_path);
        }
        if self.is_trash() || self.is_recent() {
            return None;
        }
        let url = Url::parse(&self.0).ok()?;
        let segments: Vec<&str> = url.path_segments()?.collect();
        if segments.is_empty() {
            return None;
        }
        let mut url = url;
        url.path_segments_mut().ok()?.pop();
        Some(Self(normalize_uri(&strip_trailing_slash(url.as_str()))))
    }

    /// Display name: last path component, or a friendly name for roots.
    pub fn display_name(&self) -> String {
        match self.basename() {
            Some(name) => name,
            None => match self.scheme() {
                "file" => "/".to_string(),
                "trash" => "Trash".to_string(),
                "recent" => "Recent".to_string(),
                _ => Url::parse(&self.0)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_string))
                    .unwrap_or_else(|| self.0.clone()),
            },
        }
    }

    /// Last non-empty path segment, percent-decoded. `None` for roots.
    pub fn basename(&self) -> Option<String> {
        if let Some(path) = self.to_file_path() {
            return path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
        }
        if self.is_trash() || self.is_recent() {
            return None;
        }
        let url = Url::parse(&self.0).ok()?;
        let last = url.path_segments()?.rfind(|segment| !segment.is_empty())?;
        Some(decode_segment(last))
    }

    /// Breadcrumbs from the root down to this location.
    pub fn breadcrumbs(&self) -> Vec<Breadcrumb> {
        if let Some(path) = self.to_file_path() {
            let mut crumbs = vec![Breadcrumb {
                label: "/".to_string(),
                location: Self::root(),
            }];
            let mut current = PathBuf::from("/");
            for component in path.components() {
                if let Component::Normal(part) = component {
                    current.push(part);
                    crumbs.push(Breadcrumb {
                        label: part.to_string_lossy().into_owned(),
                        location: Self::from_path(&current),
                    });
                }
            }
            return crumbs;
        }
        if self.is_trash() || self.is_recent() {
            return vec![Breadcrumb {
                label: self.display_name(),
                location: self.clone(),
            }];
        }
        let Ok(url) = Url::parse(&self.0) else {
            return vec![Breadcrumb {
                label: self.0.clone(),
                location: self.clone(),
            }];
        };
        let Some(segments) = url.path_segments() else {
            return vec![Breadcrumb {
                label: self.0.clone(),
                location: self.clone(),
            }];
        };
        let parts: Vec<String> = segments
            .filter(|part| !part.is_empty())
            .map(decode_segment)
            .collect();
        let userinfo = match url.username() {
            "" => String::new(),
            user => format!("{user}@"),
        };
        let root_label = match (url.host_str(), url.port()) {
            (Some(host), Some(port)) => format!("{}://{userinfo}{host}:{port}", url.scheme()),
            (Some(host), None) => format!("{}://{userinfo}{host}", url.scheme()),
            (None, _) => format!("{}://", url.scheme()),
        };
        let mut root_url = url.clone();
        root_url.set_path("/");
        root_url.set_query(None);
        root_url.set_fragment(None);
        let mut crumbs = vec![Breadcrumb {
            label: root_label,
            location: Self(normalize_uri(root_url.as_str())),
        }];
        let mut current = root_url;
        for part in parts {
            if let Ok(mut path_segments) = current.path_segments_mut() {
                path_segments.push(&part);
            }
            crumbs.push(Breadcrumb {
                label: part,
                location: Self(normalize_uri(&strip_trailing_slash(current.as_str()))),
            });
        }
        crumbs
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn decode_segment(segment: &str) -> String {
    percent_decode_str(segment).decode_utf8_lossy().into_owned()
}

fn strip_trailing_slash(uri: &str) -> String {
    let trimmed = uri.trim_end_matches('/');
    if trimmed.is_empty() || trimmed.ends_with(':') && !trimmed.contains("://") {
        return uri.to_string();
    }
    // Keep the root slash of hierarchical URIs such as file:///, trash:///, sftp://host/.
    if let Some((scheme, rest)) = uri.split_once("://") {
        if rest.is_empty() || rest == "/" {
            return format!("{scheme}:///");
        }
        if let Some((authority, path)) = rest.split_once('/')
            && path.is_empty()
        {
            return format!("{scheme}://{authority}");
        }
    }
    trimmed.to_string()
}

fn normalize_uri(uri: &str) -> String {
    match Url::parse(uri) {
        Ok(url) => {
            if url.scheme() == "file"
                && let Ok(path) = url.to_file_path()
                && let Ok(canonical) = Url::from_file_path(path)
            {
                return strip_trailing_slash(canonical.as_str());
            }
            strip_trailing_slash(url.as_str())
        }
        Err(_) => uri.to_string(),
    }
}

fn absolute_path(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut cleaned = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::RootDir | Component::Prefix(_) => cleaned.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                cleaned.pop();
            }
            Component::Normal(part) => cleaned.push(part),
        }
    }
    if cleaned.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_roundtrip() {
        let loc = Location::from_path("/tmp/hyprfiles test/é.txt");
        assert!(loc.is_local());
        assert_eq!(
            loc.to_file_path().unwrap(),
            PathBuf::from("/tmp/hyprfiles test/é.txt")
        );
        assert_eq!(loc.display_name(), "é.txt");
        assert_eq!(
            loc.parent().unwrap().to_file_path().unwrap(),
            PathBuf::from("/tmp/hyprfiles test")
        );
    }

    #[test]
    fn trailing_slash_is_removed_except_root() {
        assert_eq!(
            Location::from_uri("file:///home/user/").uri(),
            "file:///home/user"
        );
        assert_eq!(Location::from_uri("file:///").uri(), "file:///");
        assert_eq!(Location::from_uri("trash:///").uri(), "trash:///");
    }

    #[test]
    fn resolve_relative_and_tilde() {
        let base = Location::from_path("/home/alice/docs");
        let child = base.resolve_input("../pictures/a.png").unwrap();
        assert_eq!(
            child.to_file_path().unwrap(),
            PathBuf::from("/home/alice/pictures/a.png")
        );
        let home = Location::home();
        let from_tilde = home.resolve_input("~/x").unwrap();
        assert_eq!(
            from_tilde.to_file_path().unwrap(),
            home.to_file_path().unwrap().join("x")
        );
        assert_eq!(base.resolve_input("   ").unwrap_err(), LocationError::Empty);
    }

    #[test]
    fn join_encodes_special_characters() {
        let parent = Location::from_path("/tmp/out");
        let child = parent.join("a b#c.txt");
        assert_eq!(child.basename().unwrap(), "a b#c.txt");
        assert_eq!(child.parent().unwrap(), parent);
    }

    #[test]
    fn breadcrumbs_local() {
        let loc = Location::from_path("/home/alice/docs");
        let crumbs = loc.breadcrumbs();
        let labels: Vec<&str> = crumbs.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, vec!["/", "home", "alice", "docs"]);
        assert_eq!(crumbs.last().unwrap().location, loc);
        assert_eq!(
            crumbs[1].location.to_file_path().unwrap(),
            PathBuf::from("/home")
        );
    }

    #[test]
    fn remote_locations() {
        let remote = Location::parse("sftp://user@host.example/pub/").unwrap();
        assert_eq!(remote.uri(), "sftp://user@host.example/pub");
        assert!(!remote.is_local());
        let child = remote.join("file name.txt");
        assert_eq!(child.basename().unwrap(), "file name.txt");
        assert_eq!(child.parent().unwrap(), remote);
        assert_eq!(remote.breadcrumbs()[0].label, "sftp://user@host.example");
        assert!(
            remote
                .resolve_input("sub/file")
                .unwrap()
                .uri()
                .ends_with("/pub/sub/file")
        );
    }

    #[test]
    fn root_and_special_locations_have_no_parent() {
        assert!(Location::root().parent().is_none());
        assert!(Location::trash().parent().is_none());
        assert_eq!(Location::trash().display_name(), "Trash");
        assert_eq!(Location::recent().display_name(), "Recent");
    }

    #[test]
    fn invalid_uri_is_rejected() {
        assert!(Location::root().resolve_input("file://[bad").is_err());
    }
}
