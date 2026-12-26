//! Relm4 component wiring the model, widgets and background workers together.

use crate::actions;
use crate::build;
use crate::dialogs;
use crate::model::{
    AppModel, AppMsg, ClipboardState, DeviceOp, PaneId, PreviewState, SearchToggle, Tab,
};
use crate::ops;
use crate::widgets::AppWidgets;
use gtk::gio::prelude::FileMonitorExt;
use gtk::prelude::*;
use hyprfiles_core::{Location, SortOrder};
use hyprfiles_filesystem::{CreatedEntry, FilePair, TrashPair, UndoAction, UndoEntry};
use hyprfiles_plugins::PluginRegistry;
use hyprfiles_settings::{Settings, load_settings};
use hyprfiles_transfers::{TransferEngine, TransferEvent, TransferKind};
use relm4::{ComponentParts, ComponentSender, Sender, SimpleComponent};
use std::cell::Cell;
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Startup payload for one HyprFiles window.
pub struct AppInit {
    /// Folder or URI shown when the window opens.
    pub start_location: Location,
}

fn show_location(
    model: &mut AppModel,
    tab_id: u64,
    pane: PaneId,
    location: Location,
    sender: &ComponentSender<AppModel>,
) {
    let Some(index) = model.tab_index_by_id(tab_id) else {
        return;
    };
    let prefs = model.settings.directory_prefs(location.uri()).cloned();
    {
        let state = model.tabs[index].pane_mut(pane);
        state.location = location.clone();
        state.selection.clear();
        state.selection_rev = state.selection_rev.wrapping_add(1);
        state.cancel_search();
        state.search.active = false;
        state.search.query.clear();
        state.search.error = None;
        state.search.searching = false;
        state.search_results = None;
        state.error = None;
        state.loading = true;
        state.entries.clear();
        state.usage = None;
        state.apply_prefs(prefs.as_ref(), &model.settings);
        state.content_changed();
    }
    model.location_editing = false;
    model.pending_select = None;
    model.status.clear();
    model.bump_path();
    model.bump_tabs();
    model.bump_sidebar();
    if model.active_tab_id() == tab_id && model.active_pane_id() == pane {
        ops::request_preview(model, sender);
        model.focus_rev = model.focus_rev.wrapping_add(1);
    }
    ops::load_pane(model, tab_id, pane, location, sender);
}

fn navigate(
    model: &mut AppModel,
    tab_id: u64,
    pane: PaneId,
    location: Location,
    record: bool,
    sender: &ComponentSender<AppModel>,
) {
    let Some(index) = model.tab_index_by_id(tab_id) else {
        return;
    };
    {
        let state = model.tabs[index].pane_mut(pane);
        if record {
            state.history.navigate(location.clone());
        } else {
            state.history.replace_current(location.clone());
        }
    }
    show_location(model, tab_id, pane, location, sender);
}

fn prune_selection(model: &mut AppModel, tab_index: usize, pane: PaneId) -> bool {
    let state = model.tabs[tab_index].pane_mut(pane);
    let visible = state.visible_entries();
    let before = state.selection.len();
    state
        .selection
        .retain(|location| visible.iter().any(|entry| &entry.location == location));
    if state.selection.len() != before {
        state.selection_rev = state.selection_rev.wrapping_add(1);
        true
    } else {
        false
    }
}

fn close_search(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    {
        let state = model.active_pane_mut();
        state.cancel_search();
        state.search.active = false;
        state.search.query.clear();
        state.search.extensions.clear();
        state.search.min_size.clear();
        state.search.mime.clear();
        state.search.modified_index = 0;
        state.search.kind = None;
        state.search.error = None;
        state.search.searching = false;
        state.content_changed();
    }
    let tab_index = model.active_tab.min(model.tabs.len().saturating_sub(1));
    let pane = model.tabs[tab_index].active_pane;
    if prune_selection(model, tab_index, pane) {
        ops::request_preview(model, sender);
    }
}

/// Recompute in-folder filter errors or restart a recursive search after a
/// search option or text changed.
fn apply_search_change(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    let recursive = {
        let state = model.active_pane_mut();
        if state.search.recursive {
            true
        } else {
            let query = state.search.build_query(&[]);
            let error = if state.search.active
                && !state.search.min_size.trim().is_empty()
                && query.size.is_none()
            {
                Some("Minimum size is not valid (use bytes or a suffix such as 10M)".to_string())
            } else if state.search.active {
                query
                    .validate()
                    .err()
                    .map(|err| format!("Invalid regular expression: {err}"))
            } else {
                None
            };
            state.search.error = error;
            if state.search.error.is_some() {
                state.search_results = None;
            }
            state.content_changed();
            false
        }
    };
    if recursive {
        ops::start_search(model, sender);
    } else {
        let tab_index = model.active_tab.min(model.tabs.len().saturating_sub(1));
        let pane = model.tabs[tab_index].active_pane;
        if prune_selection(model, tab_index, pane) {
            ops::request_preview(model, sender);
        }
    }
}

fn drag_transfer_kind(sources: &[Location], target: &Location) -> TransferKind {
    let Some(target_dev) = target
        .to_file_path()
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| std::os::unix::fs::MetadataExt::dev(&meta))
    else {
        return TransferKind::Copy;
    };
    let same_device = !sources.is_empty()
        && sources.iter().all(|source| {
            source
                .to_file_path()
                .and_then(|path| std::fs::symlink_metadata(path).ok())
                .map(|meta| std::os::unix::fs::MetadataExt::dev(&meta) == target_dev)
                .unwrap_or(false)
        });
    if same_device {
        TransferKind::Move
    } else {
        TransferKind::Copy
    }
}

fn trash_selection(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    let locations = model.selection();
    if locations.is_empty() {
        sender.input(AppMsg::Status(
            "Select one or more items to move to Trash".to_string(),
        ));
        return;
    }
    let count = locations.len();
    ops::start_undoable_task(
        model,
        format!("Moving {count} item(s) to Trash"),
        sender,
        true,
        move |_| {
            let mut pairs = Vec::new();
            let mut done = 0usize;
            let mut errors = Vec::new();
            for location in &locations {
                match hyprfiles_filesystem::trash_with_record(location) {
                    Ok(Some(pair)) => {
                        done += 1;
                        pairs.push(pair);
                    }
                    Ok(None) => done += 1,
                    Err(err) => errors.push(format!("{}: {err}", location.display_path())),
                }
            }
            let entry = (!pairs.is_empty()).then(|| {
                UndoEntry::new(
                    format!("Move {} item(s) to Trash", pairs.len()),
                    UndoAction::Trash { pairs },
                )
            });
            if errors.is_empty() {
                (true, format!("Moved {done} item(s) to Trash"), entry)
            } else {
                (
                    false,
                    format!(
                        "Moved {done} of {count} item(s) to Trash:\n{}",
                        errors.join("\n")
                    ),
                    entry,
                )
            }
        },
    );
}

fn delete_selection(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    let locations = model.selection();
    if locations.is_empty() {
        sender.input(AppMsg::Status(
            "Select one or more items to delete".to_string(),
        ));
        return;
    }
    let count = locations.len();
    model.redo_stack.clear();
    ops::start_task(
        model,
        format!("Deleting {count} item(s) permanently"),
        sender,
        true,
        move |_| {
            let mut done = 0usize;
            let mut errors = Vec::new();
            for location in &locations {
                match hyprfiles_filesystem::delete_permanently(location) {
                    Ok(()) => done += 1,
                    Err(err) => errors.push(format!("{}: {err}", location.display_path())),
                }
            }
            if errors.is_empty() {
                Ok(format!("Permanently deleted {done} item(s)"))
            } else {
                Err(format!(
                    "Deleted {done} of {count} item(s):\n{}",
                    errors.join("\n")
                ))
            }
        },
    );
}

#[allow(deprecated)]
fn connect_prefer_dark_notify(
    settings: &gtk::Settings,
    sender: &ComponentSender<AppModel>,
) -> gtk::glib::SignalHandlerId {
    let sender = sender.clone();
    settings.connect_gtk_application_prefer_dark_theme_notify(move |_| {
        sender.input(AppMsg::ThemeChanged);
    })
}

fn accent_css_for(palette: &crate::palette::ThemePalette) -> String {
    match (palette.accent_source, palette.accent_bg) {
        (crate::palette::AccentSource::Theme, _) | (_, None) => String::new(),
        (_, Some(accent)) => crate::palette::accent_css(palette, accent),
    }
}

