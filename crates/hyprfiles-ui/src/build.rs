//! Construction of the main window widget tree.

use crate::model::{AppMsg, PaneId};
use crate::widgets::{AppWidgets, BuildCtx, HeaderWidgets, PaneWidgets, SearchWidgets};
use crate::{search_ui, util};
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use hyprfiles_core::Location;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Main menu shown by the header bar menu button.
pub fn header_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let create = gio::Menu::new();
    create.append(Some("New Tab"), Some("win.new-tab"));
    create.append(Some("New Window"), Some("win.new-window"));
    create.append(Some("New Folder…"), Some("win.new-folder"));
    create.append(Some("New File…"), Some("win.new-file"));
    menu.append_section(None, &create);

    let edit = gio::Menu::new();
    edit.append(Some("Undo"), Some("win.undo"));
    edit.append(Some("Redo"), Some("win.redo"));
    edit.append(Some("Paste"), Some("win.paste"));
    edit.append(Some("Select All"), Some("win.select-all"));
    edit.append(Some("Deselect All"), Some("win.deselect-all"));
    menu.append_section(None, &edit);

    let place = gio::Menu::new();
    place.append(Some("Bookmark This Folder"), Some("win.bookmark"));
    place.append(Some("Build Search Index"), Some("win.build-index"));
    menu.append_section(None, &place);

    let tools = gio::Menu::new();
    tools.append(Some("Find Duplicates…"), Some("win.find-duplicates"));
    tools.append(Some("Command Palette…"), Some("win.command-palette"));
    menu.append_section(None, &tools);

    let app = gio::Menu::new();
    app.append(Some("Settings…"), Some("win.settings"));
    app.append(Some("Keyboard Shortcuts…"), Some("win.shortcuts"));
    app.append(Some("About HyprFiles"), Some("win.about"));
    app.append(Some("Quit"), Some("win.quit"));
    menu.append_section(None, &app);
    menu
}

