//! Command palette: search and run any named application action.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use relm4::ComponentSender;
use std::cell::RefCell;
use std::rc::Rc;

/// One palette entry.
pub struct Command {
    pub action: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// Every command exposed by the palette (in display order).
pub const COMMANDS: &[Command] = &[
    Command {
        action: "win.new-tab",
        label: "New Tab",
        description: "Open the current folder in a new tab",
    },
    Command {
        action: "win.new-window",
        label: "New Window",
        description: "Open another HyprFiles window",
    },
    Command {
        action: "win.close-tab",
        label: "Close Tab",
        description: "Close the current tab",
    },
    Command {
        action: "win.new-folder",
        label: "New Folder",
        description: "Create a folder in the current directory",
    },
    Command {
        action: "win.new-file",
        label: "New File",
        description: "Create an empty file",
    },
    Command {
        action: "win.undo",
        label: "Undo",
        description: "Undo the last reversible file operation",
    },
    Command {
        action: "win.redo",
        label: "Redo",
        description: "Redo the last undone file operation",
    },
    Command {
        action: "win.open",
        label: "Open",
        description: "Open the selected items",
    },
    Command {
        action: "win.open-terminal",
        label: "Open in Terminal",
        description: "Start a terminal in the current folder",
    },
    Command {
        action: "win.open-containing",
        label: "Open Containing Folder",
        description: "Show the folder containing the selected file",
    },
    Command {
        action: "win.rename",
        label: "Rename…",
        description: "Rename the selected item",
    },
    Command {
        action: "win.bulk-rename",
        label: "Bulk Rename…",
        description: "Rename several selected items with a pattern",
    },
    Command {
        action: "win.copy",
        label: "Copy",
        description: "Copy selected items to the clipboard",
    },
    Command {
        action: "win.copy-name",
        label: "Copy Name",
        description: "Copy the selected item names",
    },
    Command {
        action: "win.copy-path",
        label: "Copy Path",
        description: "Copy the selected item paths",
    },
    Command {
        action: "win.copy-uri",
        label: "Copy URI",
        description: "Copy the selected item URIs",
    },
    Command {
        action: "win.cut",
        label: "Cut",
        description: "Cut selected items to the clipboard",
    },
    Command {
        action: "win.paste",
        label: "Paste",
        description: "Paste copied or cut items into the current folder",
    },
    Command {
        action: "win.duplicate",
        label: "Duplicate",
        description: "Duplicate the selected items in place",
    },
    Command {
        action: "win.trash",
        label: "Move to Trash",
        description: "Move selected items to the trash",
    },
    Command {
        action: "win.restore-trash",
        label: "Restore from Trash",
        description: "Restore selected items to their original folder",
    },
    Command {
        action: "win.delete",
        label: "Delete Permanently…",
        description: "Delete selected items without using the trash",
    },
    Command {
        action: "win.select-all",
        label: "Select All",
        description: "Select every visible item",
    },
    Command {
        action: "win.deselect-all",
        label: "Deselect All",
        description: "Clear the selection",
    },
    Command {
        action: "win.find",
        label: "Filter This Folder",
        description: "Filter the current folder by name",
    },
    Command {
        action: "win.search",
        label: "Search Recursively",
        description: "Search this folder and subfolders",
    },
    Command {
        action: "win.location",
        label: "Edit Location",
        description: "Type a path or URI to open",
    },
    Command {
        action: "win.refresh",
        label: "Refresh",
        description: "Reload the current folder",
    },
    Command {
        action: "win.back",
        label: "Back",
        description: "Go back in history",
    },
    Command {
        action: "win.forward",
        label: "Forward",
        description: "Go forward in history",
    },
    Command {
        action: "win.up",
        label: "Up",
        description: "Go to the parent folder",
    },
    Command {
        action: "win.home",
        label: "Home",
        description: "Go to the home folder",
    },
    Command {
        action: "win.show-hidden",
        label: "Toggle Hidden Files",
        description: "Show or hide dotfiles",
    },
    Command {
        action: "win.view-grid",
        label: "Grid View",
        description: "Large icon grid",
    },
    Command {
        action: "win.view-list",
        label: "List View",
        description: "Detailed sortable list",
    },
    Command {
        action: "win.view-compact",
        label: "Compact View",
        description: "Dense icon list",
    },
    Command {
        action: "win.view-dual",
        label: "Toggle Dual Pane",
        description: "Show two folders side by side",
    },
    Command {
        action: "win.toggle-sidebar",
        label: "Toggle Sidebar",
        description: "Show or hide the places sidebar",
    },
    Command {
        action: "win.toggle-inspector",
        label: "Toggle Inspector",
        description: "Show or hide the preview and metadata panel",
    },
    Command {
        action: "win.transfers",
        label: "Toggle Transfers",
        description: "Show or hide the transfer queue",
    },
    Command {
        action: "win.bookmark",
        label: "Bookmark This Folder",
        description: "Add the current folder to the sidebar",
    },
    Command {
        action: "win.extract-here",
        label: "Extract Here",
        description: "Extract the selected archive into this folder",
    },
    Command {
        action: "win.extract-to",
        label: "Extract To…",
        description: "Extract the selected archive to a chosen folder",
    },
    Command {
        action: "win.compress",
        label: "Compress…",
        description: "Create an archive from the selected items",
    },
    Command {
        action: "win.compare",
        label: "Compare Two Files…",
        description: "Compare two selected files byte by byte",
    },
    Command {
        action: "win.checksum",
        label: "Checksum…",
        description: "Compute SHA-256, SHA-512 or BLAKE3 checksums",
    },
    Command {
        action: "win.permissions",
        label: "Permissions…",
        description: "Edit UNIX permissions of the selected item",
    },
    Command {
        action: "win.properties",
        label: "Properties…",
        description: "Show detailed information about the selection",
    },
    Command {
        action: "win.create-symlink",
        label: "Create Link…",
        description: "Create a symbolic link next to the selected item",
    },
    Command {
        action: "win.find-duplicates",
        label: "Find Duplicates…",
        description: "Scan a folder for identical files",
    },
    Command {
        action: "win.build-index",
        label: "Build Search Index",
        description: "Rebuild the optional filename index for this folder",
    },
    Command {
        action: "win.command-palette",
        label: "Command Palette",
        description: "Search for a command",
    },
    Command {
        action: "win.settings",
        label: "Settings",
        description: "Open HyprFiles settings",
    },
    Command {
        action: "win.shortcuts",
        label: "Keyboard Shortcuts",
        description: "Show all keyboard shortcuts",
    },
    Command {
        action: "win.about",
        label: "About HyprFiles",
        description: "Version and license information",
    },
    Command {
        action: "win.quit",
        label: "Quit",
        description: "Close this window",
    },
];

/// Human readable label for a `win.*` action name.
pub fn action_label(action: &str) -> &'static str {
    COMMANDS
        .iter()
        .find(|command| command.action == action)
        .map(|command| command.label)
        .unwrap_or("Action")
}

