//! Versioned TOML configuration stored in XDG-compliant directories.
//!
//! Loading never overwrites user data: an unparsable file is moved to a
//! timestamped `.invalid-*.toml` backup before defaults are used, and a file
//! written by a newer HyprFiles version is opened read-only.

use hyprfiles_core::{Location, SortKey, SortOrder, ViewKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Current configuration schema version.
pub const CURRENT_VERSION: u32 = 1;

/// Default keyboard shortcuts: GAction name -> GTK accelerator.
pub const DEFAULT_SHORTCUTS: &[(&str, &str)] = &[
    ("win.new-tab", "<Control>t"),
    ("win.new-window", "<Control>n"),
    ("win.close-tab", "<Control>w"),
    ("win.new-folder", "<Control><Shift>n"),
    ("win.new-file", "<Control><Alt>n"),
    ("win.undo", "<Control>z"),
    ("win.redo", "<Control><Shift>z"),
    ("win.rename", "F2"),
    ("win.copy", "<Control>c"),
    ("win.cut", "<Control>x"),
    ("win.paste", "<Control>v"),
    ("win.trash", "Delete"),
    ("win.delete", "<Shift>Delete"),
    ("win.select-all", "<Control>a"),
    ("win.deselect-all", "<Control><Shift>a"),
    ("win.find", "<Control>f"),
    ("win.search", "<Control><Shift>f"),
    ("win.location", "<Control>l"),
    ("win.refresh", "F5"),
    ("win.back", "<Alt>Left"),
    ("win.forward", "<Alt>Right"),
    ("win.up", "<Alt>Up"),
    ("win.home", "<Alt>Home"),
    ("win.show-hidden", "<Control>h"),
    ("win.view-grid", "<Control>1"),
    ("win.view-list", "<Control>2"),
    ("win.view-compact", "<Control>3"),
    ("win.view-dual", "<Control>4"),
    ("win.command-palette", "<Control><Shift>p"),
    ("win.transfers", "<Control><Shift>j"),
    ("win.toggle-sidebar", "F9"),
    ("win.toggle-inspector", "F10"),
    ("win.duplicate", "<Control>d"),
    ("win.properties", "<Alt>Return"),
    ("win.settings", "<Control>comma"),
    ("win.shortcuts", "<Control>question"),
    ("win.quit", "<Control>q"),
];

/// Errors raised while persisting settings.
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("could not serialize settings: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("I/O error while saving settings: {0}")]
    Io(#[from] std::io::Error),
    #[error("settings file is read-only: {0}")]
    ReadOnly(String),
}

/// Top-level HyprFiles configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub general: GeneralSettings,
    pub search: SearchSettings,
    pub transfers: TransferSettings,
    pub preview: PreviewSettings,
    pub index: IndexSettings,
    pub window: WindowSettings,
    pub shortcuts: BTreeMap<String, String>,
    pub bookmarks: Vec<Bookmark>,
    pub per_directory: BTreeMap<String, DirectoryPrefs>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            general: GeneralSettings::default(),
            search: SearchSettings::default(),
            transfers: TransferSettings::default(),
            preview: PreviewSettings::default(),
            index: IndexSettings::default(),
            window: WindowSettings::default(),
            shortcuts: default_shortcuts(),
            bookmarks: Vec::new(),
            per_directory: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Clamp and repair values that are out of range. Never fails.
    pub fn validate(&mut self) {
        self.version = CURRENT_VERSION;
        self.general.icon_size = self.general.icon_size.clamp(32, 160);
        self.transfers.max_concurrent = self.transfers.max_concurrent.clamp(1, 8);
        self.window.width = self.window.width.clamp(640, 7680);
        self.window.height = self.window.height.clamp(480, 4320);
        self.preview.max_text_bytes = self.preview.max_text_bytes.clamp(4_096, 8 * 1024 * 1024);
        for (action, default) in DEFAULT_SHORTCUTS {
            self.shortcuts
                .entry((*action).to_string())
                .or_insert_with(|| (*default).to_string());
        }
        // Drop shortcut entries that are not accelerators we know about only
        // if they are not valid strings; unknown action names are harmless.
        self.index.max_entries = self.index.max_entries.clamp(1_000, 5_000_000);
        self.bookmarks
            .retain(|b| !b.name.trim().is_empty() && !b.location.uri().is_empty());
        // Keep map keys consistent with the location stored inside them.
        let cleaned: BTreeMap<String, DirectoryPrefs> = self
            .per_directory
            .iter()
            .filter(|(uri, _)| !uri.is_empty())
            .map(|(uri, prefs)| (uri.clone(), prefs.clone()))
            .collect();
        self.per_directory = cleaned;
    }

    /// Default user configuration path (`$XDG_CONFIG_HOME/hyprfiles/settings.toml`).
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        base.join("hyprfiles").join("settings.toml")
    }

    /// Default cache directory (`$XDG_CACHE_HOME/hyprfiles`).
    pub fn cache_dir() -> PathBuf {
        let base = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        base.join("hyprfiles")
    }

    /// Look up view preferences for a directory URI.
    pub fn directory_prefs(&self, uri: &str) -> Option<&DirectoryPrefs> {
        self.per_directory.get(uri)
    }

    /// Record a view preference for a directory and return whether it changed.
    pub fn set_directory_prefs(&mut self, uri: &str, prefs: DirectoryPrefs) -> bool {
        if self.per_directory.get(uri) == Some(&prefs) {
            return false;
        }
        self.per_directory.insert(uri.to_string(), prefs);
        true
    }
}

