# HyprFiles Architecture

HyprFiles is a Cargo workspace with fourteen crates. Business logic lives in
plain Rust crates that do not depend on GTK widgets; the UI crate is a thin
Relm4/GTK4 layer over those crates. Dependencies flow in one direction:

```
hyprfiles-app
   └── hyprfiles-ui
          ├── hyprfiles-core           (no workspace deps; URI/entry/sorting/formatting)
          ├── hyprfiles-navigation  ── hyprfiles-core
          ├── hyprfiles-filesystem  ── hyprfiles-core
          ├── hyprfiles-search      ── hyprfiles-core
          ├── hyprfiles-transfers   ── hyprfiles-core
          ├── hyprfiles-archive        (in-process archive codecs; no UI/types deps)
          ├── hyprfiles-preview     ── hyprfiles-archive
          ├── hyprfiles-metadata    ── hyprfiles-core
          ├── hyprfiles-permissions    (path + mode operations; no UI deps)
          ├── hyprfiles-devices        (GIO volume monitor helpers; UI turns results into locations)
          ├── hyprfiles-settings    ── hyprfiles-core
          └── hyprfiles-plugins        (provider traits, registry, terminal action)
```

No crate depends on `hyprfiles-ui`, and feature crates never depend on each
other in a cycle; the registry enforces this at build time.

## Crates

