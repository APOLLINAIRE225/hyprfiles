//! Search / filter bar widgets and their synchronisation with the model.

use crate::model::{AppModel, AppMsg, MODIFIED_FILTER_LABELS, SearchToggle};
use crate::util;
use crate::widgets::{BuildCtx, SearchWidgets};
use gtk::prelude::*;
use hyprfiles_core::FileKind;
use std::cell::Cell;
use std::rc::Rc;

/// File-kind filter choices for the search bar.
pub const KIND_OPTIONS: &[(&str, Option<FileKind>)] = &[
    ("Any type", None),
    ("Folder", Some(FileKind::Directory)),
    ("Image", Some(FileKind::Image)),
    ("Text", Some(FileKind::Text)),
    ("Source code", Some(FileKind::Code)),
    ("Audio", Some(FileKind::Audio)),
    ("Video", Some(FileKind::Video)),
    ("PDF", Some(FileKind::Pdf)),
    ("Archive", Some(FileKind::Archive)),
    ("Document", Some(FileKind::Document)),
    ("Executable", Some(FileKind::Executable)),
];

fn toggle(label: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::with_label(label);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button
}

/// Build the hidden-by-default search bar.
pub fn build(ctx: &BuildCtx) -> SearchWidgets {
    let sender = &ctx.sender;
    let guard = Rc::new(Cell::new(false));

    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some(
        "Filter this folder, or enable Recursive to search below it",
    ));
    entry.set_hexpand(true);
    entry.set_search_delay(120);
    {
        let s = sender.clone();
        let g = guard.clone();
        entry.connect_search_changed(move |e| {
            if !g.get() {
                s.input(AppMsg::SearchText {
                    text: e.text().to_string(),
                });
            }
        });
        let s = sender.clone();
        entry.connect_stop_search(move |_| s.input(AppMsg::CloseSearch));
    }

    let spinner = gtk::Spinner::new();
    spinner.set_size_request(16, 16);
    spinner.set_visible(false);
    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_max_width_chars(42);
    let close = util::icon_button("window-close-symbolic", "Close search (Esc)");
    {
        let s = sender.clone();
        close.connect_clicked(move |_| s.input(AppMsg::CloseSearch));
    }

    let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row1.append(&entry);
    row1.append(&spinner);
    row1.append(&status);
    row1.append(&close);

    let recursive = toggle("Recursive", "Search this folder and all subfolders");
    let hidden = toggle("Hidden", "Include hidden files and folders");
    let case_sensitive = toggle("Match case", "Case sensitive search");
    let regex = toggle("Regex", "Treat the query as a regular expression");
    let use_index = toggle(
        "Use index",
        "Search the optional filename index instead of scanning the disk",
    );
    let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    row2.append(&recursive);
    row2.append(&hidden);
    row2.append(&case_sensitive);
    row2.append(&regex);
    row2.append(&use_index);

    let labels: Vec<&str> = KIND_OPTIONS.iter().map(|(label, _)| *label).collect();
    let kind = gtk::DropDown::from_strings(&labels);
    kind.set_tooltip_text(Some("Filter by file kind"));
    let extensions = gtk::Entry::new();
    extensions.set_placeholder_text(Some("Extensions: pdf, png"));
    extensions.set_width_chars(18);
    extensions.set_tooltip_text(Some("Comma separated extensions, without dots"));
    let min_size = gtk::Entry::new();
    min_size.set_placeholder_text(Some("Min size: 1M"));
    min_size.set_width_chars(12);
    min_size.set_tooltip_text(Some("Minimum file size, e.g. 512K, 10M, 1G"));
    let type_label = gtk::Label::new(Some("Filters:"));
    type_label.add_css_class("dim-label");
    let row3 = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row3.append(&type_label);
    row3.append(&kind);
    row3.append(&extensions);
    row3.append(&min_size);

    let mime = gtk::Entry::new();
    mime.set_placeholder_text(Some("MIME: image, text, application/pdf"));
    mime.set_width_chars(22);
    mime.set_tooltip_text(Some(
        "MIME group such as image or text, or an exact type such as application/pdf",
    ));
    let modified = gtk::DropDown::from_strings(&MODIFIED_FILTER_LABELS);
    modified.set_tooltip_text(Some("Only show files modified within this period"));
    let more_label = gtk::Label::new(Some("More:"));
    more_label.add_css_class("dim-label");
    let row4 = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row4.append(&more_label);
    row4.append(&mime);
    row4.append(&modified);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.add_css_class("hyprfiles-searchbar");
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(10);
    content.set_margin_end(10);
    content.append(&row1);
    content.append(&row2);
    content.append(&row3);
    content.append(&row4);

    let revealer = gtk::Revealer::new();
    revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    revealer.set_child(Some(&content));
    revealer.set_reveal_child(false);

    for (button, option) in [
        (&recursive, SearchToggle::Recursive),
        (&hidden, SearchToggle::IncludeHidden),
        (&case_sensitive, SearchToggle::CaseSensitive),
        (&regex, SearchToggle::Regex),
        (&use_index, SearchToggle::UseIndex),
    ] {
        let s = sender.clone();
        let g = guard.clone();
        button.connect_toggled(move |b| {
            if !g.get() {
                s.input(AppMsg::SearchToggle {
                    option,
                    active: b.is_active(),
                });
            }
        });
    }
    {
        let s = sender.clone();
        let g = guard.clone();
        kind.connect_selected_notify(move |dropdown| {
            if g.get() {
                return;
            }
            let index = dropdown.selected() as usize;
            let kind = KIND_OPTIONS.get(index).and_then(|(_, kind)| *kind);
            s.input(AppMsg::SearchKind { kind });
        });
    }
    {
        let s = sender.clone();
        let g = guard.clone();
        extensions.connect_changed(move |e| {
            if !g.get() {
                s.input(AppMsg::SearchExtensions {
                    text: e.text().to_string(),
                });
            }
        });
        let s = sender.clone();
        let g = guard.clone();
        min_size.connect_changed(move |e| {
            if !g.get() {
                s.input(AppMsg::SearchMinSize {
                    text: e.text().to_string(),
                });
            }
        });
        let s = sender.clone();
        let g = guard.clone();
        mime.connect_changed(move |e| {
            if !g.get() {
                s.input(AppMsg::SearchMime {
                    text: e.text().to_string(),
                });
            }
        });
        let s = sender.clone();
        let g = guard.clone();
        modified.connect_selected_notify(move |dropdown| {
            if !g.get() {
                s.input(AppMsg::SearchModified {
                    index: dropdown.selected(),
                });
            }
        });
    }

    SearchWidgets {
        revealer,
        entry,
        recursive,
        hidden,
        case_sensitive,
        regex,
        use_index,
        kind,
        extensions,
        min_size,
        mime,
        modified,
        status,
        spinner,
        guard,
        last_active: Cell::new(false),
    }
}

