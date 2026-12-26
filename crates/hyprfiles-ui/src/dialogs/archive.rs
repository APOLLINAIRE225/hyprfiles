//! Dialogs for extracting archives and creating new ones.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use hyprfiles_archive::ArchiveFormat;
use relm4::ComponentSender;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn password_entry() -> gtk::PasswordEntry {
    let entry = gtk::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    entry.set_placeholder_text(Some("Password (only for encrypted archives)"));
    entry
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Choose a destination and password before extracting an archive.
pub fn show_extract_to(model: &AppModel, sender: &ComponentSender<AppModel>, archive: PathBuf) {
    let window = dialogs::base_window(&model.window, "Extract Archive", 560, true);
    let content = dialogs::dialog_body(10);
    let heading = gtk::Label::new(Some(&format!("Extract “{}”", file_name(&archive))));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    heading.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    content.append(&heading);
    content.append(&util::dim_label(
        "Entries with absolute paths, `..` components or unsafe link targets are rejected. Existing files are never overwritten unless you allow it below.",
    ));

    let destination = gtk::Entry::new();
    let default_dir = archive
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    destination.set_text(&default_dir.to_string_lossy());
    destination.set_hexpand(true);
    destination.set_activates_default(true);
    content.append(&dialogs::form_row("Destination folder", &destination));

    let password = password_entry();
    let overwrite = gtk::CheckButton::with_label("Overwrite existing files at the destination");
    overwrite.set_tooltip_text(Some(
        "Off by default: existing files are reported as conflicts and left untouched",
    ));
    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_xalign(0.0);
    status.set_wrap(true);
    content.append(&password);
    content.append(&overwrite);
    content.append(&status);

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    let extract = util::text_button("Extract", true);
    {
        let sender = sender.clone();
        let window = window.clone();
        let destination = destination.clone();
        let password = password.clone();
        let overwrite = overwrite.clone();
        let status = status.clone();
        let archive = archive.clone();
        extract.connect_clicked(move |_| {
            let text = destination.text().trim().to_string();
            if text.is_empty() {
                status.set_label("Enter a destination folder.");
                return;
            }
            let dest = PathBuf::from(&text);
            if dest.exists() && !dest.is_dir() {
                status.set_label("The destination exists and is not a folder.");
                return;
            }
            let pw = password.text().to_string();
            sender.input(AppMsg::ExtractRequested {
                archive: archive.clone(),
                destination: dest,
                password: if pw.is_empty() { None } else { Some(pw) },
                overwrite: overwrite.is_active(),
            });
            window.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&extract);
    content.append(&buttons);
    window.set_default_widget(Some(&extract));
    window.set_child(Some(&content));
    window.present();
}

fn default_archive_name(sources: &[PathBuf], format: ArchiveFormat) -> String {
    let stem = if sources.len() == 1 {
        let path = &sources[0];
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".to_string());
        let is_dir = path.is_dir();
        let (stem, _ext) = hyprfiles_filesystem::split_stem(&name, is_dir);
        if stem.is_empty() {
            name
        } else {
            stem.to_string()
        }
    } else {
        sources
            .first()
            .and_then(|path| path.parent())
            .and_then(|parent| parent.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".to_string())
    };
    format!("{stem}.{}", format.extension())
}

/// Choose format, name, destination and options before creating an archive.
pub fn show_compress(
    model: &AppModel,
    sender: &ComponentSender<AppModel>,
    sources: Vec<PathBuf>,
    dir: PathBuf,
) {
    let window = dialogs::base_window(&model.window, "Create Archive", 580, true);
    let content = dialogs::dialog_body(10);
    let heading = gtk::Label::new(Some(&format!(
        "Create Archive from {} {}",
        sources.len(),
        if sources.len() == 1 { "item" } else { "items" }
    )));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    content.append(&heading);
    let mut preview: Vec<String> = sources.iter().take(6).map(|path| file_name(path)).collect();
    if sources.len() > 6 {
        preview.push(format!("… and {} more", sources.len() - 6));
    }
    content.append(&util::dim_label(&format!("Items: {}", preview.join(", "))));
    content.append(&util::dim_label(
        "Symbolic links and special files are skipped rather than stored as links; ZIP and 7Z files can be encrypted.",
    ));

    let labels: Vec<&str> = ArchiveFormat::ALL
        .iter()
        .map(|format| format.label())
        .collect();
    let format_dd = gtk::DropDown::from_strings(&labels);
    format_dd.set_selected(0);
    content.append(&dialogs::form_row("Format", &format_dd));

    let destination = gtk::Entry::new();
    destination.set_text(&dir.to_string_lossy());
    destination.set_hexpand(true);
    destination.set_activates_default(true);
    content.append(&dialogs::form_row("Save in folder", &destination));

    let name = gtk::Entry::new();
    name.set_text(&default_archive_name(&sources, ArchiveFormat::Zip));
    name.set_hexpand(true);
    name.set_activates_default(true);
    content.append(&dialogs::form_row("Archive name", &name));

    let password = password_entry();
    let password_hint = util::dim_label("Passwords are supported for ZIP and 7Z archives.");
    let store_only = gtk::CheckButton::with_label("Store files without compression");
    let overwrite =
        gtk::CheckButton::with_label("Overwrite an existing archive with the same name");
    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_xalign(0.0);
    status.set_wrap(true);
    content.append(&password);
    content.append(&password_hint);
    content.append(&store_only);
    content.append(&overwrite);
    content.append(&status);

    {
        let name = name.clone();
        let password = password.clone();
        let password_hint = password_hint.clone();
        let last_ext = Rc::new(RefCell::new(ArchiveFormat::Zip.extension().to_string()));
        let guard = Rc::new(Cell::new(false));
        format_dd.connect_selected_notify(move |dropdown| {
            if guard.get() {
                return;
            }
            let format = ArchiveFormat::ALL
                .get(dropdown.selected() as usize)
                .copied()
                .unwrap_or(ArchiveFormat::Zip);
            let old_suffix = format!(".{}", last_ext.borrow());
            let new_suffix = format!(".{}", format.extension());
            let current = name.text().to_string();
            let updated = match current.strip_suffix(&old_suffix) {
                Some(stem) => format!("{stem}{new_suffix}"),
                None => current,
            };
            guard.set(true);
            name.set_text(&updated);
            guard.set(false);
            *last_ext.borrow_mut() = format.extension().to_string();
            let supports_password = matches!(format, ArchiveFormat::Zip | ArchiveFormat::SevenZip);
            password.set_sensitive(supports_password);
            if supports_password {
                password_hint.set_label("Passwords are supported for ZIP and 7Z archives.");
            } else {
                password_hint
                    .set_label("TAR archives cannot be encrypted; the password field is disabled.");
            }
        });
    }

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    let create = util::text_button("Create", true);
    {
        let sender = sender.clone();
        let window = window.clone();
        let format_dd = format_dd.clone();
        let destination = destination.clone();
        let name = name.clone();
        let password = password.clone();
        let overwrite = overwrite.clone();
        let store_only = store_only.clone();
        let status = status.clone();
        let sources = sources.clone();
        create.connect_clicked(move |_| {
            let format = ArchiveFormat::ALL
                .get(format_dd.selected() as usize)
                .copied()
                .unwrap_or(ArchiveFormat::Zip);
            let folder_text = destination.text().trim().to_string();
            let folder = PathBuf::from(&folder_text);
            if folder_text.is_empty() || !folder.is_dir() {
                status.set_label("The destination folder does not exist.");
                return;
            }
            let mut archive_name = name.text().trim().to_string();
            if archive_name.is_empty() {
                status.set_label("Enter a name for the archive.");
                return;
            }
            let suffix = format!(".{}", format.extension());
            if !archive_name.to_ascii_lowercase().ends_with(&suffix.to_ascii_lowercase()) {
                archive_name.push_str(&suffix);
            }
            if let Err(err) = hyprfiles_filesystem::validate_name(&archive_name) {
                status.set_label(&format!("Invalid archive name: {err}"));
                return;
            }
            let archive_path = folder.join(&archive_name);
            if archive_path.exists() && !overwrite.is_active() {
                status.set_label("An archive with that name already exists. Enable overwrite or choose another name.");
                return;
            }
            let pw = password.text().to_string();
            let password_value = if pw.is_empty() { None } else { Some(pw) };
            if password_value.is_some()
                && matches!(format, ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz)
            {
                status.set_label("TAR archives cannot be encrypted. Clear the password or choose ZIP or 7Z.");
                return;
            }
            sender.input(AppMsg::CompressRequested {
                format,
                destination: archive_path,
                sources: sources.clone(),
                password: password_value,
                overwrite: overwrite.is_active(),
                store_only: store_only.is_active(),
            });
            window.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&create);
    content.append(&buttons);
    window.set_default_widget(Some(&create));
    window.set_child(Some(&content));
    window.present();
}