/// Re-extract the active theme palette and synchronize only the pieces that
/// genuinely need explicit refresh: the desktop-accent colour-role override,
/// the generated icon, and (when the icon theme changed) icon lookups.
fn refresh_palette(model: &mut AppModel) {
    // Read the active theme's own named colours without interference from our
    // accent-role overrides, then re-apply the accent if one is exposed.
    model.accent_provider.load_from_string("");
    let display = model.palette_probe.display();
    let stock_theme = gtk::Settings::for_display(&display)
        .gtk_theme_name()
        .map(|name| crate::palette::is_stock_gtk_theme(&name))
        .unwrap_or(true);
    crate::palette::sync_semantic_palette_fragment(&model.dank_provider, stock_theme);
    let palette = crate::palette::extract_palette(
        &model.palette_probe,
        model.portal_accent,
        model.portal_proxy.is_some(),
    );
    if palette == model.palette {
        // Re-apply the accent colour-role override that was cleared above so
        // unrelated theme notifications never drop an exposed system accent.
        model
            .accent_provider
            .load_from_string(&accent_css_for(&model.palette));
        return;
    }
    let icon_theme_changed = palette.icon_theme_name != model.palette.icon_theme_name;
    tracing::info!(
        theme = %palette.theme_name,
        icon_theme = %palette.icon_theme_name,
        scheme = %palette.color_scheme,
        dark = palette.is_dark,
        semantic = palette.semantic_override,
        fg = %crate::palette::opt_hex(palette.fg),
        bg = %crate::palette::opt_hex(palette.bg),
        selected_bg = %crate::palette::opt_hex(palette.selected_bg),
        accent_bg = %crate::palette::opt_hex(palette.accent_bg),
        accent_fg = %crate::palette::opt_hex(palette.accent_fg),
        accent_source = palette.accent_source.label(),
        borders = %crate::palette::opt_hex(palette.borders),
        "GTK theme palette updated"
    );
    model.palette = palette;
    model
        .palette_provider
        .load_from_string(&model.palette.palette_css());
    model
        .accent_provider
        .load_from_string(&accent_css_for(&model.palette));
    if let Some((icon_name, path)) =
        crate::palette::write_theme_icon(&model.palette, &model.thumbnails.cache_dir)
    {
        model.window.set_icon_name(Some(&icon_name));
        model.palette_icon_path = Some(path);
    }
    if icon_theme_changed {
        // File and sidebar icons were resolved against the previous icon
        // theme; rebuild the views and sidebar so fresh lookups run.
        model.theme_rev = model.theme_rev.wrapping_add(1);
        for tab in &mut model.tabs {
            for pane in &mut tab.panes {
                pane.content_changed();
            }
        }
        model.bump_sidebar();
        model.bump_inspector();
    }
}

fn start_undo_redo(model: &mut AppModel, was_undo: bool, sender: &ComponentSender<AppModel>) {
    if model.undo_in_progress {
        sender.input(AppMsg::Status("Undo/redo is already running".to_string()));
        return;
    }
    let entry = if was_undo {
        model.undo_stack.pop()
    } else {
        model.redo_stack.pop()
    };
    let Some(mut entry) = entry else {
        sender.input(AppMsg::Status(if was_undo {
            "Nothing to undo".to_string()
        } else {
            "Nothing to redo".to_string()
        }));
        return;
    };
    model.undo_in_progress = true;
    let label = if was_undo {
        format!("Undoing {}", entry.label)
    } else {
        format!("Redoing {}", entry.label)
    };
    let (id, cancel) = model.start_busy(label);
    let sender = sender.clone();
    let _ = std::thread::Builder::new()
        .name(format!("hyprfiles-undo-{id}"))
        .spawn(move || {
            let action_label = entry.label.clone();
            let result = if was_undo {
                entry.action.undo(cancel.as_ref())
            } else {
                entry.action.redo(cancel.as_ref())
            }
            .map(|()| {
                if was_undo {
                    format!("Undid {action_label}")
                } else {
                    format!("Redid {action_label}")
                }
            })
            .map_err(|err| err.to_string());
            sender.input(AppMsg::UndoRedoDone {
                id,
                was_undo,
                entry,
                result,
            });
        });
}

fn spawn_devices_refresh(sender: &ComponentSender<AppModel>) {
    let sender = sender.clone();
    let _ = std::thread::Builder::new()
        .name("hyprfiles-devices".to_string())
        .spawn(move || {
            let items = hyprfiles_devices::list_devices();
            sender.input(AppMsg::DevicesRefreshed(items));
        });
}

impl SimpleComponent for AppModel {
    type Init = AppInit;
    type Input = AppMsg;
    type Output = ();
    type Root = gtk::ApplicationWindow;
    type Widgets = AppWidgets;

    fn init_root() -> Self::Root {
        let app = relm4::main_application();
        let window = gtk::ApplicationWindow::new(&app);
        window.set_title(Some("HyprFiles"));
        window
    }