fn build_header(ctx: &BuildCtx) -> HeaderWidgets {
    let sender = &ctx.sender;
    let guard = Rc::new(Cell::new(false));
    let button = |icon: &str, tip: &str| util::icon_button(icon, tip);

    let back = button("go-previous-symbolic", "Back (Alt+Left)");
    let forward = button("go-next-symbolic", "Forward (Alt+Right)");
    let up = button("go-up-symbolic", "Up (Alt+Up)");
    let home = button("go-home-symbolic", "Home (Alt+Home)");
    {
        let s = sender.clone();
        back.connect_clicked(move |_| s.input(AppMsg::Back));
        let s = sender.clone();
        forward.connect_clicked(move |_| s.input(AppMsg::Forward));
        let s = sender.clone();
        up.connect_clicked(move |_| s.input(AppMsg::Up));
        let s = sender.clone();
        home.connect_clicked(move |_| s.input(AppMsg::Home));
    }

    // Location stack: breadcrumbs or editable entry.
    let breadcrumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let breadcrumbs_scroll = gtk::ScrolledWindow::new();
    breadcrumbs_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
    breadcrumbs_scroll.set_child(Some(&breadcrumbs));
    breadcrumbs_scroll.set_hexpand(true);
    breadcrumbs_scroll.set_propagate_natural_width(false);

    let location_entry = gtk::Entry::new();
    location_entry.set_placeholder_text(Some("Enter a path or URI"));
    location_entry.set_hexpand(true);
    {
        let s = sender.clone();
        location_entry.connect_activate(move |entry| {
            let text = entry.text().to_string();
            s.input(AppMsg::LocationEntryActivated(text));
        });
        let s = sender.clone();
        let key_controller = gtk::EventControllerKey::new();
        key_controller.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                s.input(AppMsg::EndEditLocation);
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        location_entry.add_controller(key_controller);
    }

    let path_stack = gtk::Stack::new();
    path_stack.set_hexpand(true);
    path_stack.set_size_request(300, -1);
    path_stack.add_named(&breadcrumbs_scroll, Some("breadcrumbs"));
    path_stack.add_named(&location_entry, Some("entry"));
    path_stack.set_visible_child_name("breadcrumbs");

    // Right-hand controls.
    let search_toggle = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Search (Ctrl+F / Ctrl+Shift+F)")
        .build();
    search_toggle.add_css_class("flat");
    {
        let s = sender.clone();
        let g = guard.clone();
        search_toggle.connect_toggled(move |btn| {
            if g.get() {
                return;
            }
            if btn.is_active() {
                s.input(AppMsg::ToggleSearch { recursive: false });
            } else {
                s.input(AppMsg::CloseSearch);
            }
        });
    }

    let view_grid = gtk::ToggleButton::builder()
        .icon_name("view-grid-symbolic")
        .tooltip_text("Grid view (Ctrl+1)")
        .build();
    let view_list = gtk::ToggleButton::builder()
        .icon_name("view-list-symbolic")
        .tooltip_text("List view (Ctrl+2)")
        .build();
    let view_compact = gtk::ToggleButton::builder()
        .icon_name("view-continuous-symbolic")
        .tooltip_text("Compact view (Ctrl+3)")
        .build();
    let views_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    views_box.add_css_class("linked");
    views_box.append(&view_grid);
    views_box.append(&view_list);
    views_box.append(&view_compact);
    for (btn, kind) in [
        (&view_grid, hyprfiles_core::ViewKind::Grid),
        (&view_list, hyprfiles_core::ViewKind::List),
        (&view_compact, hyprfiles_core::ViewKind::Compact),
    ] {
        let s = sender.clone();
        let g = guard.clone();
        let button = btn.clone();
        btn.connect_toggled(move |b| {
            if g.get() {
                return;
            }
            if b.is_active() {
                // Keep the pressed button visually active even if the model
                // keeps the same view (e.g. per-directory override).
                let _ = &button;
                s.input(AppMsg::SetView(kind));
            }
        });
    }

    let dual_toggle = gtk::ToggleButton::builder()
        .icon_name("view-dual-symbolic")
        .tooltip_text("Dual pane (Ctrl+4)")
        .build();
    dual_toggle.add_css_class("flat");
    {
        let s = sender.clone();
        let g = guard.clone();
        dual_toggle.connect_toggled(move |b| {
            if !g.get() {
                s.input(AppMsg::ToggleDual);
                let _ = b;
            }
        });
    }
    let inspector_toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-right-symbolic")
        .tooltip_text("Inspector (F10)")
        .build();
    inspector_toggle.add_css_class("flat");
    {
        let s = sender.clone();
        let g = guard.clone();
        inspector_toggle.connect_toggled(move |_| {
            if !g.get() {
                s.input(AppMsg::RunAction("win.toggle-inspector".into()));
            }
        });
    }
    let sidebar_toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Sidebar (F9)")
        .build();
    sidebar_toggle.add_css_class("flat");
    {
        let s = sender.clone();
        let g = guard.clone();
        sidebar_toggle.connect_toggled(move |_| {
            if !g.get() {
                s.input(AppMsg::RunAction("win.toggle-sidebar".into()));
            }
        });
    }

    HeaderWidgets {
        back,
        forward,
        up,
        home,
        path_stack,
        breadcrumbs,
        breadcrumbs_scroll,
        location_entry,
        search_toggle,
        view_grid,
        view_list,
        view_compact,
        dual_toggle,
        inspector_toggle,
        sidebar_toggle,
        guard,
    }
}

