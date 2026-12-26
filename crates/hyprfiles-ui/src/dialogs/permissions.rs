//! Permission editor: rwx check boxes, octal entry and guarded recursion.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use hyprfiles_permissions::Permissions;
use relm4::ComponentSender;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Check buttons paired with a getter that reads their bit from `Permissions`.
type CheckRegistry = Rc<RefCell<Vec<(gtk::CheckButton, fn(&Permissions) -> bool)>>>;

fn bit_check(
    tip: &str,
    initial: bool,
    set: fn(&mut Permissions, bool),
    perms: &Rc<RefCell<Permissions>>,
    guard: &Rc<Cell<bool>>,
    octal: &gtk::Entry,
) -> gtk::CheckButton {
    let check = gtk::CheckButton::new();
    check.set_active(initial);
    check.set_tooltip_text(Some(tip));
    check.set_halign(gtk::Align::Center);
    let perms = perms.clone();
    let guard = guard.clone();
    let octal = octal.clone();
    check.connect_toggled(move |button| {
        let active = button.is_active();
        let mut current = perms.borrow_mut();
        set(&mut current, active);
        if !guard.get() {
            guard.set(true);
            octal.set_text(&current.octal());
            guard.set(false);
        }
    });
    check
}

/// Open the permissions dialog for a single selected file or folder.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let paths = model.selected_paths();
    if paths.len() != 1 {
        dialogs::show_info(
            &model.window,
            "Permissions",
            "Select exactly one file or folder to edit its permissions.",
        );
        return;
    }
    let path = paths[0].clone();
    let details = match hyprfiles_metadata::inspect(&path) {
        Ok(details) => details,
        Err(err) => {
            dialogs::show_error(
                &model.window,
                "Permissions",
                &format!("Could not inspect {}: {err}", path.display()),
            );
            return;
        }
    };
    if details.is_symlink {
        dialogs::show_info(
            &model.window,
            "Permissions",
            "This item is a symbolic link. Permissions of link targets are edited at the target itself, so HyprFiles does not offer to change link permissions.",
        );
        return;
    }

    let window = dialogs::base_window(&model.window, "Permissions", 560, true);
    let content = dialogs::dialog_body(10);
    let heading = gtk::Label::new(Some(&format!("Permissions — {}", details.name)));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    heading.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    content.append(&heading);
    let path_label = util::dim_label(&path.display().to_string());
    path_label.set_selectable(true);
    content.append(&path_label);
    content.append(&util::dim_label(&format!(
        "Owner: {} ({}) · Group: {} ({}) · Mode {} ({})",
        details.owner,
        details.uid,
        details.group,
        details.gid,
        details.permissions,
        Permissions::from_mode(details.mode).octal()
    )));

    let initial = Permissions::from_mode(details.mode);
    let perms = Rc::new(RefCell::new(initial));
    let guard = Rc::new(Cell::new(false));
    let octal = gtk::Entry::new();
    octal.set_text(&initial.octal());
    octal.set_width_chars(8);
    octal.set_max_length(6);
    octal.set_tooltip_text(Some("Four digit octal mode such as 0644 or 0755"));
    let registry: CheckRegistry = Rc::new(RefCell::new(Vec::new()));

    let grid = gtk::Grid::new();
    grid.set_column_spacing(18);
    grid.set_row_spacing(6);
    grid.set_halign(gtk::Align::Start);
    for (col, title) in [(1, "Read"), (2, "Write"), (3, "Execute")] {
        let label = gtk::Label::new(Some(title));
        label.add_css_class("dim-label");
        grid.attach(&label, col, 0, 1, 1);
    }
    let rows: [(&str, &str); 3] = [("Owner", "owner"), ("Group", "group"), ("Others", "other")];
    let add_bit = |row: i32,
                   col: i32,
                   action: &str,
                   set: fn(&mut Permissions, bool),
                   get: fn(&Permissions) -> bool| {
        let labels = [
            ("Read", "Allow reading"),
            ("Write", "Allow modifying"),
            ("Execute", "Allow running or entering folders"),
        ];
        let (short, tip) = labels[(col - 1) as usize];
        let tooltip = format!("{action}: {short} — {tip}");
        let check = bit_check(&tooltip, get(&initial), set, &perms, &guard, &octal);
        grid.attach(&check, col, row, 1, 1);
        registry.borrow_mut().push((check, get));
    };
    for (offset, (class, _)) in rows.iter().enumerate() {
        let row = (offset + 1) as i32;
        let class_label = gtk::Label::new(Some(class));
        class_label.set_xalign(0.0);
        grid.attach(&class_label, 0, row, 1, 1);
    }
    add_bit(1, 1, "Owner", |p, v| p.owner.read = v, |p| p.owner.read);
    add_bit(1, 2, "Owner", |p, v| p.owner.write = v, |p| p.owner.write);
    add_bit(
        1,
        3,
        "Owner",
        |p, v| p.owner.execute = v,
        |p| p.owner.execute,
    );
    add_bit(2, 1, "Group", |p, v| p.group.read = v, |p| p.group.read);
    add_bit(2, 2, "Group", |p, v| p.group.write = v, |p| p.group.write);
    add_bit(
        2,
        3,
        "Group",
        |p, v| p.group.execute = v,
        |p| p.group.execute,
    );
    add_bit(3, 1, "Others", |p, v| p.other.read = v, |p| p.other.read);
    add_bit(3, 2, "Others", |p, v| p.other.write = v, |p| p.other.write);
    add_bit(
        3,
        3,
        "Others",
        |p, v| p.other.execute = v,
        |p| p.other.execute,
    );
    content.append(&grid);

    let special_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    {
        let add_special = |label: &str,
                           tip: &str,
                           set: fn(&mut Permissions, bool),
                           get: fn(&Permissions) -> bool| {
            let check = gtk::CheckButton::with_label(label);
            check.set_active(get(&initial));
            check.set_tooltip_text(Some(tip));
            let p = perms.clone();
            let g = guard.clone();
            let o = octal.clone();
            check.connect_toggled(move |button| {
                let active = button.is_active();
                let mut current = p.borrow_mut();
                set(&mut current, active);
                if !g.get() {
                    g.set(true);
                    o.set_text(&current.octal());
                    g.set(false);
                }
            });
            registry.borrow_mut().push((check.clone(), get));
            special_row.append(&check);
        };
        add_special(
            "Setuid",
            "Run as the file owner (rarely needed)",
            |p, v| p.setuid = v,
            |p| p.setuid,
        );
        add_special(
            "Setgid",
            "Run with the file group or inherit folder group",
            |p, v| p.setgid = v,
            |p| p.setgid,
        );
        add_special(
            "Sticky",
            "Restrict deletion in shared folders (e.g. /tmp)",
            |p, v| p.sticky = v,
            |p| p.sticky,
        );
    }
    content.append(&special_row);
    content.append(&dialogs::form_row("Octal mode", &octal));

    {
        let perms = perms.clone();
        let guard = guard.clone();
        let octal = octal.clone();
        let registry = registry.clone();
        octal.connect_changed(move |entry| {
            if guard.get() {
                return;
            }
            match hyprfiles_permissions::parse_octal(&entry.text()) {
                Ok(mode) => {
                    entry.remove_css_class("error");
                    let updated = Permissions::from_mode(mode);
                    *perms.borrow_mut() = updated;
                    guard.set(true);
                    for (check, get) in registry.borrow().iter() {
                        check.set_active(get(&updated));
                    }
                    guard.set(false);
                }
                Err(_) => {
                    if entry.text().trim().is_empty() {
                        entry.remove_css_class("error");
                    } else {
                        entry.add_css_class("error");
                    }
                }
            }
        });
    }

    let recursive =
        gtk::CheckButton::with_label("Apply recursively to every item inside this folder");
    let confirm = gtk::CheckButton::with_label(
        "I understand that this changes permissions for all files and folders inside, skipping symbolic links",
    );
    confirm.set_sensitive(false);
    if details.is_dir {
        content.append(&recursive);
        content.append(&confirm);
        let confirm_clone = confirm.clone();
        recursive.connect_toggled(move |button| {
            let on = button.is_active();
            confirm_clone.set_sensitive(on);
            if !on {
                confirm_clone.set_active(false);
            }
        });
    } else {
        recursive.set_visible(false);
        confirm.set_visible(false);
    }

    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_xalign(0.0);
    status.set_wrap(true);
    content.append(&status);

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    let apply = util::text_button("Apply", true);
    {
        let sender = sender.clone();
        let window = window.clone();
        let status = status.clone();
        let octal = octal.clone();
        let recursive = recursive.clone();
        let confirm = confirm.clone();
        let path = path.clone();
        apply.connect_clicked(move |_| {
            let mode = match hyprfiles_permissions::parse_octal(&octal.text()) {
                Ok(mode) => mode,
                Err(err) => {
                    status.set_label(&format!("Invalid octal mode: {err}"));
                    return;
                }
            };
            let is_recursive = recursive.is_visible() && recursive.is_active();
            if is_recursive && !confirm.is_active() {
                status.set_label(
                    "Tick the confirmation box before changing permissions recursively.",
                );
                return;
            }
            let confirmed = !is_recursive || confirm.is_active();
            sender.input(AppMsg::ApplyPermissions {
                path: path.clone(),
                mode,
                recursive: is_recursive,
                confirmed,
            });
            window.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&apply);
    content.append(&buttons);
    window.set_default_widget(Some(&apply));
    window.set_child(Some(&content));
    cancel.grab_focus();
    window.present();
}
