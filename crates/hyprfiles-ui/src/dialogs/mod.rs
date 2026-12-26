//! Dialog windows built imperatively on top of plain GTK4.

pub mod archive;
pub mod bulk_rename;
pub mod checksum;
pub mod conflict;
pub mod duplicates;
pub mod palette;
pub mod permissions;
pub mod properties;
pub mod settings;
pub mod shortcuts;

use crate::util;
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;

/// Transient dialog window attached to the main window.
pub fn base_window(
    parent: &gtk::ApplicationWindow,
    title: &str,
    width: i32,
    modal: bool,
) -> gtk::Window {
    let window = gtk::Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(modal)
        .destroy_with_parent(true)
        .resizable(true)
        .default_width(width)
        .build();
    let keys = gtk::EventControllerKey::new();
    let w = window.clone();
    keys.connect_key_pressed(move |_, keyval, _, _| {
        if keyval == gtk::gdk::Key::Escape {
            w.close();
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    window
}

/// Vertical padding container used by all dialogs.
pub fn dialog_body(spacing: i32) -> gtk::Box {
    let body = gtk::Box::new(gtk::Orientation::Vertical, spacing);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body
}

/// Right-aligned horizontal button row.
pub fn button_row() -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    row.set_margin_top(6);
    row
}

/// Cancel button that simply closes its dialog.
pub fn cancel_button(window: &gtk::Window) -> gtk::Button {
    let cancel = util::text_button("Cancel", false);
    let w = window.clone();
    cancel.connect_clicked(move |_| w.close());
    cancel
}

/// Label + control row for form-like dialogs.
pub fn form_row(label: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let text = gtk::Label::new(Some(label));
    text.set_xalign(0.0);
    text.set_width_chars(14);
    text.set_max_width_chars(14);
    text.set_valign(gtk::Align::Center);
    widget.set_hexpand(true);
    row.append(&text);
    row.append(widget);
    row
}

/// Run `work` off the main thread and show its returned text in `label`.
/// The label is only touched on the main context, and the background thread
/// holds a weak reference so closing the window never keeps it alive.
pub fn spawn_label_task<F>(label: &gtk::Label, work: F)
where
    F: FnOnce() -> String + Send + 'static,
{
    let weak: glib::SendWeakRef<gtk::Label> = label.downgrade().into();
    let ctx = glib::MainContext::default();
    let _ = std::thread::Builder::new()
        .name("hyprfiles-dialog-task".to_string())
        .spawn(move || {
            let text = work();
            ctx.invoke(move || {
                if let Some(label) = (*weak).upgrade() {
                    label.set_label(&text);
                }
            });
        });
}

/// Modal confirmation dialog. `on_accept` runs after the dialog closes.
pub fn confirm<F>(
    parent: &gtk::ApplicationWindow,
    title: &str,
    body: &str,
    accept_label: &str,
    destructive: bool,
    on_accept: F,
) where
    F: FnOnce() + 'static,
{
    let window = base_window(parent, title, 440, true);
    let content = dialog_body(12);
    let message = gtk::Label::new(Some(body));
    message.set_wrap(true);
    message.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    message.set_xalign(0.0);
    message.set_max_width_chars(54);
    content.append(&message);

    let buttons = button_row();
    let cancel = cancel_button(&window);
    let accept = util::text_button(accept_label, !destructive);
    if destructive {
        accept.add_css_class("destructive-action");
    }
    let callback = RefCell::new(Some(on_accept));
    let w = window.clone();
    accept.connect_clicked(move |_| {
        w.close();
        if let Some(callback) = callback.borrow_mut().take() {
            callback();
        }
    });
    buttons.append(&cancel);
    buttons.append(&accept);
    content.append(&buttons);
    if destructive {
        window.set_default_widget(Some(&cancel));
        cancel.grab_focus();
    } else {
        window.set_default_widget(Some(&accept));
        accept.grab_focus();
    }
    window.set_child(Some(&content));
    window.present();
}

/// Modal single-line prompt (new folder, new file, rename, ...).
pub fn prompt_text<F>(
    parent: &gtk::ApplicationWindow,
    title: &str,
    body: &str,
    initial: &str,
    accept_label: &str,
    on_accept: F,
) where
    F: FnOnce(String) + 'static,
{
    let window = base_window(parent, title, 420, true);
    let content = dialog_body(10);
    if !body.is_empty() {
        let message = gtk::Label::new(Some(body));
        message.set_wrap(true);
        message.set_xalign(0.0);
        content.append(&message);
    }
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    entry.select_region(0, -1);
    entry.grab_focus();
    content.append(&entry);

    let buttons = button_row();
    let cancel = cancel_button(&window);
    let accept = util::text_button(accept_label, true);
    let callback = RefCell::new(Some(on_accept));
    let entry_for_click = entry.clone();
    let w_for_click = window.clone();
    accept.connect_clicked(move |_| {
        let text = entry_for_click.text().to_string();
        w_for_click.close();
        if let Some(callback) = callback.borrow_mut().take() {
            callback(text);
        }
    });
    let accept_for_enter = accept.clone();
    entry.connect_activate(move |_| accept_for_enter.emit_clicked());
    buttons.append(&cancel);
    buttons.append(&accept);
    content.append(&buttons);
    window.set_default_widget(Some(&accept));
    window.set_child(Some(&content));
    window.present();
}

/// Non-modal informational window with selectable, scrollable text.
pub fn show_info(parent: &gtk::ApplicationWindow, title: &str, body: &str) {
    let window = base_window(parent, title, 560, false);
    window.set_default_height(200);
    let content = dialog_body(10);
    // Keep lines intact (no wrapping) so hashes and long paths can be copied
    // accurately; the scrolled window scrolls horizontally when needed.
    let label = util::selectable_label(body);
    label.set_wrap(false);
    label.set_xalign(0.0);
    label.set_yalign(0.0);
    label.set_valign(gtk::Align::Start);
    label.set_margin_top(4);
    label.set_margin_bottom(4);
    label.set_margin_start(4);
    label.set_margin_end(4);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(80);
    scroll.set_max_content_height(420);
    scroll.set_propagate_natural_height(true);
    scroll.set_propagate_natural_width(false);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&label));
    content.append(&scroll);
    let buttons = button_row();
    let close = util::text_button("Close", true);
    let w = window.clone();
    close.connect_clicked(move |_| w.close());
    buttons.append(&close);
    content.append(&buttons);
    window.set_child(Some(&content));
    close.grab_focus();
    window.present();
}