fn build_pane(ctx: &BuildCtx, pane: PaneId) -> PaneWidgets {
    let sender = &ctx.sender;
    let store = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::MultiSelection::new(Some(store.clone()));
    let suppress_selection = Rc::new(Cell::new(false));
    {
        let store = store.clone();
        let suppress = suppress_selection.clone();
        let sender = sender.clone();
        selection.connect_selection_changed(move |sel, _, _| {
            if suppress.get() {
                return;
            }
            let mut locations = Vec::new();
            for position in 0..store.n_items() {
                if !sel.is_selected(position) {
                    continue;
                }
                if let Some(item) = store
                    .item(position)
                    .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
                    && let Ok(entry) = item.try_borrow::<hyprfiles_core::FileEntry>()
                {
                    locations.push(entry.location.clone());
                }
            }
            sender.input(AppMsg::SelectionChanged { pane, locations });
        });
    }

    let loading_spinner = gtk::Spinner::new();
    loading_spinner.set_size_request(28, 28);
    loading_spinner.start();
    let loading_label = util::dim_label("Loading…");
    loading_label.set_xalign(0.5);
    let loading_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    loading_box.set_halign(gtk::Align::Center);
    loading_box.set_valign(gtk::Align::Center);
    loading_box.set_vexpand(true);
    loading_box.append(&loading_spinner);
    loading_box.append(&loading_label);

    let error_icon = gtk::Image::from_icon_name("dialog-error-symbolic");
    error_icon.set_pixel_size(40);
    error_icon.add_css_class("dim-label");
    let error_label = gtk::Label::new(None);
    error_label.set_wrap(true);
    error_label.set_selectable(true);
    error_label.set_justify(gtk::Justification::Center);
    error_label.set_max_width_chars(60);
    let retry = util::text_button("Retry", false);
    {
        let s = sender.clone();
        retry.connect_clicked(move |_| s.input(AppMsg::Refresh));
    }
    let error_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    error_box.set_halign(gtk::Align::Center);
    error_box.set_valign(gtk::Align::Center);
    error_box.set_vexpand(true);
    error_box.append(&error_icon);
    error_box.append(&error_label);
    error_box.append(&retry);

    let empty_icon = gtk::Image::from_icon_name("folder-symbolic");
    empty_icon.set_pixel_size(48);
    empty_icon.add_css_class("dim-label");
    let empty_label = gtk::Label::new(Some("This folder is empty"));
    empty_label.add_css_class("dim-label");
    let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    empty_box.set_halign(gtk::Align::Center);
    empty_box.set_valign(gtk::Align::Center);
    empty_box.set_vexpand(true);
    empty_box.append(&empty_icon);
    empty_box.append(&empty_label);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_hexpand(true);
    scroller.set_vexpand(true);
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroller.add_css_class("hyprfiles-pane-scroll");

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    stack.add_named(&loading_box, Some("loading"));
    stack.add_named(&error_box, Some("error"));
    stack.add_named(&empty_box, Some("empty"));
    stack.add_named(&scroller, Some("content"));
    stack.set_visible_child_name("loading");

    let location_shared = Rc::new(RefCell::new(Location::home()));
    let drop = gtk::DropTarget::new(
        gtk::gdk::FileList::static_type(),
        gtk::gdk::DragAction::COPY | gtk::gdk::DragAction::MOVE,
    );
    let loc = location_shared.clone();
    let drop_sender = sender.clone();
    drop.connect_drop(move |target, value, _x, _y| {
        let target_location = loc.borrow().clone();
        if target_location.is_trash() || target_location.is_recent() {
            return false;
        }
        let Some(uris) = util::dropped_uris(value) else {
            return false;
        };
        let actions = target
            .current_drop()
            .map(|d| d.actions())
            .unwrap_or(gtk::gdk::DragAction::COPY);
        let copy_only = !actions.contains(gtk::gdk::DragAction::MOVE);
        drop_sender.input(AppMsg::DropUris {
            uris,
            target: target_location,
            action_copy_only: copy_only,
        });
        true
    });
    stack.add_controller(drop);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("hyprfiles-pane");
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.append(&stack);

    PaneWidgets {
        root,
        stack,
        loading_label,
        loading_spinner,
        error_label,
        empty_label,
        scroller,
        store,
        selection,
        last_content_rev: Cell::new(u64::MAX),
        last_tab_id: Cell::new(u64::MAX),
        last_selection_rev: Cell::new(u64::MAX),
        last_view_visible: Cell::new(false),
        view_signature: RefCell::new(None),
        suppress_selection,
        location_shared,
    }
}

/// Build the complete main window contents and return handles to all widgets.
pub fn build_window(window: &gtk::ApplicationWindow, ctx: &BuildCtx) -> AppWidgets {
    let header = build_header(ctx);
    build_window_inner(window, ctx, header)
}

