//! Application state model. All business state lives here; GTK widgets only
//! render this state and forward user intents as [`crate::AppMsg`] values.

pub use crate::msg::AppMsg;
use hyprfiles_core::{
    FileEntry, FileKind, Location, SortKey, SortOrder, SortSpec, ViewKind, sort_entries,
};
use hyprfiles_devices::VolumeItem;
use hyprfiles_navigation::History;
use hyprfiles_plugins::{MetadataField, PluginRegistry};
use hyprfiles_preview::{PreviewContent, PreviewOptions};
use hyprfiles_search::{MimeFilter, SearchCancel, SearchQuery, SizeBound, TimeBound};
use hyprfiles_settings::{DirectoryPrefs, Settings};
use hyprfiles_transfers::{
    HistoryEntry, JobId, PendingConflict, TransferEngine, TransferEvent, TransferKind,
    TransferReport,
};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Identifies one of the two panes of a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaneId {
    Left,
    Right,
}

impl PaneId {
    pub const ALL: [PaneId; 2] = [PaneId::Left, PaneId::Right];

    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }

    pub fn from_index(index: usize) -> Self {
        if index == 1 { Self::Right } else { Self::Left }
    }
}

/// Boolean search options toggled from the search bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchToggle {
    Recursive,
    IncludeHidden,
    CaseSensitive,
    Regex,
    UseIndex,
}

/// State of the search / filter UI for one pane.
#[derive(Clone, Debug)]
pub struct SearchState {
    pub active: bool,
    pub query: String,
    pub recursive: bool,
    pub case_sensitive: bool,
    pub regex: bool,
    pub include_hidden: bool,
    pub extensions: String,
    pub min_size: String,
    /// Optional MIME filter: a group like `image` or an exact type like `text/plain`.
    pub mime: String,
    /// Index into [`MODIFIED_FILTER_DAYS`] (0 = any time).
    pub modified_index: u32,
    pub kind: Option<FileKind>,
    pub use_index: bool,
    pub searching: bool,
    pub generation: u64,
    pub scanned_dirs: u64,
    pub scanned_entries: u64,
    pub current_dir: String,
    pub cancel: Option<SearchCancel>,
    pub error: Option<String>,
}

impl SearchState {
    pub fn from_settings(settings: &hyprfiles_settings::SearchSettings) -> Self {
        Self {
            active: false,
            query: String::new(),
            recursive: settings.recursive,
            case_sensitive: settings.case_sensitive,
            regex: settings.use_regex,
            include_hidden: settings.include_hidden,
            extensions: String::new(),
            min_size: String::new(),
            mime: String::new(),
            modified_index: 0,
            kind: None,
            use_index: settings.use_index,
            searching: false,
            generation: 0,
            scanned_dirs: 0,
            scanned_entries: 0,
            current_dir: String::new(),
            cancel: None,
            error: None,
        }
    }

    /// True when any search or filter criterion is active (besides toggles).
    pub fn has_filters(&self) -> bool {
        !self.query.trim().is_empty()
            || !self.extensions.trim().is_empty()
            || !self.min_size.trim().is_empty()
            || !self.mime.trim().is_empty()
            || self.modified_index > 0
            || self.kind.is_some()
    }

    /// Cancel a running search and invalidate late results.
    pub fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.searching = false;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn next_generation(&mut self) -> u64 {
        self.cancel();
        self.generation
    }

    pub fn build_query(&self, excluded: &[String]) -> SearchQuery {
        let extensions = self
            .extensions
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .map(|part| part.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|part| !part.is_empty())
            .collect();
        let size = parse_size_suffix(&self.min_size).map(SizeBound::AtLeast);
        let mime_text = self.mime.trim().to_ascii_lowercase();
        let mime = if mime_text.is_empty() {
            None
        } else if mime_text.contains('/') {
            Some(MimeFilter::Exact(mime_text))
        } else {
            Some(MimeFilter::Group(mime_text))
        };
        let modified = modified_cutoff(self.modified_index).map(TimeBound::After);
        SearchQuery {
            pattern: self.query.trim().to_string(),
            regex: self.regex,
            case_sensitive: self.case_sensitive,
            recursive: self.recursive,
            include_hidden: self.include_hidden,
            extensions,
            mime,
            size,
            modified,
            kind: self.kind,
            include_directories: false,
            excluded_paths: excluded.to_vec(),
        }
    }
}

/// Time ranges offered by the search bar's "Modified" filter. Index 0 means
/// any time; other entries are numbers of days back from now.
pub const MODIFIED_FILTER_DAYS: [u32; 4] = [0, 7, 30, 365];

