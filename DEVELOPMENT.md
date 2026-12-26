# Development Notes

This file records milestone progress, engineering decisions, verification
results and known limitations for HyprFiles.

## Milestone status

| Milestone | Scope | Status |
| --- | --- | --- |
| 0 | Workspace foundation, tooling, license, repository layout | Complete |
| 1 | Core types, filesystem/GIO, navigation, settings | Complete |
| 2 | GTK4/Relm4 shell, views, tabs, navigation, sidebar | Complete |
| 3 | File operations, transfer engine, conflict handling, trash/restore | Complete |
| 4 | Search, index, preview inspector, thumbnails | Complete |
| 5 | Archives, checksums, compare, duplicates, permissions, bulk rename, palette | Complete |
| 6 | Devices, remotes, plugins, settings UI, polish, accessibility shortcuts | Complete |
| 7 | Docs, desktop integration, packaging metadata, verification | Complete (see caveats below) |
| 8 | Live directory monitoring, Undo/Redo, package builds and release validation | Complete |

### What was built

- **14-crate workspace** with no circular dependencies: `core`, `navigation`,
  `filesystem`, `search`, `transfers`, `archive`, `metadata`, `preview`,
  `permissions`, `devices`, `settings`, `plugins`, `ui`, `app`.
- **Pure GTK4/Relm4 UI** (libadwaita deliberately not used) that respects the
  system theme, icons, fonts, dark/light preference and accent colors without
  hardcoding a palette. HyprFiles' own CSS uses only structural rules and
  runtime-generated semantic aliases (`@hpf_*`); real third-party GTK themes
  style widgets natively. `palette.rs` extracts the resolved theme palette
  through a realized probe widget into optional RGB values (used for logs,
  generated aliases and the recolored window/About icon; missing colors never
  receive invented fallbacks). Because GTK's built-in Default/Adwaita CSS
  ignores the libadwaita-style semantic roles, HyprFiles reads desktop-provided
  semantic roles when that stock theme is active — loading DankMaterialShell's
  generated `$XDG_CONFIG_HOME/gtk-4.0/dank-colors.css` read-only if needed —
  and bridges the exact system colors (`window_bg_color`, `window_fg_color`,
  `view_bg_color`, `headerbar_bg_color`, `sidebar_bg_color`,
  `popover_bg_color`, `accent_bg_color`, ...) to its widgets through generated
  aliases and a scoped semantic layer. Real custom GTK themes disable that
  bridge and keep native styling. System accent colors exposed by GTK
  (`gtk-accent-color`) or the XDG Desktop Portal Settings interface
  (`org.freedesktop.appearance accent-color`, `color-scheme`,
  `SettingChanged`) are integrated by overriding only GTK's selected/accent
  color roles with the exact accent color and an accessible foreground chosen
  from the active theme palette; if no accent is exposed the active theme's
  accent is kept and the override provider stays empty. Updates are fully
  event-driven (`GtkSettings` notifications, `org.gnome.desktop.interface`
  GSettings changes, Portal `SettingChanged` and a `GFileMonitor` on the GTK
  config directory for desktop color fragments; no polling) and never rebuild
  the UI for color-only changes; an icon-theme change rebuilds views/sidebar
  to re-resolve icons. File and folder icons come from GIO content types and
  the active `GtkIconTheme` (full-colour themed icons preferred, symbolic
  fallback). Audio and video files have an embedded libmpv player (OpenGL
  render API into GTK4 `GLArea` for video, audio output for sound) both inline
  in the preview inspector and in a resizable player window opened by
  Enter/double-click/Open, with play/pause, replay, seek, time and volume
  controls and cleanup on close or selection change.
- **Live folders and Undo/Redo**: `watcher.rs` keeps GIO monitors for displayed
  folders, coalesces events with a 250 ms debounce and softly refreshes panes
  while preserving selection and scroll; `hyprfiles-filesystem::undo` provides
  reversible create/rename/copy/move/trash/restore actions with UI stacks,
  `Ctrl+Z`/`Ctrl+Shift+Z`, Edit menu/palette entries and a status-bar undo
  indicator. Transfer reports include safe completed destination pairs for
  undo; replaced/merged destinations are intentionally not recorded.
- **Real operations everywhere**: every menu item, toolbar button, context menu
  entry, dialog and keyboard shortcut is wired. There are no demo files,
  hardcoded fake listings or dead placeholder controls.