fn default_shortcuts() -> BTreeMap<String, String> {
    DEFAULT_SHORTCUTS
        .iter()
        .map(|(action, accel)| ((*action).to_string(), (*accel).to_string()))
        .collect()
}

/// General navigation and display preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub default_view: ViewKind,
    pub icon_size: u32,
    pub show_hidden: bool,
    pub show_sidebar: bool,
    pub show_inspector: bool,
    pub folders_first: bool,
    pub confirm_delete: bool,
    pub confirm_trash: bool,
    pub show_permissions: bool,
    pub thumbnails: bool,
    /// Terminal emulator for "Open in Terminal"; empty means auto-detect.
    pub terminal: String,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            default_view: ViewKind::Grid,
            icon_size: 64,
            show_hidden: false,
            show_sidebar: true,
            show_inspector: false,
            folders_first: true,
            confirm_delete: true,
            confirm_trash: false,
            show_permissions: false,
            thumbnails: true,
            terminal: String::new(),
        }
    }
}

/// Search preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSettings {
    pub recursive: bool,
    pub include_hidden: bool,
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub use_index: bool,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            recursive: true,
            include_hidden: false,
            case_sensitive: false,
            use_regex: false,
            use_index: false,
        }
    }
}

/// Transfer queue preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferSettings {
    pub max_concurrent: usize,
    pub keep_history: bool,
}

impl Default for TransferSettings {
    fn default() -> Self {
        Self {
            max_concurrent: 3,
            keep_history: true,
        }
    }
}

/// Preview panel preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreviewSettings {
    pub enabled: bool,
    pub max_text_bytes: u64,
    pub show_hidden_details: bool,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_text_bytes: 512 * 1024,
            show_hidden_details: false,
        }
    }
}

/// Optional search index preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IndexSettings {
    pub enabled: bool,
    pub excluded_dirs: Vec<String>,
    pub max_entries: usize,
}

impl Default for IndexSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            excluded_dirs: vec![
                "/proc".to_string(),
                "/sys".to_string(),
                "/dev".to_string(),
                "/run".to_string(),
            ],
            max_entries: 500_000,
        }
    }
}

/// Persisted window geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            width: 1200,
            height: 760,
            maximized: false,
        }
    }
}

/// A user bookmark shown in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub name: String,
    pub location: Location,
}

/// Per-directory overrides.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectoryPrefs {
    pub view: Option<ViewKind>,
    pub sort_key: Option<SortKey>,
    pub sort_order: Option<SortOrder>,
    pub show_hidden: Option<bool>,
}

/// Result of loading a settings file. `warning` explains any recovery step,
/// `read_only` asks callers not to write the file back.
#[derive(Clone, Debug)]
pub struct LoadOutcome {
    pub settings: Settings,
    pub warning: Option<String>,
    pub backup: Option<PathBuf>,
    pub read_only: bool,
}

/// Load settings from `path` without ever panicking or losing recoverable data.
pub fn load_settings(path: &Path) -> LoadOutcome {
    let fallback = |warning: String, backup: Option<PathBuf>, read_only: bool| LoadOutcome {
        settings: Settings::default(),
        warning: Some(warning),
        backup,
        read_only,
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut settings = Settings::default();
            settings.validate();
            return LoadOutcome {
                settings,
                warning: None,
                backup: None,
                read_only: false,
            };
        }
        Err(err) => {
            return fallback(
                format!(
                    "Could not read {}: {err}. Using defaults without overwriting it.",
                    path.display()
                ),
                None,
                true,
            );
        }
    };
    match toml::from_str::<Settings>(&text) {
        Ok(mut settings) => {
            if settings.version > CURRENT_VERSION {
                return fallback(
                    format!(
                        "{} was written by a newer HyprFiles version (config version {}). Using defaults read-only.",
                        path.display(),
                        settings.version
                    ),
                    None,
                    true,
                );
            }
            let previous_version = settings.version;
            settings.validate();
            let warning = (previous_version < CURRENT_VERSION).then(|| {
                format!("Migrated settings from version {previous_version} to {CURRENT_VERSION}.")
            });
            LoadOutcome {
                settings,
                warning,
                backup: None,
                read_only: false,
            }
        }
        Err(err) => {
            let backup = backup_invalid_file(path);
            let warning = match &backup {
                Some(backup) => format!(
                    "Invalid settings file ({err}). It was preserved as {} and defaults are used.",
                    backup.display()
                ),
                None => format!("Invalid settings file ({err}). Defaults are used."),
            };
            fallback(warning, backup, false)
        }
    }
}

