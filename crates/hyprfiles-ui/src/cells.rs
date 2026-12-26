//! Cell widgets, context menus and per-cell gestures for the file views.

use crate::model::{AppModel, AppMsg, PaneId};
use crate::thumbs::ThumbnailService;
use crate::{icons, util};
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use hyprfiles_core::FileEntry;
use relm4::ComponentSender;

/// Everything a cell needs to render and to talk back to the model.
#[derive(Clone)]
pub struct ViewCtx {
    pub sender: ComponentSender<AppModel>,
    pub pane: PaneId,
    pub store: gtk::gio::ListStore,
    pub selection: gtk::MultiSelection,
    pub thumbs: Option<ThumbnailService>,
    pub icon_size: i32,
    pub compact: bool,
    pub show_permissions: bool,
}

/// Build the context menu shared by all file cells.
pub fn context_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let open = gio::Menu::new();
    open.append(Some("Open"), Some("win.open"));
    open.append(Some("Open in Terminal"), Some("win.open-terminal"));
    open.append(Some("Open Containing Folder"), Some("win.open-containing"));
    menu.append_section(None, &open);

    let edit = gio::Menu::new();
    edit.append(Some("Cut"), Some("win.cut"));
    edit.append(Some("Copy"), Some("win.copy"));
    edit.append(Some("Paste"), Some("win.paste"));
    edit.append(Some("Duplicate"), Some("win.duplicate"));
    edit.append(Some("Rename…"), Some("win.rename"));
    edit.append(Some("Bulk Rename…"), Some("win.bulk-rename"));
    menu.append_section(None, &edit);

    let remove = gio::Menu::new();
    remove.append(Some("Restore from Trash"), Some("win.restore-trash"));
    remove.append(Some("Move to Trash"), Some("win.trash"));
    remove.append(Some("Delete Permanently…"), Some("win.delete"));
    menu.append_section(None, &remove);

    let names = gio::Menu::new();
    names.append(Some("Copy Name"), Some("win.copy-name"));
    names.append(Some("Copy Path"), Some("win.copy-path"));
    names.append(Some("Copy URI"), Some("win.copy-uri"));
    names.append(Some("Create Link…"), Some("win.create-symlink"));
    menu.append_section(None, &names);

    let archives = gio::Menu::new();
    archives.append(Some("Extract Here"), Some("win.extract-here"));
    archives.append(Some("Extract To…"), Some("win.extract-to"));
    archives.append(Some("Compress…"), Some("win.compress"));
    menu.append_section(None, &archives);

    let info = gio::Menu::new();
    info.append(Some("Compare Two Files"), Some("win.compare"));
    info.append(Some("Checksum…"), Some("win.checksum"));
    info.append(Some("Permissions…"), Some("win.permissions"));
    info.append(Some("Properties…"), Some("win.properties"));
    menu.append_section(None, &info);
    menu
}

fn find_index(store: &gtk::gio::ListStore, uri: &str) -> Option<u32> {
    for position in 0..store.n_items() {
        let Some(item) = store
            .item(position)
            .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
        else {
            continue;
        };
        let matches = item
            .try_borrow::<FileEntry>()
            .map(|entry| entry.location.uri() == uri)
            .unwrap_or(false);
        if matches {
            return Some(position);
        }
    }
    None
}

fn list_item_entry(list_item: &gtk::ListItem) -> Option<FileEntry> {
    let item = list_item.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    item.try_borrow::<FileEntry>()
        .ok()
        .map(|entry| entry.clone())
}