- **Background work**: listings, transfers, thumbnails, search, previews,
  hashing, duplicates, archives, permission changes and index building run off
  the GTK main loop; UI updates arrive as `AppMsg` values with generation
  counters/cancellation tokens to ignore stale results.
- **Desktop files and packaging**: desktop entry, AppStream metadata,
  scalable SVG icon, Makefile install, Arch PKGBUILD, Debian packaging
  metadata, Fedora spec, `cargo-deb` metadata and `cargo-generate-rpm`
  metadata with explicit runtime dependencies.
- **0.2.0 packages built**: Debian amd64 `.deb`, arm64 `.deb`,
  Fedora-compatible x86_64 `.rpm`, Arch x86_64 and Arch Linux ARM aarch64
  `.pkg.tar.zst` (plus x86_64 debug symbols package) and a source release
  tarball.

## Engineering decisions

- **Immediate-mode-like state separation**: a single `AppModel` owns all state;
  widgets are a projection synchronized from revision counters. Worker threads
  only send messages, never touch GTK objects. The one exception is thumbnail
  cell refresh, which walks realized cells on the main thread when notified.
- **No global async runtime**: short-lived `std::thread` workers and
  crossbeam/std mpsc channels keep dependencies small and avoid runtime leaks.
  Cancellation uses `AtomicBool`, `Gio::Cancellable` or generation numbers.
- **Relm4 `SimpleComponent` with imperative widgets**: avoids macro
  limitations for multi-window, dynamic tab bars and virtualized column/grid
  views while still giving a structured message loop. `RelmApp` uses
  `NON_UNIQUE`; `Ctrl+N` opens another component window and calls
  `detach_runtime()` on its controller so its service lives as long as the
  window.
- **Keyboard shortcuts as a window `ShortcutController`**: checking the focused
  widget lets text entries keep `Ctrl+A/C/V/...` while search/location/palette
  shortcuts still work. Shortcuts are rebuilt from settings on save.
- **GIO-first filesystem layer**: local and remote operations share one code
  path. Local transfers use a streaming implementation with pause/resume and
  temporary-file cleanup; remote transfers fall back to `GFile::copy/move`.
- **In-process archive codecs** (`zip`, `tar`, `flate2`, `xz2`,
  `sevenz-rust2`) so no external archiver CLI is required. Safety checks are
  implemented before extraction and enforced with entry/size/ratio limits.
- **Optional external tools** for PDF (`pdfinfo`, `pdftoppm`) and media
  (`ffprobe`) metadata because their libraries were not available in the
  target environment; arguments are fixed (no shell) and failures degrade to
  clear inspector messages.
- **Trash via GIO/GVFS** rather than reimplementing the freedesktop trash spec;
  `restore_from_trash` reads `trash::orig-path` and never overwrites an existing
  original location. Trash tests are opt-in (`HYPRFILES_TEST_TRASH=1`) so the
  default test run does not touch the user's trash.
- **Configuration**: versioned TOML, atomic rename saves, invalid files backed
  up as `settings.invalid-*.toml`, newer versions opened read-only. Cache
  (thumbnails, PDF previews, search index) is disposable.

## Verification log (2026-12-26)