/// Labels matching [`MODIFIED_FILTER_DAYS`].
pub const MODIFIED_FILTER_LABELS: [&str; 4] =
    ["Any time", "Past 7 days", "Past 30 days", "Past year"];

/// UNIX cutoff timestamp (seconds) for a modified filter index, if any.
pub fn modified_cutoff(index: u32) -> Option<i64> {
    let days = *MODIFIED_FILTER_DAYS.get(index as usize).unwrap_or(&0);
    if days == 0 {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    Some(now - i64::from(days) * 86_400)
}

/// Whether a MIME type passes the textual MIME filter (`image`, `text/plain`).
pub fn mime_matches(filter: &str, content_type: Option<&str>) -> bool {
    let filter = filter.trim().to_ascii_lowercase();
    if filter.is_empty() {
        return true;
    }
    let Some(content) = content_type else {
        return false;
    };
    let content = content.to_ascii_lowercase();
    if filter.contains('/') {
        content == filter
    } else {
        content.starts_with(&format!("{filter}/"))
    }
}

/// Parse a human readable size such as `10K`, `2.5M`, `1 GiB` or plain bytes.
pub fn parse_size_suffix(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;
    const TIB: u64 = 1024u64 * 1024 * 1024 * 1024;
    let units: [(&str, u64); 12] = [
        ("kib", KIB),
        ("kb", KIB),
        ("k", KIB),
        ("mib", MIB),
        ("mb", MIB),
        ("m", MIB),
        ("gib", GIB),
        ("gb", GIB),
        ("g", GIB),
        ("tib", TIB),
        ("tb", TIB),
        ("t", TIB),
    ];
    let matched = units
        .iter()
        .find_map(|(suffix, factor)| lower.strip_suffix(suffix).map(|rest| (rest, *factor)));
    let (number, multiplier) = match matched {
        Some(pair) => pair,
        None => match lower.strip_suffix('b') {
            Some(rest) => (rest, 1),
            None => (lower.as_str(), 1),
        },
    };
    let value: f64 = number.trim().parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some((value * multiplier as f64) as u64)
}

/// One navigation pane inside a tab.
#[derive(Clone, Debug)]
pub struct PaneState {
    pub location: Location,
    pub history: History,
    pub entries: Vec<FileEntry>,
    /// When `Some`, these search results are displayed instead of `entries`.
    pub search_results: Option<Vec<FileEntry>>,
    pub loading: bool,
    pub error: Option<String>,
    pub list_generation: u64,
    /// Bumped whenever the displayed/sorted list changes; the widget layer
    /// repopulates its store when its own counter differs.
    pub content_rev: u64,
    pub view: ViewKind,
    pub sort: SortSpec,
    pub show_hidden: bool,
    pub selection: Vec<Location>,
    /// Bumped when the selection is changed programmatically by the model.
    pub selection_rev: u64,
    pub search: SearchState,
    pub usage: Option<String>,
}

impl PaneState {
    pub fn new(location: Location, settings: &Settings) -> Self {
        Self {
            history: History::new(Some(location.clone())),
            location,
            entries: Vec::new(),
            search_results: None,
            loading: false,
            error: None,
            list_generation: 0,
            content_rev: 0,
            view: settings.general.default_view,
            sort: SortSpec {
                key: SortKey::Name,
                order: SortOrder::Ascending,
                folders_first: settings.general.folders_first,
            },
            show_hidden: settings.general.show_hidden,
            selection: Vec::new(),
            selection_rev: 0,
            search: SearchState::from_settings(&settings.search),
            usage: None,
        }
    }

    /// Apply per-directory overrides stored in settings, if any.
    pub fn apply_prefs(&mut self, prefs: Option<&DirectoryPrefs>, settings: &Settings) {
        let Some(prefs) = prefs else { return };
        if let Some(view) = prefs.view {
            self.view = view;
        }
        if let Some(key) = prefs.sort_key {
            self.sort.key = key;
        }
        if let Some(order) = prefs.sort_order {
            self.sort.order = order;
        }
        if let Some(hidden) = prefs.show_hidden {
            self.show_hidden = hidden;
        }
        self.sort.folders_first = settings.general.folders_first;
    }

    /// Entries that should currently be shown, sorted according to the pane.
    pub fn visible_entries(&self) -> Vec<FileEntry> {
        if let Some(results) = &self.search_results {
            let mut out = results.clone();
            sort_entries(&mut out, &self.sort);
            return out;
        }
        if self.search.active && self.search.recursive && self.search.searching {
            return Vec::new();
        }
        let filtering = self.search.active && !self.search.recursive;
        let mut out: Vec<FileEntry> = self
            .entries
            .iter()
            .filter(|entry| self.show_hidden || !entry.is_hidden)
            .filter(|entry| !filtering || self.matches_in_folder_search(entry))
            .cloned()
            .collect();
        sort_entries(&mut out, &self.sort);
        out
    }

    /// Whether `entry` passes the active in-folder (non-recursive) search
    /// filters: name pattern (plain or regex), extensions, kind and min size.
    fn matches_in_folder_search(&self, entry: &FileEntry) -> bool {
        let search = &self.search;
        let pattern = search.query.trim();
        if !pattern.is_empty() {
            if search.regex {
                let compiled = regex::RegexBuilder::new(pattern)
                    .case_insensitive(!search.case_sensitive)
                    .build();
                match compiled {
                    Ok(re) => {
                        if !re.is_match(&entry.name) {
                            return false;
                        }
                    }
                    Err(_) => return false,
                }
            } else if search.case_sensitive {
                if !entry.name.contains(pattern) {
                    return false;
                }
            } else if !entry.name.to_lowercase().contains(&pattern.to_lowercase()) {
                return false;
            }
        }
        let extensions: Vec<String> = search
            .extensions
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .map(|part| part.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|part| !part.is_empty())
            .collect();
        if !extensions.is_empty() {
            if entry.is_dir {
                return false;
            }
            let ext = entry.extension_lower().unwrap_or_default();
            if !extensions.contains(&ext) {
                return false;
            }
        }
        if let Some(kind) = search.kind
            && entry.kind != kind
        {
            return false;
        }
        if !search.min_size.trim().is_empty() {
            match parse_size_suffix(&search.min_size) {
                Some(min) => {
                    if entry.is_dir || entry.size.is_none_or(|size| size < min) {
                        return false;
                    }
                }
                None => return false,
            }
        }
        if !mime_matches(&search.mime, entry.content_type.as_deref()) {
            return false;
        }
        if let Some(cutoff) = modified_cutoff(search.modified_index)
            && entry.modified.is_none_or(|modified| modified < cutoff)
        {
            return false;
        }
        true
    }

    /// Replace the selection with `locations` and notify the view layer.
    pub fn set_selection(&mut self, locations: Vec<Location>) {
        self.selection = locations;
        self.selection_rev = self.selection_rev.wrapping_add(1);
    }

    /// Bump the search generation and cancel any running search.
    pub fn cancel_search(&mut self) {
        self.search.cancel();
        self.search_results = None;
        self.search.searching = false;
        self.search.error = None;
        self.search.scanned_dirs = 0;
        self.search.current_dir.clear();
    }

    /// The list backing the pane right now (entries, filter or search results).
    pub fn base_entries(&self) -> &[FileEntry] {
        self.search_results.as_deref().unwrap_or(&self.entries)
    }

    pub fn is_searching(&self) -> bool {
        self.search.active && self.search.recursive && self.search.searching
    }

    pub fn content_changed(&mut self) {
        self.content_rev = self.content_rev.wrapping_add(1);
    }

    /// True when the pane shows a virtual folder (trash, recent) or remote URI.
    pub fn is_local(&self) -> bool {
        self.location.is_local()
    }
}

/// One tab holds one or two independent panes.
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: u64,
    pub panes: [PaneState; 2],
    pub dual: bool,
    pub active_pane: PaneId,
}

