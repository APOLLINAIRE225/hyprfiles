//! Mapping from `win.*` GAction names to model messages and dialogs.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::ops;
use gtk::prelude::*;
use hyprfiles_core::{Location, ViewKind};
use hyprfiles_settings::Bookmark;
use relm4::ComponentSender;

/// Extra actions referenced by context menus that are not listed in the palette.
pub const EXTRA_ACTIONS: &[&str] = &[
    "win.copy-name",
    "win.copy-path",
    "win.copy-uri",
    "win.restore-trash",
];

fn refresh_uri(model: &AppModel) -> String {
    model.location().uri().to_string()
}

fn set_clipboard(model: &mut AppModel, text: &str, what: &str) {
    if text.is_empty() {
        return;
    }
    model.window.clipboard().set_text(text);
    model.status(format!("Copied {what} to the clipboard"));
}

/// Open a location in the active pane using the most specific information
/// available: directories are navigated to, other entries are handed to the
/// desktop's default application through GIO (never executed directly).
pub fn activate_location(
    model: &mut AppModel,
    location: Location,
    sender: &ComponentSender<AppModel>,
) {
    let known_dir = model
        .active_pane()
        .base_entries()
        .iter()
        .find(|entry| entry.location == location)
        .map(|entry| entry.is_dir);
    let is_dir = known_dir.unwrap_or_else(|| {
        location
            .to_file_path()
            .map(|path| {
                std::fs::metadata(path)
                    .map(|meta| meta.is_dir())
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    });
    if is_dir {
        let tab_id = model.active_tab_id();
        let pane = model.active_pane_id();
        sender.input(AppMsg::Navigate {
            tab_id,
            pane,
            location,
            record: true,
        });
        return;
    }
    let media = {
        let pane = model.active_pane();
        let entry = pane
            .base_entries()
            .iter()
            .find(|entry| entry.location == location)
            .cloned()
            .or_else(|| {
                pane.search_results
                    .as_ref()
                    .and_then(|entries| entries.iter().find(|entry| entry.location == location))
                    .cloned()
            });
        let name = entry
            .as_ref()
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| location.display_name());
        let kind = entry
            .as_ref()
            .map(|entry| entry.kind)
            .unwrap_or_else(|| hyprfiles_core::classify(&name, None, false, false));
        let media_kind = match kind {
            hyprfiles_core::FileKind::Audio => Some(hyprfiles_preview::MediaKind::Audio),
            hyprfiles_core::FileKind::Video => Some(hyprfiles_preview::MediaKind::Video),
            _ => None,
        };
        media_kind.and_then(|kind| {
            let path = location.to_file_path()?;
            path.is_file().then_some((path, kind, name))
        })
    };
    if let Some((path, kind, name)) = media {
        crate::player::play_with_window(&model.window, &path, kind, &name);
        model.status(format!("Playing {name} in the embedded player"));
        return;
    }
    let name = location.display_name();
    let display = location.display_path();
    ops::start_task(model, format!("Opening {name}"), sender, false, move |_| {
        match hyprfiles_filesystem::open_entry(&location) {
            Ok(hyprfiles_filesystem::OpenOutcome::Launched) => Ok(format!("Opened {display}")),
            Ok(hyprfiles_filesystem::OpenOutcome::Directory) => Ok(format!(
                "{display} is a folder; open it again to view its contents"
            )),
            Err(err) => Err(format!("Could not open {name}: {err}")),
        }
    });
}

fn prompt_new_folder(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let uri = refresh_uri(model);
    let s = sender.clone();
    dialogs::prompt_text(
        &model.window,
        "New Folder",
        "Create a folder in the current directory:",
        "New Folder",
        "Create",
        move |name| {
            s.input(AppMsg::CreateFolder {
                name,
                refresh_uri: uri.clone(),
            })
        },
    );
}

fn prompt_new_file(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let uri = refresh_uri(model);
    let s = sender.clone();
    dialogs::prompt_text(
        &model.window,
        "New File",
        "Create an empty file in the current directory:",
        "untitled.txt",
        "Create",
        move |name| {
            s.input(AppMsg::CreateFile {
                name,
                refresh_uri: uri.clone(),
            })
        },
    );
}

fn prompt_rename(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let Some(entry) = model.selected_single() else {
        sender.input(AppMsg::Status(
            "Select exactly one item to rename".to_string(),
        ));
        return;
    };
    if entry.location.is_trash() || entry.location.is_recent() {
        sender.input(AppMsg::Status(
            "Items in Trash or Recent cannot be renamed".to_string(),
        ));
        return;
    }
    let Some(parent) = entry.location.parent() else {
        sender.input(AppMsg::Status(
            "This location cannot be renamed".to_string(),
        ));
        return;
    };
    let uri = refresh_uri(model);
    let from = entry.location.clone();
    let s = sender.clone();
    dialogs::prompt_text(
        &model.window,
        "Rename",
        &format!("New name for “{}”:", entry.name),
        &entry.name,
        "Rename",
        move |name| {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            s.input(AppMsg::RenameTo {
                to: parent.join(&trimmed),
                from: from.clone(),
                refresh_uri: uri.clone(),
            });
        },
    );
}

fn prompt_symlink(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let Some(entry) = model.selected_single() else {
        sender.input(AppMsg::Status(
            "Select exactly one item to link to".to_string(),
        ));
        return;
    };
    let uri = refresh_uri(model);
    let target = entry.location.uri().to_string();
    let default_name = format!("{} link", entry.name);
    let s = sender.clone();
    dialogs::prompt_text(
        &model.window,
        "Create Link",
        &format!(
            "Create a symbolic link in this folder pointing to “{}”. Link name:",
            entry.name
        ),
        &default_name,
        "Create",
        move |name| {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            s.input(AppMsg::CreateSymlink {
                target: target.clone(),
                name: trimmed,
                refresh_uri: uri.clone(),
            });
        },
    );
}

fn open_terminal(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    let dir = model
        .selected_single()
        .filter(|entry| entry.is_dir)
        .and_then(|entry| entry.location.to_file_path())
        .or_else(|| model.location().to_file_path());
    let Some(dir) = dir else {
        sender.input(AppMsg::Status(
            "A terminal can only be opened in a local folder".to_string(),
        ));
        return;
    };
    match hyprfiles_plugins::spawn_terminal_at(&dir, &model.settings.general.terminal) {
        Ok(name) => sender.input(AppMsg::Status(format!(
            "Opened {name} in {}",
            dir.display()
        ))),
        Err(err) => sender.input(AppMsg::Error(err.to_string())),
    }
}

fn extract_here(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    let Some(path) = model.selected_single_path() else {
        sender.input(AppMsg::Status(
            "Select a single archive to extract".to_string(),
        ));
        return;
    };
    if hyprfiles_archive::detect_format(&path).is_none() {
        sender.input(AppMsg::Status(
            "The selected file is not a supported archive".to_string(),
        ));
        return;
    }
    let destination = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| path.clone());
    ops::start_extract(model, path, destination, None, false, sender);
}

