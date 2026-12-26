//! Inspector panel: selection facts, lazy preview content and plugin metadata.

use crate::model::{AppModel, AppMsg};
use crate::util;
use crate::widgets::AppWidgets;
use gtk::prelude::*;
use hyprfiles_core::format_size;
use hyprfiles_preview::{MediaKind, PreviewContent};
use relm4::ComponentSender;

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label
}

fn section(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.add_css_class("dim-label");
    label.set_xalign(0.0);
    label.set_margin_top(6);
    label
}

fn kv(key: &str, value: &str) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let key_label = gtk::Label::new(Some(key));
    key_label.add_css_class("dim-label");
    key_label.set_xalign(0.0);
    key_label.set_width_chars(11);
    key_label.set_max_width_chars(11);
    key_label.set_valign(gtk::Align::Start);
    let value_label = gtk::Label::new(Some(value));
    value_label.set_xalign(0.0);
    value_label.set_hexpand(true);
    value_label.set_wrap(true);
    value_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    value_label.set_selectable(true);
    row.append(&key_label);
    row.append(&value_label);
    row.upcast()
}

fn picture(path: &std::path::Path) -> gtk::Widget {
    let picture = gtk::Picture::new();
    picture.set_filename(Some(path));
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_can_shrink(true);
    picture.set_size_request(-1, 240);
    picture.set_halign(gtk::Align::Center);
    picture.upcast()
}

fn text_view(text: &str) -> gtk::Widget {
    let view = gtk::TextView::new();
    view.set_editable(false);
    view.set_cursor_visible(false);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::Char);
    view.add_css_class("hyprfiles-preview-text");
    view.buffer().set_text(text);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(200);
    scroll.set_max_content_height(400);
    scroll.set_propagate_natural_height(true);
    scroll.set_child(Some(&view));
    scroll.upcast()
}

