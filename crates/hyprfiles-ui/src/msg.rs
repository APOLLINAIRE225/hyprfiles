//! Messages processed by the application component.

use crate::model::{DeviceOp, PaneId, SearchToggle};
use crate::palette::PaletteColor;
use hyprfiles_core::{FileEntry, FileKind, Location, SortKey, ViewKind};
use hyprfiles_metadata::{ChecksumAlgorithm, DuplicateReport};
use hyprfiles_plugins::MetadataField;
use hyprfiles_preview::PreviewContent;
use hyprfiles_search::SearchOutcome;
use hyprfiles_transfers::{ConflictDecision, JobId, TransferEvent};
use std::path::PathBuf;

#[derive(Debug)]
pub enum AppMsg {
    // ---- Navigation and views (active tab) ----
    /// Open a location in a pane of a specific tab.
    Navigate {
        tab_id: u64,
        pane: PaneId,
        location: Location,
        record: bool,
    },
    /// Open a location in the active tab's active pane (sidebar, bookmarks).
    OpenLocation(Location),
    Back,
    Forward,
    Up,
    Home,
    Refresh,
    ToggleHidden,
    SetView(ViewKind),
    ToggleDual,
    SetActivePane(PaneId),
    SortBy {
        pane: PaneId,
        key: SortKey,
    },
    BeginEditLocation,
    EndEditLocation,
    LocationEntryActivated(String),
    OpenIndex {
        pane: PaneId,
        index: u32,
    },
    OpenLocationInTab {
        tab_id: u64,
        pane: PaneId,
        location: Location,
    },

    // ---- Async listing ----
    ListingDone {
        tab_id: u64,
        pane: PaneId,
        generation: u64,
        location: Location,
        result: Result<Vec<FileEntry>, String>,
    },
    UsageReady {
        uri: String,
        text: String,
    },
    /// A GIO monitor reported a change in a displayed directory.
    DirectoryEvent {
        uri: String,
    },
    /// Debounced monitor events are ready to be applied.
    DirtyDirectoriesReady,
    /// Soft refresh result that preserves selection and scroll.
    ListingRefreshed {
        tab_id: u64,
        pane: PaneId,
        generation: u64,
        location: Location,
        result: Result<Vec<FileEntry>, String>,
    },

    // ---- Selection ----
    SelectionChanged {
        pane: PaneId,
        locations: Vec<Location>,
    },
    Activate {
        pane: PaneId,
        location: Option<Location>,
    },
    FocusSelection,

    // ---- Tabs ----
    NewTab {
        location: Option<Location>,
        duplicate: bool,
    },
    CloseTab(usize),
    SelectTab(usize),

    // ---- Search ----
    ToggleSearch {
        recursive: bool,
    },
    CloseSearch,
    SearchText {
        text: String,
    },
    SearchToggle {
        option: SearchToggle,
        active: bool,
    },
    SearchKind {
        kind: Option<FileKind>,
    },
    SearchExtensions {
        text: String,
    },
    SearchMinSize {
        text: String,
    },
    SearchMime {
        text: String,
    },
    SearchModified {
        index: u32,
    },
    SearchBatch {
        tab_id: u64,
        pane: PaneId,
        generation: u64,
        entries: Vec<FileEntry>,
        scanned_dirs: u64,
        current_dir: String,
    },
    SearchFinished {
        tab_id: u64,
        pane: PaneId,
        generation: u64,
        outcome: Result<SearchOutcome, String>,
    },

    // ---- Actions ----
    RunAction(String),
    Status(String),
    Error(String),
    OpResult {
        id: u64,
        ok: bool,
        message: String,
        refresh: bool,
    },
    /// Completion of a file operation that may be recorded for undo.
    UndoableOpDone {
        id: u64,
        ok: bool,
        message: String,
        refresh: bool,
        entry: Option<hyprfiles_filesystem::UndoEntry>,
    },
    Undo,
    Redo,
    UndoRedoDone {
        id: u64,
        was_undo: bool,
        entry: hyprfiles_filesystem::UndoEntry,
        result: Result<String, String>,
    },

