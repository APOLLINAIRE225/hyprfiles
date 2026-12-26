# Changelog

All notable changes to HyprFiles are documented in this file. The format
follows [Keep a Changelog](https://keepachangelog.com/) and versions follow
[Semantic Versioning](https://semver.org/).

## [0.2.0] — 2026-12-26

### Added

- **Live directory monitoring**: GIO `GFileMonitor` watchers for every displayed
  folder, 250 ms event coalescing, in-place soft refresh preserving selection
  and vertical scroll position, automatic pruning of vanished selections and
  graceful fallback to `F5` for unsupported schemes/backends.
- **Undo/Redo**: `Ctrl+Z` / `Ctrl+Shift+Z`, Edit menu, command palette and
  status-bar indicator for create file/folder/symlink, rename/bulk rename,
  duplicate, copy/move transfers with newly created destinations, and
  Trash/restore operations. Includes reversible trash-location tracking,
  redo clearing on new operations, partial-success recording, safe refusal to
  remove non-empty folders when undoing creation, and worker-thread execution
  with cancellation checks.

## [0.1.0] — 2026-12-25

Initial public release.

### Added

- Modular workspace: core, filesystem, navigation, search, transfers, archive,
  metadata, preview, permissions, devices, settings, plugins, UI and app.
- GTK4/Relm4 user interface without libadwaita, following the system theme,
  icons, fonts, light/dark preference and accent colors without hardcoded UI
  colors. HyprFiles CSS uses runtime-generated semantic aliases and native
  widget styling for real GTK themes; the resolved theme palette is extracted
  at runtime for diagnostics and palette-recolored window/About icons. When
  stock Adwaita/Default ignores desktop-provided libadwaita-style semantic
  roles (such as DankMaterialShell's `dank-colors.css`), a generated semantic
  bridge applies the exact system backgrounds, foregrounds, sidebar,
  headerbar, views, entries, menus, dialogs and accents while third-party GTK
  themes keep native styling. Desktop accent colors exposed by `GtkSettings`
  or the XDG Desktop Portal Settings interface are applied to GTK
  selected/accent roles, file selection and the generated icon, with live
  `GtkSettings`/`Gio::Settings`/Portal/file-monitor change notifications and
  no polling. File, folder and sidebar icons resolve through the active system
  icon theme and are refreshed when the icon theme changes.
- Grid, list, compact and dual-pane views with tabs, back/forward history,
  breadcrumbs, editable location bar, sidebar places, bookmarks, hidden files,
  per-directory preferences, drag-and-drop and multiple windows. Grid view
  generates cached thumbnails from images and real video frames (`ffmpeg`,
  with first-frame fallback and timeout).
- File operations: open with default app, create file/folder, copy/cut/paste,
  move, rename, bulk rename with live preview and conflict detection,
  duplicate, symlink, delete permanently, move to Trash, restore from Trash,
  copy name/path/URI, directory size and properties.
- Background transfer queue with configurable concurrency, progress, speed,
  ETA, pause/resume, cancel, retry, history, conflict dialog (Replace, Skip,
  Rename automatically, Compare for files, Cancel, apply to all) and partial
  file cleanup.
- Instant in-folder filtering and recursive search with regex, case
  sensitivity, hidden files, extensions, kind, MIME type, minimum size,
  modified date, cancellation and an optional rebuildable filename index.
- Lazy inspector previews for text/code, images, PDFs (via poppler tools),
  audio/video metadata (via ffprobe), archives, folders and plugin metadata,
  with size limits, loading/error/cancelled states and no file execution.
  Embedded audio/video player backed by libmpv: video rendered into a GTK4
  `GLArea`, audio-only panel, play/pause/replay, seek, time, volume, Space/Escape
  shortcuts, compact inspector player and resizable player window; metadata
  from ffprobe and grid video thumbnails via ffmpeg.
- In-process ZIP, TAR, TAR.GZ, TAR.XZ and 7Z listing, extraction and creation
  with password support (ZIP/7Z), progress/cancel, and protections against
  traversal, escaping symlinks, decompression bombs and unsafe overwrites.
  Relative symlinks confined to the destination are recreated safely (large
  icon-theme archives with hundreds of thousands of entries are supported).
- Power tools: SHA-256/SHA-512/BLAKE3 checksums, compare two files,
  duplicate finder, UNIX permissions editor (rwx, octal, special bits,
  recursive with confirmation), command palette, open in terminal and
  plugin registry with built-in terminal action.
- GIO device sidebar with mount/unmount/eject, usage display and volume
  monitor refresh; GIO remote support where backends are installed.
- Versioned TOML settings with validation, atomic writes, invalid-file backup
  and read-only handling for newer formats.
- Desktop entry, AppStream metadata, SVG icon, Arch PKGBUILD, Debian metadata,
  Fedora RPM spec, Makefile install target, README, architecture and
  development documentation, and GPL-3.0-or-later license.
