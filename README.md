# HyprFiles

**Official product page:** [apollinaire.tech/software/linux/HyprFiles](https://apollinaire.tech/software/linux/HyprFiles) ([English](https://apollinaire.tech/en/software/linux/HyprFiles)) · [Releases and downloads](https://github.com/APOLLINAIRE225/hyprfiles/releases) · [Issue tracker](https://github.com/APOLLINAIRE225/hyprfiles/issues)

![HyprFiles main window in a dark theme: sidebar, breadcrumbs, file grid with thumbnails and status bar](docs/screenshots/hero.png)

HyprFiles is a native Linux file manager written in Rust with GTK4, Relm4 and
GIO/GFile. It is designed to feel at home on any GTK desktop: it follows the
system light/dark preference, GTK theme, icon theme, fonts, accent colors and
accessibility settings instead of shipping its own theme or CSS overrides.
File and folder icons are resolved at runtime from GIO content types and looked
up in the active `GtkIconTheme`, preferring the theme's full-colour icons
(including themed folder colours) and falling back to symbolic variants only
when a theme lacks them.

The application does not reduce theming to a light/dark switch and does not
hardcode a palette. HyprFiles' layout CSS contains **no literal colour values**:
custom presentation states (active tab, active sidebar place, active-pane
outline, file selection, keycaps, dividers) reference semantic aliases
generated at runtime from the active theme palette, while ordinary widgets use
native GTK styling whenever a real third-party GTK theme is active. GTK itself
therefore restyles HyprFiles whenever the active theme, colour scheme or
accent changes — no application-level palette replaces the theme.

GTK's built-in `Default`/`Adwaita` theme CSS, however, uses literal hex colours
and ignores the libadwaita-style semantic roles (`window_bg_color`,
`window_fg_color`, `view_bg_color`, `view_fg_color`, `headerbar_bg_color`,
`sidebar_bg_color`, `popover_bg_color`, `card_bg_color`, `dialog_bg_color`,
`accent_bg_color`, `destructive_*`, ...). Desktop environments and shells such
as DankMaterialShell (DMS) export their real system palette through these
roles, e.g. in a generated `$XDG_CONFIG_HOME/gtk-4.0/dank-colors.css` fragment
(and in a `gtk.css` that may import it). While the stock GTK theme is active,
HyprFiles reads those desktop roles — loading the DMS fragment read-only if
needed — extracts their exact RGB values through a realized probe and bridges
them to its own widgets using generated aliases plus a scoped semantic role
layer. This is how background, foreground, sidebar, headerbar, views, entries,
menus, dialogs, selection and accents follow the true system dark/light theme
on this desktop. Real third-party GTK themes (for example `YellowDark`,
`TealDark` or `Breeze`) always take precedence and keep their own native CSS;
the bridge is disabled for them. No literal palette is bundled or invented.

`palette.rs` reads the resolved palette of the active GTK theme through a
realized probe widget (`theme_fg_color`, `theme_bg_color`, `theme_base_color`,
`theme_selected_bg_color/fg_color`, `insensitive_*`, `theme_unfocused_*`,
`borders`, `warning_color`, `error_color`, `success_color`,
`content_view_bg`, `text_view_bg`, the optional libadwaita-style roles above,
and `accent_bg_color/fg_color` when defined). All fields are optional and
logged as exact RGB values; missing colours are never replaced by invented
fallbacks. The extracted palette recolours the generated application icon
(window icon and About logo) in the cache directory, and the theme's icon
theme is used for file, folder, sidebar and device icons through GIO
content-type lookup and `GtkIconTheme`.

Desktop accent colours are integrated only from supported sources: GTK's
`gtk-accent-color` property (populated by GTK from desktop settings) and the
XDG Desktop Portal Settings interface (`org.freedesktop.appearance`
`accent-color` / `color-scheme`, using `ReadOne`/`Read` and `SettingChanged`).
When a desktop exposes an accent colour, a small CSS provider overrides only
GTK's selected/accent colour roles with that exact RGB colour and an accessible
foreground chosen from the active theme palette; when no accent colour is
exposed the provider is empty and the active GTK theme is left untouched. No
named accent palette is hardcoded or invented.

All changes are event-driven, without polling or restarting: `GtkSettings`
notifications (`gtk-theme-name`, `gtk-interface-color-scheme`,
`gtk-accent-color`, `gtk-icon-theme-name`, `gtk-application-prefer-dark-theme`),
`Gio::Settings` changes on `org.gnome.desktop.interface`, Portal
`SettingChanged` signals, and a `GFileMonitor` on
`$XDG_CONFIG_HOME/gtk-4.0` so generated desktop colour fragments update live.
Colour-only changes refresh the generated aliases/accent roles and icon
without rebuilding widgets; icon-theme changes rebuild file views and the
sidebar so icons are resolved against the new theme.

The application is not a mock-up: every button, menu entry, shortcut, dialog
and background worker is wired to real filesystem or GIO operations.

## Screenshots

Every screenshot below is an actual capture of HyprFiles 0.2.0 running on
Linux — no mock-ups or invented interface.

| Main interface (dark theme) | Native theme adaptation (light) |
| --- | --- |
| ![Grid view with breadcrumbs, sidebar places, image thumbnails and live folder monitoring](docs/screenshots/main-dark.png) | ![The same folder under a light desktop palette with a blue system accent](docs/screenshots/theme-light.png) |
| **Dual pane and media preview** | **File inspector and preview** |
| ![Dual-pane layout with active pane outline, inspector metadata and embedded libmpv video player](docs/screenshots/dual-pane-player.png) | ![Inspector showing type, size, modified date, permissions and a text preview without executing the file](docs/screenshots/inspector-preview.png) |

More screenshots and download instructions are available on the
[official HyprFiles page](https://apollinaire.tech/software/linux/HyprFiles).

## Highlights

- **Views** — Grid (image and video-frame thumbnails, configurable icon size),
  List (type, size, modified, optional permissions column, sort bar), Compact,
  and Dual Pane with independent panes and a visible active-pane outline.
  Video thumbnails are decoded from a real frame with `ffmpeg` and cached
  like image thumbnails.
- **Navigation & live folders** — Multiple tabs, back/forward history,
  up/home, breadcrumbs, editable location bar (`Ctrl+L`, accepts paths, `~`,
  relative names and URIs), sidebar places, bookmarks, `trash:///` and
  `recent:///`, hidden-file toggle, per-directory view/sort/hidden
  preferences, keyboard navigation, drag-and-drop, multiple windows and an
  internal command palette. Displayed folders are watched with GIO
  `GFileMonitor`; external creations, deletions and renames refresh the view
  automatically (debounced) while preserving selection and scroll position.
- **Undo / Redo** — Reversible stack for create file/folder/symlink, rename,
  bulk rename, duplicate, copy/move transfers and Trash restore, available via
  `Ctrl+Z` / `Ctrl+Shift+Z`, the Edit menu and command palette, with a status
  bar indicator of the next undo step. Redo history is discarded on a new
  operation; permanent deletion, permission/archive changes and transfers that
  replaced or merged an existing destination are intentionally not undoable.
- **File management** — Open with the desktop default application (never
  executes files directly), create files and folders, copy, cut, paste, move,
  rename, bulk rename with live preview and conflict detection, duplicate,
  create symbolic links, copy name/path/URI, permanent delete, move to Trash
  and restore from Trash, directory size calculation and properties.
- **Transfer queue** — Asynchronous copy/move queue with configurable
  concurrency, progress, speed, ETA, pause, resume, cancel, retry, history,
  conflict resolution (Replace, Skip, Rename automatically, Cancel, optional
  byte-by-byte Compare for files, and "apply to all"), temporary partial-file
  cleanup and no early success reporting. Local transfers stream through a
  worker pool; remote transfers fall back to GIO.
- **Search** — Instant in-folder filtering and cancellable recursive search by
  name, regular expression, case sensitivity, extension, file kind, MIME group
  or exact type, minimum size and modified date, with optional hidden files.
  An optional, transparently rebuildable filename index can be built on demand
  and used when available; the filesystem search always works without it.
- **Preview inspector & embedded media player** — Lazy, cancellable previews
  for images, text/code (size-limited), PDF first page via
  `pdftoppm`/`pdfinfo` when installed, archive contents, folder summaries and
  file metadata. Audio and video files get an embedded player in the inspector
  and a larger resizable player window when opened (Enter/double-click/Open):
  libmpv renders video directly into a GTK4 `GLArea` and plays audio through
  the system audio output, with play/pause, replay, seek, time and volume
  controls, Space/Escape shortcuts, metadata from `ffprobe`, and automatic
  resource cleanup when the selection changes or the player closes. Files are
  treated as untrusted data and are never executed.
- **Archives** — List, extract (whole archive through the dialog; the archive
  API also supports extracting selected entries), and create ZIP, TAR,
  TAR.GZ, TAR.XZ and 7Z entirely in-process.
  Passwords are supported for ZIP and 7Z creation/extraction where the format
  allows it. Extraction rejects absolute paths, `..` traversal, escaping
  symlinks, excessive entry counts/sizes/compression ratios, skips hard links,
  unsafe link targets and special entries, and safely recreates relative
  symlinks confined to the extraction directory (needed for large icon-theme
  archives); existing files are never overwritten unless explicitly allowed.
- **Power tools** — SHA-256, SHA-512 and BLAKE3 checksums; compare two files;
  find duplicate files by size and SHA-256; UNIX permission editor with
  owner/group display, rwx checkboxes, octal input and explicit recursive
  confirmation; bulk rename; command palette; optional terminal.
- **Linux integration** — Removable volumes through GIO's volume monitor with
  mount, unmount, eject, disk usage and filesystem information; UNIX
  permissions, owners, groups and symlink targets; GIO remotes (SFTP/SMB) when
  the corresponding GIO backends are installed. HyprFiles never runs `sudo`,
  never elevates privileges and only uses desktop/polkit authorization through
  GIO.
- **Settings & plugins** — Versioned TOML configuration in XDG directories
  with validation, read-only handling for newer files and timestamped backup
  of unparsable files. Internal compile-time plugin registry (context actions,
  operations, preview/archive/metadata providers) with a built-in terminal
  action; no dynamic library loading.

## Building

Requirements:

- Rust 1.93 or newer (edition 2024; tested with Rust 1.100.1)
- GTK 4.24+ development files (4.24 APIs are used for accent/colour-scheme settings), GLib/GIO 2.80+, gdk-pixbuf 2
- libmpv (`mpv` package on Arch, `libmpv-dev` on Debian/Ubuntu, `mpv-libs-devel` on Fedora) and EGL/OpenGL for the embedded audio/video player
- A C compiler and pkg-config for the GTK sys crates

On Arch Linux:

```sh
sudo pacman -S --needed base-devel rust cargo gtk4 glib2 gdk-pixbuf2 mpv
```

Build and run from a checkout:

```sh
cargo run -p hyprfiles-app --release -- /path/to/folder
# or
make run
```

`cargo run -p hyprfiles-app -- --help` documents the CLI:

```
hyprfiles [OPTIONS] [LOCATION]
  -h, --help       Show help
  -V, --version    Show version
```

`LOCATION` may be an absolute/relative path, `~`, or a URI such as `sftp://`.
Each CLI invocation opens an independent process/window (`NON_UNIQUE`).

### Optional external tools

HyprFiles works without them and reports a clear message when a feature needs
one:

| Tool | Used for |
| --- | --- |
| `ffmpeg` | Video-frame thumbnails in grid view (`-ss 1` frame, first-frame fallback, 10 s timeout) |
| `ffprobe` (ffmpeg) | Audio/video metadata preview |
| `pdftoppm`, `pdfinfo` (poppler) | PDF metadata and first-page preview |
| `xdg-utils` / GIO handlers | Opening files with the default application |
| `gvfs` backends | SFTP/SMB remotes and trash browsing |
| `udisks2` | Mounting/ejecting removable volumes through GIO |
| A terminal (`$TERMINAL`, Settings, or kitty/foot/alacritty/...) | Open in Terminal |

## Installing from the desktop menu

A root `Makefile` installs the binary, desktop entry, AppStream metadata, icon
and license under `PREFIX` (default `/usr/local`):

```sh
make install                 # installs to /usr/local
sudo make install PREFIX=/usr
```

For packagers there are templates and cargo metadata:

- `packaging/arch/PKGBUILD` — Arch Linux (`cd packaging/arch && makepkg -si`)
- `packaging/debian/` — `control`, `rules`, `changelog`, `copyright`,
  `source/format` for `dpkg-buildpackage`; a prebuilt `.deb` can also be
  produced with `cargo build --release --locked` followed by
  `cargo deb -p hyprfiles-app --no-dbgsym` (uses `[package.metadata.deb]` in
  `crates/hyprfiles-app/Cargo.toml`)
- `packaging/fedora/hyprfiles.spec` — Fedora RPM spec; a binary `.rpm` can
  also be produced with `cargo build --release --locked` followed by
  `(cd crates/hyprfiles-app && cargo generate-rpm)` (uses
  `[package.metadata.generate-rpm]` and explicit Fedora runtime dependencies)

Release artifacts (x86_64 `.deb`, `.rpm`, Arch `.pkg.tar.zst`, aarch64/arm64
`.deb` and Arch `.pkg.tar.zst`, source tarball and SHA-256 checksums) are
attached to GitHub Releases. Package metadata declares GTK4, GIO, GdkPixbuf,
libmpv, EGL and XZ runtime dependencies and installs the desktop entry,
AppStream metadata, scalable icon and license under `/usr`.

### Android Linux / ARM64

HyprFiles is a native GTK4 desktop application, not an Android APK. On Android
it can run inside a glibc Linux environment such as Termux with `proot-distro`
(Arch Linux ARM or Ubuntu/Debian arm64) plus an X11/Wayland display like
Termux:X11, installing `hyprfiles-0.2.0-1-aarch64.pkg.tar.zst` (Arch Linux ARM)
or `hyprfiles_0.2.0-1_arm64.deb` (Debian/Ubuntu arm64) inside that Linux root.
Native Termux/bionic is not supported because GTK4, GLib/GIO and libmpv are
glibc desktop libraries. The Arch PKGBUILD declares both `x86_64` and `aarch64`
and builds natively on Arch Linux ARM; the Debian metadata and `cargo-deb`
configuration support arm64 (`cargo deb --target aarch64-unknown-linux-gnu -p
hyprfiles-app --no-dbgsym`).

Desktop integration files live in `data/`:

- `data/io.github.hyprfiles.HyprFiles.desktop`
- `data/io.github.hyprfiles.HyprFiles.metainfo.xml`
- `data/io.github.hyprfiles.HyprFiles.svg`

After installing, `hyprfiles` appears in the application menu as **HyprFiles**
and can be selected as the default handler for folders. `desktop-file-validate`
passes on the desktop entry.

## First steps and shortcuts

Most defaults are listed in **Keyboard Shortcuts** (command palette or menu).
All shortcuts can be edited or disabled in `[shortcuts]` in the configuration
file; shortcuts are ignored while typing in text fields except for search,
location entry, command palette and quit so normal editing keys keep working.

| Action | Default |
| --- | --- |
| New tab / window / close tab | `Ctrl+T`, `Ctrl+N`, `Ctrl+W` |
| New folder / new file | `Ctrl+Shift+N`, `Ctrl+Alt+N` |
| Copy / cut / paste / duplicate | `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `Ctrl+D` |
| Rename / properties | `F2`, `Alt+Return` |
| Move to Trash / delete permanently | `Delete`, `Shift+Delete` |
| Filter this folder / recursive search | `Ctrl+F`, `Ctrl+Shift+F` |
| Location bar | `Ctrl+L` |
| Refresh | `F5` |
| Back / forward / up / home | `Alt+Left`, `Alt+Right`, `Alt+Up`, `Alt+Home` |
| Show hidden files | `Ctrl+H` |
| Grid / list / compact / dual pane | `Ctrl+1`, `Ctrl+2`, `Ctrl+3`, `Ctrl+4` |
| Command palette | `Ctrl+Shift+P` |
| Transfers dock | `Ctrl+Shift+J` |
| Toggle sidebar / inspector | `F9`, `F10` |
| Settings / shortcuts / quit | `Ctrl+,`, `Ctrl+?`, `Ctrl+Q` |

The command palette exposes every action, including actions without a default
shortcut (checksums, archive extraction/compression, compare, bulk rename,
copy name/path/URI, restore from Trash, permissions, find duplicates, build
search index, open in terminal, bookmark, ...).

### Configuration and cache locations

- Settings: `$XDG_CONFIG_HOME/hyprfiles/settings.toml` (default
  `~/.config/hyprfiles/settings.toml`)
- Thumbnails, rendered PDF previews and the optional search index:
  `$XDG_CACHE_HOME/hyprfiles/` (default `~/.cache/hyprfiles/`)

If `settings.toml` cannot be parsed it is kept as a timestamped
`settings.invalid-*.toml` backup and defaults are used. A file written by a
newer schema version is loaded read-only for the session so it is never
clobbered. Unknown values are clamped or defaulted by `Settings::validate`.

## Testing and quality gates

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
cargo build --workspace --release --locked
```

Trash tests touch the user's trash directory and are opt-in:

```sh
HYPRFILES_TEST_TRASH=1 cargo test -p hyprfiles-filesystem --test fs_ops
```

They create temporary folders in `$HOME` (GIO refuses to trash files on
tmpfs/system-internal mounts such as `/tmp`) and restore them afterwards.

Integration tests cover copy/move, conflict handling, cancellation, rename,
permanent delete, trash/restore, permissions, symlinks, archive extraction and
safety limits, search and index, previews, devices, plugins, settings
round-trips and the UI model helpers. See `DEVELOPMENT.md` for the latest
verification log and GUI smoke-test notes.

## Known limitations

These are deliberate boundaries of the 0.1 release, not hidden failures:

- **Remote transfers** use GIO's `GFile::copy/move`; pause and mid-file cancel
  are not available there. Cancellation is honoured between files and
  conflicts are still asked. Local transfers have full pause/resume/cancel and
  clean up temporary partial files.
- **Copy metadata**: directory modification times are not preserved on copy;
  extracted archive directory modes are applied best-effort and limited to
  the destination subtree.
- **7Z** listing/extraction requires the correct password up front; ZIP
  central directories cannot hide file names even when entries are encrypted.
- **Embedded media playback** uses libmpv (linked at build time) for both
  audio and video, with video decoded into a GTK4 `GLArea` and audio sent to
  the system audio server. Codec support therefore follows the installed
  `mpv`/FFmpeg build. `ffprobe` remains optional for metadata and `ffmpeg` for
  grid video thumbnails; without `ffmpeg` or if decoding a frame fails the
  generic video icon is shown. The embedded player is not a substitute for a
  dedicated full-featured media center (no playlists/subtitles in the player
  window yet).
- **PDF previews** require the external poppler utilities (`pdfinfo`,
  `pdftoppm`); without them the inspector shows a clear "unavailable" message.
- **Trash browsing** depends on the GIO/GVFS trash backend. Moving files on
  system-internal mounts (for example `/tmp` tmpfs) to Trash is refused by GIO;
  HyprFiles surfaces that error and leaves the file untouched. Trash undo
  records depend on the same backend exposing trash metadata (`trash:///`).
- **Live monitoring** uses GIO directory monitors (`GFileMonitor`) with a
  250 ms debounce. Unsupported schemes (for example `recent:///` in some
  backends, or remote mounts without monitor support) silently fall back to
  manual refresh (`F5`). External changes never clear the selection except
  when selected items disappear.
- **Undo scope**: create file/folder/symlink, rename/bulk rename, duplicate,
  copy/move transfers that created a new destination, and Trash/restore are
  reversible. Permanent deletion, permission changes, archive
  extraction/compression, external changes and transfers that replaced or
  merged an existing destination are not recorded; undoing a newly created
  folder refuses to delete it if it has become non-empty.
- **Accent colour via the XDG portal**: when a desktop exposes an accent colour,
  HyprFiles applies that exact colour to its semantic custom states, file
  selection, the widgets covered by the active desktop-palette bridge and the
  generated icon. GTK 4.24's built-in Default/Adwaita CSS hardcodes literal
  accent shades, so on stock Adwaita without a desktop semantic palette
  (libadwaita-style roles) some native widgets that only consume those literals
  keep the theme's own accent; when a desktop semantic palette such as DMS
  `dank-colors.css` is available, HyprFiles' semantic bridge styles its own
  widgets using the exact accent, and full third-party GTK themes recolour all
  native widgets themselves. GNOME's `accent-color` GSettings string key is
  not mapped to an invented palette: only actual colour values from GTK or the
  XDG portal are used. The portal in the development session returned
  `NotFound` for `accent-color`, so portal accent behaviour was verified with a
  spec-compliant mock Settings portal on a private D-Bus session.
- **Desktop semantic palette bridge**: the libadwaita-style colour roles used
  by the bridge are standard semantic names, but the automatic read-only load
  of `$XDG_CONFIG_HOME/gtk-4.0/dank-colors.css` is specific to
  DankMaterialShell's generated GTK fragment. Other desktops either provide
  native GTK themes/user `gtk.css` (used normally) or only expose accent and
  colour-scheme through the portal. If GTK itself already loads `gtk.css`
  importing that fragment, the same colours are simply resolved through GTK.
  Real third-party GTK themes always disable the bridge so their native CSS
  remains authoritative.
- **HighContrast GTK quirk**: in GTK 4.24, switching a running process away
  from the built-in `HighContrast` theme left GTK's own CSS on HighContrast
  colours even though `gtk-theme-name` changed back. Standard Adwaita,
  light/dark and custom theme switches update live; restarting resets this GTK
  behaviour. HyprFiles never substitutes stale colours itself; the palette
  shown in logs always comes from GTK's currently resolved colours.
- **Devices**: mounting, unmounting and ejecting rely on GIO/udisks2. No
  privileged helper or password prompt is spawned by HyprFiles itself.
- **Icon theme**: if the desktop icon theme lacks specific symbolic names,
  HyprFiles falls back to generic alternatives. Full-color fallback icons are
  not bundled.
- **Plugins** are compiled in. There is no dynamic library loading, scripting
  runtime or plugin marketplace.
- **Window geometry** width/height are read from settings at startup; changes
  to window size made interactively are not written back automatically.
- **External-tool only features** (PDF rendering, media metadata) are not
  available on systems without those tools, and tests that need `ffprobe` or
  `pdftoppm` skip or report unavailable when the binaries are missing.

## Security notes

- Filesystem content is treated as untrusted input. Names and paths are
  validated; archives are checked for traversal, absolute paths, escaping
  links, decompression bombs and entry limits before writing anything.
- No shell is ever invoked for file operations or external tools; commands use
  fixed argv. The terminal action spawns the configured program directly.
- Filesystem permissions are respected. There is no automatic elevation, no
  saved passwords and no network transmission of file content by HyprFiles.
- The application works offline; only user-requested GIO remote locations use
  the network.
- Internal storage uses atomic settings writes and a private cache directory.

## License

HyprFiles is free software licensed under the GNU General Public License,
version 3 or (at your option) any later version. See `LICENSE`.

See also: [ARCHITECTURE.md](ARCHITECTURE.md) for the crate map and threading
model, [DEVELOPMENT.md](DEVELOPMENT.md) for milestone status and verification,
and [CHANGELOG.md](CHANGELOG.md) for release notes.