    // ---- Transfers ----
    Transfer(TransferEvent),

    // ---- Settings ----
    SettingsSaved(Result<(), String>),
    /// Re-read the active theme palette and refresh colors/icons if it changed.
    ThemeChanged,
    /// The XDG Desktop Portal reported a new (or removed) system accent color.
    PortalAccentChanged(Option<PaletteColor>),
    SettingsChanged(Box<hyprfiles_settings::Settings>),
    BookmarksChanged,

    // ---- Devices ----
    DevicesChanged,
    DevicesRefreshed(Vec<hyprfiles_devices::VolumeItem>),
    DeviceMountResult {
        result: Result<Option<String>, String>,
        opened_uri: Option<String>,
    },

    // ---- Preview / thumbnails ----
    PreviewReady {
        generation: u64,
        content: PreviewContent,
        metadata: Vec<MetadataField>,
    },
    ThumbDone {
        uri: String,
    },

    // ---- Background tools ----
    ChecksumDone {
        id: u64,
        title: String,
        lines: Vec<String>,
        errors: Vec<String>,
    },
    CompareDone {
        id: u64,
        title: String,
        lines: Vec<String>,
    },
    DuplicatesDone {
        id: u64,
        report: DuplicateReport,
    },
    PermissionDone {
        id: u64,
        ok: bool,
        message: String,
    },
    ArchiveDone {
        id: u64,
        ok: bool,
        title: String,
        message: String,
        refresh_uri: Option<String>,
    },
    IndexDone {
        id: u64,
        message: String,
    },
    BusyCancel,
    InfoDialog {
        title: String,
        body: String,
    },
    CloseWindow,
    /// Used by drag-and-drop to request a transfer into a directory.
    DropUris {
        uris: Vec<String>,
        target: Location,
        action_copy_only: bool,
    },
    /// Clipboard paste requested by menu/accelerator.
    Paste {
        into: Option<Location>,
        cut: bool,
    },
    CopySelection {
        cut: bool,
    },
    DuplicateSelection,
    TrashSelection {
        confirmed: bool,
    },
    DeleteSelection {
        skip_confirm: bool,
    },
    CreateFolder {
        name: String,
        refresh_uri: String,
    },
    CreateFile {
        name: String,
        refresh_uri: String,
    },
    RenameTo {
        from: Location,
        to: Location,
        refresh_uri: String,
    },
    BulkRenameApply {
        pairs: Vec<(PathBuf, PathBuf)>,
        refresh_uri: String,
    },
    CreateSymlink {
        target: String,
        name: String,
        refresh_uri: String,
    },
    RestoreTrash {
        locations: Vec<Location>,
        refresh_uri: String,
    },
    OpenContaining {
        location: Location,
    },
    RemoveBookmark(usize),
    // ---- Dialog-submitted background work ----
    ConflictResolved {
        job_id: JobId,
        decision: ConflictDecision,
        apply_all: bool,
    },
    ConflictDialogClosed,
    ApplyPermissions {
        path: PathBuf,
        mode: u32,
        recursive: bool,
        confirmed: bool,
    },
    ChecksumsRequested {
        files: Vec<PathBuf>,
        algorithms: Vec<ChecksumAlgorithm>,
    },
    DuplicatesRequested {
        root: PathBuf,
        min_size: u64,
    },
    ExtractRequested {
        archive: PathBuf,
        destination: PathBuf,
        password: Option<String>,
        overwrite: bool,
    },
    CompressRequested {
        format: hyprfiles_archive::ArchiveFormat,
        destination: PathBuf,
        sources: Vec<PathBuf>,
        password: Option<String>,
        overwrite: bool,
        store_only: bool,
    },
    DeviceAction {
        id: String,
        action: DeviceOp,
    },
}
