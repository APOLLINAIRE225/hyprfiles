//! Read-only list of all keyboard shortcuts.

use crate::dialogs;
use crate::dialogs::palette::{action_label, pretty_accel};
use crate::model::AppModel;
use crate::util;
use gtk::prelude::*;

/// Show the shortcuts reference window for the current settings.
pub fn show(model: &AppModel) {
    let window = dialogs::base_window(&model.window, "Keyboard Shortcuts", 540, false);
    let content = dialogs::dialog_body(10);
    let heading = gtk::Label::new(Some("Keyboard Shortcuts"));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    content.append(&heading);
    content.append(&util::dim_label(
        "Shortcuts can be changed in the `shortcuts` table of the configuration file or cleared to disable an action. Restart HyprFiles after editing the file by hand.",
    ));

    let mut entries: Vec<(String, String)> = model
        .settings
        .shortcuts
        .iter()
        .map(|(action, accel)| {
            let label = action_label(action).to_string();
            let text = if accel.trim().is_empty() {
                "Disabled".to_string()
            } else {
                pretty_accel(accel)
            };
            (label, text)
        })
        .collect();
    entries.sort_by_key(|a| a.0.to_lowercase());

    let grid = gtk::Grid::new();
    grid.set_column_spacing(24);
    grid.set_row_spacing(5);
    for (row, (label, accel)) in entries.iter().enumerate() {
        let name = gtk::Label::new(Some(label));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        let key = gtk::Label::new(Some(accel));
        key.set_xalign(1.0);
        key.add_css_class("hyprfiles-keycap");
        grid.attach(&name, 0, row as i32, 1, 1);
        grid.attach(&key, 1, row as i32, 1, 1);
    }
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(380);
    scroll.set_max_content_height(560);
    scroll.set_propagate_natural_height(true);
    scroll.set_child(Some(&grid));
    content.append(&scroll);

    let buttons = dialogs::button_row();
    let close = util::text_button("Close", true);
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    buttons.append(&close);
    content.append(&buttons);
    window.set_default_widget(Some(&close));
    window.set_child(Some(&content));
    close.grab_focus();
    window.present();
}
