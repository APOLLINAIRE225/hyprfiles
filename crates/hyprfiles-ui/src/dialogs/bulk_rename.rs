//! Bulk rename dialog with live preview and conflict detection.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use relm4::ComponentSender;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

// Mirrors the dialog's input fields directly for live preview recomputation.
#[allow(clippy::too_many_arguments)]
fn build_names(
    mode: u32,
    files: &[(std::path::PathBuf, bool)],
    find: &str,
    replace: &str,
    prefix: &str,
    suffix: &str,
    start: u64,
    step: u64,
) -> Result<Vec<String>, String> {
    let regex = if mode == 1 && !find.is_empty() {
        Some(regex::Regex::new(find).map_err(|err| format!("Invalid regular expression: {err}"))?)
    } else {
        None
    };
    let mut names = Vec::with_capacity(files.len());
    for (index, (path, is_dir)) in files.iter().enumerate() {
        let old = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (stem, ext) = hyprfiles_filesystem::split_stem(&old, *is_dir);
        let new_name = match mode {
            0 => {
                if find.is_empty() {
                    old.clone()
                } else {
                    old.replace(find, replace)
                }
            }
            1 => match &regex {
                Some(regex) => regex.replace_all(&old, replace).into_owned(),
                None => old.clone(),
            },
            2 => format!("{prefix}{stem}{suffix}{ext}"),
            3 => format!("{prefix}{}{suffix}{ext}", start + index as u64 * step),
            _ => old.clone(),
        };
        names.push(new_name);
    }
    Ok(names)
}