impl Tab {
    pub fn new(id: u64, location: Location, settings: &Settings) -> Self {
        Self {
            id,
            panes: [
                PaneState::new(location.clone(), settings),
                PaneState::new(location, settings),
            ],
            dual: false,
            active_pane: PaneId::Left,
        }
    }

    pub fn pane(&self, pane: PaneId) -> &PaneState {
        &self.panes[pane.index()]
    }

    pub fn pane_mut(&mut self, pane: PaneId) -> &mut PaneState {
        &mut self.panes[pane.index()]
    }

    pub fn active(&self) -> &PaneState {
        self.pane(self.active_pane)
    }

    pub fn active_mut(&mut self) -> &mut PaneState {
        let pane = self.active_pane;
        self.pane_mut(pane)
    }

    pub fn title(&self) -> String {
        let name = self.active().location.display_name();
        if name.chars().count() > 28 {
            format!("{}…", name.chars().take(27).collect::<String>())
        } else {
            name
        }
    }
}

/// Internal clipboard for copy/cut/paste.
#[derive(Clone, Debug)]
pub struct ClipboardState {
    pub kind: TransferKind,
    pub sources: Vec<Location>,
}

/// Lifecycle of a transfer job as displayed in the transfer panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Finished,
}

/// UI state for one transfer job.
#[derive(Clone, Debug)]
pub struct JobUi {
    pub id: JobId,
    pub description: String,
    pub kind: TransferKind,
    pub state: JobState,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub total_items: u64,
    pub done_items: u64,
    pub speed_bps: f64,
    pub eta_secs: u64,
    pub errors: Vec<String>,
    pub report: Option<TransferReport>,
    pub last_pct: i64,
    pub conflict_waiting: bool,
}