Environment: Arch Linux, Rust 1.100.1, GTK 4.24.2, GLib/GIO 2.90.3, Wayland
session under niri; `ffmpeg`/`ffprobe`, `mpv`/libmpv + EGL/OpenGL,
`pdftoppm`/`pdfinfo`, `unzip`, `tar`, `xz`, `gio` available;
libadwaita/poppler-glib/vte/gtk-sourceview not installed.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Pass (0 warnings) |
| `cargo test --workspace --all-targets --locked` | Pass — 22 test binaries, **142 passed**, 0 failed (gated trash tests are no-ops without the opt-in env var) |
| `HYPRFILES_TEST_TRASH=1 cargo test -p hyprfiles-filesystem --test fs_ops --locked` | Pass — 10 passed, including real trash + restore round-trip; trash left clean |
| `cargo build --workspace --release --locked` | Pass — `target/release/hyprfiles` ≈ 8.6 MiB; `--version` prints `hyprfiles 0.2.0` |
| `desktop-file-validate data/io.github.hyprfiles.HyprFiles.desktop` | Pass (no warnings/hints after removing a duplicate main category) |
| XML parse of metainfo + SVG | Pass |
| `make install DESTDIR=/tmp/opencode/install` | Pass — installed binary, desktop entry, metainfo, icon and license; `--version` prints `hyprfiles 0.2.0`; release binary launched under Wayland with isolated config/cache and ran until timeout with only the startup info log |
| `cargo deb --no-dbgsym -p hyprfiles-app` | Pass — `hyprfiles_0.2.0-1_amd64.deb` (2.4 MB); control lists explicit Debian runtime `Depends` (GTK4, GIO/Glib with t64 alternative, GdkPixbuf, libmpv2, EGL, XZ, libgcc-s1, libc6, shared-mime-info, hicolor-icon-theme); extracted binary prints `hyprfiles 0.2.0` |
| `(cd crates/hyprfiles-app && cargo generate-rpm)` | Pass — `hyprfiles-0.2.0-1.x86_64.rpm` (2.7 MB); `rpm -qpi/-qpR/-qpl` verified explicit Fedora-style Requires (`gtk4`, `glib2`, `gdk-pixbuf2`, `mpv-libs`, `shared-mime-info`, `hicolor-icon-theme`), license and desktop integration files |
| `makepkg` in `packaging/arch` | Pass — clean release build + full `check()` suite (22 binaries, 142 passed) produced `hyprfiles-0.2.0-1-x86_64.pkg.tar.zst` and `hyprfiles-debug-0.2.0-1-x86_64.pkg.tar.zst`; inspected `.PKGINFO`, payload and extracted `hyprfiles --version` (`0.2.0`). `options=('!lto')` avoids GCC LTO bitcode from bundled C crates failing with rust-lld while Rust thin LTO remains enabled |
| `cargo build --release --locked --target aarch64-unknown-linux-gnu` | Pass — cross-compiled with clang 23/lld against an Arch Linux ARM aarch64 sysroot (GTK 4.24.2, GIO 2.90.3, libmpv 2.6.0); `hyprfiles --version` prints `0.2.0` under `qemu-aarch64 -L sysroot` |
| aarch64 test suites under `qemu-aarch64` | Pass — `hyprfiles-filesystem` `undo_ops` 3 tests, `fs_ops` 10 tests and `hyprfiles-transfers` `transfer_ops` 8 tests passed; GUI launch under qemu-user is not representative and was not used as Android validation |
| ARM packages | Pass — `hyprfiles_0.2.0-1_arm64.deb` (`Architecture: arm64`, explicit Debian runtime deps, extracted binary runs under qemu) and `hyprfiles-0.2.0-1-aarch64.pkg.tar.zst` (Arch Linux ARM metadata/payload, `arch = aarch64`, explicit Arch deps, extracted binary runs under qemu); attached with updated `SHA256SUMS` to release `v0.2.0` |

### Transfer concurrency regression found during verification

