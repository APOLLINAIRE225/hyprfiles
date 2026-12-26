//! Sidebar: places, bookmarks and removable devices.

use crate::icons;
use crate::model::{AppModel, AppMsg, DeviceOp};
use crate::util;
use crate::widgets::AppWidgets;
use gtk::prelude::*;
use relm4::ComponentSender;

fn section_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.add_css_class("dim-label");
    label.set_xalign(0.0);
    label.set_margin_start(12);
    label.set_margin_end(8);
    label.set_margin_top(10);
    label.set_margin_bottom(4);
    label
}

fn nav_button(
    icon: &str,
    label: &str,
    tooltip: &str,
    active: bool,
    sender: &ComponentSender<AppModel>,
    location: hyprfiles_core::Location,
) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("hyprfiles-sidebar-row");
    if active {
        button.add_css_class("active-place");
    }
    button.set_tooltip_text(Some(tooltip));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_margin_start(6);
    row.set_margin_end(6);
    row.set_margin_top(5);
    row.set_margin_bottom(5);
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(16);
    let text = gtk::Label::new(Some(label));
    text.set_xalign(0.0);
    text.set_hexpand(true);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    row.append(&image);
    row.append(&text);
    button.set_child(Some(&row));
    let s = sender.clone();
    button.connect_clicked(move |_| s.input(AppMsg::OpenLocation(location.clone())));
    button
}

fn small_action(
    label: &str,
    tooltip: &str,
    id: String,
    action: DeviceOp,
    sender: &ComponentSender<AppModel>,
) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("flat");
    button.add_css_class("hyprfiles-small-button");
    button.set_tooltip_text(Some(tooltip));
    let s = sender.clone();
    button.connect_clicked(move |_| {
        s.input(AppMsg::DeviceAction {
            id: id.clone(),
            action,
        })
    });
    button
}

/// Rebuild sidebar rows when the model's sidebar revision changes.
pub fn sync(model: &AppModel, widgets: &AppWidgets, sender: &ComponentSender<AppModel>) {
    if widgets.sidebar_rev.get() == model.sidebar_rev {
        return;
    }
    widgets.sidebar_rev.set(model.sidebar_rev);
    while let Some(child) = widgets.sidebar_rows.first_child() {
        widgets.sidebar_rows.remove(&child);
    }
    let active = model.location();

    widgets.sidebar_rows.append(&section_label("Places"));
    for place in hyprfiles_navigation::standard_places() {
        let preferred = if place.kind == hyprfiles_navigation::PlaceKind::Trash && active.is_trash()
        {
            "user-trash-full"
        } else {
            place.icon_name
        };
        let icon = icons::resolve_icon(preferred, &[place.icon_name, "folder"]);
        let is_active = place.location == active;
        let button = nav_button(
            &icon,
            &place.label,
            &place.location.display_path(),
            is_active,
            sender,
            place.location,
        );
        widgets.sidebar_rows.append(&button);
    }

    if !model.settings.bookmarks.is_empty() {
        widgets.sidebar_rows.append(&section_label("Bookmarks"));
        for (index, bookmark) in model.settings.bookmarks.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            let bookmark_icon = icons::resolve_icon("user-bookmarks", &["folder"]);
            let button = nav_button(
                &bookmark_icon,
                &bookmark.name,
                &bookmark.location.display_path(),
                bookmark.location == active,
                sender,
                bookmark.location.clone(),
            );
            button.set_hexpand(true);
            let remove = util::icon_button("window-close-symbolic", "Remove bookmark");
            remove.add_css_class("hyprfiles-small-button");
            let s = sender.clone();
            remove.connect_clicked(move |_| s.input(AppMsg::RemoveBookmark(index)));
            row.append(&button);
            row.append(&remove);
            widgets.sidebar_rows.append(&row);
        }
    }

    if !model.devices.is_empty() {
        widgets.sidebar_rows.append(&section_label("Devices"));
        for device in &model.devices {
            let icon = icons::device_icon(device);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            let main = gtk::Button::new();
            main.add_css_class("flat");
            main.add_css_class("hyprfiles-sidebar-row");
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            content.set_margin_start(6);
            content.set_margin_end(6);
            content.set_margin_top(5);
            content.set_margin_bottom(5);
            let image = gtk::Image::from_icon_name(&icon);
            image.set_pixel_size(16);
            let label = gtk::Label::new(Some(&device.name));
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_hexpand(true);
            content.append(&image);
            content.append(&label);
            main.set_child(Some(&content));
            let s = sender.clone();
            let id = device.id.clone();
            let open_uri = device.open_uri().map(str::to_string);
            let mounted = device.is_mounted;
            let can_mount = device.can_mount;
            if mounted {
                let uri = open_uri.clone().unwrap_or_default();
                main.set_tooltip_text(Some(if uri.is_empty() {
                    &device.name
                } else {
                    uri.as_str()
                }));
                main.connect_clicked(move |_| {
                    if let Ok(location) = hyprfiles_core::Location::parse(&uri) {
                        s.input(AppMsg::OpenLocation(location));
                    }
                });
            } else if can_mount {
                main.set_tooltip_text(Some("Mount this volume"));
                main.connect_clicked(move |_| {
                    s.input(AppMsg::DeviceAction {
                        id: id.clone(),
                        action: DeviceOp::Mount,
                    })
                });
            } else {
                main.set_tooltip_text(Some(&device.name));
                main.set_sensitive(false);
            }
            row.append(&main);
            if device.can_mount && !device.is_mounted {
                row.append(&small_action(
                    "Mount",
                    "Mount this volume",
                    device.id.clone(),
                    DeviceOp::Mount,
                    sender,
                ));
            }
            if device.is_mounted && device.can_unmount {
                row.append(&small_action(
                    "Unmount",
                    "Unmount this volume",
                    device.id.clone(),
                    DeviceOp::Unmount,
                    sender,
                ));
            }
            if device.can_eject {
                row.append(&small_action(
                    "Eject",
                    "Eject this device",
                    device.id.clone(),
                    DeviceOp::Eject,
                    sender,
                ));
            }
            widgets.sidebar_rows.append(&row);
        }
    }
}