/// Conflict dialog payload.
#[derive(Clone, Debug)]
pub struct ConflictDialogState {
    pub job_id: JobId,
    pub conflict: PendingConflict,
    pub source: String,
    pub destination: String,
    pub is_dir: bool,
}

/// A cancellable background task shown in the status bar.
#[derive(Clone, Debug)]
pub struct BusyTask {
    pub id: u64,
    pub label: String,
    pub cancel: Arc<AtomicBool>,
}

/// Operation requested on a device entry in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceOp {
    Mount,
    Unmount,
    Eject,
}

/// State for the file inspector (preview panel).
#[derive(Clone, Debug, Default)]
pub struct PreviewState {
    pub generation: u64,
    pub loading: bool,
    pub content: Option<PreviewContent>,
    pub metadata: Vec<MetadataField>,
    pub target: Option<Location>,
    pub message: Option<String>,
    pub cancel: Option<Arc<AtomicBool>>,
}

/// Thumbnail generation status shared between UI closures and worker threads.
#[derive(Clone, Debug)]
pub enum ThumbEntry {
    Pending,
    Ready(PathBuf),
    Failed,
}

pub type ThumbRegistry = Arc<Mutex<HashMap<String, ThumbEntry>>>;

/// Message sent to the thumbnail worker pool.
#[derive(Clone, Debug)]
pub struct ThumbRequest {
    pub key: String,
    pub uri: String,
    pub path: PathBuf,
    pub target: PathBuf,
    pub px: u32,
    pub is_video: bool,
}

/// The complete application state for one window.
pub struct AppModel {
    pub window: gtk::ApplicationWindow,
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub settings_read_only: bool,
    /// Exact colors of the active GTK theme, refreshed on every theme change.
    pub palette: crate::palette::ThemePalette,
    /// Provider that only overrides GTK's accent/selected colour roles when a
    /// desktop accent is exposed by GTK or the XDG portal.
    pub accent_provider: gtk::CssProvider,
    /// Provider carrying the exact palette aliases and, for the stock GTK
    /// theme, the semantic system-palette bridge.
    pub palette_provider: gtk::CssProvider,
    /// Provider that loads the desktop-generated semantic GTK colour fragment
    /// (e.g. DankMaterialShell's `dank-colors.css`) when the stock GTK theme
    /// cannot consume those roles itself.
    pub dank_provider: gtk::CssProvider,
    pub dank_monitor: Option<gtk::gio::FileMonitor>,
    pub dank_monitor_id: Option<gtk::glib::SignalHandlerId>,
    pub palette_probe: gtk::Box,
    pub palette_icon_path: Option<PathBuf>,
    pub theme_rev: u64,
    pub gtk_settings: Option<gtk::Settings>,
    pub gtk_signal_ids: Vec<gtk::glib::SignalHandlerId>,
    pub desktop_settings: Option<gtk::gio::Settings>,
    pub desktop_signal_id: Option<gtk::glib::SignalHandlerId>,
    pub portal_proxy: Option<gtk::gio::DBusProxy>,
    pub portal_signal_id: Option<gtk::glib::SignalHandlerId>,
    pub portal_accent: Option<crate::palette::PaletteColor>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub next_tab_id: u64,
    pub sidebar_visible: bool,
    pub inspector_visible: bool,
    pub transfers_visible: bool,
    pub location_editing: bool,
    pub path_rev: u64,
    pub tabs_rev: u64,
    pub sidebar_rev: u64,
    pub inspector_rev: u64,
    pub transfers_rev: u64,
    pub status: String,
    pub clipboard: Option<ClipboardState>,
    pub engine: TransferEngine,
    pub jobs: Vec<JobUi>,
    pub history: Vec<HistoryEntry>,
    pub pending_conflicts: VecDeque<ConflictDialogState>,
    pub busy: Vec<BusyTask>,
    pub next_busy_id: u64,
    pub preview: PreviewState,
    pub plugins: Arc<PluginRegistry>,
    pub devices: Vec<VolumeItem>,
    /// Window-scoped keyboard shortcut controller, rebuilt when settings change.
    pub shortcuts_controller: gtk::ShortcutController,
    /// Kept alive for the lifetime of the window so volume monitor signals fire.
    pub volume_monitor: gtk::gio::VolumeMonitor,
    pub thumbnails: crate::thumbs::ThumbnailService,
    pub thumb_rev: u64,
    pub focus_rev: u64,
    pub pending_select: Option<Location>,
    /// GIO monitors for the directories currently shown in any pane.
    pub directory_watchers: crate::watcher::DirectoryWatchers,
    pub pending_directory_events: BTreeSet<String>,
    pub directory_refresh_timer: Option<gtk::glib::SourceId>,
    /// Reversible file operations, most recent last.
    pub undo_stack: Vec<hyprfiles_filesystem::UndoEntry>,
    pub redo_stack: Vec<hyprfiles_filesystem::UndoEntry>,
    pub undo_in_progress: bool,
    pub last_synced_tab: Cell<u64>,
    pub search_ignore: Cell<bool>,
    pub dialog_open: Cell<bool>,
}