| Crate | Responsibility |
| --- | --- |
| `hyprfiles-core` | `Location` (normalized URI with path/URI parsing, relative resolution, parent, breadcrumbs), `FileEntry`, `FileKind`/`classify`, view and sort specs (`sort_entries`), size/speed/ETA/mode formatting. No I/O. |
| `hyprfiles-navigation` | Browser-style back/forward `History`, `standard_places()` (Home, Desktop, Documents, Downloads, Pictures, Music, Videos, Trash, File System via GLib special dirs) and in-directory `NameFilter`. |
| `hyprfiles-filesystem` | GIO/GFile-backed directory listing, entry lookup, opening with the default application, directory size, create/rename/duplicate/symlink/trash/permanent-delete/**restore-from-trash**, name validation and unique naming, reversible `UndoAction`/`UndoEntry` operations (including trash-to-undo record lookup), cancellation and `FsError`. |
| `hyprfiles-search` | Query model (`SearchQuery`, MIME/size/time bounds), cancellable filesystem walker with incremental events, and an optional disposable TSV filename index with in-memory querying. |
| `hyprfiles-transfers` | Async transfer queue: semaphore-bounded workers, per-job pause/resume/cancel/conflict control blocks, streaming local copy with temporary partial-file cleanup, GIO remote fallback, events, history and reports. |
| `hyprfiles-archive` | Format detection and in-process listing, extraction and creation for ZIP, TAR, TAR.GZ, TAR.XZ and 7Z; safety validation; configurable size/ratio/entry limits; optional ZIP/7Z passwords. |
| `hyprfiles-metadata` | Streaming SHA-256/SHA-512/BLAKE3 hashing, detailed `FileDetails` inspection, streaming file comparison and duplicate discovery (size grouping then SHA-256). |
| `hyprfiles-preview` | Pure-Rust preview dispatch: text/code with byte cap, images, PDF metadata + first-page render through poppler tools, audio/video metadata through `ffprobe`, archive listing, directory summary, metadata and safe unsupported/error/cancel states. |
| `hyprfiles-permissions` | Permission bit model and octal parser/formatter, single-path `chmod`, and recursive change with explicit confirmation, symlink skipping, cancellation, progress and error collection. |
| `hyprfiles-devices` | GIO volume monitor enumeration, filesystem usage queries, and mount/unmount/eject through GIO `MountOperation` in async or timed blocking form. |
| `hyprfiles-settings` | Versioned TOML schema, defaults, validation/clamping, atomic save, invalid-file backup, read-only handling for newer versions, bookmarks, shortcut map and per-directory preferences. |
| `hyprfiles-plugins` | Compile-time extension points: action/operation/preview/archive/metadata provider traits, `PluginRegistry`, `ActionContext`, built-in terminal action and `spawn_terminal_at`. |
| `hyprfiles-ui` | Relm4 component, imperative GTK4 widgets, dialogs, embedded libmpv audio/video player, thumbnails worker pool, theme-palette extraction, system accent/portal integration and generated icon, action dispatch and view synchronization. |
| `hyprfiles-app` | CLI parsing (`--help`, `--version`, optional location), tracing setup and process entry point. |

## UI architecture

`AppModel` is a `Relm4::SimpleComponent` with `Root = gtk::ApplicationWindow`,
`Input = AppMsg`, `Output = ()` and manual widget construction (no `view!`
macro). All user intents are expressed as `AppMsg` variants:

- Navigation, tabs, selection, sorting, view switching and search state live in
  `model.rs` (`Tab` → two `PaneState`s, each with its own history, listing,
  search state, sort/view preferences, selection and revisions).
- Widgets (`widgets.rs`, built in `build.rs`) own no business state. They are
  built once per window and updated in `view_sync::sync_all`:
  - The header bar (navigation buttons, breadcrumbs/editable location stack,
    view switches, search/dual/inspector/sidebar toggles) is synchronized from
    the active pane/tab.
  - The tab bar is rebuilt when `tabs_rev` changes.
  - Each pane uses a shared `gio::ListStore` + `gtk::MultiSelection` backing
    virtualized `GridView` (grid/compact) or `ColumnView` (list). Cells are
    lazily bound by `SignalListItemFactory`; only visible cells request
    thumbnails. `pane::sync_pane` repopulates the store when `content_rev`
    changes, rebuilds the view when its `ViewSignature` changes, restores
    selection when `selection_rev` changes and chooses the loading, error,
    empty or content stack page.
  - The sidebar (places, bookmarks, devices) rebuilds on `sidebar_rev`; the
    inspector rebuilds on `inspector_rev`; the transfer dock rebuilds on
    `transfers_rev`; status text, busy indicator and transfer label are cheap
    per-update synchronization.
  - **Live directory monitoring** (`watcher.rs`): `DirectoryWatchers` keeps one
    GIO `FileMonitor` per non-`recent:///` location shown in any pane, removes
    monitors for closed/navigated-away locations, disconnects handlers and
    cancels monitors on shutdown, and remembers unsupported schemes. Monitor
    events send `AppMsg::DirectoryEvent`; `AppModel` coalesces them for 250 ms
    and calls `ops::refresh_pane_in_place` for matching panes. Soft refreshes
    keep existing entries visible until `ListingRefreshed` arrives, replace
    entries without clearing the view, prune only vanished selections, keep
    the preview target stable when the selection survives, and restore the
    vertical scroll offset after the store repopulates. `F5` remains the
    fallback when a backend cannot monitor a scheme.
  - **Undo/Redo**: `AppModel` owns bounded `undo_stack`/`redo_stack` of
    `hyprfiles_filesystem::UndoEntry` values and an `undo_in_progress` guard.
    `UndoableOpDone` records entries for create/rename/bulk-rename/duplicate/
    Trash/restore tasks (partial successes still record their successful
    paths); finished copy/move transfer reports include `completed`
    source→destination pairs only for newly created destinations (replaced or
    merged destinations are omitted). `Ctrl+Z`/`Ctrl+Shift+Z` (`win.undo` /
    `win.redo`) pop an entry, execute `UndoAction::undo/redo` on a worker with
    the shared cancel flag, push it to the opposite stack on success, refresh
    all panes, and restore the entry to its original stack on failure.
    `UndoAction` mutates trash locations in place so repeated trash/restore
    cycles stay reversible. New operations clear redo history.
- **Theme and icon integration** (`palette.rs`, `icons.rs`): no hardcoded UI
  palette, no light/dark assumptions, no polling. Layout CSS (`lib.rs`)
  contains only structural rules plus generated `@hpf_*` semantic aliases for
  HyprFiles-specific states (active tab/sidebar place, active pane outline,
  file selection, keycaps, dividers); the aliases are built at runtime from
  the exact resolved theme/desktop colours. Real third-party GTK themes style
  ordinary widgets natively. GTK's built-in `Default`/`Adwaita` CSS ignores
  the libadwaita-style semantic roles, so when the active theme is stock
  Adwaita/Default and the desktop provides those roles (for example
  DankMaterialShell's `$XDG_CONFIG_HOME/gtk-4.0/dank-colors.css`, or a user
  `gtk.css` importing such a fragment), a `dank_provider` loads that fragment
  read-only at application priority and `palette_css` emits exact colour
  aliases plus a semantic role bridge for windows, headerbar, sidebar, views,
  entries, buttons, popovers, dialogs, selection, checks/switches, progress
  bars, scrollbars and tooltips. The bridge uses only generated aliases — no
  literal colours in CSS — and is disabled for any real third-party GTK theme
  so that theme's styling always wins. A zero-sized probe widget lets
  `palette.rs` read the resolved named colours (`theme_*`, borders,
  warning/error/success, unfocused/insensitive, and optional semantic colours
  such as `window_*`, `view_*`, `headerbar_*`, `sidebar_*`, `card_*`,
  `popover_*`, `dialog_*`, `accent_*`, `destructive_*`, `error_*`) through
  `lookup_color` (the only public GTK4 API for theme named colours; deprecated
  but deliberate). Every colour is stored as an `Option`; missing colours are
  never replaced with invented values. The extracted palette drives
  diagnostics logs and the generated application SVG icon stored under
  `$XDG_CACHE_HOME/hyprfiles/theme-icons/hyprfiles-theme-<hash>.svg` (added to
  the icon-theme search path and used for the window icon and About logo;
  generation is skipped and the installed/system icon retained if required
  colours are unavailable).
  Desktop accent integration has two supported sources: `GtkSettings`
  `gtk-accent-color` (when GTK exposes a non-default accent) and the XDG
  Desktop Portal Settings interface (`org.freedesktop.portal.Settings`:
  `ReadOne`/`Read` for `org.freedesktop.appearance accent-color` and
  `color-scheme`, plus the `SettingChanged` signal). When an accent colour is
  exposed, a `CssProvider` at `APPLICATION + 1` overrides only GTK's
  selected/accent colour roles with that exact RGB colour and the highest-
  contrast foreground from the active theme palette; otherwise that provider
  is empty and the active theme's accent is kept. No named accent table is
  hardcoded. Live updates use `GtkSettings` notify signals (theme name,
  colour scheme, accent, icon theme, prefer-dark), `Gio::Settings` changes on
  `org.gnome.desktop.interface`, Portal `SettingChanged`, and a
  `GFileMonitor` on the GTK config directory for generated desktop colour
  fragments (`dank-colors.css`); there is no fallback polling. On change the
  palette is re-extracted with the accent-role override temporarily cleared
  (so our own overrides never feed back into extraction), the dynamic
  palette/accent providers and generated icon are refreshed, and file
  views/sidebar are rebuilt only when the icon theme itself changed
  (`theme_rev`). All signal handlers, the monitor and CSS providers are
  disconnected/removed on shutdown.
  `icons.rs` resolves file icons from `Gio::content_type_get_icon` names
  against the active `GtkIconTheme` (full-colour icons preferred, symbolic
  fallback); sidebar places, bookmarks and GIO volume icons use the same
  lookup, and toolbar controls use standard symbolic action icons from the
  theme.
- `dialogs/` contains imperative modal/non-modal windows built from plain GTK4
  widgets: conflict resolution, checksum, duplicates, permissions, properties,
  bulk rename, command palette, settings, shortcuts, archive extraction and
  creation. Dialog helpers provide consistent spacing, confirmations, prompts
  and non-modal information windows. Escape closes dialogs; destructive
  confirmations default to Cancel; closing the conflict dialog cancels the
  transfer rather than leaving it blocked.
- Keyboard shortcuts are installed as a window-scoped `GtkShortcutController`
  built from `settings.shortcuts`. The controller checks the focused widget:
  when an editable text field has focus, only search/location/palette/quit
  actions fire, leaving `Ctrl+A/C/V/...` to the entry. Window actions are also
  installed as `win.*` `Gio::SimpleAction`s so menus, context menus, shortcuts
  and the command palette share one dispatch path in `actions.rs`.
- Window actions are rebuilt on `SettingsChanged`; `GtkApplication` uses
  `NON_UNIQUE` so each CLI invocation opens an independent window process.
  `Ctrl+N` opens another Relm4 component window in the same process and calls
  `detach_runtime()` so its component service stays alive with the window.

## Threading model

The GTK main loop never performs long filesystem, network, hashing or archive
work. There is no global async runtime (no Tokio); work uses short-lived
`std::thread` workers plus small dedicated thread pools:

- **Directory listing**: `ops::load_pane` spawns a worker that calls
  `hyprfiles_filesystem::list_directory`, sends `ListingDone` (validated by a
  per-pane generation counter) and queries filesystem usage, sending
  `UsageReady`.
- **Transfers**: `TransferEngine` runs queued jobs on worker threads limited by
  a semaphore (`transfers.max_concurrent`), emitting `TransferEvent`s on an
  `mpsc` channel. A forwarder thread turns them into `AppMsg::Transfer`.
  Pause/resume/cancel/conflict answers go through `JobControl` condition
  variables; the UI never blocks waiting for a worker.
- **Recursive search**: a worker walks the filesystem with a `SearchCancel`
  flag, emitting throttled `SearchBatch` updates and a final `SearchFinished`.
  Changing query/options cancels the old search and increments the generation,
  so stale results are discarded. In-folder filtering is purely in-memory.
- **Thumbnails**: `ThumbnailService` runs three worker threads over a crossbeam
  channel; requests are deduplicated in a shared registry and results are
  cached under `$XDG_CACHE_HOME/hyprfiles/thumbnails` keyed by URI, mtime, size
  and pixel size. Images are decoded/scaled with gdk-pixbuf; videos run
  `ffmpeg` with fixed arguments (no shell, stdin null, 10 s timeout) to extract
  one frame at 1 s (falling back to the first frame for short clips), scaled
  into the thumbnail box and validated as PNG before atomic cache rename.
  Failure or missing `ffmpeg` falls back to the generic icon. `ThumbDone`
  updates already-realized cells.
- **Inspector preview**: `ops::request_preview` cancels the previous preview
  with an `AtomicBool` and runs `preview()` plus plugin metadata extraction on
  a worker; a generation counter rejects late results.
- **Embedded media player** (`player.rs`): audio and video use libmpv through a
  small FFI binding (no external player process). Video is rendered with
  libmpv's OpenGL render API into a `GtkGLArea`; mpv draws into the FBO that
  GTK binds during the render signal, and the process numeric locale is set to
  C for libmpv. Audio-only files use libmpv's audio output with a placeholder
  panel. A 150 ms main-thread ticker drains mpv events and updates play/pause/
  replay state, position, duration and seek UI. Both the compact inspector
  player and the resizable player window built on double-click/Enter/Open share
  the same widget; mpv handles are shut down when the inspector is rebuilt or
  hidden, when the player window closes/unrealizes, or on application shutdown.
  The player depends on libmpv/EGL at build and runtime; metadata still comes
  from `ffprobe` and grid thumbnails from `ffmpeg`.
- **Short operations** (create/rename/duplicate/trash/delete/symlink/restore,
  checksums, duplicate scan, permissions, index build, extract/compress) run
  through named worker helpers that report `OpResult`, `ArchiveDone`,
  `ChecksumDone`, `PermissionDone`, `DuplicatesDone` or `IndexDone`. Tracked
  tasks add a `BusyTask` entry shown in the status bar with a Cancel button.
- **Devices**: listing and mount/unmount/eject run off the main thread; GIO
  volume monitor signals trigger a background refresh.
- **Settings persistence**: atomic write on a background thread; results come
  back as `SettingsSaved`.

Short local metadata queries (for example `stat`-like `exists` checks when
validating a new name, or reading metadata for the properties/permissions
dialogs) happen synchronously for responsiveness; anything proportional to
file contents or directory tree size is off the main loop.

## Transfer engine

`TransferEngine` holds an `Arc<EngineInner>` with job controls, queued
requests, history and a concurrency semaphore. `submit` validates sources and
destination and queues a job; workers:

1. Resolve source entries and build a plan (totals, item counts).
2. For each item, check destination conflicts before writing. Conflict policy
   is "ask" by default: the worker emits `Conflict`, blocks on a condition
   variable, and the UI opens one dialog at a time. A decision may be applied
   to all remaining conflicts of that job.
3. **Local path**: regular files are streamed in chunks to a temporary name in
   the destination directory, flushed/renamed into place (so a partially
   written file never appears as finished), preserving permissions and
   timestamps where supported; pause/resume happens between chunks, cancel
   removes the temporary file. Directories are created and merged; symlinks
   are recreated without following their targets.
4. **Remote/GIO path**: `GFile::copy`/`move` with conflict handling between
   items; pause and mid-file cancellation are not possible through GIO, which
   is documented in the UI and README.
5. Emit progress (bytes, items, speed, ETA) throttled, then `Finished` with a
   `TransferReport` (`success` only when not cancelled and error-free). The UI
   shows job state, progress, errors, retry and history; panes refresh after a
   successful or partially successful job.

## Archive safety

`extract_archive` canonicalizes the destination root, rejects entries whose
normalized names are absolute or contain `..`, and writes by joining the
validated relative path inside the destination. Relative symbolic links are
recreated only when their lexically resolved target stays inside the
destination and cannot escape through pre-existing symlinks; absolute targets,
escaping `..` targets, targets resolving to the root, hard links and special
files are skipped and never materialized. Extraction enforces maximum entry
count (default 500,000, sized for large icon-theme archives), per-entry size,
total size and compression ratio (zip-bomb guards), tracks processed entries
for progress/cancel, applies directory modes best-effort at the end and never
overwrites a file unless `ArchiveOptions::overwrite` is set (otherwise the
existing file is reported as a conflict). ZIP/7Z encryption is supported where
the format allows; TAR variants reject passwords with a clear error.

Creation accepts regular files and directories, walks them without following
symlinks (links/special files are recorded as skipped), supports ZIP/TAR
compression levels (or store-only), optional ZIP/7Z AES passwords, overwrite
protection and cancellation.

## Search and indexing

`SearchQuery` supports literal and Rust-regex names (case-sensitive or not),
extensions, file kind, MIME group/exact filter, size bound, modified-time
bound, hidden inclusion, recursion and excluded path prefixes. The walker uses
the filesystem as the source of truth, never follows directory symlinks, emits
incremental matches and collects unreadable-directory errors.

The optional index is a plain TSV file under the cache directory with a header,
root paths and entries. It is built on demand (command palette → "Build Search
Index"), checked for root and loaded lazily, and any failure or stale/missing
index silently falls back to the live walker. Deleting the cache directory is
always safe.

## Settings and persistence

`settings.toml` is versioned (`CURRENT_VERSION = 1`). `load_settings`:

- returns defaults when the file is absent;
- moves an unparsable/invalid file to `settings.invalid-<timestamp>.toml` and
  returns defaults with a warning;
- opens a file with a newer version read-only (no writes for the session);
- validates and clamps values (`Settings::validate`) after loading and before
  saving.

`save_settings_atomic` writes to a temporary file in the same directory and
renames it into place. Per-directory view/sort/hidden overrides are stored by
URI in `per_directory`; bookmarks, shortcut map, search/transfer/preview/index
preferences and window size live alongside them.

Cache artifacts (thumbnails, PDF renders, search index) live under
`$XDG_CACHE_HOME/hyprfiles`, separate from user configuration and never
required for correctness.

## Security boundaries

- File names are validated (no `/`, NUL, `.`/`..`, bounded length) before
  create/rename/symlink operations; symlink deletion never follows the link;
  root, home, trash and parentless locations are protected from permanent
  deletion/trash by `guard_not_root`.
- Files are opened with the desktop's registered handler via
  `Gio::AppInfo::launch_default_for_uri`; HyprFiles never executes a selected
  file or passes user text through a shell.
- External tools (`pdfinfo`, `pdftoppm`, `ffprobe`, `ffmpeg`) are invoked with fixed
  argument lists and without a shell, with size caps and output directed to a
  private cache path; they are optional.
- Preview and archive content is bounded by explicit size/entry/ratio limits
  and treated as data.
- No privilege elevation, no `sudo`, no credential storage. Removable device
  operations use GIO and therefore desktop authorization/polkit when needed.

## Testing strategy

- Pure crates have unit tests for core types/formatting, settings, name
  filtering, query building, archive parsing helpers, permission bit algebra,
  CLI/palette helpers and preview helpers.
- Integration tests use `tempfile` directories and real files for: filesystem
  operations, conflict and cancellation semantics, symlinks, rename/delete,
  optional trash/restore; archive extraction/creation round-trips, corruption,
  traversal/bomb/password errors; search walker/index; previews (guarded by
  available external tools); transfer engine progress/cancel/pause/conflicts;
  checksums/compare/duplicates; permissions; devices availability; settings
  persistence/backup; plugins.
- GUI smoke tests were performed under a live Wayland/niri session with
  `wtype` keyboard injection and window screenshots; see `DEVELOPMENT.md`.
