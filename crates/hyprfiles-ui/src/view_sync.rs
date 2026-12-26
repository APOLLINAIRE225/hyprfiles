//! Synchronizes the persistent chrome (header, tabs, panes, inspector,
//! transfers, status bar) with the model after every message.

use crate::model::{AppModel, AppMsg, PaneId};
use crate::widgets::AppWidgets;
use crate::{icons, inspector, pane, search_ui, sidebar, transfers_ui};
use gtk::prelude::*;
use hyprfiles_core::ViewKind;
use relm4::ComponentSender;

fn sync_header(model: &AppModel, widgets: &mut AppWidgets, sender: &ComponentSender<AppModel>) {
    let tab = model.active_tab();
    let active_pane = tab.active_pane;
    let pane_state = tab.active();
    let h = &widgets.header;

    if widgets.path_rev.get() != model.path_rev {
        widgets.path_rev.set(model.path_rev);
        while let Some(child) = h.breadcrumbs.first_child() {
            h.breadcrumbs.remove(&child);
        }
        let crumbs = pane_state.location.breadcrumbs();
        if crumbs.is_empty() {
            let label = gtk::Label::new(Some(&pane_state.location.display_name()));
            label.add_css_class("heading");
            h.breadcrumbs.append(&label);
        }
        for (index, crumb) in crumbs.iter().enumerate() {
            if index > 0 {
                let sep = gtk::Label::new(Some("›"));
                sep.add_css_class("dim-label");
                sep.set_margin_start(2);
                sep.set_margin_end(2);
                h.breadcrumbs.append(&sep);
            }
            let button = gtk::Button::with_label(&crumb.label);
            button.add_css_class("flat");
            button.add_css_class("hyprfiles-crumb");
            button.set_tooltip_text(Some(&crumb.location.display_path()));
            let s = sender.clone();
            let tab_id = tab.id;
            let location = crumb.location.clone();
            button.connect_clicked(move |_| {
                s.input(AppMsg::Navigate {
                    tab_id,
                    pane: active_pane,
                    location: location.clone(),
                    record: true,
                });
            });
            h.breadcrumbs.append(&button);
        }
        let adjustment = h.breadcrumbs_scroll.hadjustment();
        gtk::glib::idle_add_local_once(move || {
            let target = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            adjustment.set_value(target);
        });
    }

    if model.location_editing {
        h.path_stack.set_visible_child_name("entry");
        if !widgets.last_editing.get() {
            h.location_entry
                .set_text(&pane_state.location.display_path());
            h.location_entry.grab_focus();
            h.location_entry.select_region(0, -1);
        }
    } else {
        h.path_stack.set_visible_child_name("breadcrumbs");
    }
    widgets.last_editing.set(model.location_editing);

    h.guard.set(true);
    h.search_toggle.set_active(pane_state.search.active);
    h.view_grid.set_active(pane_state.view == ViewKind::Grid);
    h.view_list.set_active(pane_state.view == ViewKind::List);
    h.view_compact
        .set_active(pane_state.view == ViewKind::Compact);
    h.dual_toggle.set_active(tab.dual);
    h.inspector_toggle.set_active(model.inspector_visible);
    h.sidebar_toggle.set_active(model.sidebar_visible);
    h.back.set_sensitive(pane_state.history.can_go_back());
    h.forward.set_sensitive(pane_state.history.can_go_forward());
    h.up.set_sensitive(pane_state.location.parent().is_some());
    h.guard.set(false);
}