fn copy_selection(model: &mut AppModel, cut: bool, sender: &ComponentSender<AppModel>) {
    if model.selection().is_empty() {
        sender.input(AppMsg::Status("Select one or more items first".to_string()));
        return;
    }
    sender.input(AppMsg::CopySelection { cut });
    if cut {
        sender.input(AppMsg::Status("Cut to clipboard".to_string()));
    } else {
        sender.input(AppMsg::Status("Copied to clipboard".to_string()));
    }
}

fn select_all(model: &mut AppModel) {
    let locations: Vec<Location> = model
        .active_pane()
        .visible_entries()
        .into_iter()
        .map(|entry| entry.location)
        .collect();
    model.active_pane_mut().set_selection(locations);
}

fn copy_names(model: &mut AppModel, kind: CopyWhat) {
    let entries = model.selected_entries();
    let values: Vec<String> = entries
        .iter()
        .map(|entry| match kind {
            CopyWhat::Name => entry.name.clone(),
            CopyWhat::Path => entry.location.display_path(),
            CopyWhat::Uri => entry.location.uri().to_string(),
        })
        .collect();
    let label = match kind {
        CopyWhat::Name => "name(s)",
        CopyWhat::Path => "path(s)",
        CopyWhat::Uri => "URI(s)",
    };
    set_clipboard(model, &values.join("\n"), label);
}

