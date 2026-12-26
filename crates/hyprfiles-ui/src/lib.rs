//! GTK4/Relm4 user interface for HyprFiles.
//!
//! The UI is a thin rendering layer: all state lives in [`AppModel`], every
//! background filesystem operation runs on a worker thread and reports back
//! as an [`AppMsg`], and GTK's main loop is never blocked by disk or network
//! access.

mod actions;
mod app;
mod build;
mod cells;
mod dialogs;
mod icons;
mod inspector;
mod model;
mod msg;
mod ops;
mod palette;
mod pane;
mod player;
mod search_ui;
mod sidebar;
mod thumbs;
mod transfers_ui;
mod util;
mod view_sync;
mod views;
mod watcher;
mod widgets;

pub use app::AppInit;
pub use hyprfiles_core::Location;
pub use model::AppModel;
pub use msg::AppMsg;

/// Application identifier shared by the window, desktop file and D-Bus name.
pub const APP_ID: &str = "io.github.hyprfiles.HyprFiles";

/// Layout and structural state stylesheet. All colours reference semantic
/// aliases generated at runtime from the active theme/desktop palette — no
/// literal colour values are defined here — so GTK recomputes them whenever
/// the active theme, colour scheme or accent changes. The probe rule keeps the
/// raw GTK named colours so `palette.rs` can resolve the active theme values
/// for diagnostics and the generated application icon.
const APP_CSS: &str = r#"
.hyprfiles-palette-probe {
    color: @theme_fg_color;
    background-color: alpha(@theme_bg_color, 0.0);
}
.hyprfiles-pane.active-pane {
    box-shadow: inset 0 0 0 2px @hpf_accent_bg;
}
gridview.hyprfiles-view > child:selected,
gridview.hyprfiles-view > child:selected:focus,
columnview.hyprfiles-list row:selected,
columnview.hyprfiles-list row:selected:focus {
    background-color: @hpf_accent_bg;
    color: @hpf_accent_fg;
}
gridview.hyprfiles-view > child:selected:hover,
columnview.hyprfiles-list row:selected:hover {
    background-color: alpha(@hpf_accent_bg, 0.92);
    color: @hpf_accent_fg;
}
.hyprfiles-tab {
    border-radius: 6px;
}
.hyprfiles-tab-active {
    background-color: @hpf_accent_bg;
    color: @hpf_accent_fg;
    font-weight: 600;
}
.hyprfiles-sidebar-row.active-place {
    background-color: @hpf_accent_bg;
    color: @hpf_accent_fg;
    font-weight: 600;
}
.hyprfiles-tab-label {
    padding: 2px 8px;
    min-height: 24px;
}
.hyprfiles-tab-close {
    padding: 2px 4px;
    min-height: 20px;
    min-width: 20px;
}
.hyprfiles-crumb {
    padding: 2px 6px;
    min-height: 24px;
}
.hyprfiles-tabbar {
    border-bottom: 1px solid @hpf_border;
}
.hyprfiles-statusbar {
    border-top: 1px solid @hpf_border;
}
.hyprfiles-transfers {
    border-top: 1px solid @hpf_border;
}
.hyprfiles-transfer-row {
    padding: 4px 0;
}
.hyprfiles-preview-text {
    font-family: monospace;
}
.hyprfiles-player-video {
    background-color: @hpf_view_bg;
    border-radius: 6px;
}
.hyprfiles-player-audio {
    background-color: alpha(@hpf_window_fg, 0.04);
    border-radius: 8px;
    padding: 14px;
}
.hyprfiles-player-status {
    font-size: smaller;
}
.hyprfiles-keycap {
    font-family: monospace;
    background-color: alpha(@hpf_window_fg, 0.10);
    color: @hpf_window_fg;
    padding: 1px 6px;
    border-radius: 4px;
}
.hyprfiles-small-button {
    padding: 1px 6px;
    min-height: 20px;
}
.hyprfiles-cell {
    border-radius: 6px;
}
.hyprfiles-palette-list row {
    border-radius: 6px;
}
.hyprfiles-sort-button {
    padding: 2px 8px;
    min-height: 24px;
}
.hyprfiles-list-header {
    border-bottom: 1px solid @hpf_border;
}
columnview.hyprfiles-list header {
    min-height: 0;
    padding: 0;
    margin: 0;
    border: none;
}
columnview.hyprfiles-list header * {
    min-height: 0;
    min-width: 0;
    padding: 0;
    margin: 0;
    border: none;
    font-size: 1px;
}
"#;

