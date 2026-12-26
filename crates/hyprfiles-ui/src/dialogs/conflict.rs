//! Conflict resolution dialog for transfers that meet an existing target.

use crate::dialogs;
use crate::model::{AppModel, AppMsg, ConflictDialogState};
use crate::util;
use gtk::prelude::*;
use hyprfiles_transfers::ConflictDecision;
use relm4::ComponentSender;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

/// Show the next queued conflict, verifying it is still pending in the engine.
pub fn show_next(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    if model.dialog_open.get() {
        return;
    }
    loop {
        let Some(state) = model.pending_conflicts.pop_front() else {
            return;
        };
        match model.engine.pending_conflict(state.job_id) {
            Ok(Some(pending)) if pending.id == state.conflict.id => {
                present(model, state, sender);
                return;
            }
            _ => continue,
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn compare_text(source: PathBuf, destination: PathBuf) -> String {
    let cancel = AtomicBool::new(false);
    match hyprfiles_metadata::compare_files(&source, &destination, &cancel) {
        Ok(result) if result.equal => "The two files are identical.".to_string(),
        Ok(result) => {
            let offset = result
                .first_difference
                .map(|offset| format!("first difference at byte offset {offset}"))
                .unwrap_or_else(|| "file lengths differ".to_string());
            format!(
                "The files differ: {offset} (source {} bytes, destination {} bytes).",
                result.len_a, result.len_b
            )
        }
        Err(err) => format!("Could not compare the files: {err}"),
    }
}

fn present(model: &AppModel, state: ConflictDialogState, sender: &ComponentSender<AppModel>) {
    model.dialog_open.set(true);
    let window = dialogs::base_window(&model.window, "File Already Exists", 580, true);
    let content = dialogs::dialog_body(10);

    let heading = gtk::Label::new(Some(&format!(
        "“{}” already exists",
        file_name(&state.destination)
    )));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    content.append(&heading);

    let explanation = if state.is_dir {
        "A folder with the same name exists at the destination. Replace merges into it. Skip leaves the existing folder untouched, Rename keeps both, and Cancel stops this transfer."
    } else {
        "A file with the same name exists at the destination. Replace overwrites it. Skip keeps the existing file, Rename keeps both by choosing a new name, and Cancel stops this transfer."
    };
    content.append(&util::dim_label(explanation));

    let paths = gtk::Box::new(gtk::Orientation::Vertical, 4);
    for (label, value) in [
        ("Source", &state.source),
        ("Destination", &state.destination),
    ] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let key = gtk::Label::new(Some(label));
        key.add_css_class("dim-label");
        key.set_width_chars(12);
        key.set_xalign(0.0);
        let val = util::selectable_label(value);
        val.set_hexpand(true);
        row.append(&key);
        row.append(&val);
        paths.append(&row);
    }
    content.append(&paths);

    let compare_status = gtk::Label::new(None);
    compare_status.add_css_class("dim-label");
    compare_status.set_xalign(0.0);
    compare_status.set_wrap(true);
    compare_status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    compare_status.set_visible(false);
    content.append(&compare_status);

    let apply_all = gtk::CheckButton::with_label(
        "Apply this choice to all remaining conflicts in this transfer",
    );
    content.append(&apply_all);

    let buttons = dialogs::button_row();
    let compare = util::text_button("Compare", false);
    compare.set_tooltip_text(Some("Compare the two files byte by byte"));
    if state.is_dir {
        compare.set_sensitive(false);
    } else {
        let status = compare_status.clone();
        let source = PathBuf::from(&state.source);
        let destination = PathBuf::from(&state.destination);
        compare.connect_clicked(move |_| {
            let source = source.clone();
            let destination = destination.clone();
            status.set_visible(true);
            status.set_label("Comparing files…");
            dialogs::spawn_label_task(&status, move || compare_text(source, destination));
        });
    }
    let cancel = util::text_button("Cancel Transfer", false);
    let skip = util::text_button("Skip", false);
    let rename = util::text_button("Rename", false);
    let replace = util::text_button("Replace", true);
    replace.add_css_class("destructive-action");

    let job_id = state.job_id;
    let resolved = Rc::new(Cell::new(false));
    {
        let sender = sender.clone();
        let window = window.clone();
        let apply = apply_all.clone();
        let resolved = resolved.clone();
        replace.connect_clicked(move |_| {
            resolved.set(true);
            sender.input(AppMsg::ConflictResolved {
                job_id,
                decision: ConflictDecision::Replace,
                apply_all: apply.is_active(),
            });
            window.close();
        });
    }
    for (button, decision) in [
        (&skip, ConflictDecision::Skip),
        (&rename, ConflictDecision::Rename),
        (&cancel, ConflictDecision::Cancel),
    ] {
        let sender = sender.clone();
        let window = window.clone();
        let apply = apply_all.clone();
        let resolved = resolved.clone();
        button.connect_clicked(move |_| {
            resolved.set(true);
            sender.input(AppMsg::ConflictResolved {
                job_id,
                decision,
                apply_all: apply.is_active(),
            });
            window.close();
        });
    }

    buttons.append(&compare);
    buttons.append(&cancel);
    buttons.append(&skip);
    buttons.append(&rename);
    buttons.append(&replace);
    content.append(&buttons);

    {
        let sender = sender.clone();
        window.connect_close_request(move |_| {
            // Closing the dialog with Escape or the window button is treated
            // like Cancel so the transfer job never waits forever.
            if !resolved.get() {
                resolved.set(true);
                sender.input(AppMsg::ConflictResolved {
                    job_id,
                    decision: ConflictDecision::Cancel,
                    apply_all: false,
                });
            }
            sender.input(AppMsg::ConflictDialogClosed);
            gtk::glib::Propagation::Proceed
        });
    }
    // Skip is the default so pressing Enter never overwrites by accident.
    window.set_default_widget(Some(&skip));
    window.set_child(Some(&content));
    skip.grab_focus();
    window.present();
}
