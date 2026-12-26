Name:           hyprfiles
Version:        0.2.0
Release:        1%{?dist}
Summary:        Native GTK4 file manager with dual panes, live folders and Undo/Redo
License:        GPL-3.0-or-later
URL:            https://github.com/APOLLINAIRE225/hyprfiles
Source0:        %{url}/archive/refs/tags/v%{version}/%{name}-%{version}.tar.gz

BuildRequires:  rustc >= 1.93
BuildRequires:  cargo
BuildRequires:  gtk4-devel >= 4.24
BuildRequires:  glib2-devel >= 2.80
BuildRequires:  mpv-libs-devel
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gcc
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib

Requires:       hicolor-icon-theme
Requires:       mpv-libs
Recommends:     xdg-utils
Recommends:     gvfs
Recommends:     ffmpeg-free
Recommends:     poppler-utils
Suggests:       udisks2
Suggests:       unzip

%description
HyprFiles is a keyboard-friendly file manager written in Rust with GTK4 and
GIO. It follows the desktop GTK and icon themes and offers grid, list, compact
and dual-pane views, tabs, bookmarks, editable locations and trash. Displayed
folders are watched with GIO monitors and common file operations support
Undo/Redo.

It provides a background transfer queue with pause/resume and conflict
resolution, instant in-folder filtering and recursive search (name, regex,
extension, kind, MIME, size and date), safe archive extraction and creation
(ZIP, TAR, TAR.GZ, TAR.XZ and 7Z), lazy previews for images, text, PDF,
audio/video metadata and archives, checksums, a duplicate finder, file
comparison, UNIX permission editing, bulk rename and a command palette.

%prep
%autosetup -n %{name}-%{version}

%build
# For distribution builds without network access, vendor crates with
# `cargo vendor` and point Cargo at the vendor directory beforehand.
cargo build --release --locked

%install
install -Dm755 target/release/hyprfiles %{buildroot}%{_bindir}/hyprfiles
install -Dm644 data/io.github.hyprfiles.HyprFiles.desktop \
    %{buildroot}%{_datadir}/applications/io.github.hyprfiles.HyprFiles.desktop
install -Dm644 data/io.github.hyprfiles.HyprFiles.metainfo.xml \
    %{buildroot}%{_metainfodir}/io.github.hyprfiles.HyprFiles.metainfo.xml
install -Dm644 data/io.github.hyprfiles.HyprFiles.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.hyprfiles.HyprFiles.svg

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.hyprfiles.HyprFiles.desktop
appstream-util validate-relax --nonet \
    %{buildroot}%{_metainfodir}/io.github.hyprfiles.HyprFiles.metainfo.xml

%files
%license LICENSE
%{_bindir}/hyprfiles
%{_datadir}/applications/io.github.hyprfiles.HyprFiles.desktop
%{_metainfodir}/io.github.hyprfiles.HyprFiles.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.hyprfiles.HyprFiles.svg

%changelog
* Sat Dec 26 2026 HyprFiles Contributors <hyprfiles@users.noreply.github.com> - 0.2.0-1
- Live GIO directory monitoring and Undo/Redo stack

* Fri Dec 25 2026 HyprFiles Contributors <hyprfiles@users.noreply.github.com> - 0.1.0-1
- Initial package