fn format_duration(seconds: Option<f64>) -> String {
    let Some(total) = seconds.filter(|s| s.is_finite() && *s >= 0.0) else {
        return "—".to_string();
    };
    let total = total.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Rebuild the inspector contents when its revision changes.
pub fn sync(model: &AppModel, widgets: &AppWidgets, sender: &ComponentSender<AppModel>) {
    if widgets.inspector_rev.get() == model.inspector_rev {
        return;
    }
    widgets.inspector_rev.set(model.inspector_rev);
    widgets.inspector_player.borrow_mut().take();
    clear(&widgets.inspector_box);
    if !model.inspector_visible {
        return;
    }

    let selected = model.selected_single();
    let title = selected
        .as_ref()
        .map(|entry| entry.name.as_str())
        .unwrap_or("Inspector");
    widgets.inspector_box.append(&heading(title));
    if let Some(entry) = &selected {
        let location_line = util::dim_label(entry.location.display_path().as_str());
        location_line.set_selectable(true);
        widgets.inspector_box.append(&location_line);
        if let Some(target) = &entry.symlink_target {
            widgets
                .inspector_box
                .append(&util::dim_label(&format!("Symbolic link → {target}")));
        }
        let facts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        facts.append(&kv("Type", &entry.type_label()));
        facts.append(&kv("Size", &util::size_text(entry)));
        facts.append(&kv("Modified", &util::format_time(entry.modified)));
        if let Some(mode) = entry.mode {
            facts.append(&kv("Permissions", &hyprfiles_core::format_mode(mode)));
        }
        widgets.inspector_box.append(&facts);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let open = util::text_button("Open", false);
        {
            let s = sender.clone();
            let location = entry.location.clone();
            let pane = model.active_pane_id();
            open.connect_clicked(move |_| {
                s.input(AppMsg::Activate {
                    pane,
                    location: Some(location.clone()),
                })
            });
        }
        let properties = util::text_button("Properties…", false);
        {
            let s = sender.clone();
            properties
                .connect_clicked(move |_| s.input(AppMsg::RunAction("win.properties".to_string())));
        }
        actions.append(&open);
        actions.append(&properties);
        widgets.inspector_box.append(&actions);
    }

    if let Some(message) = &model.preview.message {
        widgets.inspector_box.append(&util::dim_label(message));
    }
    if model.preview.loading {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(16, 16);
        spinner.start();
        row.append(&spinner);
        row.append(&util::dim_label("Generating preview…"));
        widgets.inspector_box.append(&row);
    } else if let Some(content) = &model.preview.content {
        render_content(widgets, content);
    }
    if !model.preview.metadata.is_empty() {
        widgets.inspector_box.append(&section("Metadata"));
        for field in &model.preview.metadata {
            widgets
                .inspector_box
                .append(&kv(&field.label, &field.value));
        }
    }
    if selected.is_none()
        && model.preview.message.is_none()
        && model.preview.content.is_none()
        && !model.preview.loading
    {
        widgets.inspector_box.append(&util::dim_label(
            "Select a file to preview its content and metadata.",
        ));
    }
}

fn render_content(widgets: &AppWidgets, content: &PreviewContent) {
    match content {
        PreviewContent::Text(preview) => {
            let mut caption = format!("{} bytes", preview.total_bytes);
            if let Some(language) = &preview.language {
                caption.push_str(&format!(" · {language}"));
            }
            if preview.truncated {
                caption.push_str(" · truncated preview");
            }
            widgets.inspector_box.append(&util::dim_label(&caption));
            widgets.inspector_box.append(&text_view(&preview.text));
        }
        PreviewContent::Image(image) => {
            widgets.inspector_box.append(&picture(&image.path));
            let caption = format!(
                "{} × {} · {} · {}",
                image.dimensions.width,
                image.dimensions.height,
                image.format,
                format_size(image.bytes)
            );
            widgets.inspector_box.append(&util::dim_label(&caption));
        }
        PreviewContent::Pdf(pdf) => {
            let mut caption = String::from("PDF document");
            if let Some(pages) = pdf.pages {
                caption.push_str(&format!(" · {pages} pages"));
            }
            if let Some(title) = &pdf.title {
                caption.push_str(&format!(" · {title}"));
            }
            widgets.inspector_box.append(&util::dim_label(&caption));
            match &pdf.rendered_page {
                Some(path) => widgets.inspector_box.append(&picture(path)),
                None => {
                    let note = pdf
                        .render_error
                        .clone()
                        .unwrap_or_else(|| "No page preview available.".to_string());
                    widgets.inspector_box.append(&util::dim_label(&note));
                }
            }
        }
        PreviewContent::Media(media) => {
            let info = &media.info;
            let label = match media.kind {
                MediaKind::Audio => "Audio",
                MediaKind::Video => "Video",
            };
            widgets.inspector_box.append(&section(label));
            match crate::player::build_player(media.path.clone(), media.kind, false, 180, false) {
                Ok(player) => {
                    widgets.inspector_box.append(player.widget());
                    *widgets.inspector_player.borrow_mut() = Some(player);
                }
                Err(message) => {
                    widgets.inspector_box.append(&util::dim_label(&format!(
                        "Embedded player unavailable: {message}"
                    )));
                }
            }
            if let Some(title) = &info.title {
                widgets.inspector_box.append(&kv("Title", title));
            }
            if let Some(artist) = &info.artist {
                widgets.inspector_box.append(&kv("Artist", artist));
            }
            if let Some(album) = &info.album {
                widgets.inspector_box.append(&kv("Album", album));
            }
            widgets
                .inspector_box
                .append(&kv("Duration", &format_duration(info.duration_secs)));
            if let (Some(width), Some(height)) = (info.width, info.height) {
                widgets
                    .inspector_box
                    .append(&kv("Resolution", &format!("{width} × {height}")));
            }
            if let Some(codec) = &info.video_codec {
                widgets.inspector_box.append(&kv("Video codec", codec));
            }
            if let Some(codec) = &info.audio_codec {
                widgets.inspector_box.append(&kv("Audio codec", codec));
            }
            if let Some(bitrate) = info.bitrate_bps {
                widgets
                    .inspector_box
                    .append(&kv("Bitrate", &format!("{} kb/s", bitrate / 1000)));
            }
            widgets.inspector_box.append(&util::dim_label(
                "Use the player controls above, double-click the file, or press Enter to open it in a larger player window.",
            ));
        }
        PreviewContent::Archive(archive) => {
            let mut caption = format!(
                "{} archive · {} entries",
                archive.format.label(),
                archive.total_entries
            );
            if archive.truncated {
                caption.push_str(" (preview truncated)");
            }
            widgets.inspector_box.append(&util::dim_label(&caption));
            if let Some(note) = &archive.note {
                widgets.inspector_box.append(&util::dim_label(note));
            }
            for entry in archive.entries.iter().take(80) {
                let prefix = if entry.is_dir { "folder" } else { "file" };
                let suffix = if entry.encrypted { " · encrypted" } else { "" };
                let name = if entry.name.is_empty() {
                    entry.raw_name.as_str()
                } else {
                    entry.name.as_str()
                };
                let line = format!("[{prefix}] {name} · {}{suffix}", format_size(entry.size));
                widgets.inspector_box.append(&util::dim_label(&line));
            }
            if archive.total_entries > 80 {
                widgets.inspector_box.append(&util::dim_label(
                    "… extract the archive to see every entry.",
                ));
            }
        }
        PreviewContent::Directory(directory) => {
            let folder_noun = if directory.directories == 1 {
                "folder"
            } else {
                "folders"
            };
            let file_noun = if directory.files == 1 {
                "file"
            } else {
                "files"
            };
            let mut caption = format!(
                "{} {folder_noun} · {} {file_noun}",
                directory.directories, directory.files
            );
            if directory.more_entries {
                caption.push_str(&format!(
                    " (counted the first {})",
                    directory.entries_counted
                ));
            }
            widgets.inspector_box.append(&util::dim_label(&caption));
        }
        PreviewContent::File(file) => {
            let mut caption = format!("{} · {}", file.mime, format_size(file.size));
            if file.binary {
                caption.push_str(" · binary");
            }
            widgets.inspector_box.append(&util::dim_label(&caption));
            if let Some(note) = &file.note {
                widgets.inspector_box.append(&util::dim_label(note));
            }
            if let Some(target) = &file.symlink_target {
                widgets.inspector_box.append(&util::dim_label(&format!(
                    "Link target: {}",
                    target.display()
                )));
            }
        }
        PreviewContent::Empty => {
            widgets
                .inspector_box
                .append(&util::dim_label("This file is empty."));
        }
        PreviewContent::Unsupported { reason } => {
            widgets
                .inspector_box
                .append(&util::dim_label("No preview available."));
            widgets.inspector_box.append(&util::dim_label(reason));
        }
        PreviewContent::Error { message } => {
            widgets
                .inspector_box
                .append(&util::dim_label("Preview failed:"));
            widgets.inspector_box.append(&util::dim_label(message));
        }
        PreviewContent::Cancelled => {
            widgets
                .inspector_box
                .append(&util::dim_label("Preview cancelled."));
        }
    }
}