/// Alias for error messages; the title distinguishes the kind of problem.
pub fn show_error(parent: &gtk::ApplicationWindow, title: &str, body: &str) {
    show_info(parent, title, body);
}

/// About dialog using the standard GTK widget. When a palette-generated icon
/// is available it is used as the dialog logo so the icon matches the active
/// theme colors.
pub fn show_about(parent: &gtk::ApplicationWindow, theme_icon: Option<&std::path::Path>) {
    let about = gtk::AboutDialog::new();
    about.set_transient_for(Some(parent));
    about.set_modal(true);
    about.set_program_name(Some("HyprFiles"));
    about.set_version(Some(env!("CARGO_PKG_VERSION")));
    about.set_comments(Some(
        "A keyboard-friendly, native GTK4 file manager with dual panes, safe archives, previews and a background transfer queue.",
    ));
    let mut logo_set = false;
    if let Some(path) = theme_icon
        && let Ok(texture) = gtk::gdk::Texture::from_filename(path)
    {
        about.set_logo(Some(&texture));
        logo_set = true;
    }
    if !logo_set {
        about.set_logo_icon_name(Some("system-file-manager"));
    }
    about.set_license_type(gtk::License::Gpl30);
    about.set_website(Some("https://github.com/APOLLINAIRE225/hyprfiles"));
    about.set_website_label("HyprFiles on GitHub");
    about.present();
}
