//! Settings editor built from the validated `Settings` schema.

use crate::dialogs;
use crate::model::{AppModel, AppMsg};
use crate::util;
use gtk::prelude::*;
use hyprfiles_core::ViewKind;
use hyprfiles_settings::Bookmark;
use relm4::ComponentSender;
use std::cell::RefCell;
use std::rc::Rc;

fn section(title: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(title));
    label.add_css_class("heading");
    label.add_css_class("dim-label");
    label.set_xalign(0.0);
    label.set_margin_top(14);
    label
}

fn check(label: &str, active: bool, tip: &str) -> gtk::CheckButton {
    let button = gtk::CheckButton::with_label(label);
    button.set_active(active);
    button.set_tooltip_text(Some(tip));
    button
}

fn refresh_bookmarks(container: &gtk::Box, bookmarks: &Rc<RefCell<Vec<Bookmark>>>) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    if bookmarks.borrow().is_empty() {
        container.append(&util::dim_label("No bookmarks yet."));
        return;
    }
    let total = bookmarks.borrow().len();
    for index in 0..total {
        let bookmark = bookmarks.borrow()[index].clone();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let label = gtk::Label::new(Some(&format!(
            "{} — {}",
            bookmark.name,
            bookmark.location.display_path()
        )));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let remove = util::icon_button("window-close-symbolic", "Remove bookmark");
        let b = bookmarks.clone();
        let c = container.clone();
        remove.connect_clicked(move |_| {
            {
                let mut list = b.borrow_mut();
                if index < list.len() {
                    list.remove(index);
                }
            }
            refresh_bookmarks(&c, &b);
        });
        row.append(&label);
        row.append(&remove);
        container.append(&row);
    }
}