impl AppModel {
    // ---- Accessors ----

    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active_tab.min(self.tabs.len() - 1)]
    }

    pub fn active_tab_mut(&mut self) -> &mut Tab {
        let index = self.active_tab.min(self.tabs.len() - 1);
        &mut self.tabs[index]
    }

    pub fn active_tab_id(&self) -> u64 {
        self.active_tab().id
    }

    pub fn tab_id(&self) -> u64 {
        self.active_tab_id()
    }

    pub fn pane(&self, pane: PaneId) -> &PaneState {
        self.active_tab().pane(pane)
    }

    pub fn pane_mut(&mut self, pane: PaneId) -> &mut PaneState {
        self.active_tab_mut().pane_mut(pane)
    }

    pub fn active_pane_id(&self) -> PaneId {
        self.active_tab().active_pane
    }

    pub fn active_pane(&self) -> &PaneState {
        self.active_tab().active()
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneState {
        self.active_tab_mut().active_mut()
    }

    pub fn tab_index_by_id(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub fn location(&self) -> Location {
        self.active_pane().location.clone()
    }

    pub fn selection(&self) -> Vec<Location> {
        self.active_pane().selection.clone()
    }

    /// Entries selected in the active pane, in selection order.
    pub fn selected_entries(&self) -> Vec<FileEntry> {
        let pane = self.active_pane();
        if pane.selection.is_empty() {
            return Vec::new();
        }
        let base = pane.base_entries();
        pane.selection
            .iter()
            .filter_map(|loc| base.iter().find(|entry| &entry.location == loc).cloned())
            .collect()
    }

    /// Local file system paths for the current selection (non-local skipped).
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries()
            .iter()
            .filter_map(|entry| entry.location.to_file_path())
            .collect()
    }

    pub fn selected_single_path(&self) -> Option<PathBuf> {
        let selected = self.selected_entries();
        if selected.len() == 1 {
            selected[0].location.to_file_path()
        } else {
            None
        }
    }

    /// Selection if it is exactly one entry.
    pub fn selected_single(&self) -> Option<FileEntry> {
        let selected = self.selected_entries();
        if selected.len() == 1 {
            Some(selected[0].clone())
        } else {
            None
        }
    }

    pub fn status(&mut self, message: impl Into<String>) {
        self.status = message.into();
    }

    pub fn bump_path(&mut self) {
        self.path_rev = self.path_rev.wrapping_add(1);
    }

    pub fn bump_tabs(&mut self) {
        self.tabs_rev = self.tabs_rev.wrapping_add(1);
    }

    pub fn bump_sidebar(&mut self) {
        self.sidebar_rev = self.sidebar_rev.wrapping_add(1);
    }

    pub fn bump_inspector(&mut self) {
        self.inspector_rev = self.inspector_rev.wrapping_add(1);
    }

    pub fn bump_transfers(&mut self) {
        self.transfers_rev = self.transfers_rev.wrapping_add(1);
    }

    // ---- Background task tracking ----

    pub fn start_busy(&mut self, label: impl Into<String>) -> (u64, Arc<AtomicBool>) {
        self.next_busy_id = self.next_busy_id.wrapping_add(1);
        let id = self.next_busy_id;
        let cancel = Arc::new(AtomicBool::new(false));
        self.busy.push(BusyTask {
            id,
            label: label.into(),
            cancel: cancel.clone(),
        });
        (id, cancel)
    }

    pub fn finish_busy(&mut self, id: u64) {
        self.busy.retain(|task| task.id != id);
    }

    // ---- Settings persistence ----

    pub fn preview_options(&self) -> PreviewOptions {
        let base = PreviewOptions::default();
        PreviewOptions {
            max_text_bytes: self.settings.preview.max_text_bytes,
            max_archive_entries: 500,
            archive_password: None,
            ..base
        }
    }

    /// Save settings in the background; failures are reported as status text.
    pub fn persist_settings(&self, sender: &relm4::ComponentSender<Self>) {
        if self.settings_read_only {
            return;
        }
        let settings = self.settings.clone();
        let path = self.settings_path.clone();
        let sender = sender.clone();
        std::thread::spawn(move || {
            let result = hyprfiles_settings::save_settings_atomic(&path, &settings)
                .map_err(|err| format!("Could not save settings: {err}"));
            sender.input(crate::AppMsg::SettingsSaved(result));
        });
    }

    /// Save view/sort/hidden overrides for the given pane's directory.
    pub fn remember_directory_prefs(
        &mut self,
        pane: PaneId,
        sender: &relm4::ComponentSender<Self>,
    ) {
        let state = self.pane(pane);
        let prefs = DirectoryPrefs {
            view: Some(state.view),
            sort_key: Some(state.sort.key),
            sort_order: Some(state.sort.order),
            show_hidden: Some(state.show_hidden),
        };
        let uri = state.location.uri().to_string();
        if self.settings.set_directory_prefs(&uri, prefs) {
            self.persist_settings(sender);
        }
    }

    // ---- Transfer events ----

    pub fn job_mut(&mut self, id: JobId) -> Option<&mut JobUi> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    pub fn active_job_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| job.state != JobState::Finished)
            .count()
    }

    pub fn handle_transfer_event(
        &mut self,
        event: TransferEvent,
        sender: &relm4::ComponentSender<Self>,
    ) {
        use hyprfiles_transfers::TransferEvent as E;
        match event {
            E::Queued {
                job_id,
                description,
            } => {
                self.jobs.push(JobUi {
                    id: job_id,
                    description,
                    kind: TransferKind::Copy,
                    state: JobState::Queued,
                    total_bytes: 0,
                    done_bytes: 0,
                    total_items: 0,
                    done_items: 0,
                    speed_bps: 0.0,
                    eta_secs: 0,
                    errors: Vec::new(),
                    report: None,
                    last_pct: -1,
                    conflict_waiting: false,
                });
                if self.jobs.len() > 100
                    && let Some(pos) = self
                        .jobs
                        .iter()
                        .position(|job| job.state == JobState::Finished)
                {
                    self.jobs.remove(pos);
                }
                self.bump_transfers();
            }
            E::Started {
                job_id,
                total_bytes,
                total_items,
            } => {
                if let Some(job) = self.job_mut(job_id) {
                    job.state = JobState::Running;
                    job.total_bytes = total_bytes;
                    job.total_items = total_items;
                    job.conflict_waiting = false;
                }
                self.bump_transfers();
            }
            E::Progress {
                job_id,
                done_bytes,
                total_bytes,
                done_items,
                total_items,
                speed_bps,
                eta_secs,
            } => {
                let mut changed = false;
                if let Some(job) = self.job_mut(job_id) {
                    job.state = if job.state == JobState::Paused {
                        JobState::Paused
                    } else {
                        JobState::Running
                    };
                    job.done_bytes = done_bytes;
                    job.total_bytes = total_bytes;
                    job.done_items = done_items;
                    job.total_items = total_items;
                    job.speed_bps = speed_bps;
                    job.eta_secs = eta_secs;
                    let pct = done_bytes
                        .saturating_mul(100)
                        .checked_div(total_bytes)
                        .map(|value| value as i64)
                        .unwrap_or(100);
                    if pct != job.last_pct {
                        job.last_pct = pct;
                        changed = true;
                    }
                }
                if changed {
                    self.bump_transfers();
                }
            }
            E::Paused { job_id } => {
                if let Some(job) = self.job_mut(job_id) {
                    job.state = JobState::Paused;
                }
                self.bump_transfers();
            }
            E::Resumed { job_id } => {
                if let Some(job) = self.job_mut(job_id) {
                    job.state = JobState::Running;
                }
                self.bump_transfers();
            }
            E::Conflict {
                job_id,
                conflict_id,
                source,
                destination,
                is_dir,
            } => {
                if let Some(job) = self.job_mut(job_id) {
                    job.conflict_waiting = true;
                }
                self.pending_conflicts.push_back(ConflictDialogState {
                    job_id,
                    conflict: PendingConflict {
                        id: conflict_id,
                        source: source.clone(),
                        destination: destination.clone(),
                        is_dir,
                    },
                    source,
                    destination,
                    is_dir,
                });
                self.bump_transfers();
                crate::dialogs::conflict::show_next(self, sender);
            }
            E::ItemError {
                job_id,
                path,
                message,
            } => {
                if let Some(job) = self.job_mut(job_id) {
                    job.errors.push(format!("{path}: {message}"));
                }
                self.bump_transfers();
            }
            E::Warning { job_id, message } => {
                if let Some(job) = self.job_mut(job_id) {
                    job.errors.push(message);
                }
                self.bump_transfers();
            }
            E::Finished { job_id, report } => {
                let (description, kind) = match self.job_mut(job_id) {
                    Some(job) => {
                        job.state = JobState::Finished;
                        job.report = Some(report.clone());
                        job.conflict_waiting = false;
                        job.done_bytes = if report.bytes_transferred > 0 {
                            report.bytes_transferred
                        } else {
                            job.done_bytes
                        };
                        job.total_bytes = job.total_bytes.max(job.done_bytes);
                        job.last_pct = 100;
                        if report.errors.is_empty() {
                            job.done_items = job.done_items.max(report.items_done);
                        }
                        for err in &report.errors {
                            job.errors.push(format!("{}: {}", err.path, err.message));
                        }
                        (job.description.clone(), job.kind)
                    }
                    None => (String::from("Transfer"), report.kind),
                };
                self.history.insert(
                    0,
                    HistoryEntry {
                        job_id,
                        description: description.clone(),
                        kind,
                        report: report.clone(),
                        finished_at: std::time::SystemTime::now(),
                    },
                );
                self.history.truncate(100);
                let summary = if report.cancelled {
                    format!("{description}: cancelled")
                } else if report.success {
                    format!("{description}: done")
                } else {
                    format!("{description}: finished with errors")
                };
                self.status = summary;
                self.pending_conflicts.retain(|item| item.job_id != job_id);
                self.bump_transfers();
                if !report.completed.is_empty() {
                    let pairs: Vec<hyprfiles_filesystem::FilePair> = report
                        .completed
                        .iter()
                        .map(|item| hyprfiles_filesystem::FilePair {
                            from: item.source.clone(),
                            to: item.destination.clone(),
                        })
                        .collect();
                    let action = match report.kind {
                        TransferKind::Copy => hyprfiles_filesystem::UndoAction::Copy { pairs },
                        TransferKind::Move => hyprfiles_filesystem::UndoAction::Move { pairs },
                    };
                    self.record_undo(hyprfiles_filesystem::UndoEntry::new(
                        description.clone(),
                        action,
                    ));
                }
                // Transfers can change the destination (and, for moves, the
                // source) listings of any open pane.
                if report.items_done > 0 || report.success {
                    self.refresh_all_panes(sender);
                }
            }
        }
    }

    /// Start loading all panes of one tab (used at startup, new tabs, refresh).
    pub fn load_tab(&mut self, tab_index: usize, sender: &relm4::ComponentSender<Self>) {
        let Some(tab) = self.tabs.get(tab_index) else {
            return;
        };
        let id = tab.id;
        let panes = tab.panes.clone();
        for pane_id in PaneId::ALL {
            let state = &panes[pane_id.index()];
            if state.loading && state.list_generation > 0 {
                continue;
            }
            crate::ops::load_pane(self, id, pane_id, state.location.clone(), sender);
        }
    }

    /// Reload every pane of every tab whose directory may have changed.
    pub fn refresh_all_panes(&mut self, sender: &relm4::ComponentSender<Self>) {
        let tabs: Vec<(u64, PaneId, Location)> = self
            .tabs
            .iter()
            .flat_map(|tab| {
                PaneId::ALL
                    .into_iter()
                    .map(move |pane| (tab.id, pane, tab.pane(pane).location.clone()))
            })
            .collect();
        for (tab_id, pane, location) in tabs {
            crate::ops::load_pane(self, tab_id, pane, location, sender);
        }
    }

    /// Reload panes that show `location` (or its children after extraction).
    pub fn refresh_location(&mut self, location: &Location, sender: &relm4::ComponentSender<Self>) {
        let targets: Vec<(u64, PaneId, Location)> = self
            .tabs
            .iter()
            .flat_map(|tab| {
                PaneId::ALL.into_iter().filter_map(move |pane| {
                    let state = tab.pane(pane);
                    (state.location == *location).then(|| (tab.id, pane, state.location.clone()))
                })
            })
            .collect();
        for (tab_id, pane, loc) in targets {
            crate::ops::load_pane(self, tab_id, pane, loc, sender);
        }
    }

    /// Synchronize GIO directory monitors with the locations of all open panes.
    pub fn sync_directory_watches(&mut self, sender: &relm4::ComponentSender<Self>) {
        let mut desired = BTreeSet::new();
        for tab in &self.tabs {
            for pane in PaneId::ALL {
                let location = &tab.pane(pane).location;
                if !location.is_recent() {
                    desired.insert(location.uri().to_string());
                }
            }
        }
        self.directory_watchers.sync(&desired, sender);
    }

    /// Soft-refresh panes whose monitored directory changed, preserving
    /// selection and scroll position.
    pub fn refresh_watched_directories(
        &mut self,
        dirty: &BTreeSet<String>,
        sender: &relm4::ComponentSender<Self>,
    ) {
        let targets: Vec<(u64, PaneId, Location)> = self
            .tabs
            .iter()
            .flat_map(|tab| {
                PaneId::ALL.into_iter().filter_map(move |pane| {
                    let state = tab.pane(pane);
                    dirty
                        .contains(state.location.uri())
                        .then(|| (tab.id, pane, state.location.clone()))
                })
            })
            .collect();
        for (tab_id, pane, location) in targets {
            crate::ops::refresh_pane_in_place(self, tab_id, pane, location, sender);
        }
    }

    /// Record a new reversible operation, discarding any redo history.
    pub fn record_undo(&mut self, entry: hyprfiles_filesystem::UndoEntry) {
        self.undo_stack.push(entry);
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    /// Move an entry onto the redo stack without clearing it.
    pub fn push_redo(&mut self, entry: hyprfiles_filesystem::UndoEntry) {
        self.redo_stack.push(entry);
        if self.redo_stack.len() > 100 {
            self.redo_stack.remove(0);
        }
    }

    /// Restore an entry to the undo stack after a successful redo.
    pub fn push_undo_preserving_redo(&mut self, entry: hyprfiles_filesystem::UndoEntry) {
        self.undo_stack.push(entry);
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_size_suffix_handles_units_and_rejects_garbage() {
        assert_eq!(parse_size_suffix("0"), Some(0));
        assert_eq!(parse_size_suffix("512"), Some(512));
        assert_eq!(parse_size_suffix("10K"), Some(10 * 1024));
        assert_eq!(parse_size_suffix("10kb"), Some(10 * 1024));
        assert_eq!(parse_size_suffix("1.5M"), Some(1_572_864));
        assert_eq!(parse_size_suffix("2 GiB"), Some(2 * 1024 * 1024 * 1024));
        assert_eq!(parse_size_suffix("5b"), Some(5));
        assert_eq!(parse_size_suffix(""), None);
        assert_eq!(parse_size_suffix("abc"), None);
        assert_eq!(parse_size_suffix("-1M"), None);
    }

    #[test]
    fn mime_filter_matches_groups_and_exact_types() {
        assert!(mime_matches("image", Some("image/png")));
        assert!(mime_matches("IMAGE", Some("image/jpeg")));
        assert!(!mime_matches("image", Some("text/plain")));
        assert!(mime_matches("text/plain", Some("text/plain")));
        assert!(!mime_matches("text/plain", Some("text/html")));
        assert!(!mime_matches("image", None));
        assert!(mime_matches("", None));
    }

    #[test]
    fn modified_cutoff_maps_indices_to_past_timestamps() {
        assert_eq!(modified_cutoff(0), None);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let week = modified_cutoff(1).unwrap();
        assert!(week < now && week >= now - 7 * 86_400 - 5);
        let month = modified_cutoff(2).unwrap();
        assert!(month < week);
        let year = modified_cutoff(3).unwrap();
        assert!(year < month);
        assert_eq!(modified_cutoff(99), None);
    }

    #[test]
    fn search_state_builds_full_query() {
        let mut search = SearchState::from_settings(&hyprfiles_settings::SearchSettings::default());
        search.query = "report".to_string();
        search.case_sensitive = true;
        search.regex = true;
        search.recursive = true;
        search.include_hidden = true;
        search.extensions = "pdf, .docx; txt".to_string();
        search.min_size = "2M".to_string();
        search.mime = "application/pdf".to_string();
        search.modified_index = 2;
        search.kind = Some(FileKind::Pdf);
        let query = search.build_query(&["/proc".to_string()]);
        assert_eq!(query.pattern, "report");
        assert!(query.regex && query.case_sensitive && query.recursive && query.include_hidden);
        assert_eq!(query.extensions, vec!["pdf", "docx", "txt"]);
        assert_eq!(query.size, Some(SizeBound::AtLeast(2 * 1024 * 1024)));
        assert_eq!(
            query.mime,
            Some(MimeFilter::Exact("application/pdf".to_string()))
        );
        assert!(matches!(query.modified, Some(TimeBound::After(_))));
        assert_eq!(query.kind, Some(FileKind::Pdf));
        assert_eq!(query.excluded_paths, vec!["/proc"]);

        search.mime = "image".to_string();
        search.modified_index = 0;
        search.min_size.clear();
        let query = search.build_query(&[]);
        assert_eq!(query.mime, Some(MimeFilter::Group("image".to_string())));
        assert_eq!(query.modified, None);
        assert_eq!(query.size, None);
    }
}