The full test run once failed `concurrency_limit_is_respected` ("at most 2 jobs
may run at once, saw 3"). Root cause: the worker released the semaphore slot
before emitting `TransferEvent::Finished`, so the next queued job could emit
`Started` before the previous `Finished` was observed. File operations were
still limited, but event ordering could show an extra active job in the UI.
Fixed by emitting completion before releasing the slot; the test passed five
consecutive runs and the full suite passed afterwards.

## GUI smoke test

System theme verification (all live, without restarting HyprFiles unless
noted):

| Scenario | How tested | Observed result |
| --- | --- | --- |
| A. Light + blue accents | Stock Adwaita with an isolated config lacking desktop semantic colors, `color-scheme prefer-light` | Palette log `fg=#2e3436 bg=#f6f5f4 selected_bg=#3584e4 borders=#cdc7c2`; light UI with blue active tab/selection. |
| B. Dark + blue accents | Stock Adwaita without desktop semantic colors, `prefer-dark` | `fg=#eeeeec bg=#353535 selected_bg=#15539e borders=#1b1b1b`; dark UI blue active tab. |
| C. Light + yellow accents | Custom full GTK4 themes `YellowLight` (and fake portal light+yellow `#f6d32d`) | Live theme change logged `theme=YellowLight selected_bg=#f6d32d accent_fg=#1a1a1a`; screenshots showed yellow active tab, yellow selected cells with dark text, light background. |
| D. Dark + yellow accents | `YellowDark` (hue-rotated Default-dark CSS with yellow accent literals and named colors) + portal mock | Logged `fg=#eeeeec bg=#353535 selected_bg=#f6d32d accent_bg=#f6d32d borders=#1b1b1b`; screenshot yellow active tab/selection on dark theme. |
| E. Light + purple accents | `PurpleLight` + portal mock light+purple (`#9141ac`) | Logged `selected_bg=#9141ac accent_fg=#ffffff`; screenshots purple active tab/selection, light background. |
| F. Dark + purple accents | `PurpleDark` + portal mock dark+purple | Logged `bg=#353535 selected_bg=#9141ac accent_bg=#9141ac`; screenshot purple active tab; yellow→purple switch updated live. |
| G. Custom GTK theme | `TealDark`: full Default-dark CSS with backgrounds/fg/borders/accents transformed to teal/green (`#102a2a`, `#0b1f1f`, `#d8f3f0`, `#2ec27e`, `#1e4d4a`) | Live switch logged `semantic=false` and exact palette; screenshot showed window background, text, list rows, icons, borders, status bar and active tab all following the custom theme. |
| H. Icon theme change | Custom `TestIcons` icon theme (inherits Adwaita, overrides folder/text icons) switched live via gsettings | Logged `icon_theme=TestIcons`; views rebuilt and folder icons became magenta, text icons cyan; switching back restored Adwaita icons. |
| I. No accent exposed | Real session portal returns `NotFound` for `accent-color`; also mock portal with accent removed | `accent_source=theme`, accent falls back to the active theme/desktop palette; removing the mock accent returned to that palette with no stale yellow/purple. |
| J. Theme change during file operation | Copied 3500 files to `/home/apollinaire/job-dst` (1529 present when theme changed) and switched Adwaita dark → `PurpleDark` | Palette updated live during the transfer; transfer continued and completed all 3500 files; transfer dock showed completed job under the new theme. |
| K. Real DMS system dark palette | Real niri + DankMaterialShell session whose `$XDG_CONFIG_HOME/gtk-4.0/dank-colors.css` provided `window_bg=#270d38`, `window_fg=#f5ddff`, `view_bg=#1f072f`, `sidebar_bg=#2e1241`, `accent_bg=#c39bff`, `accent_fg=#410084` | Logged `theme=Adwaita semantic=true fg=#f5ddff bg=#270d38 selected_bg=#c39bff accent_bg=#c39bff accent_fg=#410084`; screenshots showed the DMS purple backgrounds, foregrounds, sidebar, headerbar, entries, dialogs (Settings/Properties), checkboxes and selected cells with the exact system palette. Editing `dank-colors.css` live (`#0d1b2a`, `#4fc3f7`, `#d7ecff`) updated the running window within ~1 s via the file monitor, and restoring it restored the purple palette. Switching `gtk-theme` to `YellowDark`/`TealDark` disabled the bridge (`semantic=false`) and followed the custom theme; switching back to `Adwaita` restored the DMS palette live. |

Additional notes:

- The real session's `xdg-desktop-portal` exposes `color-scheme` but not
  `accent-color` (`org.freedesktop.portal.Error.NotFound`). GTK's
  `gtk-accent-color` is therefore the default opaque black sentinel; HyprFiles
  treats that as “no accent exposed” and keeps the theme's own accent. Portal
  accent integration was verified against a private D-Bus session running a
  spec-compliant mock `org.freedesktop.portal.Settings` service, with live
  `SettingChanged` signals for `color-scheme` and `accent-color` (yellow, purple,
  blue, removal).
- `gsettings org.gnome.desktop.interface accent-color` (the GNOME string key)
  is not mapped by HyprFiles to any hardcoded palette: when the desktop does not
  expose an actual color through GTK/portal, no color is invented.
- Context menu/main menu popover was captured under a custom theme and followed
  native GTK theme colors; custom themes style all stock GTK widgets natively.
  Under the stock Adwaita theme with a desktop semantic palette present, the
  generated semantic bridge (`palette_css`) styles HyprFiles widgets (windows,
  headerbar, sidebar, views, buttons, entries, popovers, dialogs, checks,
  switches, progress bars, scrollbars, tooltips and selection) only with
  aliases generated from exact extracted colors; the semantic bridge contains
  no colour literals (asserted by a unit test). The bridge is disabled for
  third-party GTK themes. DMS-provided `dank-colors.css` was loaded read-only
  when present; the user's `gtk.css` (if any) keeps higher GTK priority.
- On this system plain `Adwaita` with the DMS fragment present now resolves to
  the DMS semantic palette (`semantic=true`), not stock `#353535`/`#eeeeec`;
  the stock Adwaita baseline (scenarios A/B) requires an isolated
  `XDG_CONFIG_HOME` without that desktop fragment.
- GTK 4.24 quirk observed: switching a running process from `HighContrast` back
  to `Adwaita`/custom themes left GTK's own default CSS on HighContrast colors
  even though `gtk-theme-name` changed; switching among Adwaita, light/dark
  color-scheme and custom themes worked live. Restarting GTK resets this.
- GTK 4.24's built-in Default/Adwaita CSS uses literal accent hex values rather
  than semantic variables, so a portal-exposed accent on plain Adwaita affects
  HyprFiles' semantic CSS (active tab/sidebar, pane outline, file selection,
  generated icon), while stock native widgets in that built-in theme keep its
  literal blue unless the active GTK theme's own CSS uses accent roles. Full
  custom GTK themes recolor native widgets natively and HyprFiles inherits them.
