//! Widget handles owned by the application window.

use hyprfiles_core::{Location, ViewKind};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Signature of a built view; when it changes the pane rebuilds its view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewSignature {
    pub kind: ViewKind,
    pub icon_size: i32,
    pub show_permissions: bool,
    pub thumbnails: bool,
    pub compact: bool,
}

pub struct HeaderWidgets {
    pub back: gtk::Button,
    pub forward: gtk::Button,
    pub up: gtk::Button,
    pub home: gtk::Button,
    pub path_stack: gtk::Stack,
    pub breadcrumbs: gtk::Box,
    pub breadcrumbs_scroll: gtk::ScrolledWindow,
    pub location_entry: gtk::Entry,
    pub search_toggle: gtk::ToggleButton,
    pub view_grid: gtk::ToggleButton,
    pub view_list: gtk::ToggleButton,
    pub view_compact: gtk::ToggleButton,
    pub dual_toggle: gtk::ToggleButton,
    pub inspector_toggle: gtk::ToggleButton,
    pub sidebar_toggle: gtk::ToggleButton,
    /// Guard set while syncing toggle states from the model.
    pub guard: Rc<Cell<bool>>,
}

pub struct SearchWidgets {
    pub revealer: gtk::Revealer,
    pub entry: gtk::SearchEntry,
    pub recursive: gtk::ToggleButton,
    pub hidden: gtk::ToggleButton,
    pub case_sensitive: gtk::ToggleButton,
    pub regex: gtk::ToggleButton,
    pub use_index: gtk::ToggleButton,
    pub kind: gtk::DropDown,
    pub extensions: gtk::Entry,
    pub min_size: gtk::Entry,
    pub mime: gtk::Entry,
    pub modified: gtk::DropDown,
    pub status: gtk::Label,
    pub spinner: gtk::Spinner,
    pub guard: Rc<Cell<bool>>,
    pub last_active: Cell<bool>,
}

pub struct PaneWidgets {
    pub root: gtk::Box,
    pub stack: gtk::Stack,
    pub loading_label: gtk::Label,
    pub loading_spinner: gtk::Spinner,
    pub error_label: gtk::Label,
    pub empty_label: gtk::Label,
    pub scroller: gtk::ScrolledWindow,
    pub store: gtk::gio::ListStore,
    pub selection: gtk::MultiSelection,
    pub last_content_rev: Cell<u64>,
    pub last_tab_id: Cell<u64>,
    pub last_selection_rev: Cell<u64>,
    pub last_view_visible: Cell<bool>,
    pub view_signature: RefCell<Option<ViewSignature>>,
    pub suppress_selection: Rc<Cell<bool>>,
    pub location_shared: Rc<RefCell<Location>>,
}

pub struct AppWidgets {
    pub window: gtk::ApplicationWindow,
    pub header: HeaderWidgets,
    pub tab_bar: gtk::Box,
    pub tabs_rev: Cell<u64>,
    pub sidebar_root: gtk::ScrolledWindow,
    pub sidebar_rows: gtk::Box,
    pub sidebar_rev: Cell<u64>,
    pub sidebar_targets: Rc<RefCell<Vec<Location>>>,
    pub search: SearchWidgets,
    pub panes: [PaneWidgets; 2],
    pub panes_paned: gtk::Paned,
    pub inner_paned: gtk::Paned,
    pub main_paned: gtk::Paned,
    pub inspector_scroll: gtk::ScrolledWindow,
    pub inspector_box: gtk::Box,
    pub inspector_player: Rc<RefCell<Option<crate::player::MediaPlayer>>>,
    pub inspector_rev: Cell<u64>,
    pub path_rev: Cell<u64>,
    pub last_dual: Cell<bool>,
    pub last_inspector: Cell<bool>,
    pub last_sidebar: Cell<bool>,
    pub last_editing: Cell<bool>,
    pub thumb_rev: Cell<u64>,
    pub focus_rev: Cell<u64>,
    pub theme_rev: Cell<u64>,
    pub location_editing_rev: Cell<u64>,
    pub transfers_revealer: gtk::Revealer,
    pub transfers_box: gtk::Box,
    pub transfers_rev: Cell<u64>,
    pub status_left: gtk::Label,
    pub status_busy_box: gtk::Box,
    pub status_busy_spinner: gtk::Spinner,
    pub status_busy_label: gtk::Label,
    pub status_busy_cancel: gtk::Button,
    pub status_right: gtk::Label,
    pub transfers_button: gtk::Button,
    pub search_rev: Cell<u64>,
}

/// Context passed to the view builder while constructing widgets.
#[derive(Clone)]
pub struct BuildCtx {
    pub sender: relm4::ComponentSender<crate::AppModel>,
}
