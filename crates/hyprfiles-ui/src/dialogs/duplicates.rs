//! Duplicate finder setup dialog and result text builder.

use crate::dialogs;
use crate::model::{AppModel, AppMsg, parse_size_suffix};
use crate::util;
use gtk::prelude::*;
use hyprfiles_core::format_size;
use hyprfiles_metadata::DuplicateReport;
use relm4::ComponentSender;
use std::path::PathBuf;

/// Open the duplicate scan dialog, defaulting to the selected folder or the
/// current directory.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let start_dir = model
        .selected_single()
        .filter(|entry| entry.is_dir)
        .and_then(|entry| entry.location.to_file_path())
        .or_else(|| model.location().to_file_path())
        .unwrap_or_default();

    let window = dialogs::base_window(&model.window, "Find Duplicate Files", 560, true);
    let content = dialogs::dialog_body(10);
    let heading = gtk::Label::new(Some("Find Duplicate Files"));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    content.append(&heading);
    content.append(&util::dim_label(
        "Files below the chosen folder are grouped by size and verified with SHA-256 content hashes. Symbolic links are not followed.",
    ));

    let folder = gtk::Entry::new();
    folder.set_text(&start_dir.to_string_lossy());
    folder.set_hexpand(true);
    folder.set_activates_default(true);
    content.append(&dialogs::form_row("Folder", &folder));

    let min_size = gtk::Entry::new();
    min_size.set_placeholder_text(Some("0 (any size), or e.g. 1M"));
    min_size.set_text("0");
    min_size.set_hexpand(true);
    min_size.set_activates_default(true);
    content.append(&dialogs::form_row("Minimum size", &min_size));

    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_xalign(0.0);
    content.append(&status);

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    let start = util::text_button("Start Scan", true);
    {
        let sender = sender.clone();
        let window = window.clone();
        let folder = folder.clone();
        let min_size = min_size.clone();
        let status = status.clone();
        start.connect_clicked(move |_| {
            let root_text = folder.text().trim().to_string();
            if root_text.is_empty() {
                status.set_label("Choose a folder to scan.");
                return;
            }
            let root = PathBuf::from(&root_text);
            if !root.is_dir() {
                status.set_label("The scan folder does not exist or is not a directory.");
                return;
            }
            let size_text = min_size.text().trim().to_string();
            let min_size_bytes = if size_text.is_empty() {
                0
            } else {
                match parse_size_suffix(&size_text) {
                    Some(value) => value,
                    None => {
                        status.set_label(
                            "Minimum size is not valid. Use bytes or a suffix such as 1M.",
                        );
                        return;
                    }
                }
            };
            sender.input(AppMsg::DuplicatesRequested {
                root,
                min_size: min_size_bytes,
            });
            window.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&start);
    content.append(&buttons);
    window.set_default_widget(Some(&start));
    window.set_child(Some(&content));
    window.present();
}

/// Human readable multi-line report shown after a duplicate scan.
pub fn report_body(report: &DuplicateReport) -> String {
    let mut lines = Vec::new();
    if report.cancelled {
        lines.push(
            "The scan was cancelled before completion; results may be incomplete.".to_string(),
        );
    }
    lines.push(format!(
        "Scanned {} files and hashed {} candidates.",
        report.scanned_files, report.hashed_files
    ));
    if report.groups.is_empty() {
        lines.push("No duplicate files were found.".to_string());
    } else {
        lines.push(format!(
            "Found {} groups of identical files, wasting {}.",
            report.groups.len(),
            format_size(report.wasted_bytes)
        ));
        for (index, group) in report.groups.iter().enumerate().take(100) {
            lines.push(String::new());
            let short_hash: String = group.hash.chars().take(16).collect();
            lines.push(format!(
                "{}. {} bytes each · {} copies · SHA-256 {short_hash}…",
                index + 1,
                group.size,
                group.files.len()
            ));
            for file in &group.files {
                lines.push(format!("    {}", file.display()));
            }
        }
        if report.groups.len() > 100 {
            lines.push(format!(
                "\n… and {} more groups.",
                report.groups.len() - 100
            ));
        }
    }
    if !report.errors.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "{} entries could not be read:",
            report.errors.len()
        ));
        for error in report.errors.iter().take(12) {
            lines.push(format!("    {error}"));
        }
        if report.errors.len() > 12 {
            lines.push(format!("    … and {} more", report.errors.len() - 12));
        }
    }
    lines.join("\n")
}
