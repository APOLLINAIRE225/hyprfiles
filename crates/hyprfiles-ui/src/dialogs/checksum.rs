//! Checksum dialog: pick algorithms for the selected files.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use hyprfiles_metadata::ChecksumAlgorithm;
use relm4::ComponentSender;

/// Open the checksum dialog for the active selection.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let files = model.selected_paths();
    if files.is_empty() {
        dialogs::show_info(
            &model.window,
            "Checksum",
            "Select one or more local files to compute checksums.",
        );
        return;
    }
    let window = dialogs::base_window(&model.window, "Checksum", 520, true);
    let content = dialogs::dialog_body(10);

    let heading = gtk::Label::new(Some(&format!(
        "Compute checksums for {}",
        if files.len() == 1 {
            "1 file".to_string()
        } else {
            format!("{} files", files.len())
        }
    )));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    content.append(&heading);

    let names: Vec<String> = files
        .iter()
        .take(8)
        .map(|path| path.display().to_string())
        .collect();
    let mut listing = names.join("\n");
    if files.len() > 8 {
        listing.push_str(&format!("\n… and {} more", files.len() - 8));
    }
    let list = util::selectable_label(&listing);
    list.add_css_class("hyprfiles-preview-text");
    list.set_selectable(true);
    content.append(&list);

    let mut checks = Vec::new();
    for algorithm in ChecksumAlgorithm::ALL {
        let check = gtk::CheckButton::with_label(algorithm.label());
        check.set_active(algorithm == ChecksumAlgorithm::Sha256);
        checks.push((algorithm, check.clone()));
        content.append(&check);
    }
    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_xalign(0.0);
    content.append(&status);

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    let compute = util::text_button("Compute", true);
    {
        let sender = sender.clone();
        let window = window.clone();
        let status = status.clone();
        let checks = checks.clone();
        let files = files.clone();
        compute.connect_clicked(move |_| {
            let algorithms: Vec<ChecksumAlgorithm> = checks
                .iter()
                .filter(|(_, check)| check.is_active())
                .map(|(algorithm, _)| *algorithm)
                .collect();
            if algorithms.is_empty() {
                status.set_label("Select at least one algorithm.");
                return;
            }
            sender.input(AppMsg::ChecksumsRequested {
                files: files.clone(),
                algorithms,
            });
            window.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&compute);
    content.append(&buttons);
    window.set_default_widget(Some(&compute));
    window.set_child(Some(&content));
    compute.grab_focus();
    window.present();
}