- System settings were restored afterwards (`gtk-theme Adwaita`,
  `color-scheme prefer-dark`, `icon-theme Adwaita`, `accent-color blue`).

The GUI was exercised in a live Wayland/niri session with `wtype` keyboard
injection and window screenshots (`niri msg action screenshot-window`). The
session used an isolated `XDG_CONFIG_HOME`/`XDG_CACHE_HOME` so no user config
was modified, plus temporary test folders. Verified flows:

- First launch, window layout, sidebar places, status bar usage/free space,
  sidebar bookmark creation/removal, per-directory view/hidden preferences
  persisted to TOML.
- Live folder monitoring: external file creation/deletion in the displayed
  folder refreshed the grid automatically after the debounce; selection of a
  surviving item was preserved while the external change appeared.
- Undo/Redo: creating a folder via the dialog, `Ctrl+Z` removed it, `Ctrl+Shift+Z`
  recreated it, with status messages and the status-bar `Undo: ...` indicator;
  filesystem integration tests cover create/rename/copy/move/trash/restore
  undo/redo round-trips, non-empty folder protection and cancellation.
- Grid view (image and video-frame thumbnails generated and refreshed
  asynchronously; video frames via `ffmpeg`, including short-clip fallback),
  list view (Type/Size/Modified/Permissions data, sort bar, hidden native
  column header), compact mode, dual-pane toggle with active-pane outline.
- Location bar (`Ctrl+L`), path entry navigation, breadcrumbs, Up/Back,
  hidden-file toggle (`Ctrl+H`), tab create/close, new window (`Ctrl+N`,
  verified independent component runtime), quit.
- Search bar: instant in-folder filtering, recursive search (incremental
  results, nested matches with thumbnails), MIME group filter (`image` found
  nested PNGs recursively), clear/close, stale selection pruned and inspector
  cleared.
- Inspector: text preview (`hello world`), archive listing preview, folder
  summary, properties window, directory-size calculation on a folder
  (background worker + weak label update), permissions dialog rendering.
- Embedded media player: generated MP4/WebM/MKV test videos and MP3/M4A audio;
  double-click/Enter opens a GTK player window with real video frames rendered
  through libmpv/GLArea and audio playback; play/pause/replay, seek and volume
  controls respond; Space toggles playback, Escape closes cleanly without
  killing the main window; compact video/audio players render in the inspector
  and release libmpv resources when selection changes.
- Command palette: search/filter, run actions, updated shortcut display.
- Create folder prompt with refresh and auto-selection; create file prompt;
  rename prompt with refresh and auto-selection; delete confirmation (Esc
  cancels, destructive default is Cancel).
- Transfers: copy/paste via clipboard produced a completed job in the dock;
  second paste opened the conflict dialog; choosing Skip kept the existing
  file and finished the job; cut/paste moved a file across folders.
- Checksums dialog computed SHA-256 and SHA-512; duplicate scan reported both
  duplicate groups; bulk rename dialog live preview and conflict status;
  compress dialog created a real ZIP; extract dialog extracted a ZIP to a new
  folder.
- Trash: file moved to Trash via palette, Trash location listed it, restore
  action put it back with status message, Trash showed "Trash is empty".
- Settings dialog saved and rebuilt shortcuts; shortcuts dialog displayed
  pretty-printed keycaps; help/version CLI; installed release binary launch.

Bugs found and fixed during smoke testing:

1. `Ctrl+A`/copy/paste shortcuts were stolen from search/location entries by
   global accelerators → replaced with a focus-aware `ShortcutController`.
2. List view cells for Type/Size/Modified were blank and the native header
   duplicated the sort bar → text cells simplified to labels; native header
   hidden on realize and via CSS.