fn backup_invalid_file(path: &Path) -> Option<PathBuf> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let file_name = path.file_name()?.to_string_lossy();
    let backup = path.with_file_name(format!("{file_name}.invalid-{stamp}.toml"));
    std::fs::rename(path, &backup).ok().map(|_| backup)
}

/// Write settings atomically (temporary file + rename), creating parent directories.
pub fn save_settings_atomic(path: &Path, settings: &Settings) -> Result<(), SettingsError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut validated = settings.clone();
    validated.validate();
    let text = toml::to_string_pretty(&validated)?;
    let tmp = path.with_extension(format!("toml.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hyprfiles").join(name);
        (dir, path)
    }

    #[test]
    fn defaults_are_valid_and_complete() {
        let mut settings = Settings::default();
        settings.shortcuts.clear();
        settings.validate();
        assert_eq!(settings.version, CURRENT_VERSION);
        assert_eq!(settings.general.icon_size, 64);
        assert_eq!(settings.shortcuts.len(), DEFAULT_SHORTCUTS.len());
        assert_eq!(settings.shortcuts["win.new-tab"], "<Control>t");
    }

    #[test]
    fn roundtrip_and_atomic_save() {
        let (_dir, path) = temp_path("settings.toml");
        let mut settings = Settings::default();
        settings.general.default_view = ViewKind::Compact;
        settings.general.show_hidden = true;
        settings.transfers.max_concurrent = 6;
        settings.bookmarks.push(Bookmark {
            name: "Projects".to_string(),
            location: Location::from_path("/tmp/projects"),
        });
        settings.set_directory_prefs(
            "file:///tmp",
            DirectoryPrefs {
                view: Some(ViewKind::Grid),
                ..Default::default()
            },
        );
        save_settings_atomic(&path, &settings).unwrap();
        let outcome = load_settings(&path);
        assert!(outcome.warning.is_none());
        assert!(!outcome.read_only);
        assert_eq!(outcome.settings, settings);
        assert!(
            !path
                .with_extension(format!("toml.tmp-{}", std::process::id()))
                .exists()
        );
    }

    #[test]
    fn missing_file_gives_defaults_without_warning() {
        let (_dir, path) = temp_path("missing.toml");
        let outcome = load_settings(&path);
        assert!(outcome.warning.is_none());
        assert!(!path.exists());
        assert_eq!(outcome.settings, {
            let mut s = Settings::default();
            s.validate();
            s
        });
    }

    #[test]
    fn invalid_file_is_backed_up_not_lost() {
        let (_dir, path) = temp_path("settings.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "this is = not valid toml [").unwrap();
        let outcome = load_settings(&path);
        assert!(!outcome.read_only);
        let backup = outcome.backup.expect("invalid file must be backed up");
        assert!(backup.exists());
        assert!(!path.exists());
        assert!(outcome.warning.unwrap().contains("Invalid settings"));
        assert_eq!(
            std::fs::read_to_string(backup).unwrap(),
            "this is = not valid toml ["
        );
    }

    #[test]
    fn newer_version_is_read_only_and_preserved() {
        let (_dir, path) = temp_path("settings.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = "version = 99\n[general]\nshow_hidden = true\n";
        std::fs::write(&path, original).unwrap();
        let outcome = load_settings(&path);
        assert!(outcome.read_only);
        assert!(outcome.warning.unwrap().contains("newer"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let (_dir, path) = temp_path("settings.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[general]\nicon_size = 4000\n[transfers]\nmax_concurrent = 0\n[index]\nmax_entries = 1\n",
        )
        .unwrap();
        let outcome = load_settings(&path);
        assert_eq!(outcome.settings.general.icon_size, 160);
        assert_eq!(outcome.settings.transfers.max_concurrent, 1);
        assert_eq!(outcome.settings.index.max_entries, 1_000);
    }

    #[test]
    fn empty_shortcut_override_disables_binding() {
        let (_dir, path) = temp_path("settings.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[shortcuts]\n\"win.quit\" = \"\"\n").unwrap();
        let outcome = load_settings(&path);
        assert_eq!(
            outcome
                .settings
                .shortcuts
                .get("win.quit")
                .map(String::as_str),
            Some("")
        );
        assert_eq!(outcome.settings.shortcuts["win.new-tab"], "<Control>t");
    }

    #[test]
    fn future_version_migration_sets_warning() {
        let (_dir, path) = temp_path("settings.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "version = 0\n[general]\nshow_hidden = true\n").unwrap();
        let outcome = load_settings(&path);
        assert!(!outcome.read_only);
        assert!(outcome.settings.general.show_hidden);
        assert!(outcome.warning.unwrap().contains("Migrated"));
    }
}