fn sync_tabs(model: &AppModel, widgets: &mut AppWidgets, sender: &ComponentSender<AppModel>) {
    if widgets.tabs_rev.get() == model.tabs_rev {
        return;
    }
    widgets.tabs_rev.set(model.tabs_rev);
    while let Some(child) = widgets.tab_bar.first_child() {
        widgets.tab_bar.remove(&child);
    }
    for (index, tab) in model.tabs.iter().enumerate() {
        let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        holder.add_css_class("hyprfiles-tab");
        if index == model.active_tab {
            holder.add_css_class("hyprfiles-tab-active");
        }
        let label = gtk::Button::with_label(&tab.title());
        label.add_css_class("flat");
        label.add_css_class("hyprfiles-tab-label");
        label.set_tooltip_text(Some(&tab.active().location.display_path()));
        {
            let s = sender.clone();
            label.connect_clicked(move |_| s.input(AppMsg::SelectTab(index)));
        }
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("hyprfiles-tab-close");
        close.set_tooltip_text(Some("Close tab"));
        {
            let s = sender.clone();
            close.connect_clicked(move |_| s.input(AppMsg::CloseTab(index)));
        }
        holder.append(&label);
        holder.append(&close);
        widgets.tab_bar.append(&holder);
    }
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.add_css_class("flat");
    add.set_tooltip_text(Some("New tab"));
    {
        let s = sender.clone();
        add.connect_clicked(move |_| {
            s.input(AppMsg::NewTab {
                location: None,
                duplicate: false,
            })
        });
    }
    widgets.tab_bar.append(&add);
}

fn sync_status(model: &AppModel, widgets: &mut AppWidgets) {
    let pane_state = model.active_pane();
    let entries = pane_state.visible_entries();
    let selected = pane_state
        .selection
        .iter()
        .filter(|location| entries.iter().any(|entry| &entry.location == *location))
        .count();
    let info = if selected > 0 {
        format!("{selected} of {} selected", entries.len())
    } else if entries.len() == 1 {
        "1 item".to_string()
    } else {
        format!("{} items", entries.len())
    };
    let left = if model.status.is_empty() {
        info.clone()
    } else {
        model.status.clone()
    };
    if widgets.status_left.label().as_str() != left.as_str() {
        widgets.status_left.set_label(&left);
    }
    let mut right_parts: Vec<String> = Vec::new();
    if !model.status.is_empty() {
        right_parts.push(info);
    }
    if pane_state.search.active && pane_state.search.recursive && pane_state.is_searching() {
        right_parts.push("Searching…".to_string());
    }
    if let Some(usage) = &pane_state.usage {
        right_parts.push(usage.clone());
    }
    let active_jobs = model.active_job_count();
    if active_jobs > 0 {
        right_parts.push(format!("{active_jobs} active transfer(s)"));
    }
    if let Some(entry) = model.undo_stack.last() {
        right_parts.push(format!("Undo: {}", entry.label));
    }
    let right = right_parts.join("  ·  ");
    if widgets.status_right.label().as_str() != right.as_str() {
        widgets.status_right.set_label(&right);
    }
    if let Some(task) = model.busy.last() {
        widgets.status_busy_box.set_visible(true);
        if widgets.status_busy_label.label().as_str() != task.label.as_str() {
            widgets.status_busy_label.set_label(&task.label);
        }
        widgets.status_busy_spinner.start();
    } else {
        widgets.status_busy_box.set_visible(false);
        widgets.status_busy_spinner.stop();
    }
    let transfers_label = if active_jobs > 0 {
        format!("Transfers ({active_jobs})")
    } else {
        "Transfers".to_string()
    };
    if widgets
        .transfers_button
        .label()
        .as_ref()
        .map(|label| label.as_str())
        != Some(transfers_label.as_str())
    {
        widgets.transfers_button.set_label(&transfers_label);
    }
}

fn sync_chrome(model: &AppModel, widgets: &mut AppWidgets) {
    // Sidebar visibility
    let has_sidebar = widgets.main_paned.start_child().is_some();
    if model.sidebar_visible && !has_sidebar {
        widgets
            .main_paned
            .set_start_child(Some(&widgets.sidebar_root));
        widgets.main_paned.set_position(230);
    } else if !model.sidebar_visible && has_sidebar {
        widgets.main_paned.set_start_child(None::<&gtk::Widget>);
    }

    // Inspector visibility
    if model.inspector_visible {
        widgets.inspector_scroll.set_visible(true);
        if widgets.inner_paned.end_child().is_none() {
            widgets
                .inner_paned
                .set_end_child(Some(&widgets.inspector_scroll));
            let width = widgets.inner_paned.width();
            if width > 600 {
                widgets.inner_paned.set_position(width - 350);
            }
        }
    } else {
        widgets.inspector_scroll.set_visible(false);
        if widgets.inner_paned.end_child().is_some() {
            widgets.inner_paned.set_end_child(None::<&gtk::Widget>);
        }
    }

    widgets
        .transfers_revealer
        .set_reveal_child(model.transfers_visible);
}