/// Copy the active pane's search state into the search bar widgets.
pub fn sync(ws: &SearchWidgets, model: &AppModel) {
    let pane = model.active_pane();
    let search = &pane.search;
    ws.revealer.set_reveal_child(search.active);

    ws.guard.set(true);
    if ws.entry.text().as_str() != search.query {
        ws.entry.set_text(&search.query);
    }
    ws.recursive.set_active(search.recursive);
    ws.hidden.set_active(search.include_hidden);
    ws.case_sensitive.set_active(search.case_sensitive);
    ws.regex.set_active(search.regex);
    ws.use_index.set_active(search.use_index);
    if ws.extensions.text().as_str() != search.extensions {
        ws.extensions.set_text(&search.extensions);
    }
    if ws.min_size.text().as_str() != search.min_size {
        ws.min_size.set_text(&search.min_size);
    }
    if ws.mime.text().as_str() != search.mime {
        ws.mime.set_text(&search.mime);
    }
    let modified_index = search
        .modified_index
        .min(MODIFIED_FILTER_LABELS.len() as u32 - 1);
    if ws.modified.selected() != modified_index {
        ws.modified.set_selected(modified_index);
    }
    let kind_index = KIND_OPTIONS
        .iter()
        .position(|(_, k)| *k == search.kind)
        .unwrap_or(0) as u32;
    if ws.kind.selected() != kind_index {
        ws.kind.set_selected(kind_index);
    }
    ws.guard.set(false);

    if search.searching {
        ws.spinner.start();
        ws.spinner.set_visible(true);
    } else {
        ws.spinner.stop();
        ws.spinner.set_visible(false);
    }
    let matches = pane.search_results.as_ref().map(|r| r.len()).unwrap_or(0);
    let has_filters = search.has_filters();
    let status = if let Some(err) = &search.error {
        format!("Search error: {err}")
    } else if search.active && search.recursive && search.searching {
        let dir = if search.current_dir.is_empty() {
            String::new()
        } else {
            format!(" · {}", util::shorten(&search.current_dir, 28))
        };
        let noun = if matches == 1 { "match" } else { "matches" };
        format!("Searching… {matches} {noun}{dir}")
    } else if search.active && search.recursive && has_filters {
        let noun = if matches == 1 { "match" } else { "matches" };
        format!("{matches} {noun}")
    } else if search.active && !search.recursive && has_filters {
        "Filtering current folder".to_string()
    } else {
        String::new()
    };
    ws.status.set_label(&status);

    let was_active = ws.last_active.replace(search.active);
    if search.active && !was_active {
        ws.entry.grab_focus();
    }
}
