//! Keeps the pane widgets in sync with the model for the active tab.

use crate::cells::ViewCtx;
use crate::model::{AppModel, PaneId, PaneState};
use crate::views;
use crate::widgets::{PaneWidgets, ViewSignature};
use gtk::prelude::*;
use hyprfiles_core::{FileEntry, ViewKind};
use relm4::ComponentSender;

/// Repopulate the store, rebuild the view when its signature changed, restore
/// selection and pick the right placeholder page.
pub fn sync_pane(
    model: &AppModel,
    pane_id: PaneId,
    ws: &PaneWidgets,
    sender: &ComponentSender<AppModel>,
) {
    let tab = model.active_tab();
    let state = tab.pane(pane_id);
    *ws.location_shared.borrow_mut() = state.location.clone();

    ws.root.remove_css_class("active-pane");
    if tab.dual && tab.active_pane == pane_id {
        ws.root.add_css_class("active-pane");
    }

    let entries = state.visible_entries();
    let tab_changed = ws.last_tab_id.get() != tab.id;
    let content_changed = ws.last_content_rev.get() != state.content_rev || tab_changed;

    let general = &model.settings.general;
    let sig = ViewSignature {
        kind: state.view,
        icon_size: general.icon_size as i32,
        show_permissions: general.show_permissions,
        thumbnails: general.thumbnails,
        compact: state.view == ViewKind::Compact,
    };
    let sig_changed = ws.view_signature.borrow().as_ref() != Some(&sig);
    let rebuild_view = sig_changed || ws.scroller.child().is_none();
    // Preserve the scroll offset across soft listing refreshes and live
    // directory monitor updates (same tab, existing content).
    let preserved_scroll =
        (content_changed && !tab_changed && ws.last_content_rev.get() != u64::MAX)
            .then(|| ws.scroller.vadjustment().value());

    if content_changed {
        ws.store.remove_all();
        ws.suppress_selection.set(true);
        for entry in &entries {
            let object = gtk::glib::BoxedAnyObject::new(entry.clone());
            ws.store.append(&object);
        }
        ws.suppress_selection.set(false);
        ws.last_content_rev.set(state.content_rev);
        ws.last_tab_id.set(tab.id);
    }

    if rebuild_view {
        let ctx = ViewCtx {
            sender: sender.clone(),
            pane: pane_id,
            store: ws.store.clone(),
            selection: ws.selection.clone(),
            thumbs: sig.thumbnails.then(|| model.thumbnails.clone()),
            icon_size: sig.icon_size,
            compact: sig.compact,
            show_permissions: sig.show_permissions,
        };
        let view = views::build_view(state.view, &ctx);
        ws.scroller.set_child(Some(&view));
        *ws.view_signature.borrow_mut() = Some(sig);
    }

    if content_changed || rebuild_view || ws.last_selection_rev.get() != state.selection_rev {
        apply_selection(ws, state, &entries);
    }
    if let Some(value) = preserved_scroll {
        let adjustment = ws.scroller.vadjustment();
        gtk::glib::idle_add_local_once(move || {
            let max = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            adjustment.set_value(value.clamp(adjustment.lower(), max));
        });
    }

    let searching = state.search.active && state.search.recursive && state.search.searching;
    let loading_page = entries.is_empty() && (state.loading || searching);
    if state.error.is_some() && entries.is_empty() && !state.loading && !searching {
        ws.error_label
            .set_label(state.error.as_deref().unwrap_or("Unknown error"));
        ws.stack.set_visible_child_name("error");
    } else if loading_page {
        let text = if searching {
            "Searching…".to_string()
        } else {
            "Loading…".to_string()
        };
        ws.loading_label.set_label(&text);
        ws.stack.set_visible_child_name("loading");
    } else if entries.is_empty() {
        let text = if state.search.active && state.search.has_filters() {
            "No matching files"
        } else if state.location.is_trash() {
            "Trash is empty"
        } else if state.location.is_recent() {
            "No recent files"
        } else {
            "This folder is empty"
        };
        ws.empty_label.set_label(text);
        ws.stack.set_visible_child_name("empty");
    } else {
        ws.stack.set_visible_child_name("content");
    }
    if loading_page {
        ws.loading_spinner.start();
    } else {
        ws.loading_spinner.stop();
    }
}

fn apply_selection(ws: &PaneWidgets, state: &PaneState, entries: &[FileEntry]) {
    ws.suppress_selection.set(true);
    ws.selection.unselect_all();
    for location in &state.selection {
        if let Some(position) = entries.iter().position(|entry| &entry.location == location) {
            ws.selection.select_item(position as u32, false);
        }
    }
    ws.suppress_selection.set(false);
    ws.last_selection_rev.set(state.selection_rev);
}