    fn init(
        init: AppInit,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let settings_path = Settings::default_path();
        let outcome = load_settings(&settings_path);
        let mut settings = outcome.settings;
        settings.validate();
        let warning = outcome.warning.clone();
        let cache_dir = Settings::cache_dir();

        let (tx, rx) = std::sync::mpsc::channel::<TransferEvent>();
        {
            let forward = sender.clone();
            let _ = std::thread::Builder::new()
                .name("hyprfiles-transfer-events".to_string())
                .spawn(move || {
                    for event in rx {
                        forward.input(AppMsg::Transfer(event));
                    }
                });
        }
        let engine = TransferEngine::new(tx, settings.transfers.max_concurrent);
        let thumbnails = crate::thumbs::ThumbnailService::start(
            cache_dir.clone(),
            settings.general.icon_size,
            sender.clone(),
        );
        let plugins = Arc::new(PluginRegistry::with_builtins());
        let monitor = hyprfiles_devices::monitor();
        let devices = hyprfiles_devices::list_devices();

        root.set_default_size(settings.window.width as i32, settings.window.height as i32);
        if settings.window.maximized {
            root.maximize();
        }

        let ctx = crate::widgets::BuildCtx {
            sender: sender.clone(),
        };
        let mut widgets = build::build_window(&root, &ctx);

        // A zero-sized probe widget carries the current theme's named colors
        // so the resolved palette can be read for diagnostics and the icon.
        let probe = gtk::Box::new(gtk::Orientation::Vertical, 0);
        probe.add_css_class("hyprfiles-palette-probe");
        probe.set_can_target(false);
        probe.set_focusable(false);
        probe.set_size_request(0, 0);
        if let Some(outer) = root
            .child()
            .and_then(|child| child.downcast::<gtk::Box>().ok())
        {
            outer.append(&probe);
        }
        gtk::prelude::WidgetExt::realize(&root);

        // XDG Desktop Portal Settings gives the actual desktop accent colour
        // (if the desktop exposes one) and live change notifications. When it
        // is unavailable, GTK settings and the active theme remain the source.
        let portal_proxy = crate::palette::create_portal_proxy();
        let portal_accent = portal_proxy
            .as_ref()
            .and_then(crate::palette::read_portal_accent);
        let portal_color_scheme = portal_proxy
            .as_ref()
            .and_then(crate::palette::read_portal_color_scheme);
        tracing::debug!(
            connected = portal_proxy.is_some(),
            accent = %crate::palette::opt_hex(portal_accent),
            color_scheme = ?portal_color_scheme,
            "XDG Desktop Portal Settings appearance state"
        );
        let portal_signal_id = portal_proxy.as_ref().map(|proxy| {
            let s = sender.clone();
            proxy.connect_g_signal(None, move |_, _, signal, params| {
                if signal != "SettingChanged" {
                    return;
                }
                let Some((namespace, key, value)) = crate::palette::parse_setting_changed(params)
                else {
                    return;
                };
                if namespace != crate::palette::PORTAL_APPEARANCE_NAMESPACE {
                    return;
                }
                if key == crate::palette::PORTAL_ACCENT_KEY {
                    let accent = crate::palette::parse_portal_accent(&value);
                    s.input(AppMsg::PortalAccentChanged(accent));
                } else if key == crate::palette::PORTAL_COLOR_SCHEME_KEY || key == "contrast" {
                    s.input(AppMsg::ThemeChanged);
                }
            })
        });

        let display = gtk::gdk::Display::default();
        let dank_provider = gtk::CssProvider::new();
        if let Some(display) = &display {
            let stock_theme = gtk::Settings::for_display(display)
                .gtk_theme_name()
                .map(|name| crate::palette::is_stock_gtk_theme(&name))
                .unwrap_or(true);
            crate::palette::sync_semantic_palette_fragment(&dank_provider, stock_theme);
            gtk::style_context_add_provider_for_display(
                display,
                &dank_provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let portal_connected = portal_proxy.is_some();
        let palette = crate::palette::extract_palette(&probe, portal_accent, portal_connected);
        let palette_provider = gtk::CssProvider::new();
        palette_provider.load_from_string(&palette.palette_css());
        let accent_provider = gtk::CssProvider::new();
        accent_provider.load_from_string(&accent_css_for(&palette));
        if let Some(display) = &display {
            gtk::style_context_add_provider_for_display(
                display,
                &palette_provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
            gtk::style_context_add_provider_for_display(
                display,
                &accent_provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        let theme_icon = crate::palette::write_theme_icon(&palette, &cache_dir);
        if let Some((icon_name, _)) = &theme_icon {
            root.set_icon_name(Some(icon_name));
        }
        let palette_icon_path = theme_icon.map(|(_, path)| path);
        tracing::info!(
            theme = %palette.theme_name,
            icon_theme = %palette.icon_theme_name,
            scheme = %palette.color_scheme,
            dark = palette.is_dark,
            semantic = palette.semantic_override,
            fg = %crate::palette::opt_hex(palette.fg),
            bg = %crate::palette::opt_hex(palette.bg),
            selected_bg = %crate::palette::opt_hex(palette.selected_bg),
            accent_bg = %crate::palette::opt_hex(palette.accent_bg),
            accent_fg = %crate::palette::opt_hex(palette.accent_fg),
            accent_source = palette.accent_source.label(),
            borders = %crate::palette::opt_hex(palette.borders),
            "resolved GTK theme palette"
        );

        // Desktop-generated semantic colour fragments (e.g. DMS
        // dank-colors.css) can change without a GtkSettings notification.
        // Watch the GTK config directory instead of polling.
        let mut dank_monitor = None;
        let mut dank_monitor_id = None;
        if let Some(dir) = crate::palette::gtk_config_dir()
            && dir.is_dir()
            && let Ok(monitor) = gtk::gio::File::for_path(&dir).monitor_directory(
                gtk::gio::FileMonitorFlags::NONE,
                gtk::gio::Cancellable::NONE,
            )
        {
            let s = sender.clone();
            let id = monitor.connect_changed(move |_, _, _, _| s.input(AppMsg::ThemeChanged));
            dank_monitor = Some(monitor);
            dank_monitor_id = Some(id);
        }

        // Native GTK notifications for theme, icon theme, colour scheme and
        // accent changes. No polling: GTK restyles itself from semantic CSS
        // and these signals refresh the palette/icon cache when necessary.
        let mut gtk_signal_ids = Vec::new();
        let mut gtk_settings = None;
        let mut desktop_settings = None;
        let mut desktop_signal_id = None;
        if let Some(display) = gtk::gdk::Display::default() {
            let settings = gtk::Settings::for_display(&display);
            {
                let s = sender.clone();
                gtk_signal_ids.push(
                    settings.connect_gtk_theme_name_notify(move |_| s.input(AppMsg::ThemeChanged)),
                );
            }
            gtk_signal_ids.push(connect_prefer_dark_notify(&settings, &sender));
            {
                let s = sender.clone();
                gtk_signal_ids
                    .push(settings.connect_gtk_icon_theme_name_notify(move |_| {
                        s.input(AppMsg::ThemeChanged)
                    }));
            }
            {
                let s = sender.clone();
                gtk_signal_ids.push(
                    settings
                        .connect_gtk_accent_color_notify(move |_| s.input(AppMsg::ThemeChanged)),
                );
            }
            {
                let s = sender.clone();
                gtk_signal_ids.push(settings.connect_gtk_interface_color_scheme_notify(
                    move |_| s.input(AppMsg::ThemeChanged),
                ));
            }
            gtk_settings = Some(settings);
            let schema_available = gtk::gio::SettingsSchemaSource::default()
                .map(|source| source.lookup("org.gnome.desktop.interface", true).is_some())
                .unwrap_or(false);
            if schema_available {
                let settings = gtk::gio::Settings::new("org.gnome.desktop.interface");
                let s = sender.clone();
                let id = settings.connect_changed(None, move |_, key| {
                    if matches!(
                        key,
                        "color-scheme" | "accent-color" | "gtk-theme" | "icon-theme" | "font-name"
                    ) {
                        s.input(AppMsg::ThemeChanged);
                    }
                });
                desktop_signal_id = Some(id);
                desktop_settings = Some(settings);
            }
        }

        let shortcuts_controller = crate::build_shortcut_controller(&sender, &settings.shortcuts);
        root.add_controller(shortcuts_controller.clone());

        let mut tab = Tab::new(1, init.start_location.clone(), &settings);
        for pane_state in &mut tab.panes {
            if let Some(prefs) = settings.directory_prefs(pane_state.location.uri()) {
                pane_state.apply_prefs(Some(prefs), &settings);
            }
        }
        let sidebar_visible = settings.general.show_sidebar;
        let inspector_visible = settings.general.show_inspector;

        let mut model = AppModel {
            window: root.clone(),
            settings,
            settings_path,
            settings_read_only: outcome.read_only,
            palette,
            accent_provider,
            palette_provider,
            dank_provider,
            dank_monitor,
            dank_monitor_id,
            palette_probe: probe,
            palette_icon_path,
            theme_rev: 0,
            gtk_settings,
            gtk_signal_ids,
            desktop_settings,
            desktop_signal_id,
            portal_proxy,
            portal_signal_id,
            portal_accent,
            tabs: vec![tab],
            active_tab: 0,
            next_tab_id: 2,
            sidebar_visible,
            inspector_visible,
            transfers_visible: false,
            location_editing: false,
            path_rev: 0,
            tabs_rev: 0,
            sidebar_rev: 0,
            inspector_rev: 0,
            transfers_rev: 0,
            status: String::new(),
            clipboard: None,
            engine,
            jobs: Vec::new(),
            history: Vec::new(),
            pending_conflicts: VecDeque::new(),
            busy: Vec::new(),
            next_busy_id: 0,
            preview: PreviewState::default(),
            plugins,
            devices,
            shortcuts_controller,
            volume_monitor: monitor,
            thumbnails,
            thumb_rev: 0,
            focus_rev: 0,
            pending_select: None,
            directory_watchers: crate::watcher::DirectoryWatchers::new(),
            pending_directory_events: BTreeSet::new(),
            directory_refresh_timer: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_in_progress: false,
            last_synced_tab: Cell::new(0),
            search_ignore: Cell::new(false),
            dialog_open: Cell::new(false),
        };

        // ---- Widget wiring that is not specific to a single message ----
        {
            let s = sender.clone();
            widgets
                .status_busy_cancel
                .connect_clicked(move |_| s.input(AppMsg::BusyCancel));
        }
        for (index, pane_id) in PaneId::ALL.into_iter().enumerate() {
            let gesture = gtk::GestureClick::new();
            let s = sender.clone();
            gesture.connect_pressed(move |_, _, _, _| s.input(AppMsg::SetActivePane(pane_id)));
            widgets.panes[index].root.add_controller(gesture);
        }
        // Volume monitor signals keep the sidebar device list current.
        {
            let s = sender.clone();
            model
                .volume_monitor
                .connect_mount_added(move |_, _| s.input(AppMsg::DevicesChanged));
            let s = sender.clone();
            model
                .volume_monitor
                .connect_mount_removed(move |_, _| s.input(AppMsg::DevicesChanged));
            let s = sender.clone();
            model
                .volume_monitor
                .connect_volume_added(move |_, _| s.input(AppMsg::DevicesChanged));
            let s = sender.clone();
            model
                .volume_monitor
                .connect_volume_removed(move |_, _| s.input(AppMsg::DevicesChanged));
            let s = sender.clone();
            model
                .volume_monitor
                .connect_drive_changed(move |_, _| s.input(AppMsg::DevicesChanged));
            let s = sender.clone();
            model
                .volume_monitor
                .connect_drive_connected(move |_, _| s.input(AppMsg::DevicesChanged));
            let s = sender.clone();
            model
                .volume_monitor
                .connect_drive_disconnected(move |_, _| s.input(AppMsg::DevicesChanged));
        }

        crate::install_window_actions(&root, &sender);
        model.bump_path();
        model.bump_tabs();
        model.bump_sidebar();
        model.sync_directory_watches(&sender);
        model.load_tab(0, &sender);
        model.update_view(&mut widgets, sender.clone());

        if let Some(message) = warning {
            dialogs::show_error(&root, "Configuration", &message);
        }
        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: AppMsg, sender: ComponentSender<Self>) {
        match message {
            AppMsg::Navigate {
                tab_id,
                pane,
                location,
                record,
            } => {
                navigate(self, tab_id, pane, location, record, &sender);
            }
            AppMsg::OpenLocation(location) => {
                let tab_id = self.active_tab_id();
                let pane = self.active_pane_id();
                navigate(self, tab_id, pane, location, true, &sender);
            }
            AppMsg::OpenLocationInTab {
                tab_id,
                pane,
                location,
            } => {
                navigate(self, tab_id, pane, location, true, &sender);
            }
            AppMsg::Back => {
                let target = self.active_pane_mut().history.go_back();
                match target {
                    Some(location) => {
                        let tab_id = self.active_tab_id();
                        let pane = self.active_pane_id();
                        show_location(self, tab_id, pane, location, &sender);
                    }
                    None => sender.input(AppMsg::Status("Nothing to go back to".to_string())),
                }
            }
            AppMsg::Forward => {
                let target = self.active_pane_mut().history.go_forward();
                match target {
                    Some(location) => {
                        let tab_id = self.active_tab_id();
                        let pane = self.active_pane_id();
                        show_location(self, tab_id, pane, location, &sender);
                    }
                    None => sender.input(AppMsg::Status("Nothing to go forward to".to_string())),
                }
            }
            AppMsg::Up => {
                let parent = self.location().parent();
                match parent {
                    Some(location) => {
                        let tab_id = self.active_tab_id();
                        let pane = self.active_pane_id();
                        navigate(self, tab_id, pane, location, true, &sender);
                    }
                    None => sender.input(AppMsg::Status(
                        "Already at the top of the file system".to_string(),
                    )),
                }
            }
            AppMsg::Home => {
                let tab_id = self.active_tab_id();
                let pane = self.active_pane_id();
                navigate(self, tab_id, pane, Location::home(), true, &sender);
            }
            AppMsg::Refresh => {
                let tab_id = self.active_tab_id();
                let pane = self.active_pane_id();
                let location = self.location();
                if !location.is_trash() && !location.is_recent() {
                    let searching = {
                        let state = self.active_pane();
                        state.search.active
                            && state.search.recursive
                            && !state.search.query.trim().is_empty()
                    };
                    ops::load_pane(self, tab_id, pane, location, &sender);
                    if searching {
                        ops::start_search(self, &sender);
                    }
                } else {
                    ops::load_pane(self, tab_id, pane, location, &sender);
                }
            }
            AppMsg::ToggleHidden => {
                let pane = self.active_pane_id();
                {
                    let state = self.pane_mut(pane);
                    state.show_hidden = !state.show_hidden;
                    state.content_changed();
                }
                self.remember_directory_prefs(pane, &sender);
            }
            AppMsg::SetView(kind) => {
                let pane = self.active_pane_id();
                if self.pane(pane).view != kind {
                    self.pane_mut(pane).view = kind;
                    self.remember_directory_prefs(pane, &sender);
                }
            }
            AppMsg::ToggleDual => {
                let active_pane = self.active_pane_id();
                let dual = {
                    let tab = self.active_tab_mut();
                    tab.dual = !tab.dual;
                    if !tab.dual {
                        tab.active_pane = PaneId::Left;
                    }
                    tab.dual
                };
                if !dual && active_pane != PaneId::Left {
                    self.location_editing = false;
                    self.pending_select = None;
                    self.bump_path();
                    self.bump_tabs();
                    self.bump_sidebar();
                    ops::request_preview(self, &sender);
                }
                sender.input(AppMsg::Status(if dual {
                    "Dual pane enabled".to_string()
                } else {
                    "Dual pane disabled".to_string()
                }));
            }
            AppMsg::SetActivePane(pane) => {
                let tab = self.active_tab();
                if !tab.dual && pane != PaneId::Left {
                    return;
                }
                if tab.active_pane != pane {
                    self.active_tab_mut().active_pane = pane;
                    self.location_editing = false;
                    self.pending_select = None;
                    self.bump_path();
                    self.bump_tabs();
                    self.bump_sidebar();
                    ops::request_preview(self, &sender);
                }
            }
            AppMsg::SortBy { pane, key } => {
                let folders_first = self.settings.general.folders_first;
                {
                    let state = self.active_tab_mut().pane_mut(pane);
                    if state.sort.key == key {
                        state.sort.order = if state.sort.order == SortOrder::Ascending {
                            SortOrder::Descending
                        } else {
                            SortOrder::Ascending
                        };
                    } else {
                        state.sort.key = key;
                        state.sort.order = SortOrder::Ascending;
                    }
                    state.sort.folders_first = folders_first;
                    state.content_changed();
                }
                self.remember_directory_prefs(pane, &sender);
            }
            AppMsg::BeginEditLocation => {
                self.location_editing = true;
                self.bump_path();
            }
            AppMsg::EndEditLocation => {
                self.location_editing = false;
                self.bump_path();
            }
            AppMsg::LocationEntryActivated(text) => {
                if text.trim().is_empty() {
                    self.location_editing = false;
                    self.bump_path();
                    return;
                }
                match self.location().resolve_input(&text) {
                    Ok(location) => {
                        self.location_editing = false;
                        let tab_id = self.active_tab_id();
                        let pane = self.active_pane_id();
                        navigate(self, tab_id, pane, location, true, &sender);
                    }
                    Err(err) => {
                        self.status(format!("Invalid location: {err}"));
                    }
                }
            }
            AppMsg::OpenIndex { pane, index } => {
                let entries = self.active_tab().pane(pane).visible_entries();
                if let Some(entry) = entries.get(index as usize) {
                    let location = entry.location.clone();
                    if self.active_tab().dual && self.active_pane_id() != pane {
                        self.active_tab_mut().active_pane = pane;
                        self.bump_path();
                        self.bump_tabs();
                        self.bump_sidebar();
                    }
                    actions::activate_location(self, location, &sender);
                }
            }
            AppMsg::ListingDone {
                tab_id,
                pane,
                generation,
                location,
                result,
            } => {
                let Some(index) = self.tab_index_by_id(tab_id) else {
                    return;
                };
                let mut stale_selection = false;
                {
                    let state = self.tabs[index].pane_mut(pane);
                    if state.list_generation != generation || state.location != location {
                        return;
                    }
                    state.loading = false;
                    match result {
                        Ok(entries) => {
                            state.entries = entries;
                            state.error = None;
                        }
                        Err(err) => {
                            state.error = Some(err);
                        }
                    }
                    let visible = state.visible_entries();
                    let before = state.selection.len();
                    state
                        .selection
                        .retain(|loc| visible.iter().any(|entry| &entry.location == loc));
                    if state.selection.len() != before {
                        state.selection_rev = state.selection_rev.wrapping_add(1);
                        stale_selection = true;
                    }
                    state.content_changed();
                }
                let active = self.active_tab_id() == tab_id && self.active_pane_id() == pane;
                let mut selected_pending = false;
                if active {
                    if let Some(pending) = self.pending_select.take() {
                        let visible = self.active_pane().visible_entries();
                        if visible.iter().any(|entry| entry.location == pending) {
                            self.active_pane_mut().set_selection(vec![pending]);
                            selected_pending = true;
                        }
                    }
                    if stale_selection || selected_pending {
                        ops::request_preview(self, &sender);
                    }
                    // The listing page may have been showing "Loading…" when
                    // navigation tried to focus the view; now that entries are
                    // visible, give the file view keyboard focus.
                    if !self.location_editing && !self.active_pane().search.active {
                        self.focus_rev = self.focus_rev.wrapping_add(1);
                    }
                }
            }
            AppMsg::UsageReady { uri, text } => {
                for tab in &mut self.tabs {
                    for pane in &mut tab.panes {
                        if pane.location.uri() == uri {
                            pane.usage = Some(text.clone());
                        }
                    }
                }
            }
            AppMsg::DirectoryEvent { uri } => {
                self.pending_directory_events.insert(uri);
                if self.directory_refresh_timer.is_none() {
                    let s = sender.clone();
                    let source =
                        gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
                            s.input(AppMsg::DirtyDirectoriesReady);
                            gtk::glib::ControlFlow::Break
                        });
                    self.directory_refresh_timer = Some(source);
                }
            }
            AppMsg::DirtyDirectoriesReady => {
                self.directory_refresh_timer = None;
                let dirty = std::mem::take(&mut self.pending_directory_events);
                if !dirty.is_empty() {
                    self.refresh_watched_directories(&dirty, &sender);
                }
            }
            AppMsg::ListingRefreshed {
                tab_id,
                pane,
                generation,
                location,
                result,
            } => {
                let Some(index) = self.tab_index_by_id(tab_id) else {
                    return;
                };
                let mut stale_selection = false;
                {
                    let state = self.tabs[index].pane_mut(pane);
                    if state.list_generation != generation || state.location != location {
                        return;
                    }
                    state.loading = false;
                    match result {
                        Ok(entries) => {
                            state.entries = entries;
                            state.error = None;
                        }
                        Err(err) => {
                            if state.search_results.is_none() {
                                state.entries.clear();
                            }
                            state.error = Some(err);
                        }
                    }
                    let visible = state.visible_entries();
                    let before = state.selection.len();
                    state
                        .selection
                        .retain(|loc| visible.iter().any(|entry| &entry.location == loc));
                    if state.selection.len() != before {
                        state.selection_rev = state.selection_rev.wrapping_add(1);
                        stale_selection = true;
                    }
                    state.content_changed();
                }
                let active = self.active_tab_id() == tab_id && self.active_pane_id() == pane;
                if active && stale_selection {
                    ops::request_preview(self, &sender);
                }
            }
            AppMsg::SelectionChanged { pane, locations } => {
                let tab_index = self.active_tab.min(self.tabs.len() - 1);
                let dual = self.tabs[tab_index].dual;
                let was_active = self.tabs[tab_index].active_pane == pane;
                if dual && !was_active {
                    self.tabs[tab_index].active_pane = pane;
                    self.location_editing = false;
                    self.pending_select = None;
                    self.bump_path();
                    self.bump_tabs();
                    self.bump_sidebar();
                }
                if dual || pane == PaneId::Left {
                    self.tabs[tab_index].pane_mut(pane).selection = locations;
                }
                if self.tabs[tab_index].active_pane == pane {
                    ops::request_preview(self, &sender);
                }
            }
            AppMsg::Activate { pane, location } => {
                if self.active_tab().dual && self.active_pane_id() != pane {
                    self.active_tab_mut().active_pane = pane;
                    self.bump_path();
                    self.bump_tabs();
                    self.bump_sidebar();
                }
                if let Some(location) = location {
                    actions::activate_location(self, location, &sender);
                } else {
                    let entries = self.selected_entries();
                    for entry in entries {
                        actions::activate_location(self, entry.location, &sender);
                    }
                }
            }
            AppMsg::FocusSelection => {
                self.focus_rev = self.focus_rev.wrapping_add(1);
            }
            AppMsg::NewTab {
                location,
                duplicate,
            } => {
                let _ = duplicate;
                let location = location.unwrap_or_else(|| self.location());
                let id = self.next_tab_id;
                self.next_tab_id = self.next_tab_id.wrapping_add(1);
                let mut tab = Tab::new(id, location.clone(), &self.settings);
                for state in &mut tab.panes {
                    if let Some(prefs) = self.settings.directory_prefs(location.uri()) {
                        state.apply_prefs(Some(prefs), &self.settings);
                    }
                }
                self.tabs.push(tab);
                self.active_tab = self.tabs.len() - 1;
                self.location_editing = false;
                self.pending_select = None;
                self.status.clear();
                self.bump_path();
                self.bump_tabs();
                self.bump_sidebar();
                ops::request_preview(self, &sender);
                self.load_tab(self.active_tab, &sender);
            }
            AppMsg::CloseTab(index) => {
                if index >= self.tabs.len() {
                    return;
                }
                if self.tabs.len() == 1 {
                    self.window.close();
                    return;
                }
                self.tabs.remove(index);
                if self.active_tab >= self.tabs.len() {
                    self.active_tab = self.tabs.len() - 1;
                } else if index < self.active_tab {
                    self.active_tab -= 1;
                }
                self.location_editing = false;
                self.pending_select = None;
                self.bump_path();
                self.bump_tabs();
                self.bump_sidebar();
                self.focus_rev = self.focus_rev.wrapping_add(1);
                ops::request_preview(self, &sender);
            }
            AppMsg::SelectTab(index) => {
                if index < self.tabs.len() && index != self.active_tab {
                    self.active_tab = index;
                    self.location_editing = false;
                    self.pending_select = None;
                    self.bump_path();
                    self.bump_tabs();
                    self.bump_sidebar();
                    ops::request_preview(self, &sender);
                    self.focus_rev = self.focus_rev.wrapping_add(1);
                }
            }
            AppMsg::ToggleSearch { recursive } => {
                let active = self.active_pane().search.active;
                let same_mode = self.active_pane().search.recursive == recursive;
                if active && same_mode {
                    close_search(self, &sender);
                } else {
                    {
                        let state = self.active_pane_mut();
                        state.cancel_search();
                        state.search.active = true;
                        state.search.recursive = recursive;
                        state.search.error = None;
                    }
                    apply_search_change(self, &sender);
                }
            }
            AppMsg::CloseSearch => close_search(self, &sender),
            AppMsg::SearchText { text } => {
                self.active_pane_mut().search.query = text;
                apply_search_change(self, &sender);
            }
            AppMsg::SearchToggle { option, active } => {
                let state = self.active_pane_mut();
                match option {
                    SearchToggle::Recursive => state.search.recursive = active,
                    SearchToggle::IncludeHidden => state.search.include_hidden = active,
                    SearchToggle::CaseSensitive => state.search.case_sensitive = active,
                    SearchToggle::Regex => state.search.regex = active,
                    SearchToggle::UseIndex => state.search.use_index = active,
                }
                apply_search_change(self, &sender);
            }
            AppMsg::SearchKind { kind } => {
                self.active_pane_mut().search.kind = kind;
                apply_search_change(self, &sender);
            }
            AppMsg::SearchExtensions { text } => {
                self.active_pane_mut().search.extensions = text;
                apply_search_change(self, &sender);
            }
            AppMsg::SearchMinSize { text } => {
                self.active_pane_mut().search.min_size = text;
                apply_search_change(self, &sender);
            }
            AppMsg::SearchMime { text } => {
                self.active_pane_mut().search.mime = text;
                apply_search_change(self, &sender);
            }
            AppMsg::SearchModified { index } => {
                self.active_pane_mut().search.modified_index = index;
                apply_search_change(self, &sender);
            }
            AppMsg::SearchBatch {
                tab_id,
                pane,
                generation,
                entries,
                scanned_dirs,
                current_dir,
            } => {
                let Some(index) = self.tab_index_by_id(tab_id) else {
                    return;
                };
                let state = self.tabs[index].pane_mut(pane);
                if !state.search.active
                    || !state.search.searching
                    || state.search.generation != generation
                {
                    return;
                }
                state.search.scanned_dirs = scanned_dirs;
                state.search.scanned_entries += entries.len() as u64;
                if !current_dir.is_empty() {
                    state.search.current_dir = current_dir;
                }
                if !entries.is_empty() {
                    state
                        .search_results
                        .get_or_insert_with(Vec::new)
                        .extend(entries);
                } else if state.search_results.is_none() {
                    state.search_results = Some(Vec::new());
                }
                state.content_changed();
            }
            AppMsg::SearchFinished {
                tab_id,
                pane,
                generation,
                outcome,
            } => {
                let Some(index) = self.tab_index_by_id(tab_id) else {
                    return;
                };
                {
                    let state = self.tabs[index].pane_mut(pane);
                    if state.search.generation != generation {
                        return;
                    }
                    state.search.searching = false;
                    state.search.cancel = None;
                    match outcome {
                        Ok(result) => {
                            state.search.scanned_dirs = result.scanned_dirs;
                            state.search.scanned_entries = result.scanned_entries;
                            state.search.current_dir.clear();
                            let empty = result.matches.is_empty();
                            state.search_results = Some(result.matches);
                            state.search.error = if result.cancelled {
                                Some("Search was cancelled".to_string())
                            } else if empty && !result.errors.is_empty() {
                                Some(format!(
                                    "No matches; {} folders could not be read",
                                    result.errors.len()
                                ))
                            } else {
                                None
                            };
                        }
                        Err(err) => {
                            state.search.error = Some(err);
                            state.search_results = Some(Vec::new());
                        }
                    }
                    state.content_changed();
                }
                let active = self.active_tab_id() == tab_id && self.active_pane_id() == pane;
                if prune_selection(self, index, pane) && active {
                    ops::request_preview(self, &sender);
                }
            }
            AppMsg::RunAction(name) => actions::handle_action(&name, self, &sender),
            AppMsg::Status(text) => self.status(text),
            AppMsg::Error(text) => {
                self.status(text.clone());
                dialogs::show_error(&self.window, "HyprFiles", &text);
            }
            AppMsg::OpResult {
                id,
                ok,
                message,
                refresh,
            } => {
                self.finish_busy(id);
                if ok {
                    self.status(message);
                } else {
                    self.pending_select = None;
                    self.status(
                        message
                            .lines()
                            .next()
                            .unwrap_or("Operation failed")
                            .to_string(),
                    );
                    dialogs::show_error(&self.window, "Operation Failed", &message);
                }
                if refresh {
                    self.refresh_all_panes(&sender);
                }
            }
            AppMsg::UndoableOpDone {
                id,
                ok,
                message,
                refresh,
                entry,
            } => {
                self.finish_busy(id);
                if ok {
                    self.status(message);
                } else {
                    self.pending_select = None;
                    self.status(
                        message
                            .lines()
                            .next()
                            .unwrap_or("Operation failed")
                            .to_string(),
                    );
                    dialogs::show_error(&self.window, "Operation Failed", &message);
                }
                if let Some(entry) = entry {
                    self.record_undo(entry);
                }
                if refresh {
                    self.refresh_all_panes(&sender);
                }
            }
            AppMsg::Undo => start_undo_redo(self, true, &sender),
            AppMsg::Redo => start_undo_redo(self, false, &sender),
            AppMsg::UndoRedoDone {
                id,
                was_undo,
                entry,
                result,
            } => {
                self.finish_busy(id);
                self.undo_in_progress = false;
                match result {
                    Ok(message) => {
                        if was_undo {
                            self.push_redo(entry);
                        } else {
                            self.push_undo_preserving_redo(entry);
                        }
                        self.status(message);
                        self.refresh_all_panes(&sender);
                    }
                    Err(message) => {
                        // Put the entry back so a transient failure does not
                        // silently discard the user's undo/redo step.
                        if was_undo {
                            self.push_undo_preserving_redo(entry);
                        } else {
                            self.push_redo(entry);
                        }
                        let title = if was_undo {
                            "Undo Failed"
                        } else {
                            "Redo Failed"
                        };
                        self.status(message.clone());
                        dialogs::show_error(&self.window, title, &message);
                    }
                }
            }
            AppMsg::Transfer(event) => {
                self.handle_transfer_event(event, &sender);
            }
            AppMsg::SettingsSaved(result) => match result {
                Ok(()) => self.status("Settings saved".to_string()),
                Err(message) => {
                    self.status(message.clone());
                    dialogs::show_error(&self.window, "Settings", &message);
                }
            },
            AppMsg::ThemeChanged => refresh_palette(self),
            AppMsg::PortalAccentChanged(accent) => {
                if self.portal_accent != accent {
                    self.portal_accent = accent;
                    refresh_palette(self);
                }
            }
            AppMsg::SettingsChanged(boxed) => {
                let mut new_settings = *boxed;
                new_settings.validate();
                self.engine
                    .set_max_concurrent(new_settings.transfers.max_concurrent);
                let folders_first = new_settings.general.folders_first;
                self.sidebar_visible = new_settings.general.show_sidebar;
                self.inspector_visible = new_settings.general.show_inspector;
                self.thumbnails.px = new_settings.general.icon_size;
                self.settings = new_settings;
                for tab in &mut self.tabs {
                    for pane in &mut tab.panes {
                        pane.sort.folders_first = folders_first;
                        pane.content_changed();
                    }
                }
                self.window.remove_controller(&self.shortcuts_controller);
                let controller =
                    crate::build_shortcut_controller(&sender, &self.settings.shortcuts);
                self.window.add_controller(controller.clone());
                self.shortcuts_controller = controller;
                self.bump_path();
                self.bump_sidebar();
                ops::request_preview(self, &sender);
                self.persist_settings(&sender);
                self.status("Saving settings…".to_string());
            }
            AppMsg::BookmarksChanged => self.bump_sidebar(),
            AppMsg::DevicesChanged => spawn_devices_refresh(&sender),
            AppMsg::DevicesRefreshed(items) => {
                self.devices = items;
                self.bump_sidebar();
            }
            AppMsg::DeviceMountResult { result, opened_uri } => {
                match result {
                    Ok(_) => {
                        self.status("Volume operation completed".to_string());
                        if let Some(uri) = opened_uri {
                            let tab_id = self.active_tab_id();
                            let pane = self.active_pane_id();
                            navigate(self, tab_id, pane, Location::from_uri(&uri), true, &sender);
                        }
                    }
                    Err(err) => {
                        self.status(format!("Volume operation failed: {err}"));
                        dialogs::show_error(&self.window, "Removable Devices", &err);
                    }
                }
                sender.input(AppMsg::DevicesChanged);
            }
            AppMsg::PreviewReady {
                generation,
                content,
                metadata,
            } => {
                if generation != self.preview.generation {
                    return;
                }
                self.preview.loading = false;
                self.preview.cancel = None;
                self.preview.content = Some(content);
                self.preview.metadata = metadata;
                self.bump_inspector();
            }
            AppMsg::ThumbDone { uri } => {
                tracing::trace!(uri = %uri, "thumbnail ready");
                self.thumb_rev = self.thumb_rev.wrapping_add(1);
            }
            AppMsg::ChecksumDone {
                id,
                title,
                lines,
                errors,
            } => {
                self.finish_busy(id);
                let mut body = lines.join("\n");
                if !errors.is_empty() {
                    if !body.is_empty() {
                        body.push_str("\n\n");
                    }
                    body.push_str("Errors:\n");
                    body.push_str(&errors.join("\n"));
                }
                if body.is_empty() {
                    body = "No checksums were computed.".to_string();
                }
                self.status(format!("{title} complete"));
                dialogs::show_info(&self.window, &title, &body);
            }
            AppMsg::CompareDone { id, title, lines } => {
                self.finish_busy(id);
                self.status("Comparison complete".to_string());
                dialogs::show_info(&self.window, &title, &lines.join("\n"));
            }
            AppMsg::DuplicatesDone { id, report } => {
                self.finish_busy(id);
                let body = dialogs::duplicates::report_body(&report);
                self.status("Duplicate scan finished".to_string());
                dialogs::show_info(&self.window, "Duplicate Files", &body);
            }
            AppMsg::PermissionDone { id, ok, message } => {
                self.finish_busy(id);
                self.status(message.clone());
                if ok {
                    self.refresh_all_panes(&sender);
                } else {
                    dialogs::show_error(&self.window, "Permissions", &message);
                }
            }
            AppMsg::ArchiveDone {
                id,
                ok,
                title,
                message,
                refresh_uri: _,
            } => {
                self.finish_busy(id);
                self.status(title.clone());
                if ok {
                    dialogs::show_info(&self.window, &title, &message);
                } else {
                    dialogs::show_error(&self.window, &title, &message);
                }
                // Extraction and compression can add entries to the current
                // folder or to a new subfolder; refresh every visible pane.
                self.refresh_all_panes(&sender);
            }
            AppMsg::IndexDone { id, message } => {
                self.finish_busy(id);
                self.status(message.clone());
                dialogs::show_info(&self.window, "Search Index", &message);
            }
            AppMsg::BusyCancel => {
                for task in &self.busy {
                    task.cancel.store(true, Ordering::SeqCst);
                }
                if !self.busy.is_empty() {
                    self.status("Cancelling background task…".to_string());
                }
            }
            AppMsg::InfoDialog { title, body } => {
                dialogs::show_info(&self.window, &title, &body);
            }
            AppMsg::CloseWindow => {
                self.window.close();
            }
            AppMsg::DropUris {
                uris,
                target,
                action_copy_only,
            } => {
                if target.is_trash() || target.is_recent() {
                    sender.input(AppMsg::Status("This location is read-only".to_string()));
                    return;
                }
                let sources: Vec<Location> = uris
                    .iter()
                    .map(|uri| uri.trim())
                    .filter(|uri| !uri.is_empty())
                    .map(Location::from_uri)
                    .filter(|location| *location != target)
                    .collect();
                if sources.is_empty() {
                    sender.input(AppMsg::Status("Nothing to drop".to_string()));
                    return;
                }
                let kind = if action_copy_only {
                    TransferKind::Copy
                } else {
                    drag_transfer_kind(&sources, &target)
                };
                ops::submit_transfer_to(self, kind, sources, target, &sender);
                self.transfers_visible = true;
            }
            AppMsg::Paste { into, cut } => {
                let Some(clipboard) = self.clipboard.clone() else {
                    sender.input(AppMsg::Status("Clipboard is empty".to_string()));
                    return;
                };
                let destination = into.unwrap_or_else(|| self.location());
                let kind = if cut {
                    TransferKind::Move
                } else {
                    clipboard.kind
                };
                ops::submit_transfer_to(
                    self,
                    kind,
                    clipboard.sources.clone(),
                    destination,
                    &sender,
                );
                if kind == TransferKind::Move {
                    self.clipboard = None;
                }
                self.transfers_visible = true;
            }
            AppMsg::CopySelection { cut } => {
                let sources = self.selection();
                if sources.is_empty() {
                    sender.input(AppMsg::Status("Select one or more items first".to_string()));
                } else {
                    self.clipboard = Some(ClipboardState {
                        kind: if cut {
                            TransferKind::Move
                        } else {
                            TransferKind::Copy
                        },
                        sources,
                    });
                }
            }
            AppMsg::DuplicateSelection => {
                let locations = self.selection();
                if locations.is_empty() {
                    sender.input(AppMsg::Status(
                        "Select one or more items to duplicate".to_string(),
                    ));
                    return;
                }
                let count = locations.len();
                ops::start_undoable_task(
                    self,
                    if count == 1 {
                        "Duplicating item".to_string()
                    } else {
                        format!("Duplicating {count} items")
                    },
                    &sender,
                    true,
                    move |_| {
                        let mut pairs = Vec::new();
                        let mut done = 0usize;
                        let mut errors = Vec::new();
                        for location in &locations {
                            match hyprfiles_filesystem::duplicate(location) {
                                Ok(new_location) => {
                                    done += 1;
                                    pairs.push(FilePair {
                                        from: location.clone(),
                                        to: new_location,
                                    });
                                }
                                Err(err) => {
                                    errors.push(format!("{}: {err}", location.display_name()))
                                }
                            }
                        }
                        let entry = (!pairs.is_empty()).then(|| {
                            UndoEntry::new(
                                format!("Duplicate {} item(s)", pairs.len()),
                                UndoAction::Copy { pairs },
                            )
                        });
                        if errors.is_empty() {
                            (true, format!("Duplicated {done} item(s)"), entry)
                        } else {
                            (
                                false,
                                format!(
                                    "Duplicated {done} of {count} item(s):\n{}",
                                    errors.join("\n")
                                ),
                                entry,
                            )
                        }
                    },
                );
            }
            AppMsg::TrashSelection { confirmed } => {
                if !confirmed && self.settings.general.confirm_trash {
                    let count = self.selection().len();
                    if count == 0 {
                        sender.input(AppMsg::Status(
                            "Select one or more items to move to Trash".to_string(),
                        ));
                    } else {
                        let s = sender.clone();
                        dialogs::confirm(
                            &self.window,
                            "Move to Trash",
                            &format!(
                                "Move {count} {} to the Trash? You can restore them later from the Trash folder.",
                                if count == 1 { "item" } else { "items" }
                            ),
                            "Move to Trash",
                            false,
                            move || s.input(AppMsg::TrashSelection { confirmed: true }),
                        );
                    }
                } else {
                    trash_selection(self, &sender);
                }
            }
            AppMsg::DeleteSelection { skip_confirm } => {
                if !skip_confirm && self.settings.general.confirm_delete {
                    let count = self.selection().len();
                    if count == 0 {
                        sender.input(AppMsg::Status(
                            "Select one or more items to delete".to_string(),
                        ));
                    } else {
                        let s = sender.clone();
                        dialogs::confirm(
                            &self.window,
                            "Delete Permanently",
                            &format!(
                                "Permanently delete {count} {}? This cannot be undone. Folders are deleted with all their contents.",
                                if count == 1 { "item" } else { "items" }
                            ),
                            "Delete Permanently",
                            true,
                            move || s.input(AppMsg::DeleteSelection { skip_confirm: true }),
                        );
                    }
                } else {
                    delete_selection(self, &sender);
                }
            }
            AppMsg::CreateFolder {
                name,
                refresh_uri: _,
            } => {
                let name = name.trim().to_string();
                if let Err(err) = hyprfiles_filesystem::validate_name(&name) {
                    sender.input(AppMsg::Error(format!("Invalid folder name: {err}")));
                    return;
                }
                let parent = self.location();
                let target = parent.join(&name);
                if hyprfiles_filesystem::exists(&target) {
                    sender.input(AppMsg::Error(format!(
                        "A file or folder named “{name}” already exists here"
                    )));
                    return;
                }
                self.pending_select = Some(target);
                let label = format!("Creating folder {name}");
                ops::start_undoable_task(self, label, &sender, true, move |_| {
                    match hyprfiles_filesystem::create_directory(&parent, &name) {
                        Ok(location) => (
                            true,
                            format!("Created folder {}", location.display_name()),
                            Some(UndoEntry::new(
                                format!("Create folder {}", location.display_name()),
                                UndoAction::Create {
                                    entries: vec![CreatedEntry::Directory(location)],
                                },
                            )),
                        ),
                        Err(err) => (
                            false,
                            format!("Could not create folder “{name}”: {err}"),
                            None,
                        ),
                    }
                });
            }
            AppMsg::CreateFile {
                name,
                refresh_uri: _,
            } => {
                let name = name.trim().to_string();
                if let Err(err) = hyprfiles_filesystem::validate_name(&name) {
                    sender.input(AppMsg::Error(format!("Invalid file name: {err}")));
                    return;
                }
                let parent = self.location();
                let target = parent.join(&name);
                if hyprfiles_filesystem::exists(&target) {
                    sender.input(AppMsg::Error(format!(
                        "A file or folder named “{name}” already exists here"
                    )));
                    return;
                }
                self.pending_select = Some(target);
                let label = format!("Creating file {name}");
                ops::start_undoable_task(self, label, &sender, true, move |_| {
                    match hyprfiles_filesystem::create_file(&parent, &name) {
                        Ok(location) => (
                            true,
                            format!("Created file {}", location.display_name()),
                            Some(UndoEntry::new(
                                format!("Create file {}", location.display_name()),
                                UndoAction::Create {
                                    entries: vec![CreatedEntry::File(location)],
                                },
                            )),
                        ),
                        Err(err) => (
                            false,
                            format!("Could not create file “{name}”: {err}"),
                            None,
                        ),
                    }
                });
            }
            AppMsg::RenameTo {
                from,
                to,
                refresh_uri: _,
            } => {
                let Some(new_name) = to.basename() else {
                    sender.input(AppMsg::Error("Invalid target name".to_string()));
                    return;
                };
                if from == to {
                    return;
                }
                if let Err(err) = hyprfiles_filesystem::validate_name(&new_name) {
                    sender.input(AppMsg::Error(format!("Invalid name: {err}")));
                    return;
                }
                if hyprfiles_filesystem::exists(&to) {
                    sender.input(AppMsg::Error(format!(
                        "An item named “{new_name}” already exists here"
                    )));
                    return;
                }
                self.pending_select = Some(to.clone());
                let from_label = from.display_name();
                let label = format!("Renaming {from_label} to {new_name}");
                ops::start_undoable_task(self, label, &sender, true, move |_| {
                    match hyprfiles_filesystem::rename(&from, &new_name) {
                        Ok(location) => {
                            let entry = UndoEntry::new(
                                format!("Rename {from_label} to {}", location.display_name()),
                                UndoAction::Rename {
                                    pairs: vec![FilePair {
                                        from: from.clone(),
                                        to: location.clone(),
                                    }],
                                },
                            );
                            (
                                true,
                                format!("Renamed to {}", location.display_name()),
                                Some(entry),
                            )
                        }
                        Err(err) => (
                            false,
                            format!("Could not rename “{from_label}” to “{new_name}”: {err}"),
                            None,
                        ),
                    }
                });
            }
            AppMsg::BulkRenameApply { pairs, refresh_uri } => {
                ops::start_bulk_rename(self, pairs, refresh_uri, &sender);
            }
            AppMsg::CreateSymlink {
                target,
                name,
                refresh_uri: _,
            } => {
                let parent = self.location();
                let target_location =
                    if target.contains("://") || target.starts_with('/') || target.starts_with('~')
                    {
                        Location::parse(&target).unwrap_or_else(|_| Location::from_path(&target))
                    } else {
                        parent.join(&target)
                    };
                let name = name.trim().to_string();
                if let Err(err) = hyprfiles_filesystem::validate_name(&name) {
                    sender.input(AppMsg::Error(format!("Invalid link name: {err}")));
                    return;
                }
                let link = parent.join(&name);
                if hyprfiles_filesystem::exists(&link) {
                    sender.input(AppMsg::Error(format!(
                        "An item named “{name}” already exists here"
                    )));
                    return;
                }
                self.pending_select = Some(link);
                let label = format!("Creating link {name}");
                ops::start_undoable_task(self, label, &sender, true, move |_| {
                    match hyprfiles_filesystem::create_symlink(
                        &target_location,
                        &parent,
                        Some(&name),
                    ) {
                        Ok(location) => (
                            true,
                            format!("Created link {}", location.display_name()),
                            Some(UndoEntry::new(
                                format!("Create link {}", location.display_name()),
                                UndoAction::Create {
                                    entries: vec![CreatedEntry::Symlink {
                                        link: location,
                                        target: target_location,
                                    }],
                                },
                            )),
                        ),
                        Err(err) => (
                            false,
                            format!("Could not create link “{name}”: {err}"),
                            None,
                        ),
                    }
                });
            }
            AppMsg::RestoreTrash {
                locations,
                refresh_uri,
            } => {
                let _ = refresh_uri;
                if locations.is_empty() {
                    sender.input(AppMsg::Status(
                        "Select one or more trashed items to restore".to_string(),
                    ));
                    return;
                }
                let count = locations.len();
                let label = if count == 1 {
                    format!("Restoring {}", locations[0].display_name())
                } else {
                    format!("Restoring {count} items")
                };
                ops::start_undoable_task(self, label, &sender, true, move |_| {
                    let mut pairs = Vec::new();
                    let mut done = 0usize;
                    let mut errors = Vec::new();
                    for location in &locations {
                        match hyprfiles_filesystem::restore_from_trash(location) {
                            Ok(restored) => {
                                done += 1;
                                pairs.push(TrashPair {
                                    original: restored,
                                    trash: location.clone(),
                                });
                            }
                            Err(err) => errors.push(format!("{}: {err}", location.display_name())),
                        }
                    }
                    let entry = (!pairs.is_empty()).then(|| {
                        UndoEntry::new(
                            format!("Restore {} item(s) from Trash", pairs.len()),
                            UndoAction::RestoreTrash { pairs },
                        )
                    });
                    if errors.is_empty() {
                        (true, format!("Restored {done} item(s) from Trash"), entry)
                    } else {
                        (
                            false,
                            format!(
                                "Restored {done} of {count} item(s) from Trash:\n{}",
                                errors.join("\n")
                            ),
                            entry,
                        )
                    }
                });
            }
            AppMsg::OpenContaining { location } => {
                let Some(parent) = location.parent() else {
                    sender.input(AppMsg::Status(
                        "This item has no containing folder".to_string(),
                    ));
                    return;
                };
                let tab_id = self.active_tab_id();
                let pane = self.active_pane_id();
                navigate(self, tab_id, pane, parent, true, &sender);
                self.pending_select = Some(location);
            }
            AppMsg::RemoveBookmark(index) => {
                if index < self.settings.bookmarks.len() {
                    let removed = self.settings.bookmarks.remove(index);
                    self.bump_sidebar();
                    self.persist_settings(&sender);
                    self.status(format!("Removed bookmark “{}”", removed.name));
                }
            }
            AppMsg::ConflictResolved {
                job_id,
                decision,
                apply_all,
            } => {
                if apply_all && let Err(err) = self.engine.set_auto_conflict(job_id, Some(decision))
                {
                    self.status(format!("Could not set conflict policy: {err}"));
                }
                if let Err(err) = self.engine.resolve_conflict(job_id, decision) {
                    self.status(format!("Could not resolve conflict: {err}"));
                }
                if let Some(job) = self.job_mut(job_id) {
                    job.conflict_waiting = false;
                }
                self.bump_transfers();
            }
            AppMsg::ConflictDialogClosed => {
                self.dialog_open.set(false);
                dialogs::conflict::show_next(self, &sender);
            }
            AppMsg::ApplyPermissions {
                path,
                mode,
                recursive,
                confirmed,
            } => {
                ops::start_permissions(self, path, mode, recursive, confirmed, &sender);
            }
            AppMsg::ChecksumsRequested { files, algorithms } => {
                ops::start_checksums(self, files, algorithms, &sender);
            }
            AppMsg::DuplicatesRequested { root, min_size } => {
                ops::start_duplicates(self, root, min_size, &sender);
            }
            AppMsg::ExtractRequested {
                archive,
                destination,
                password,
                overwrite,
            } => {
                ops::start_extract(self, archive, destination, password, overwrite, &sender);
            }
            AppMsg::CompressRequested {
                format,
                destination,
                sources,
                password,
                overwrite,
                store_only,
            } => {
                ops::start_compress(
                    self,
                    format,
                    destination,
                    sources,
                    password,
                    overwrite,
                    store_only,
                    &sender,
                );
            }
            AppMsg::DeviceAction { id, action } => {
                let label = match action {
                    DeviceOp::Mount => "Mounting volume…",
                    DeviceOp::Unmount => "Unmounting volume…",
                    DeviceOp::Eject => "Ejecting volume…",
                };
                self.status(label.to_string());
                let sender = sender.clone();
                let _ = std::thread::Builder::new()
                    .name("hyprfiles-device-op".to_string())
                    .spawn(move || {
                        let timeout = Duration::from_secs(60);
                        let result = match action {
                            DeviceOp::Mount => hyprfiles_devices::mount_item_blocking(&id, timeout),
                            DeviceOp::Unmount => {
                                hyprfiles_devices::unmount_item_blocking(&id, false, timeout)
                                    .map(|_| None)
                            }
                            DeviceOp::Eject => {
                                hyprfiles_devices::eject_item_blocking(&id, timeout).map(|_| None)
                            }
                        };
                        let (result, opened_uri) = match result {
                            Ok(Some(uri)) => (Ok(Some(uri.clone())), Some(uri)),
                            Ok(None) => (Ok(None), None),
                            Err(err) => (Err(err.to_string()), None),
                        };
                        sender.input(AppMsg::DeviceMountResult { result, opened_uri });
                    });
            }
        }
        self.sync_directory_watches(&sender);
    }

    fn update_view(&self, widgets: &mut Self::Widgets, sender: ComponentSender<Self>) {
        crate::view_sync::sync_all(self, widgets, &sender);
    }

    fn shutdown(&mut self, widgets: &mut Self::Widgets, _output: Sender<Self::Output>) {
        widgets.inspector_player.borrow_mut().take();
        if let Some(settings) = &self.gtk_settings {
            for id in self.gtk_signal_ids.drain(..) {
                settings.disconnect(id);
            }
        }
        if let (Some(settings), Some(id)) = (&self.desktop_settings, self.desktop_signal_id.take())
        {
            settings.disconnect(id);
        }
        if let (Some(proxy), Some(id)) = (&self.portal_proxy, self.portal_signal_id.take()) {
            proxy.disconnect(id);
        }
        if let (Some(monitor), Some(id)) = (&self.dank_monitor, self.dank_monitor_id.take()) {
            monitor.disconnect(id);
            monitor.cancel();
        }
        self.directory_watchers.shutdown();
        if let Some(timer) = self.directory_refresh_timer.take() {
            timer.remove();
        }
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_remove_provider_for_display(&display, &self.palette_provider);
            gtk::style_context_remove_provider_for_display(&display, &self.dank_provider);
            gtk::style_context_remove_provider_for_display(&display, &self.accent_provider);
        }
        self.engine.cancel_all();
        for task in &self.busy {
            task.cancel.store(true, Ordering::SeqCst);
        }
        if let Some(cancel) = &self.preview.cancel {
            cancel.store(true, Ordering::SeqCst);
        }
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                pane.cancel_search();
            }
        }
    }
}