/// Register the application's layout stylesheet for the current display.
pub fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(APP_CSS);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn known_actions() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = dialogs::palette::COMMANDS
        .iter()
        .map(|command| command.action)
        .collect();
    for extra in actions::EXTRA_ACTIONS {
        if !names.contains(extra) {
            names.push(extra);
        }
    }
    names
}

/// Install one `gio::SimpleAction` per named window action. Every action
/// forwards a [`AppMsg::RunAction`] to the component so keyboard shortcuts,
/// menus, context menus and the command palette share one implementation.
pub fn install_window_actions(
    window: &gtk::ApplicationWindow,
    sender: &relm4::ComponentSender<AppModel>,
) {
    use gtk::gio::prelude::*;
    for action in known_actions() {
        let Some(name) = action.strip_prefix("win.") else {
            continue;
        };
        let simple = gtk::gio::SimpleAction::new(name, None);
        let s = sender.clone();
        let full = action.to_string();
        simple.connect_activate(move |_, _| {
            s.input(AppMsg::RunAction(full.clone()));
        });
        window.add_action(&simple);
    }
}

/// Actions that remain available while an entry or search box has keyboard
/// focus. Every other shortcut is left to the focused text widget so normal
/// editing keys (Ctrl+A, Ctrl+C, Ctrl+V, ...) keep working.
const TEXT_SAFE_ACTIONS: &[&str] = &[
    "win.location",
    "win.find",
    "win.search",
    "win.command-palette",
    "win.quit",
];

/// Build a window-scoped shortcut controller from the user's key map. Empty
/// accelerators disable an action; entries naming unknown actions or invalid
/// accelerator strings are ignored with a warning.
pub fn build_shortcut_controller(
    sender: &relm4::ComponentSender<AppModel>,
    shortcuts: &std::collections::BTreeMap<String, String>,
) -> gtk::ShortcutController {
    use gtk::prelude::*;
    let controller = gtk::ShortcutController::new();
    controller.set_scope(gtk::ShortcutScope::Global);
    let known = known_actions();
    for (action, accel) in shortcuts {
        if !known.contains(&action.as_str()) {
            continue;
        }
        let trimmed = accel.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(trigger) = gtk::ShortcutTrigger::parse_string(trimmed) else {
            tracing::warn!(%action, accelerator = %trimmed, "ignoring invalid shortcut accelerator");
            continue;
        };
        let sender = sender.clone();
        let name = action.clone();
        let callback = gtk::CallbackAction::new(move |widget, _| {
            let focused = widget
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok())
                .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window));
            let typing = focused
                .as_ref()
                .is_some_and(|focus| focus.is::<gtk::Editable>());
            if typing && !TEXT_SAFE_ACTIONS.contains(&name.as_str()) {
                return gtk::glib::Propagation::Proceed;
            }
            sender.input(AppMsg::RunAction(name.clone()));
            gtk::glib::Propagation::Stop
        });
        controller.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(callback)));
    }
    controller
}

/// Open another independent HyprFiles window in the same application.
pub fn open_new_window(app: &gtk::Application, start_location: Location) {
    use gtk::prelude::*;
    use relm4::{ComponentBuilder, ComponentController};
    let mut controller = ComponentBuilder::<AppModel>::default()
        .launch(AppInit { start_location })
        .detach();
    let window = controller.widget().clone();
    app.add_window(&window);
    // Keep the Relm4 runtime attached to the controller's lifetime; dropping a
    // detached controller without this shuts the component service down.
    controller.detach_runtime();
    window.present();
}

/// Run the GTK application starting at `start_location`.
pub fn run(start_location: Location) {
    tracing::info!(location = %start_location.display_path(), "starting HyprFiles");
    // Only hand the program name to GApplication: the location is handled by
    // HyprFiles itself, not by GApplication's file-open machinery.
    let program = std::env::args()
        .next()
        .unwrap_or_else(|| "hyprfiles".to_string());
    let app = relm4::RelmApp::new(APP_ID);
    // Each invocation is an independent process (NON_UNIQUE) so opening a
    // folder from the terminal or desktop always opens a fresh window.
    {
        use gtk::prelude::*;
        relm4::main_application().set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
    }
    let app = app.with_args(vec![program]);
    install_css();
    app.run::<AppModel>(AppInit { start_location });
}