/// Add the context-menu gesture and folder drop target to a cell root.
/// The captured `ListItem` always reflects the entry currently bound to the cell.
pub fn attach_cell_controllers(
    root: &impl IsA<gtk::Widget>,
    list_item: &gtk::ListItem,
    ctx: &ViewCtx,
) {
    // ---- Right click: select the clicked entry, then show the context menu ----
    let popover = gtk::PopoverMenu::from_model(Some(&context_menu()));
    popover.set_parent(root);
    popover.set_has_arrow(true);
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    let li = list_item.clone();
    let store = ctx.store.clone();
    let selection = ctx.selection.clone();
    let sender = ctx.sender.clone();
    let pane = ctx.pane;
    let popover_ref = popover.clone();
    gesture.connect_pressed(move |_, n_press, x, y| {
        if n_press != 1 {
            return;
        }
        let Some(entry) = list_item_entry(&li) else {
            return;
        };
        if let Some(position) = find_index(&store, entry.location.uri()) {
            let already_only = selection.selection().size() == 1 && selection.is_selected(position);
            if !already_only {
                selection.select_item(position, true);
            }
        }
        sender.input(AppMsg::SetActivePane(pane));
        sender.input(AppMsg::SelectionChanged {
            pane,
            locations: vec![entry.location.clone()],
        });
        // The popover parent is the cell root, so gesture coordinates map directly.
        popover_ref.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover_ref.popup();
    });
    root.add_controller(gesture);

    // ---- Dropping files onto a folder row/cell ----
    let drop = gtk::DropTarget::new(
        gtk::gdk::FileList::static_type(),
        gtk::gdk::DragAction::COPY | gtk::gdk::DragAction::MOVE,
    );
    let li_accept = list_item.clone();
    drop.connect_accept(move |_, _| {
        list_item_entry(&li_accept)
            .map(|entry| entry.is_dir)
            .unwrap_or(false)
    });
    let li_drop = list_item.clone();
    let sender = ctx.sender.clone();
    drop.connect_drop(move |target, value, _x, _y| {
        let Some(target_location) = list_item_entry(&li_drop)
            .filter(|e| e.is_dir)
            .map(|e| e.location)
        else {
            return false;
        };
        let Some(uris) = util::dropped_uris(value) else {
            return false;
        };
        let actions = target
            .current_drop()
            .map(|d| d.actions())
            .unwrap_or(gtk::gdk::DragAction::COPY);
        let copy_only = !actions.contains(gtk::gdk::DragAction::MOVE);
        sender.input(AppMsg::DropUris {
            uris,
            target: target_location,
            action_copy_only: copy_only,
        });
        true
    });
    root.add_controller(drop);
}

// ---- Grid / compact cells ----

pub fn make_grid_cell(ctx: &ViewCtx, list_item: &gtk::ListItem) -> gtk::Widget {
    let stack = gtk::Stack::new();
    let stack_size = if ctx.compact { 20 } else { ctx.icon_size };
    stack.set_size_request(stack_size, stack_size);
    stack.set_halign(gtk::Align::Center);
    stack.set_vhomogeneous(false);
    let icon = gtk::Image::from_icon_name("text-x-generic");
    icon.set_pixel_size(if ctx.compact {
        16
    } else {
        (ctx.icon_size as f32 * 0.72) as i32
    });
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_can_shrink(true);
    stack.add_named(&icon, Some("icon"));
    stack.add_named(&picture, Some("thumb"));
    stack.set_visible_child_name("icon");

    let label = gtk::Label::new(None);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if ctx.compact {
        label.set_xalign(0.0);
        label.set_hexpand(true);
    } else {
        label.set_justify(gtk::Justification::Center);
        label.set_max_width_chars((ctx.icon_size / 4).clamp(10, 28));
        label.set_halign(gtk::Align::Center);
    }

    let root = gtk::Box::new(
        if ctx.compact {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        },
        if ctx.compact { 8 } else { 6 },
    );
    root.add_css_class("hyprfiles-cell");
    root.set_margin_top(4);
    root.set_margin_bottom(4);
    root.set_margin_start(6);
    root.set_margin_end(6);
    if !ctx.compact {
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);
        root.set_size_request(ctx.icon_size.max(112), -1);
    }
    root.append(&stack);
    root.append(&label);

    attach_cell_controllers(&root, list_item, ctx);
    list_item.set_child(Some(&root));
    list_item.set_activatable(true);
    root.upcast()
}

pub fn bind_grid_cell(list_item: &gtk::ListItem, ctx: &ViewCtx) {
    let Some(root) = list_item.child() else {
        return;
    };
    let Some(entry) = list_item_entry(list_item) else {
        return;
    };
    let Some(stack) = root
        .first_child()
        .and_then(|w| w.downcast::<gtk::Stack>().ok())
    else {
        return;
    };
    let Some(label) = stack
        .next_sibling()
        .and_then(|w| w.downcast::<gtk::Label>().ok())
    else {
        return;
    };
    let Some(icon) = stack
        .child_by_name("icon")
        .and_then(|w| w.downcast::<gtk::Image>().ok())
    else {
        return;
    };
    let Some(picture) = stack
        .child_by_name("thumb")
        .and_then(|w| w.downcast::<gtk::Picture>().ok())
    else {
        return;
    };

    label.set_label(&entry.name);
    let icon_name = icons::entry_icon(&entry);
    icon.set_icon_name(Some(&icon_name));
    icon.set_pixel_size(if ctx.compact {
        16
    } else {
        (ctx.icon_size as f32 * 0.72) as i32
    });

    let mut tooltip = format!(
        "{}\n{}\n{}",
        entry.name,
        entry.type_label(),
        entry.location.display_path()
    );
    if let Some(target) = &entry.symlink_target {
        tooltip.push_str(&format!("\nLink to: {target}"));
    }
    root.set_tooltip_text(Some(&tooltip));

    picture.set_filename(None::<&std::path::Path>);
    let mut thumb_path: Option<std::path::PathBuf> = None;
    if !ctx.compact
        && let Some(thumbs) = &ctx.thumbs
    {
        thumb_path = thumb_for(thumbs, &entry);
    }
    if let Some(path) = thumb_path {
        picture.set_filename(Some(&path));
        stack.set_visible_child_name("thumb");
    } else {
        stack.set_visible_child_name("icon");
    }
}