/// Open the settings window.
pub fn show(model: &AppModel, sender: &ComponentSender<AppModel>) {
    let window = dialogs::base_window(&model.window, "HyprFiles Settings", 620, true);
    let content = dialogs::dialog_body(8);
    let heading = gtk::Label::new(Some("Settings"));
    heading.add_css_class("title-3");
    heading.set_xalign(0.0);
    content.append(&heading);
    let config_path = util::dim_label(&format!(
        "Configuration file: {}",
        model.settings_path.display()
    ));
    config_path.set_selectable(true);
    content.append(&config_path);
    if model.settings_read_only {
        content.append(&util::dim_label(
            "This file is read-only (it may come from a newer version of HyprFiles). Changes apply to this session but will not be saved.",
        ));
    }
    if model.settings.general.show_inspector {
        // no-op: inspector visibility is a session toggle, still shown below
    }

    let form = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let general = &model.settings.general;
    let defaults = hyprfiles_settings::Settings::default();

    form.append(&section("General"));
    let view = gtk::DropDown::from_strings(&["Grid", "List", "Compact"]);
    view.set_selected(match general.default_view {
        ViewKind::Grid => 0,
        ViewKind::List => 1,
        ViewKind::Compact => 2,
    });
    form.append(&dialogs::form_row("Default view", &view));
    let icon_size = gtk::SpinButton::with_range(32.0, 160.0, 8.0);
    icon_size.set_value(general.icon_size as f64);
    icon_size.set_numeric(true);
    form.append(&dialogs::form_row("Icon size (px)", &icon_size));
    let terminal = gtk::Entry::new();
    terminal.set_text(&general.terminal);
    terminal.set_placeholder_text(Some(
        "Auto-detect, or a terminal program name / absolute path",
    ));
    terminal.set_hexpand(true);
    form.append(&dialogs::form_row("Terminal", &terminal));
    let show_hidden = check(
        "Show hidden files by default",
        general.show_hidden,
        "New tabs start with dotfiles visible",
    );
    let show_sidebar = check(
        "Show sidebar",
        general.show_sidebar,
        "Show places, bookmarks and devices on the left",
    );
    let show_inspector = check(
        "Show inspector",
        general.show_inspector,
        "Open the preview and metadata panel on the right",
    );
    let folders_first = check(
        "Keep folders before files when sorting",
        general.folders_first,
        "Folders group first unless disabled",
    );
    let confirm_trash = check(
        "Ask before moving items to Trash",
        general.confirm_trash,
        "Moving to trash is normally reversible",
    );
    let confirm_delete = check(
        "Ask before deleting permanently",
        general.confirm_delete,
        "Permanent deletion cannot be undone",
    );
    let show_permissions = check(
        "Show permissions column in list view",
        general.show_permissions,
        "Adds a Permissions column to list view",
    );
    let thumbnails = check(
        "Generate image and video thumbnails",
        general.thumbnails,
        "Image thumbnails and video frames are cached under the user cache directory (videos use ffmpeg)",
    );
    for widget in [
        &show_hidden,
        &show_sidebar,
        &show_inspector,
        &folders_first,
        &confirm_trash,
        &confirm_delete,
        &show_permissions,
        &thumbnails,
    ] {
        form.append(widget);
    }

    form.append(&section("Search"));
    let search = &model.settings.search;
    let recursive = check(
        "Search subfolders by default",
        search.recursive,
        "Recursive search when enabled in the search bar",
    );
    let search_hidden = check(
        "Include hidden files in searches",
        search.include_hidden,
        "Recursive search visits dotfiles and folders",
    );
    let case_sensitive = check(
        "Case sensitive search",
        search.case_sensitive,
        "Match letter case exactly",
    );
    let use_regex = check(
        "Treat query as a regular expression",
        search.use_regex,
        "Advanced regular expression search",
    );
    let use_index = check(
        "Use the optional search index",
        search.use_index,
        "Faster repeated searches using the cache built by Build Search Index",
    );
    for widget in [
        &recursive,
        &search_hidden,
        &case_sensitive,
        &use_regex,
        &use_index,
    ] {
        form.append(widget);
    }

    form.append(&section("Transfers"));
    let max_concurrent = gtk::SpinButton::with_range(1.0, 8.0, 1.0);
    max_concurrent.set_value(model.settings.transfers.max_concurrent as f64);
    max_concurrent.set_numeric(true);
    form.append(&dialogs::form_row("Simultaneous jobs", &max_concurrent));
    let keep_history = check(
        "Keep transfer history",
        model.settings.transfers.keep_history,
        "Retain finished jobs for the session",
    );

    form.append(&section("Preview"));
    let preview_enabled = check(
        "Enable the inspector preview",
        model.settings.preview.enabled,
        "Read-only previews; files are never executed",
    );
    let max_text_kb = gtk::SpinButton::with_range(4.0, 8192.0, 64.0);
    max_text_kb.set_value((model.settings.preview.max_text_bytes / 1024).max(4) as f64);
    max_text_kb.set_numeric(true);
    form.append(&preview_enabled);
    form.append(&dialogs::form_row("Max text preview (KiB)", &max_text_kb));

    form.append(&section("Search Index"));
    let index_enabled = check(
        "Enable indexed search",
        model.settings.index.enabled,
        "Optional rebuildable filename index; never required for searching",
    );
    let index_max = gtk::SpinButton::with_range(1_000.0, 5_000_000.0, 10_000.0);
    index_max.set_value(model.settings.index.max_entries as f64);
    index_max.set_numeric(true);
    let excluded = gtk::Entry::new();
    excluded.set_text(&model.settings.index.excluded_dirs.join(", "));
    excluded.set_tooltip_text(Some(
        "Comma separated directory paths skipped while indexing",
    ));
    excluded.set_hexpand(true);
    form.append(&index_enabled);
    form.append(&dialogs::form_row("Maximum entries", &index_max));
    form.append(&dialogs::form_row("Excluded folders", &excluded));

    form.append(&section("Bookmarks"));
    let bookmarks: Rc<RefCell<Vec<Bookmark>>> =
        Rc::new(RefCell::new(model.settings.bookmarks.clone()));
    let bookmarks_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    refresh_bookmarks(&bookmarks_box, &bookmarks);
    form.append(&bookmarks_box);
    let add_bookmark = util::text_button("Bookmark Current Folder", false);
    {
        let bookmarks = bookmarks.clone();
        let bookmarks_box = bookmarks_box.clone();
        let location = model.location();
        add_bookmark.connect_clicked(move |_| {
            let mut list = bookmarks.borrow_mut();
            if !list.iter().any(|b| b.location == location) {
                list.push(Bookmark {
                    name: location.display_name(),
                    location: location.clone(),
                });
            }
            drop(list);
            refresh_bookmarks(&bookmarks_box, &bookmarks);
        });
    }
    form.append(&add_bookmark);

    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(420);
    scroll.set_max_content_height(600);
    scroll.set_propagate_natural_height(true);
    scroll.set_child(Some(&form));
    content.append(&scroll);

    let buttons = dialogs::button_row();
    let cancel = dialogs::cancel_button(&window);
    let save = util::text_button("Save", true);
    {
        let sender = sender.clone();
        let window = window.clone();
        let base = model.settings.clone();
        let _ = &defaults;
        save.connect_clicked(move |_| {
            let mut updated = base.clone();
            updated.general.default_view = match view.selected() {
                1 => ViewKind::List,
                2 => ViewKind::Compact,
                _ => ViewKind::Grid,
            };
            updated.general.icon_size = icon_size.value().round().max(32.0) as u32;
            updated.general.terminal = terminal.text().trim().to_string();
            updated.general.show_hidden = show_hidden.is_active();
            updated.general.show_sidebar = show_sidebar.is_active();
            updated.general.show_inspector = show_inspector.is_active();
            updated.general.folders_first = folders_first.is_active();
            updated.general.confirm_trash = confirm_trash.is_active();
            updated.general.confirm_delete = confirm_delete.is_active();
            updated.general.show_permissions = show_permissions.is_active();
            updated.general.thumbnails = thumbnails.is_active();
            updated.search.recursive = recursive.is_active();
            updated.search.include_hidden = search_hidden.is_active();
            updated.search.case_sensitive = case_sensitive.is_active();
            updated.search.use_regex = use_regex.is_active();
            updated.search.use_index = use_index.is_active();
            updated.transfers.max_concurrent =
                max_concurrent.value().round().clamp(1.0, 8.0) as usize;
            updated.transfers.keep_history = keep_history.is_active();
            updated.preview.enabled = preview_enabled.is_active();
            updated.preview.max_text_bytes =
                (max_text_kb.value().round() * 1024.0).max(4096.0) as u64;
            updated.index.enabled = index_enabled.is_active();
            updated.index.max_entries = index_max.value().round().max(1000.0) as usize;
            updated.index.excluded_dirs = excluded
                .text()
                .split(',')
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect();
            updated.bookmarks = bookmarks.borrow().clone();
            updated.validate();
            window.close();
            sender.input(AppMsg::SettingsChanged(Box::new(updated)));
        });
    }
    buttons.append(&cancel);
    buttons.append(&save);
    content.append(&buttons);
    window.set_default_widget(Some(&save));
    window.set_child(Some(&content));
    window.present();
}
