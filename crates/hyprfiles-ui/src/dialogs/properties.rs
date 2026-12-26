//! Properties window built from filesystem metadata.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use hyprfiles_core::{Location, format_size};
use relm4::ComponentSender;
use std::path::PathBuf;

fn field(grid: &gtk::Grid, row: i32, label: &str, value: &str) {
    let key = gtk::Label::new(Some(label));
    key.add_css_class("dim-label");
    key.set_xalign(0.0);
    key.set_valign(gtk::Align::Start);
    let val = util::selectable_label(value);
    val.set_hexpand(true);
    val.set_max_width_chars(58);
    grid.attach(&key, 0, row, 1, 1);
    grid.attach(&val, 1, row, 1, 1);
}

/// Show the properties window for the single selected entry.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let Some(entry) = model.selected_single() else {
        dialogs::show_info(
            &model.window,
            "Properties",
            "Select exactly one file or folder to view its properties.",
        );
        return;
    };
    let Some(path) = entry.location.to_file_path() else {
        dialogs::show_info(
            &model.window,
            "Properties",
            "Detailed properties are currently available for local files and folders only. Remote resources can still be browsed, copied and previewed where supported.",
        );
        return;
    };
    let details = match hyprfiles_metadata::inspect(&path) {
        Ok(details) => details,
        Err(err) => {
            dialogs::show_error(
                &model.window,
                "Properties",
                &format!("Could not read properties of {}: {err}", path.display()),
            );
            return;
        }
    };

    let window = dialogs::base_window(&model.window, "Properties", 580, false);
    let content = dialogs::dialog_body(12);
    let heading = gtk::Label::new(Some(&details.name));
    heading.add_css_class("title-3");
    heading.set_xalign(0.0);
    heading.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&heading);

    let grid = gtk::Grid::new();
    grid.set_column_spacing(16);
    grid.set_row_spacing(5);
    let kind = if details.is_symlink {
        "Symbolic link"
    } else if details.is_dir {
        "Folder"
    } else {
        "File"
    };
    let mut row = 0;
    field(&grid, row, "Kind", kind);
    row += 1;
    field(
        &grid,
        row,
        "Location",
        &details
            .path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    );
    row += 1;
    if let Some(target) = &details.symlink_target {
        field(&grid, row, "Link target", &target.display().to_string());
        row += 1;
    }
    if details.is_symlink {
        field(
            &grid,
            row,
            "Target size",
            &details
                .target_size
                .map(format_size)
                .unwrap_or_else(|| "—".to_string()),
        );
        row += 1;
    } else if !details.is_dir {
        field(
            &grid,
            row,
            "Size",
            &format!("{} ({} bytes)", format_size(details.size), details.size),
        );
        row += 1;
    }
    field(&grid, row, "Type", &details.mime);
    row += 1;
    field(
        &grid,
        row,
        "Permissions",
        &format!("{} ({:04o})", details.permissions, details.mode & 0o7777),
    );
    row += 1;
    field(
        &grid,
        row,
        "Owner",
        &format!("{} ({})", details.owner, details.uid),
    );
    row += 1;
    field(
        &grid,
        row,
        "Group",
        &format!("{} ({})", details.group, details.gid),
    );
    row += 1;
    field(
        &grid,
        row,
        "Modified",
        &util::format_time_full(details.modified),
    );
    row += 1;
    field(
        &grid,
        row,
        "Accessed",
        &util::format_time_full(details.accessed),
    );
    row += 1;
    field(
        &grid,
        row,
        "Changed",
        &util::format_time_full(details.changed),
    );
    row += 1;
    field(&grid, row, "Inode", &details.inode.to_string());
    row += 1;
    field(&grid, row, "Links", &details.hard_links.to_string());
    row += 1;
    if details.is_dir {
        let size_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let size_label = gtk::Label::new(Some("Not calculated"));
        size_label.set_xalign(0.0);
        size_label.set_hexpand(true);
        size_label.set_selectable(true);
        let calc = util::text_button("Calculate Size", false);
        {
            let dir = PathBuf::from(&details.path);
            let size_label = size_label.clone();
            let button = calc.clone();
            calc.connect_clicked(move |_| {
                button.set_sensitive(false);
                size_label.set_label("Calculating…");
                let dir = dir.clone();
                dialogs::spawn_label_task(&size_label, move || {
                    match hyprfiles_filesystem::directory_size(&Location::from_path(&dir), None) {
                        Ok(bytes) => format!("{} ({} bytes)", format_size(bytes), bytes),
                        Err(err) => format!("Could not calculate: {err}"),
                    }
                });
            });
        }
        size_row.append(&size_label);
        size_row.append(&calc);
        let key = gtk::Label::new(Some("Contents"));
        key.add_css_class("dim-label");
        key.set_xalign(0.0);
        key.set_valign(gtk::Align::Start);
        grid.attach(&key, 0, row, 1, 1);
        grid.attach(&size_row, 1, row, 1, 1);
    }
    content.append(&grid);

    let buttons = dialogs::button_row();
    let permissions = util::text_button("Permissions…", false);
    {
        let sender = sender.clone();
        let window = window.clone();
        permissions.connect_clicked(move |_| {
            window.close();
            sender.input(AppMsg::RunAction("win.permissions".to_string()));
        });
    }
    let close = util::text_button("Close", true);
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    buttons.append(&permissions);
    buttons.append(&close);
    content.append(&buttons);
    window.set_default_widget(Some(&close));
    window.set_child(Some(&content));
    close.grab_focus();
    window.present();
}