/// Look up or lazily request the thumbnail for an entry.
fn thumb_for(thumbs: &ThumbnailService, entry: &FileEntry) -> Option<std::path::PathBuf> {
    if !icons::is_thumbnailable(entry) {
        return None;
    }
    let (key, _target, _source) = thumbs.key_and_path(entry)?;
    match thumbs.status(&key) {
        Some(crate::model::ThumbEntry::Ready(path)) => Some(path),
        Some(crate::model::ThumbEntry::Failed) => None,
        Some(crate::model::ThumbEntry::Pending) => None,
        None => thumbs.request(entry, entry.location.uri()),
    }
}

// ---- Column view cells ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextColumn {
    Type,
    Size,
    Modified,
    Permissions,
}

/// Name cell (with a small icon) for the list view.
pub fn make_name_cell(ctx: &ViewCtx, list_item: &gtk::ListItem) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    root.set_margin_start(4);
    root.set_margin_end(4);
    root.set_margin_top(3);
    root.set_margin_bottom(3);
    let icon = gtk::Image::from_icon_name("text-x-generic");
    icon.set_pixel_size(16);
    let label = gtk::Label::new(None);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    root.append(&icon);
    root.append(&label);
    attach_cell_controllers(&root, list_item, ctx);
    list_item.set_child(Some(&root));
    list_item.set_activatable(true);
    root.upcast()
}

pub fn bind_name_cell(list_item: &gtk::ListItem) {
    let Some(root) = list_item.child() else {
        return;
    };
    let Some(entry) = list_item_entry(list_item) else {
        return;
    };
    let Some(icon) = root
        .first_child()
        .and_then(|w| w.downcast::<gtk::Image>().ok())
    else {
        return;
    };
    let Some(label) = icon
        .next_sibling()
        .and_then(|w| w.downcast::<gtk::Label>().ok())
    else {
        return;
    };
    let icon_name = icons::entry_icon(&entry);
    icon.set_icon_name(Some(&icon_name));
    label.set_label(&entry.name);
    let mut tooltip = format!(
        "{}\n{}\n{}",
        entry.name,
        entry.type_label(),
        entry.location.display_path()
    );
    if let Some(target) = &entry.symlink_target {
        tooltip.push_str(&format!("\nLink to: {target}"));
    }
    root.set_tooltip_text(Some(&tooltip));
}

/// Text-only cell for Type/Size/Modified/Permissions columns.
pub fn make_text_cell(ctx: &ViewCtx, list_item: &gtk::ListItem, column: TextColumn) -> gtk::Widget {
    let label = gtk::Label::new(None);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if column == TextColumn::Size {
        label.set_xalign(1.0);
    } else {
        label.set_xalign(0.0);
    }
    label.set_hexpand(true);
    label.set_valign(gtk::Align::Center);
    label.set_margin_start(6);
    label.set_margin_end(6);
    label.set_margin_top(4);
    label.set_margin_bottom(4);
    label.add_css_class("hyprfiles-column-text");
    attach_cell_controllers(&label, list_item, ctx);
    list_item.set_activatable(true);
    list_item.set_child(Some(&label));
    label.upcast()
}

pub fn bind_text_cell(list_item: &gtk::ListItem, column: TextColumn) {
    let Some(label) = list_item
        .child()
        .and_then(|w| w.downcast::<gtk::Label>().ok())
    else {
        return;
    };
    let Some(entry) = list_item_entry(list_item) else {
        return;
    };
    let text = match column {
        TextColumn::Type => entry.type_label(),
        TextColumn::Size => util::size_text(&entry),
        TextColumn::Modified => util::format_time(entry.modified),
        TextColumn::Permissions => util::mode_text(&entry),
    };
    label.set_label(&text);
    label.set_tooltip_text(Some(&text));
}
