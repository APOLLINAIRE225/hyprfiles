//! Builds virtualized GTK4 views (grid, compact, list) on top of a shared
//! `ListStore` + `MultiSelection` owned by the pane widget layer.

use crate::cells::{self, TextColumn, ViewCtx};
use crate::model::AppMsg;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use hyprfiles_core::{SortKey, ViewKind};

/// Build a view for `kind` using the shared store/selection in `ctx`.
pub fn build_view(kind: ViewKind, ctx: &ViewCtx) -> gtk::Widget {
    let view: gtk::Widget = match kind {
        ViewKind::Grid => make_grid(ctx, false).upcast(),
        ViewKind::Compact => make_grid(ctx, true).upcast(),
        ViewKind::List => make_columns(ctx),
    };
    attach_drag_source(&view, ctx);
    view
}

fn make_grid(ctx: &ViewCtx, compact: bool) -> gtk::GridView {
    let factory = gtk::SignalListItemFactory::new();
    let setup_ctx = ctx.clone();
    factory.connect_setup(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        cells::make_grid_cell(&setup_ctx, list_item);
    });
    let bind_ctx = ctx.clone();
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        cells::bind_grid_cell(list_item, &bind_ctx);
    });
    let view = gtk::GridView::new(Some(ctx.selection.clone()), Some(factory));
    view.add_css_class("hyprfiles-view");
    view.add_css_class(if compact {
        "hyprfiles-compact"
    } else {
        "hyprfiles-grid"
    });
    view.set_min_columns(if compact { 2 } else { 1 });
    view.set_max_columns(if compact { 8 } else { 24 });
    view.set_single_click_activate(false);
    view.set_tab_behavior(gtk::ListTabBehavior::Cell);
    let sender = ctx.sender.clone();
    let pane = ctx.pane;
    view.connect_activate(move |_, position| {
        sender.input(AppMsg::OpenIndex {
            pane,
            index: position,
        });
    });
    view
}

fn header_button(title: &str, key: SortKey, ctx: &ViewCtx) -> gtk::Button {
    let button = gtk::Button::with_label(title);
    button.add_css_class("flat");
    button.add_css_class("hyprfiles-sort-button");
    button.set_tooltip_text(Some(&format!(
        "Sort by {} (click again to reverse)",
        key.label()
    )));
    let sender = ctx.sender.clone();
    let pane = ctx.pane;
    button.connect_clicked(move |_| {
        sender.input(AppMsg::SortBy { pane, key });
    });
    button
}

fn text_column(
    title: &str,
    column: TextColumn,
    width: i32,
    expand: bool,
    ctx: &ViewCtx,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    let setup_ctx = ctx.clone();
    factory.connect_setup(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        cells::make_text_cell(&setup_ctx, list_item, column);
    });
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        cells::bind_text_cell(list_item, column);
    });
    let col = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    col.set_expand(expand);
    col.set_resizable(true);
    if !expand {
        col.set_fixed_width(width);
    }
    col
}

fn make_columns(ctx: &ViewCtx) -> gtk::Widget {
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    header.add_css_class("hyprfiles-list-header");
    header.set_margin_start(8);
    header.set_margin_end(8);
    header.set_margin_top(2);
    header.set_margin_bottom(2);
    header.append(&header_button("Name", SortKey::Name, ctx));
    header.append(&header_button("Type", SortKey::Type, ctx));
    header.append(&header_button("Size", SortKey::Size, ctx));
    header.append(&header_button("Modified", SortKey::Modified, ctx));
    if ctx.show_permissions {
        header.append(&header_button("Permissions", SortKey::Permissions, ctx));
    }

    let view = gtk::ColumnView::new(Some(ctx.selection.clone()));
    view.add_css_class("hyprfiles-view");
    view.add_css_class("hyprfiles-list");
    view.set_show_row_separators(false);
    view.set_show_column_separators(false);
    view.set_reorderable(false);
    view.set_single_click_activate(false);
    view.set_tab_behavior(gtk::ListTabBehavior::Cell);
    view.connect_realize(|view| {
        fn hide_headers(widget: &gtk::Widget) {
            let mut child = widget.first_child();
            while let Some(current) = child {
                if current.css_name() == "header" {
                    current.set_visible(false);
                }
                hide_headers(&current);
                child = current.next_sibling();
            }
        }
        hide_headers(view.upcast_ref());
    });

    let name_factory = gtk::SignalListItemFactory::new();
    let setup_ctx = ctx.clone();
    name_factory.connect_setup(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        cells::make_name_cell(&setup_ctx, list_item);
    });
    name_factory.connect_bind(|_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        cells::bind_name_cell(list_item);
    });
    let name_col = gtk::ColumnViewColumn::new(Some("Name"), Some(name_factory));
    name_col.set_expand(true);
    name_col.set_resizable(true);
    view.append_column(&name_col);

    view.append_column(&text_column("Type", TextColumn::Type, 150, false, ctx));
    view.append_column(&text_column("Size", TextColumn::Size, 110, false, ctx));
    view.append_column(&text_column(
        "Modified",
        TextColumn::Modified,
        165,
        false,
        ctx,
    ));
    if ctx.show_permissions {
        view.append_column(&text_column(
            "Permissions",
            TextColumn::Permissions,
            120,
            false,
            ctx,
        ));
    }

    let sender = ctx.sender.clone();
    let pane = ctx.pane;
    view.connect_activate(move |_, position| {
        sender.input(AppMsg::OpenIndex {
            pane,
            index: position,
        });
    });
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.set_hexpand(true);
    outer.set_vexpand(true);
    outer.append(&header);
    outer.append(&view);
    outer.upcast()
}

/// Make the view a drag source offering the selected files as `gdk::FileList`.
fn attach_drag_source(view: &gtk::Widget, ctx: &ViewCtx) {
    let drag = gtk::DragSource::new();
    drag.set_actions(gtk::gdk::DragAction::COPY | gtk::gdk::DragAction::MOVE);
    let store = ctx.store.clone();
    let selection = ctx.selection.clone();
    drag.connect_prepare(move |_, _, _| {
        let mut files: Vec<gio::File> = Vec::new();
        for position in 0..store.n_items() {
            if !selection.is_selected(position) {
                continue;
            }
            let Some(item) = store
                .item(position)
                .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
            else {
                continue;
            };
            if let Ok(entry) = item.try_borrow::<hyprfiles_core::FileEntry>() {
                files.push(gio::File::for_uri(entry.location.uri()));
            }
        }
        if files.is_empty() {
            return None;
        }
        let list = gtk::gdk::FileList::from_array(&files);
        Some(gtk::gdk::ContentProvider::for_value(&list.to_value()))
    });
    view.add_controller(drag);
}