enum CopyWhat {
    Name,
    Path,
    Uri,
}

/// Execute one named action on the window. Unknown actions are reported in the
/// status bar instead of failing silently.
pub fn handle_action(action: &str, model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    match action {
        "win.open" => {
            let entries = model.selected_entries();
            if entries.is_empty() {
                sender.input(AppMsg::Status("Select an item to open".to_string()));
            }
            for entry in entries {
                activate_location(model, entry.location, sender);
            }
        }
        "win.open-terminal" => open_terminal(model, sender),
        "win.open-containing" => {
            if let Some(entry) = model.selected_single() {
                sender.input(AppMsg::OpenContaining {
                    location: entry.location,
                });
            } else {
                sender.input(AppMsg::Status(
                    "Select one item to reveal its containing folder".to_string(),
                ));
            }
        }
        "win.cut" => copy_selection(model, true, sender),
        "win.copy" => copy_selection(model, false, sender),
        "win.paste" => {
            let into = model.location();
            sender.input(AppMsg::Paste {
                into: Some(into),
                cut: false,
            });
        }
        "win.duplicate" => sender.input(AppMsg::DuplicateSelection),
        "win.rename" => prompt_rename(model, sender),
        "win.bulk-rename" => dialogs::bulk_rename::show(model, sender),
        "win.trash" => sender.input(AppMsg::TrashSelection { confirmed: false }),
        "win.delete" => sender.input(AppMsg::DeleteSelection {
            skip_confirm: false,
        }),
        "win.copy-name" => copy_names(model, CopyWhat::Name),
        "win.copy-path" => copy_names(model, CopyWhat::Path),
        "win.copy-uri" => copy_names(model, CopyWhat::Uri),
        "win.create-symlink" => prompt_symlink(model, sender),
        "win.restore-trash" => {
            if !model.location().is_trash() {
                sender.input(AppMsg::Status(
                    "Restore from Trash is only available while browsing Trash".to_string(),
                ));
                return;
            }
            let entries = model.selected_entries();
            if entries.is_empty() {
                sender.input(AppMsg::Status(
                    "Select one or more trashed items to restore".to_string(),
                ));
                return;
            }
            let uri = refresh_uri(model);
            sender.input(AppMsg::RestoreTrash {
                locations: entries.into_iter().map(|entry| entry.location).collect(),
                refresh_uri: uri,
            });
        }
        "win.extract-here" => extract_here(model, sender),
        "win.extract-to" => {
            let Some(path) = model.selected_single_path() else {
                sender.input(AppMsg::Status(
                    "Select a single archive to extract".to_string(),
                ));
                return;
            };
            if hyprfiles_archive::detect_format(&path).is_none() {
                sender.input(AppMsg::Status(
                    "The selected file is not a supported archive".to_string(),
                ));
                return;
            }
            dialogs::archive::show_extract_to(model, sender, path);
        }
        "win.compress" => {
            let sources = model.selected_paths();
            if sources.is_empty() {
                sender.input(AppMsg::Status(
                    "Select one or more local items to compress".to_string(),
                ));
                return;
            }
            let dir = model
                .location()
                .to_file_path()
                .or_else(|| sources[0].parent().map(|p| p.to_path_buf()));
            match dir {
                Some(dir) => dialogs::archive::show_compress(model, sender, sources, dir),
                None => sender.input(AppMsg::Status(
                    "Choose a local folder to save the archive in".to_string(),
                )),
            }
        }
        "win.compare" => {
            let paths = model.selected_paths();
            if paths.len() != 2 {
                sender.input(AppMsg::Status(
                    "Select exactly two local files to compare".to_string(),
                ));
                return;
            }
            ops::start_compare(model, paths[0].clone(), paths[1].clone(), sender);
        }
        "win.checksum" => dialogs::checksum::show(model, sender),
        "win.permissions" => dialogs::permissions::show(model, sender),
        "win.properties" => dialogs::properties::show(model, sender),
        "win.new-tab" => {
            let location = model.location();
            sender.input(AppMsg::NewTab {
                location: Some(location),
                duplicate: false,
            });
        }
        "win.new-window" => {
            let location = model.location();
            if let Some(app) = model.window.application() {
                crate::open_new_window(&app, location);
            }
        }
        "win.close-tab" => {
            let index = model.active_tab;
            sender.input(AppMsg::CloseTab(index));
        }
        "win.new-folder" => prompt_new_folder(model, sender),
        "win.new-file" => prompt_new_file(model, sender),
        "win.select-all" => {
            select_all(model);
            sender.input(AppMsg::FocusSelection);
        }
        "win.deselect-all" => {
            model.active_pane_mut().set_selection(Vec::new());
            ops::request_preview(model, sender);
        }
        "win.find" => {
            if model.active_pane().search.active && !model.active_pane().search.recursive {
                sender.input(AppMsg::CloseSearch);
            } else {
                sender.input(AppMsg::ToggleSearch { recursive: false });
            }
        }
        "win.search" => {
            if model.active_pane().search.active && model.active_pane().search.recursive {
                sender.input(AppMsg::CloseSearch);
            } else {
                sender.input(AppMsg::ToggleSearch { recursive: true });
            }
        }
        "win.location" => sender.input(AppMsg::BeginEditLocation),
        "win.undo" => sender.input(AppMsg::Undo),
        "win.redo" => sender.input(AppMsg::Redo),
        "win.refresh" => sender.input(AppMsg::Refresh),
        "win.back" => sender.input(AppMsg::Back),
        "win.forward" => sender.input(AppMsg::Forward),
        "win.up" => sender.input(AppMsg::Up),
        "win.home" => sender.input(AppMsg::Home),
        "win.show-hidden" => sender.input(AppMsg::ToggleHidden),
        "win.view-grid" => sender.input(AppMsg::SetView(ViewKind::Grid)),
        "win.view-list" => sender.input(AppMsg::SetView(ViewKind::List)),
        "win.view-compact" => sender.input(AppMsg::SetView(ViewKind::Compact)),
        "win.view-dual" => sender.input(AppMsg::ToggleDual),
        "win.command-palette" => dialogs::palette::show(model, sender),
        "win.transfers" => {
            model.transfers_visible = !model.transfers_visible;
        }
        "win.toggle-sidebar" => {
            model.sidebar_visible = !model.sidebar_visible;
        }
        "win.toggle-inspector" => {
            model.inspector_visible = !model.inspector_visible;
            ops::request_preview(model, sender);
        }
        "win.bookmark" => {
            let location = model.location();
            if model
                .settings
                .bookmarks
                .iter()
                .any(|b| b.location == location)
            {
                sender.input(AppMsg::Status(
                    "This folder is already bookmarked".to_string(),
                ));
            } else {
                let name = location.display_name();
                model.settings.bookmarks.push(Bookmark {
                    name: name.clone(),
                    location,
                });
                model.bump_sidebar();
                model.persist_settings(sender);
                sender.input(AppMsg::Status(format!("Bookmarked “{name}”")));
            }
        }
        "win.build-index" => {
            let Some(root) = model.location().to_file_path() else {
                sender.input(AppMsg::Status(
                    "The search index can only be built for a local folder".to_string(),
                ));
                return;
            };
            ops::start_index(model, root, sender);
        }
        "win.find-duplicates" => dialogs::duplicates::show(model, sender),
        "win.settings" => dialogs::settings::show(model, sender),
        "win.shortcuts" => dialogs::shortcuts::show(model),
        "win.about" => dialogs::show_about(&model.window, model.palette_icon_path.as_deref()),
        "win.quit" => sender.input(AppMsg::CloseWindow),
        other => sender.input(AppMsg::Status(format!("Unknown action: {other}"))),
    }
}