fn build_window_inner(
    window: &gtk::ApplicationWindow,
    ctx: &BuildCtx,
    header: HeaderWidgets,
) -> AppWidgets {
    let sender = &ctx.sender;
    let header_bar = gtk::HeaderBar::new();
    header_bar.pack_start(&header.back);
    header_bar.pack_start(&header.forward);
    header_bar.pack_start(&header.up);
    header_bar.pack_start(&header.home);
    header_bar.set_title_widget(Some(&header.path_stack));
    let views_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    views_box.add_css_class("linked");
    views_box.append(&header.view_grid);
    views_box.append(&header.view_list);
    views_box.append(&header.view_compact);
    let menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Main menu")
        .menu_model(&header_menu())
        .build();
    menu.add_css_class("flat");
    header_bar.pack_end(&menu);
    header_bar.pack_end(&header.inspector_toggle);
    header_bar.pack_end(&header.sidebar_toggle);
    header_bar.pack_end(&header.dual_toggle);
    header_bar.pack_end(&views_box);
    header_bar.pack_end(&header.search_toggle);
    header_bar.set_show_title_buttons(true);
    window.set_titlebar(Some(&header_bar));

    let tab_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tab_bar.add_css_class("hyprfiles-tabbar");
    tab_bar.set_margin_start(6);
    tab_bar.set_margin_end(6);
    tab_bar.set_margin_top(4);
    tab_bar.set_margin_bottom(2);

    // Sidebar
    let sidebar_rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_rows.set_margin_top(4);
    sidebar_rows.set_margin_bottom(8);
    let sidebar_scroll = gtk::ScrolledWindow::new();
    sidebar_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sidebar_scroll.set_child(Some(&sidebar_rows));
    sidebar_scroll.set_width_request(220);
    sidebar_scroll.set_hexpand(false);
    sidebar_scroll.add_css_class("hyprfiles-sidebar");
    let sidebar_root = sidebar_scroll;

    let search: SearchWidgets = search_ui::build(ctx);

    let left_pane = build_pane(ctx, PaneId::Left);
    let right_pane = build_pane(ctx, PaneId::Right);
    let panes_paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    panes_paned.set_start_child(Some(&left_pane.root));
    panes_paned.set_end_child(None::<&gtk::Widget>);
    panes_paned.set_resize_start_child(true);
    panes_paned.set_resize_end_child(true);
    panes_paned.set_shrink_start_child(false);
    panes_paned.set_shrink_end_child(false);
    panes_paned.set_wide_handle(true);

    let inspector_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    inspector_box.set_margin_top(10);
    inspector_box.set_margin_bottom(10);
    inspector_box.set_margin_start(10);
    inspector_box.set_margin_end(10);
    let inspector_scroll = gtk::ScrolledWindow::new();
    inspector_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    inspector_scroll.set_child(Some(&inspector_box));
    inspector_scroll.set_width_request(330);
    inspector_scroll.set_visible(false);
    inspector_scroll.add_css_class("hyprfiles-inspector");

    let inner_paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    inner_paned.set_start_child(Some(&panes_paned));
    inner_paned.set_end_child(Some(&inspector_scroll));
    inner_paned.set_resize_start_child(true);
    inner_paned.set_resize_end_child(false);
    inner_paned.set_shrink_start_child(false);
    inner_paned.set_shrink_end_child(false);
    inner_paned.set_position(820);

    let main_paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    main_paned.set_start_child(Some(&sidebar_root));
    main_paned.set_end_child(Some(&inner_paned));
    main_paned.set_resize_start_child(false);
    main_paned.set_resize_end_child(true);
    main_paned.set_shrink_start_child(false);
    main_paned.set_shrink_end_child(false);
    main_paned.set_position(230);

    let center = gtk::Box::new(gtk::Orientation::Vertical, 0);
    center.set_hexpand(true);
    center.set_vexpand(true);
    center.append(&search.revealer);
    center.append(&main_paned);

    // Transfers dock
    let transfers_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    transfers_box.add_css_class("hyprfiles-transfers-list");
    let transfers_scroll = gtk::ScrolledWindow::new();
    transfers_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    transfers_scroll.set_child(Some(&transfers_box));
    transfers_scroll.set_min_content_height(96);
    transfers_scroll.set_max_content_height(170);
    transfers_scroll.set_propagate_natural_height(true);
    let transfers_title = gtk::Label::new(Some("Transfers"));
    transfers_title.add_css_class("heading");
    transfers_title.set_xalign(0.0);
    transfers_title.set_hexpand(true);
    let transfers_hide = util::icon_button("window-close-symbolic", "Hide transfers");
    {
        let s = sender.clone();
        transfers_hide.connect_clicked(move |_| s.input(AppMsg::RunAction("win.transfers".into())));
    }
    let transfers_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    transfers_header.set_margin_start(10);
    transfers_header.set_margin_end(6);
    transfers_header.set_margin_top(4);
    transfers_header.set_margin_bottom(4);
    transfers_header.append(&transfers_title);
    transfers_header.append(&transfers_hide);
    let transfers_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    transfers_content.add_css_class("hyprfiles-transfers");
    transfers_content.append(&transfers_header);
    transfers_content.append(&transfers_scroll);
    let transfers_revealer = gtk::Revealer::new();
    transfers_revealer.set_transition_type(gtk::RevealerTransitionType::SlideUp);
    transfers_revealer.set_child(Some(&transfers_content));
    transfers_revealer.set_reveal_child(false);

    // Status bar
    let status_left = gtk::Label::new(None);
    status_left.set_xalign(0.0);
    status_left.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status_left.set_hexpand(true);
    let status_busy_spinner = gtk::Spinner::new();
    status_busy_spinner.set_size_request(16, 16);
    let status_busy_label = gtk::Label::new(None);
    status_busy_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status_busy_label.set_max_width_chars(36);
    let status_busy_cancel = util::text_button("Cancel", false);
    status_busy_cancel.set_tooltip_text(Some("Cancel the running background task"));
    let status_busy_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    status_busy_box.append(&status_busy_spinner);
    status_busy_box.append(&status_busy_label);
    status_busy_box.append(&status_busy_cancel);
    status_busy_box.set_visible(false);
    let transfers_button = gtk::Button::with_label("Transfers");
    transfers_button.add_css_class("flat");
    {
        let s = sender.clone();
        transfers_button
            .connect_clicked(move |_| s.input(AppMsg::RunAction("win.transfers".into())));
    }
    let status_right = gtk::Label::new(None);
    status_right.add_css_class("dim-label");
    let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    status_bar.add_css_class("hyprfiles-statusbar");
    status_bar.set_margin_start(10);
    status_bar.set_margin_end(10);
    status_bar.set_margin_top(4);
    status_bar.set_margin_bottom(4);
    status_bar.append(&status_left);
    status_bar.append(&status_busy_box);
    status_bar.append(&transfers_button);
    status_bar.append(&status_right);

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.append(&tab_bar);
    outer.append(&center);
    outer.append(&transfers_revealer);
    outer.append(&status_bar);
    window.set_child(Some(&outer));

    AppWidgets {
        window: window.clone(),
        header,
        tab_bar,
        tabs_rev: Cell::new(u64::MAX),
        sidebar_root,
        sidebar_rows,
        sidebar_rev: Cell::new(u64::MAX),
        sidebar_targets: Rc::new(RefCell::new(Vec::new())),
        search,
        panes: [left_pane, right_pane],
        panes_paned,
        inner_paned,
        main_paned,
        inspector_scroll,
        inspector_box,
        inspector_player: Rc::new(RefCell::new(None)),
        inspector_rev: Cell::new(u64::MAX),
        path_rev: Cell::new(u64::MAX),
        last_dual: Cell::new(false),
        last_inspector: Cell::new(false),
        last_sidebar: Cell::new(false),
        last_editing: Cell::new(false),
        thumb_rev: Cell::new(u64::MAX),
        focus_rev: Cell::new(u64::MAX),
        theme_rev: Cell::new(u64::MAX),
        location_editing_rev: Cell::new(u64::MAX),
        transfers_revealer,
        transfers_box,
        transfers_rev: Cell::new(u64::MAX),
        status_left,
        status_busy_box,
        status_busy_spinner,
        status_busy_label,
        status_busy_cancel,
        status_right,
        transfers_button,
        search_rev: Cell::new(u64::MAX),
    }
}