/// Open the bulk rename dialog for the current selection.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let files: Vec<(std::path::PathBuf, bool)> = model
        .selected_entries()
        .iter()
        .filter_map(|entry| {
            entry
                .location
                .to_file_path()
                .map(|path| (path, entry.is_dir))
        })
        .collect();
    if files.is_empty() {
        dialogs::show_info(
            &model.window,
            "Bulk Rename",
            "Select one or more local files or folders to rename.",
        );
        return;
    }

    let window = dialogs::base_window(&model.window, "Bulk Rename", 720, true);
    let content = dialogs::dialog_body(10);
    let heading = gtk::Label::new(Some(&format!("Bulk Rename {} Items", files.len())));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    content.append(&heading);

    let mode = gtk::DropDown::from_strings(&[
        "Find and replace",
        "Regular expression",
        "Prefix / suffix",
        "Numbering",
    ]);
    mode.set_selected(0);
    content.append(&dialogs::form_row("Mode", &mode));

    let entry = |placeholder: &str| {
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some(placeholder));
        entry.set_hexpand(true);
        entry
    };
    let find = entry("Text or pattern to find");
    let replace = entry("Replacement (regex supports $1, $2 …)");
    let prefix = entry("Prefix (or start of numbered names)");
    let suffix = entry("Suffix inserted before the extension");
    content.append(&dialogs::form_row("Find", &find));
    content.append(&dialogs::form_row("Replace", &replace));
    content.append(&dialogs::form_row("Prefix", &prefix));
    content.append(&dialogs::form_row("Suffix", &suffix));
    let start = gtk::SpinButton::with_range(0.0, 1_000_000.0, 1.0);
    start.set_value(1.0);
    start.set_numeric(true);
    let step = gtk::SpinButton::with_range(1.0, 10_000.0, 1.0);
    step.set_value(1.0);
    step.set_numeric(true);
    let number_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    number_row.append(&start);
    number_row.append(&gtk::Label::new(Some("Step")));
    number_row.append(&step);
    start.set_hexpand(false);
    step.set_hexpand(false);
    number_row.set_hexpand(true);
    content.append(&dialogs::form_row("Numbering", &number_row));

    content.append(&util::dim_label(
        "Find/replace and regular expressions apply to the whole name. Prefix and suffix preserve the extension (the suffix goes before it). Numbering produces Prefix + number + Suffix and keeps the extension. Symbolic links are renamed, not followed.",
    ));

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(220);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&list));
    scroll.add_css_class("hyprfiles-preview-text");
    content.append(&scroll);

    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_xalign(0.0);
    status.set_wrap(true);
    content.append(&status);

    let pairs: Rc<RefCell<Vec<(std::path::PathBuf, std::path::PathBuf)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let apply = util::text_button("Rename", true);
    apply.set_sensitive(false);

    let recompute: Rc<dyn Fn()> = {
        let files = files.clone();
        let list = list.clone();
        let status = status.clone();
        let apply = apply.clone();
        let pairs = pairs.clone();
        let mode = mode.clone();
        let find = find.clone();
        let replace = replace.clone();
        let prefix = prefix.clone();
        let suffix = suffix.clone();
        let start = start.clone();
        let step = step.clone();
        Rc::new(move || {
            let mode_index = mode.selected();
            let is_find = mode_index == 0 || mode_index == 1;
            let is_affix = mode_index == 2 || mode_index == 3;
            find.set_sensitive(is_find);
            replace.set_sensitive(is_find);
            prefix.set_sensitive(is_affix);
            suffix.set_sensitive(is_affix);
            start.set_sensitive(mode_index == 3);
            step.set_sensitive(mode_index == 3);

            list.remove_all();
            pairs.borrow_mut().clear();
            apply.set_sensitive(false);

            let names = match build_names(
                mode_index,
                &files,
                find.text().trim(),
                replace.text().as_str(),
                prefix.text().as_str(),
                suffix.text().as_str(),
                start.value().max(0.0) as u64,
                step.value().max(1.0) as u64,
            ) {
                Ok(names) => names,
                Err(message) => {
                    status.set_label(&message);
                    for (path, _) in &files {
                        let old = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        append_preview_row(&list, &old, "—", Some("fix the pattern to preview"));
                    }
                    return;
                }
            };

            let mut seen: HashSet<std::path::PathBuf> = HashSet::new();
            let mut changes = Vec::new();
            let mut problems = 0usize;
            for ((path, _), new_name) in files.iter().zip(names.iter()) {
                let old = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let parent = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let mut problem: Option<String> = None;
                if let Err(err) = hyprfiles_filesystem::validate_name(new_name) {
                    problem = Some(err.to_string());
                } else if new_name != &old {
                    let dest = parent.join(new_name);
                    if !seen.insert(dest.clone()) {
                        problem = Some("another item is renamed to this same name".to_string());
                    } else if std::fs::symlink_metadata(&dest).is_ok() {
                        problem =
                            Some("a file or folder with this name already exists".to_string());
                    } else {
                        changes.push((path.clone(), dest));
                    }
                }
                match &problem {
                    Some(message) => {
                        problems += 1;
                        append_preview_row(&list, &old, new_name, Some(message));
                    }
                    None if new_name == &old => {
                        append_preview_row(&list, &old, "unchanged", None);
                    }
                    None => {
                        append_preview_row(&list, &old, new_name, None);
                    }
                }
            }

            if problems > 0 {
                status.set_label(&format!(
                    "{problems} item(s) have a naming problem shown above. Resolve them before renaming; nothing has been changed yet."
                ));
            } else if changes.is_empty() {
                status.set_label("No names will change with the current options.");
            } else {
                status.set_label(&format!(
                    "{} of {} items will be renamed.",
                    changes.len(),
                    files.len()
                ));
                apply.set_sensitive(true);
                *pairs.borrow_mut() = changes;
            }
        })
    };

    {
        let f = recompute.clone();
        mode.connect_selected_notify(move |_| f());
    }
    for input in [&find, &replace, &prefix, &suffix] {
        let f = recompute.clone();
        input.connect_changed(move |_| f());
    }
    for spin in [&start, &step] {
        let f = recompute.clone();
        spin.connect_value_changed(move |_| f());
    }
    recompute();

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    {
        let sender = sender.clone();
        let window = window.clone();
        let pairs = pairs.clone();
        let refresh_uri = model.location().uri().to_string();
        apply.connect_clicked(move |_| {
            let list = pairs.borrow().clone();
            if list.is_empty() {
                return;
            }
            sender.input(AppMsg::BulkRenameApply {
                pairs: list,
                refresh_uri: refresh_uri.clone(),
            });
            window.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&apply);
    content.append(&buttons);
    window.set_default_widget(Some(&apply));
    window.set_child(Some(&content));
    window.present();
}

fn append_preview_row(list: &gtk::ListBox, old: &str, new: &str, problem: Option<&str>) {
    let row_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
    row_box.set_margin_top(3);
    row_box.set_margin_bottom(3);
    row_box.set_margin_start(6);
    row_box.set_margin_end(6);
    let old_label = gtk::Label::new(Some(old));
    old_label.add_css_class("dim-label");
    old_label.set_xalign(0.0);
    old_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let new_label = gtk::Label::new(None);
    new_label.set_xalign(0.0);
    new_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    new_label.set_selectable(false);
    match problem {
        Some(message) => {
            new_label.set_label(&format!("⚠ {new} — {message}"));
            new_label.add_css_class("error");
        }
        None if new == "unchanged" => {
            new_label.set_label("unchanged");
            new_label.add_css_class("dim-label");
        }
        None => new_label.set_label(new),
    }
    row_box.append(&old_label);
    row_box.append(&new_label);
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);
    row.set_child(Some(&row_box));
    list.append(&row);
}