3. Grid labels truncated file names → wider cells and wider max label width.
4. Search results kept a stale inspector selection → selection is pruned when
   filters/results change.
5. Conflict dialog defaulted to Replace and closing it left the transfer
   blocked → default is now Skip; closing cancels the job; Esc closes dialogs.
6. New windows froze because dropping a detached Relm4 controller shut down
   its runtime → `detach_runtime()` is now called; verified responsive.
7. Extraction/compression only refreshed panes matching the exact destination
   → all panes refresh after archive completion.
8. Sidebar/search-bar counts and status messages had singular/plural issues and
   filter-only recursive searches showed no match count → fixed.
9. `pretty_accel` displayed `Ctrl+comma`/`Ctrl+question` instead of `Ctrl+,` /
   `Ctrl+?` → trailing key names are mapped too.
10. Trash tests depended on `trash:///` enumeration via GVFS and polluted
    trash on failure → tests use unique file names and direct trash URIs;
    a stale `gvfsd-trash` in the sandbox environment was also identified as an
    environment quirk (restarting it refreshes enumeration).

### Not covered by automated interaction in this session

These paths are implemented and mostly covered by crate tests, but were not
driven end-to-end through mouse/hardware in the sandbox:

- Right-click context menus and pointer drag-and-drop between panes or from
  external applications (the GTK gesture/drop code is present; keyboard copy/
  cut/paste and palette equivalents were verified).
- Removable volume hotplug, mount/unmount/eject on real hardware (GIO volume
  monitor wiring and device helpers are covered by availability tests only).
- GIO remote locations (SFTP/SMB) against live servers; code uses the same GIO
  paths, remote transfer limitation documented.
- Toggling every settings checkbox through the GUI; the settings model,
  validation, persistence and backup behavior are covered by unit tests, and
  the dialog Save path was verified.
- The conflict dialog's inline Compare button (the underlying compare routine
  is integration-tested; the directory-size worker exercised the same
  background-label helper pattern).

## Known limitations and follow-ups

- GTK 4.24 built-in Default/Adwaita CSS hardcodes accent literal colors, so
  portal-exposed accents are applied to HyprFiles' semantic custom states,
  file selection and generated icon but not to stock native widgets that use
  Adwaita literals; custom GTK themes recolor all native widgets themselves.
- `gtk-accent-color` default opaque black is treated as “not exposed”; portal
  accents (including dark ones) are read directly from the portal first.
- Switching away from `HighContrast` in GTK 4.24 can leave GTK's own theme CSS
  stale in a running process (observed in a standalone GTK probe as well);
  restart resets it.
- Remote transfers lack pause and mid-file cancel (GIO limitation).
- Directory mtimes are not preserved on copy; extraction applies directory
  modes best-effort.
- 7Z requires the password before listing; encrypted ZIP names are visible in
  the central directory.
- Embedded playback depends on libmpv at build/runtime; codec coverage follows
  the installed mpv/FFmpeg build, and `ffmpeg`/`ffprobe` remain optional for
  thumbnails/metadata. No playlists or subtitle controls in the player window.
- Trash enumeration depends on a responsive GVFS trash daemon. In minimal or
  container sessions without GVFS, `trash:///` listing may require the daemon
  to be running/restarted; moving to trash and restoring by item location work
  through GIO when the backend is available.
- Packaging templates are provided and metadata is validated locally, but
  distribution builds were not executed in Arch/Debian/Fedora chroots here.
- Window size changes made interactively are not written back to settings.
- Plugin extension points are compile-time only; no dynamic loading.
- GUI interaction tests are currently scripted/screenshot-based rather than
  part of `cargo test`; an AT-SPI-based regression harness would be the next
  quality step.

## Useful development commands

```sh
# Debug run with structured logs
HYPRFILES_LOG=debug cargo run -p hyprfiles-app -- /tmp

# Fast checks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
HYPRFILES_TEST_TRASH=1 cargo test -p hyprfiles-filesystem --test fs_ops --locked

# Release build and local install
cargo build --workspace --release --locked
make install DESTDIR=/tmp/hyprfiles-install
```

Test environment notes:

- `HYPRFILES_LOG` selects the tracing filter (default `info`).
- `HYPRFILES_TEST_TRASH=1` enables tests that use the real desktop trash;
  they create temp folders in `$HOME` because GIO refuses to trash files on
  tmpfs/system-internal mounts such as `/tmp`.
- Tests requiring `ffprobe`/`pdftoppm` check availability and skip or assert
  the unavailable state when tools are missing.