fn cell_widgets(root: &gtk::Widget) -> Option<(gtk::Stack, gtk::Label)> {
    let stack = root.first_child()?.downcast::<gtk::Stack>().ok()?;
    let label = stack.next_sibling()?.downcast::<gtk::Label>().ok()?;
    Some((stack, label))
}

fn visit_cells(widget: &gtk::Widget, visit: &mut dyn FnMut(&gtk::Widget)) {
    if widget.has_css_class("hyprfiles-cell") {
        visit(widget);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        visit_cells(&current, visit);
        child = current.next_sibling();
    }
}

/// Update picture widgets of already realized grid cells after a thumbnail
/// worker reported that a cached image became available.
fn refresh_thumbnails(model: &AppModel, pane_id: PaneId, ws: &crate::widgets::PaneWidgets) {
    let Some(view) = ws.scroller.child() else {
        return;
    };
    let entries = model.active_tab().pane(pane_id).visible_entries();
    let thumbs = &model.thumbnails;
    let mut stack_list: Vec<(gtk::Stack, String)> = Vec::new();
    visit_cells(&view, &mut |cell| {
        if let Some((stack, label)) = cell_widgets(cell) {
            stack_list.push((stack, label.text().to_string()));
        }
    });
    for (stack, name) in stack_list {
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.name == name && icons::is_thumbnailable(entry))
        else {
            continue;
        };
        let Some((key, _, _)) = thumbs.key_and_path(entry) else {
            continue;
        };
        let Some(path) = thumbs.ready_path(&key) else {
            continue;
        };
        if let Some(picture) = stack
            .child_by_name("thumb")
            .and_then(|w| w.downcast::<gtk::Picture>().ok())
        {
            picture.set_filename(Some(&path));
            stack.set_visible_child_name("thumb");
        }
    }
}

/// Bring every part of the window in sync with the model.
pub fn sync_all(model: &AppModel, widgets: &mut AppWidgets, sender: &ComponentSender<AppModel>) {
    sidebar::sync(model, widgets, sender);
    search_ui::sync(&widgets.search, model);
    sync_header(model, widgets, sender);
    sync_tabs(model, widgets, sender);

    if widgets.theme_rev.get() != model.theme_rev {
        widgets.theme_rev.set(model.theme_rev);
        // Force view rebuilds so cells re-resolve icons against the (possibly
        // changed) system icon theme and redraw with the new palette.
        for pane_widgets in &widgets.panes {
            pane_widgets.view_signature.borrow_mut().take();
        }
    }
    let tab = model.active_tab();
    let dual = tab.dual;
    if widgets.last_dual.get() != dual {
        widgets.last_dual.set(dual);
        if dual {
            if widgets.panes_paned.end_child().is_none() {
                widgets
                    .panes_paned
                    .set_end_child(Some(&widgets.panes[1].root));
                let width = widgets.panes_paned.width();
                if width > 400 {
                    widgets.panes_paned.set_position(width / 2);
                }
            }
        } else if widgets.panes_paned.end_child().is_some() {
            widgets.panes_paned.set_end_child(None::<&gtk::Widget>);
        }
    }
    pane::sync_pane(model, PaneId::Left, &widgets.panes[0], sender);
    if dual {
        pane::sync_pane(model, PaneId::Right, &widgets.panes[1], sender);
    }

    sync_chrome(model, widgets);
    inspector::sync(model, widgets, sender);
    transfers_ui::sync(model, widgets, sender);
    sync_status(model, widgets);

    if widgets.focus_rev.get() != model.focus_rev {
        widgets.focus_rev.set(model.focus_rev);
        let index = model.active_pane_id().index();
        if let Some(view) = widgets.panes[index].scroller.child() {
            view.grab_focus();
        }
    }
    if widgets.thumb_rev.get() != model.thumb_rev {
        widgets.thumb_rev.set(model.thumb_rev);
        refresh_thumbnails(model, PaneId::Left, &widgets.panes[0]);
        if dual {
            refresh_thumbnails(model, PaneId::Right, &widgets.panes[1]);
        }
    }
}
