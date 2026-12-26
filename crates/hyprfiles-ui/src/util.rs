//! Small formatting and GTK helper functions shared by the UI modules.

use gtk::prelude::*;
use hyprfiles_core::FileEntry;

/// Format a UNIX timestamp as `YYYY-MM-DD HH:MM` in local time.
pub fn format_time(timestamp: Option<i64>) -> String {
    let Some(ts) = timestamp else {
        return "—".to_string();
    };
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|dt| dt.format("%Y-%m-%d %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "—".to_string())
}

/// Format a UNIX timestamp with seconds.
pub fn format_time_full(timestamp: Option<i64>) -> String {
    let Some(ts) = timestamp else {
        return "—".to_string();
    };
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|dt| dt.format("%Y-%m-%d %H:%M:%S").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "—".to_string())
}

/// Truncate a string to `max` characters, adding an ellipsis when cut.
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Size column text for an entry.
pub fn size_text(entry: &FileEntry) -> String {
    if entry.is_dir {
        "—".to_string()
    } else {
        entry
            .size
            .map(hyprfiles_core::format_size)
            .unwrap_or_else(|| "—".to_string())
    }
}

/// Permission column text for an entry.
pub fn mode_text(entry: &FileEntry) -> String {
    entry
        .mode
        .map(hyprfiles_core::format_mode)
        .unwrap_or_else(|| "—".to_string())
}

/// Extract URIs from a drop value carrying a `gdk::FileList`.
pub fn dropped_uris(value: &glib::Value) -> Option<Vec<String>> {
    let list = value.get::<gtk::gdk::FileList>().ok()?;
    let uris: Vec<String> = list
        .files()
        .iter()
        .map(|file| file.uri().to_string())
        .collect();
    (!uris.is_empty()).then_some(uris)
}

/// Create a small flat icon button with a tooltip.
pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button
}

/// Create a labeled button; `primary` gives it the suggested-action style.
pub fn text_button(label: &str, primary: bool) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    if primary {
        button.add_css_class("suggested-action");
    }
    button
}

/// A label styled as secondary text.
pub fn dim_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("dim-label");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label
}

/// A selectable, wrap-enabled label.
pub fn selectable_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_selectable(true);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label
}