/// Human readable key name for an accelerator token.
fn pretty_key(token: &str) -> String {
    match token {
        "Return" => "Enter".to_string(),
        "BackSpace" => "Backspace".to_string(),
        "Delete" => "Del".to_string(),
        "Escape" => "Esc".to_string(),
        "comma" => ",".to_string(),
        "question" => "?".to_string(),
        "period" => ".".to_string(),
        "space" => "Space".to_string(),
        other => other.to_string(),
    }
}

/// Convert a GTK accelerator such as `<Control><Shift>p` to `Ctrl+Shift+p`.
pub fn pretty_accel(accel: &str) -> String {
    let mut out = String::new();
    let mut rest = accel;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let token = &rest[start + 1..start + end];
        let name = match token {
            "Control" | "Primary" | "Ctrl" => "Ctrl".to_string(),
            "Shift" => "Shift".to_string(),
            "Alt" | "Mod1" => "Alt".to_string(),
            "Super" | "Mod4" => "Super".to_string(),
            other => pretty_key(other),
        };
        out.push_str(&name);
        out.push('+');
        rest = &rest[start + end + 1..];
    }
    out.push_str(&pretty_key(rest));
    out
}

/// Open the command palette.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let window = dialogs::base_window(&model.window, "Command Palette", 640, true);
    let content = dialogs::dialog_body(8);

    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some("Type a command or action name…"));
    entry.set_search_delay(60);
    content.append(&entry);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.add_css_class("hyprfiles-palette-list");
    let rows: Rc<RefCell<Vec<(gtk::ListBoxRow, String)>>> = Rc::new(RefCell::new(Vec::new()));
    for command in COMMANDS {
        let row = gtk::ListBoxRow::new();
        row.set_widget_name(command.action);
        row.set_activatable(true);
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row_box.set_margin_top(6);
        row_box.set_margin_bottom(6);
        row_box.set_margin_start(8);
        row_box.set_margin_end(8);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 1);
        text.set_hexpand(true);
        let title = gtk::Label::new(Some(command.label));
        title.set_xalign(0.0);
        title.add_css_class("heading");
        let description = gtk::Label::new(Some(command.description));
        description.set_xalign(0.0);
        description.add_css_class("dim-label");
        description.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.append(&title);
        text.append(&description);
        row_box.append(&text);
        let accel = model
            .settings
            .shortcuts
            .get(command.action)
            .map(|a| pretty_accel(a))
            .unwrap_or_default();
        if !accel.is_empty() {
            let accel_label = gtk::Label::new(Some(&accel));
            accel_label.add_css_class("dim-label");
            row_box.append(&accel_label);
        }
        row.set_child(Some(&row_box));
        let haystack = format!(
            "{} {} {}",
            command.action, command.label, command.description
        )
        .to_lowercase();
        rows.borrow_mut().push((row.clone(), haystack));
        list.append(&row);
    }
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(320);
    scroll.set_max_content_height(320);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&list));
    content.append(&scroll);

    let empty = util::dim_label("No command matches that search.");
    empty.set_halign(gtk::Align::Center);
    empty.set_visible(false);
    content.append(&empty);

    {
        let sender = sender.clone();
        let row_window = window.clone();
        list.connect_row_activated(move |_, row| {
            let action = row.widget_name().to_string();
            row_window.close();
            sender.input(AppMsg::RunAction(action));
        });
        let stop_window = window.clone();
        entry.connect_stop_search(move |_| stop_window.close());
    }
    {
        let rows = rows.clone();
        let empty = empty.clone();
        entry.connect_search_changed(move |entry| {
            let query = entry.text().trim().to_lowercase();
            let mut visible_any = false;
            for (row, haystack) in rows.borrow().iter() {
                let show = query.is_empty() || haystack.contains(&query);
                row.set_visible(show);
                visible_any |= show;
            }
            empty.set_visible(!visible_any);
        });
    }
    {
        let rows = rows.clone();
        let sender = sender.clone();
        let window = window.clone();
        entry.connect_activate(move |_| {
            let first = rows
                .borrow()
                .iter()
                .find(|(row, _)| row.is_visible())
                .map(|(row, _)| row.widget_name().to_string());
            if let Some(action) = first {
                window.close();
                sender.input(AppMsg::RunAction(action));
            }
        });
    }

    let hint = util::dim_label("Enter runs the highlighted command · Esc closes");
    hint.set_margin_top(2);
    content.append(&hint);
    window.set_default_widget(Some(&entry));
    window.set_child(Some(&content));
    window.present();
    entry.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_accel_formats_common_shortcuts() {
        assert_eq!(pretty_accel("<Control><Shift>p"), "Ctrl+Shift+p");
        assert_eq!(pretty_accel("<Alt>Home"), "Alt+Home");
        assert_eq!(pretty_accel("<Control>comma"), "Ctrl+,");
        assert_eq!(pretty_accel("F2"), "F2");
        assert_eq!(pretty_accel("<Super>Return"), "Super+Enter");
    }

    #[test]
    fn every_palette_and_extra_action_has_a_label() {
        for command in COMMANDS {
            assert!(command.action.starts_with("win."));
            assert_eq!(action_label(command.action), command.label);
        }
        for extra in crate::actions::EXTRA_ACTIONS {
            assert_ne!(
                action_label(extra),
                "Action",
                "extra action {extra} needs a palette label"
            );
        }
    }

    #[test]
    fn palette_has_no_duplicate_actions() {
        let mut seen = std::collections::HashSet::new();
        for command in COMMANDS {
            assert!(
                seen.insert(command.action),
                "duplicate palette action {}",
                command.action
            );
        }
    }
}
