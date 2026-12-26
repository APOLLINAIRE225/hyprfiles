//! Background workers. Every function here spawns a thread and reports back
//! through [`AppMsg`] so the GTK main loop never blocks on disk or network.

use crate::model::{AppModel, AppMsg, PaneId};
use hyprfiles_archive::{ArchiveFormat, ArchiveOptions, CreateOptions};
use hyprfiles_core::{Location, format_size};
use hyprfiles_metadata::{ChecksumAlgorithm, DuplicateReport};
use hyprfiles_preview::preview;
use hyprfiles_transfers::{TransferKind, TransferRequest};
use relm4::ComponentSender;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Run a short file operation on a worker thread, tracked in the status bar.
pub fn start_task<F>(
    model: &mut AppModel,
    label: impl Into<String>,
    sender: &ComponentSender<AppModel>,
    refresh: bool,
    work: F,
) where
    F: FnOnce(&AtomicBool) -> Result<String, String> + Send + 'static,
{
    let (id, cancel) = model.start_busy(label);
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-op-{id}"))
        .spawn(move || {
            let result = work(cancel.as_ref());
            let (ok, message) = match result {
                Ok(message) => (true, message),
                Err(message) => (false, message),
            };
            sender.input(AppMsg::OpResult {
                id,
                ok,
                message,
                refresh,
            });
        })
        .ok();
}

/// Run an undoable file operation on a worker thread and report back an
/// optional undo entry even when only some selected items succeeded.
pub fn start_undoable_task<F>(
    model: &mut AppModel,
    label: impl Into<String>,
    sender: &ComponentSender<AppModel>,
    refresh: bool,
    work: F,
) where
    F: FnOnce(&AtomicBool) -> (bool, String, Option<hyprfiles_filesystem::UndoEntry>)
        + Send
        + 'static,
{
    let (id, cancel) = model.start_busy(label);
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-undoable-{id}"))
        .spawn(move || {
            let (ok, message, entry) = work(cancel.as_ref());
            sender.input(AppMsg::UndoableOpDone {
                id,
                ok,
                message,
                refresh,
                entry,
            });
        })
        .ok();
}

/// Soft-refresh a directory listing in place (used by live monitors): the
/// current entries remain visible until the new listing arrives and selection
/// is preserved by the model.
pub fn refresh_pane_in_place(
    model: &mut AppModel,
    tab_id: u64,
    pane: PaneId,
    location: Location,
    sender: &ComponentSender<AppModel>,
) {
    let Some(index) = model.tab_index_by_id(tab_id) else {
        return;
    };
    let state = model.tabs[index].pane_mut(pane);
    state.list_generation = state.list_generation.wrapping_add(1);
    let generation = state.list_generation;
    state.loading = true;
    let uri = location.uri().to_string();
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-watch-list-{tab_id}-{}", pane.index()))
        .spawn(move || {
            let result = hyprfiles_filesystem::list_directory(&location, true, None)
                .map_err(|err| err.to_string());
            sender.input(AppMsg::ListingRefreshed {
                tab_id,
                pane,
                generation,
                location: location.clone(),
                result,
            });
            if let Some((used, total)) = hyprfiles_devices::usage_summary(&uri) {
                sender.input(AppMsg::UsageReady {
                    uri,
                    text: format!(
                        "{} free of {}",
                        format_size(total.saturating_sub(used)),
                        format_size(total)
                    ),
                });
            }
        })
        .ok();
}

/// Start loading a directory listing plus its filesystem usage summary.
pub fn load_pane(
    model: &mut AppModel,
    tab_id: u64,
    pane: PaneId,
    location: Location,
    sender: &ComponentSender<AppModel>,
) {
    let Some(index) = model.tab_index_by_id(tab_id) else {
        return;
    };
    let state = model.tabs[index].pane_mut(pane);
    state.list_generation = state.list_generation.wrapping_add(1);
    let generation = state.list_generation;
    state.loading = true;
    state.error = None;
    let show_hidden = state.show_hidden;
    let _ = show_hidden;
    let uri = location.uri().to_string();
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-list-{tab_id}-{}", pane.index()))
        .spawn(move || {
            // Always enumerate hidden entries; visibility is a pure model filter
            // so toggling hidden files never needs another disk round trip.
            let result = hyprfiles_filesystem::list_directory(&location, true, None)
                .map_err(|err| err.to_string());
            sender.input(AppMsg::ListingDone {
                tab_id,
                pane,
                generation,
                location: location.clone(),
                result,
            });
            if let Some((used, total)) = hyprfiles_devices::usage_summary(&uri) {
                sender.input(AppMsg::UsageReady {
                    uri,
                    text: format!(
                        "{} free of {}",
                        format_size(total.saturating_sub(used)),
                        format_size(total)
                    ),
                });
            }
        })
        .ok();
}

/// Submit a transfer request to the engine and surface validation errors.
pub fn submit_transfer(
    model: &mut AppModel,
    request: TransferRequest,
    sender: &ComponentSender<AppModel>,
) {
    match model.engine.submit(request) {
        Ok(_) => sender.input(AppMsg::Status("Transfer queued".to_string())),
        Err(err) => sender.input(AppMsg::Error(format!("Cannot start transfer: {err}"))),
    }
}

/// Submit a copy/move of `sources` into `destination`.
pub fn submit_transfer_to(
    model: &mut AppModel,
    kind: TransferKind,
    sources: Vec<Location>,
    destination: Location,
    sender: &ComponentSender<AppModel>,
) {
    if sources.is_empty() {
        sender.input(AppMsg::Status("Nothing to paste or drop".to_string()));
        return;
    }
    if destination.is_trash() || destination.is_recent() {
        sender.input(AppMsg::Status("This location is read-only".to_string()));
        return;
    }
    let request = TransferRequest::new(kind, sources, destination);
    submit_transfer(model, request, sender);
}

/// Recompute the inspector preview for the active pane's selection.
pub fn request_preview(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    if !model.inspector_visible || !model.settings.preview.enabled {
        if let Some(cancel) = model.preview.cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        model.preview.generation = model.preview.generation.wrapping_add(1);
        model.preview.loading = false;
        model.preview.content = None;
        model.preview.metadata.clear();
        model.preview.target = None;
        model.preview.message = None;
        model.bump_inspector();
        return;
    }
    if let Some(cancel) = model.preview.cancel.take() {
        cancel.store(true, Ordering::SeqCst);
    }
    model.preview.generation = model.preview.generation.wrapping_add(1);
    let generation = model.preview.generation;
    let single = model.selected_single();
    let Some(entry) = single else {
        model.preview.loading = false;
        model.preview.content = None;
        model.preview.metadata.clear();
        model.preview.target = None;
        model.preview.message = (model.selected_entries().len() > 1)
            .then(|| "Multiple items selected. Select a single file to preview.".to_string());
        model.bump_inspector();
        return;
    };
    let Some(path) = entry.location.to_file_path() else {
        model.preview.loading = false;
        model.preview.content = None;
        model.preview.metadata.clear();
        model.preview.target = Some(entry.location.clone());
        model.preview.message = Some("Preview is only available for local files.".to_string());
        model.bump_inspector();
        return;
    };
    let options = model.preview_options();
    let cache_dir = model.thumbnails.cache_dir.clone();
    let plugins = model.plugins.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    model.preview.cancel = Some(cancel.clone());
    model.preview.loading = true;
    model.preview.content = None;
    model.preview.metadata.clear();
    model.preview.target = Some(entry.location.clone());
    model.preview.message = None;
    model.bump_inspector();
    let sender = sender.clone();
    std::thread::Builder::new()
        .name("hyprfiles-preview".to_string())
        .spawn(move || {
            let content = preview(&path, &options, cancel.as_ref(), &cache_dir);
            let metadata = if matches!(content, hyprfiles_preview::PreviewContent::Cancelled) {
                Vec::new()
            } else {
                plugins.metadata_for(&path, cancel.as_ref())
            };
            sender.input(AppMsg::PreviewReady {
                generation,
                content,
                metadata,
            });
        })
        .ok();
}

/// Extract an archive on a worker thread.
pub fn start_extract(
    model: &mut AppModel,
    archive: PathBuf,
    destination: PathBuf,
    password: Option<String>,
    overwrite: bool,
    sender: &ComponentSender<AppModel>,
) {
    let (id, cancel) = model.start_busy(format!(
        "Extracting {}",
        archive
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-extract-{id}"))
        .spawn(move || {
            let options = ArchiveOptions {
                password: password.filter(|p| !p.is_empty()),
                overwrite,
                ..ArchiveOptions::default()
            };
            let refresh_uri = Some(Location::from_path(&destination).uri().to_string());
            let (ok, title, message) = match hyprfiles_archive::extract_archive(
                &archive,
                &destination,
                &options,
                cancel.as_ref(),
                &mut |_| {},
            ) {
                Ok(report) => {
                    let mut text = format!(
                        "Extracted {} files and {} folders ({}).",
                        report.files,
                        report.dirs,
                        format_size(report.bytes)
                    );
                    if report.cancelled {
                        text.push_str(
                            " Extraction was cancelled; the archive was only partially extracted.",
                        );
                    }
                    if report.skipped > 0 {
                        text.push_str(&format!(" {} entries were skipped.", report.skipped));
                    }
                    if !report.errors.is_empty() {
                        text.push_str(&format!(" {} entries failed:", report.errors.len()));
                        for error in report.errors.iter().take(12) {
                            text.push_str(&format!("\n  {}: {}", error.path, error.message));
                        }
                        if report.errors.len() > 12 {
                            text.push_str(&format!("\n  … and {} more", report.errors.len() - 12));
                        }
                    }
                    let ok = report.is_clean();
                    (
                        ok,
                        if ok {
                            "Extraction Complete"
                        } else {
                            "Extraction Finished with Problems"
                        },
                        text,
                    )
                }
                Err(err) => {
                    let mut text = format!("Could not extract {}: {err}", archive.display());
                    if matches!(err, hyprfiles_archive::ArchiveError::PasswordRequired) {
                        text.push_str("\nUse “Extract To…” to enter the archive password.");
                    }
                    (false, "Extraction Failed", text)
                }
            };
            sender.input(AppMsg::ArchiveDone {
                id,
                ok,
                title: title.to_string(),
                message,
                refresh_uri,
            });
        })
        .ok();
}

/// Create an archive on a worker thread.
// Parameters mirror the submitted dialog values one-to-one.
#[allow(clippy::too_many_arguments)]
pub fn start_compress(
    model: &mut AppModel,
    format: ArchiveFormat,
    destination: PathBuf,
    sources: Vec<PathBuf>,
    password: Option<String>,
    overwrite: bool,
    store_only: bool,
    sender: &ComponentSender<AppModel>,
) {
    let name = destination
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (id, cancel) = model.start_busy(format!("Compressing to {name}"));
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-compress-{id}"))
        .spawn(move || {
            let options = CreateOptions {
                password: password.filter(|p| !p.is_empty()),
                overwrite,
                store_only,
            };
            let refresh_uri = destination
                .parent()
                .map(|parent| Location::from_path(parent).uri().to_string());
            let (ok, title, message) = match hyprfiles_archive::create_archive(
                format,
                &destination,
                &sources,
                &options,
                cancel.as_ref(),
                &mut |_| {},
            ) {
                Ok(report) => {
                    let mut text = format!(
                        "Created {} with {} files and {} folders ({}).",
                        destination.display(),
                        report.files,
                        report.dirs,
                        format_size(report.archive_size)
                    );
                    if report.skipped.len() == 1 {
                        text.push_str("\n1 symbolic link or special file was skipped.");
                    } else if report.skipped.len() > 1 {
                        text.push_str(&format!(
                            "\n{} symbolic links or special files were skipped.",
                            report.skipped.len()
                        ));
                    }
                    (true, "Archive Created", text)
                }
                Err(err) => (
                    false,
                    "Archive Creation Failed",
                    format!("Could not create {}: {err}", destination.display()),
                ),
            };
            sender.input(AppMsg::ArchiveDone {
                id,
                ok,
                title: title.to_string(),
                message,
                refresh_uri,
            });
        })
        .ok();
}

/// Compute the requested checksums for `files` sequentially on one worker.
pub fn start_checksums(
    model: &mut AppModel,
    files: Vec<PathBuf>,
    algorithms: Vec<ChecksumAlgorithm>,
    sender: &ComponentSender<AppModel>,
) {
    let label = if files.len() == 1 {
        "Computing checksum".to_string()
    } else {
        format!("Computing checksums ({} files)", files.len())
    };
    let (id, cancel) = model.start_busy(label);
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-checksum-{id}"))
        .spawn(move || {
            let mut lines = Vec::new();
            let mut errors = Vec::new();
            'files: for file in &files {
                let mut first = true;
                for algorithm in &algorithms {
                    if cancel.load(Ordering::SeqCst) {
                        errors.push("Cancelled".to_string());
                        break 'files;
                    }
                    match hyprfiles_metadata::hash_file(file, *algorithm, cancel.as_ref(), |_| {}) {
                        Ok(outcome) => {
                            if first {
                                lines.push(file.display().to_string());
                                first = false;
                            }
                            lines.push(format!("  {}: {}", outcome.algorithm.label(), outcome.hex));
                        }
                        Err(err) => {
                            errors.push(format!("{}: {err}", file.display()));
                            break;
                        }
                    }
                }
            }
            sender.input(AppMsg::ChecksumDone {
                id,
                title: "Checksums".to_string(),
                lines,
                errors,
            });
        })
        .ok();
}

/// Compare two files byte by byte on a worker thread.
pub fn start_compare(
    model: &mut AppModel,
    a: PathBuf,
    b: PathBuf,
    sender: &ComponentSender<AppModel>,
) {
    let (id, cancel) = model.start_busy("Comparing files");
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-compare-{id}"))
        .spawn(move || {
            let title = format!("Compare: {} ↔ {}", file_label(&a), file_label(&b));
            let lines = match hyprfiles_metadata::compare_files(&a, &b, cancel.as_ref()) {
                Ok(result) if result.equal => vec![format!(
                    "The two files are identical ({} bytes each).",
                    result.len_a
                )],
                Ok(result) => {
                    let mut lines = vec![
                        format!("A: {} ({} bytes)", a.display(), result.len_a),
                        format!("B: {} ({} bytes)", b.display(), result.len_b),
                    ];
                    match result.first_difference {
                        Some(offset) => {
                            lines.push(format!("First difference at byte offset {offset}."))
                        }
                        None => lines.push("The file lengths differ.".to_string()),
                    }
                    lines
                }
                Err(err) => vec![format!("Could not compare files: {err}")],
            };
            sender.input(AppMsg::CompareDone { id, title, lines });
        })
        .ok();
}

fn file_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Search for duplicate files on a worker thread.
pub fn start_duplicates(
    model: &mut AppModel,
    root: PathBuf,
    min_size: u64,
    sender: &ComponentSender<AppModel>,
) {
    let (id, cancel) = model.start_busy("Finding duplicate files");
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-duplicates-{id}"))
        .spawn(move || {
            let report = match hyprfiles_metadata::find_duplicates(
                &root,
                min_size,
                cancel.as_ref(),
                |_, _| {},
            ) {
                Ok(report) => report,
                Err(err) => {
                    let mut report = DuplicateReport::default();
                    report.errors.push(err.to_string());
                    report
                }
            };
            sender.input(AppMsg::DuplicatesDone { id, report });
        })
        .ok();
}

/// Rename a batch of files on a worker thread (bulk rename).
pub fn start_bulk_rename(
    model: &mut AppModel,
    pairs: Vec<(PathBuf, PathBuf)>,
    refresh_uri: String,
    sender: &ComponentSender<AppModel>,
) {
    let label = format!("Renaming {} items", pairs.len());
    let _ = refresh_uri;
    start_undoable_task(model, label, sender, true, move |_cancel| {
        let total = pairs.len();
        let mut renamed_pairs = Vec::new();
        let mut errors = Vec::new();
        for (old, new) in &pairs {
            let Some(name) = new.file_name().and_then(|n| n.to_str()) else {
                errors.push(format!("invalid target name for {}", old.display()));
                continue;
            };
            match hyprfiles_filesystem::rename(&Location::from_path(old), name) {
                Ok(location) => renamed_pairs.push(hyprfiles_filesystem::FilePair {
                    from: Location::from_path(old),
                    to: location,
                }),
                Err(err) => {
                    errors.push(format!("{} → {}: {err}", file_label(old), file_label(new)))
                }
            }
        }
        let entry = (!renamed_pairs.is_empty()).then(|| {
            hyprfiles_filesystem::UndoEntry::new(
                format!("Bulk rename {} item(s)", renamed_pairs.len()),
                hyprfiles_filesystem::UndoAction::Rename {
                    pairs: renamed_pairs,
                },
            )
        });
        if errors.is_empty() {
            (true, format!("Renamed {total} items"), entry)
        } else {
            (
                false,
                format!(
                    "Renamed {} of {total} items:\n{}",
                    total - errors.len(),
                    errors.join("\n")
                ),
                entry,
            )
        }
    });
}

/// Apply a permission change on a worker thread.
pub fn start_permissions(
    model: &mut AppModel,
    path: PathBuf,
    mode: u32,
    recursive: bool,
    confirmed: bool,
    sender: &ComponentSender<AppModel>,
) {
    let (id, cancel) = model.start_busy("Changing permissions");
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-perm-{id}"))
        .spawn(move || {
            let (ok, message) = if recursive {
                match hyprfiles_permissions::set_mode_recursive(
                    &path,
                    mode,
                    confirmed,
                    cancel.as_ref(),
                    |_| {},
                ) {
                    Ok(report) => {
                        let mut text = format!("Changed permissions on {} items", report.changed);
                        if report.skipped_symlinks > 0 {
                            text.push_str(&format!(
                                " ({} symbolic links skipped)",
                                report.skipped_symlinks
                            ));
                        }
                        if report.cancelled {
                            text.push_str(" — cancelled before completion");
                        }
                        if !report.errors.is_empty() {
                            text.push_str(&format!("; {} errors:", report.errors.len()));
                            for (p, err) in report.errors.iter().take(8) {
                                text.push_str(&format!("\n  {}: {err}", p.display()));
                            }
                        }
                        let ok = !report.cancelled && report.errors.is_empty();
                        (ok, text + ".")
                    }
                    Err(err) => (false, format!("Could not change permissions: {err}")),
                }
            } else {
                match hyprfiles_permissions::set_mode(&path, mode) {
                    Ok(()) => (
                        true,
                        format!(
                            "Set permissions to {:04o} on {}",
                            mode & 0o7777,
                            path.display()
                        ),
                    ),
                    Err(err) => (false, format!("Could not change permissions: {err}")),
                }
            };
            sender.input(AppMsg::PermissionDone { id, ok, message });
        })
        .ok();
}

/// Build the optional search index for `root`.
pub fn start_index(model: &mut AppModel, root: PathBuf, sender: &ComponentSender<AppModel>) {
    let excluded = model.settings.index.excluded_dirs.clone();
    let max_entries = model.settings.index.max_entries;
    let include_hidden = model.settings.general.show_hidden;
    let index_path = hyprfiles_search::index_path(&model.thumbnails.cache_dir);
    let (id, cancel) = model.start_busy(format!("Building search index for {}", file_label(&root)));
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(format!("hyprfiles-index-{id}"))
        .spawn(move || {
            let index = hyprfiles_search::SearchIndex::build(
                std::slice::from_ref(&root),
                &excluded,
                max_entries,
                include_hidden,
                cancel.as_ref(),
                |_| {},
            );
            let count = index.entries.len();
            let truncated = index.truncated;
            let message = match index.save(&index_path) {
                Ok(()) => {
                    let mut text = format!("Indexed {count} files under {}.", root.display());
                    if truncated {
                        text.push_str(&format!(
                            " The index reached the limit of {max_entries} entries."
                        ));
                    }
                    if cancel.load(Ordering::SeqCst) {
                        text.push_str(" Building was cancelled; the index may be incomplete.");
                    }
                    text
                }
                Err(err) => format!("Could not save the search index: {err}"),
            };
            sender.input(AppMsg::IndexDone { id, message });
        })
        .ok();
}

/// Start (or restart) the recursive search for the active pane. In-folder
/// filtering is handled synchronously by the model, so only recursive
/// searches spawn a worker here. Cancellation is generation based: results
/// arriving for an old generation are ignored by the app.
pub fn start_search(model: &mut AppModel, sender: &ComponentSender<AppModel>) {
    let tab_id = model.active_tab_id();
    let pane_id = model.active_pane_id();
    let Some(tab_index) = model.tab_index_by_id(tab_id) else {
        return;
    };
    let excluded = model.settings.index.excluded_dirs.clone();
    let index_enabled = model.settings.index.enabled;
    let cache_dir = model.thumbnails.cache_dir.clone();

    let state = model.tabs[tab_index].pane_mut(pane_id);
    if !state.search.active || !state.search.recursive {
        state.content_changed();
        return;
    }
    let query = state.search.build_query(&excluded);
    if !state.search.min_size.trim().is_empty() && query.size.is_none() {
        state.search.cancel();
        state.search.searching = false;
        state.search.error =
            Some("Minimum size is not valid (use bytes or a suffix such as 10M)".to_string());
        state.search_results = None;
        state.content_changed();
        return;
    }
    if query.is_empty() {
        state.search.cancel();
        state.search.searching = false;
        state.search.error = None;
        state.search.scanned_entries = 0;
        state.search.scanned_dirs = 0;
        state.search.current_dir.clear();
        state.search_results = None;
        state.content_changed();
        return;
    }
    if let Err(err) = query.validate() {
        state.search.cancel();
        state.search.searching = false;
        state.search.error = Some(format!("Invalid regular expression: {err}"));
        state.search_results = None;
        state.content_changed();
        return;
    }
    let Some(root_path) = state.location.to_file_path() else {
        state.search.cancel();
        state.search.searching = false;
        state.search.error =
            Some("Recursive search is only available in local folders".to_string());
        state.search_results = None;
        state.content_changed();
        return;
    };
    let generation = state.search.next_generation();
    let cancel = hyprfiles_search::SearchCancel::new();
    state.search.cancel = Some(cancel.clone());
    state.search.searching = true;
    state.search.error = None;
    state.search.scanned_dirs = 0;
    state.search.scanned_entries = 0;
    state.search.current_dir.clear();
    state.search_results = Some(Vec::new());
    state.content_changed();

    let use_index = state.search.use_index && index_enabled;
    let sender = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("hyprfiles-search".to_string())
        .spawn(move || {
            use hyprfiles_search::{SearchEvent, SearchOutcome};
            let index_file = hyprfiles_search::index_path(&cache_dir);
            let index_hit = if use_index {
                hyprfiles_search::SearchIndex::load(&index_file).and_then(|index| {
                    if index.roots.iter().any(|root| root == &root_path) {
                        index.search(&query).ok().map(|matches| {
                            let entries: Vec<hyprfiles_core::FileEntry> =
                                matches.into_iter().map(|entry| entry.to_entry()).collect();
                            (entries, index.entries.len() as u64)
                        })
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            if let Some((entries, total)) = index_hit {
                sender.input(AppMsg::SearchBatch {
                    tab_id,
                    pane: pane_id,
                    generation,
                    entries: entries.clone(),
                    scanned_dirs: 1,
                    current_dir: "search index".to_string(),
                });
                let outcome = SearchOutcome {
                    matches: entries,
                    scanned_entries: total,
                    scanned_dirs: 1,
                    errors: Vec::new(),
                    cancelled: false,
                };
                sender.input(AppMsg::SearchFinished {
                    tab_id,
                    pane: pane_id,
                    generation,
                    outcome: Ok(outcome),
                });
                return;
            }

            let mut batch: Vec<hyprfiles_core::FileEntry> = Vec::new();
            let mut scanned_dirs = 0u64;
            let mut last_emit = std::time::Instant::now();
            let flag = cancel.clone();
            let emit = |entries: Vec<hyprfiles_core::FileEntry>, scanned: u64, current: String| {
                sender.input(AppMsg::SearchBatch {
                    tab_id,
                    pane: pane_id,
                    generation,
                    entries,
                    scanned_dirs: scanned,
                    current_dir: current,
                });
            };
            let result =
                hyprfiles_search::search(&root_path, &query, flag.as_ref(), |event| match event {
                    SearchEvent::Match(entry) => {
                        batch.push(entry);
                        if batch.len() >= 64 {
                            emit(std::mem::take(&mut batch), scanned_dirs, String::new());
                            last_emit = std::time::Instant::now();
                        }
                    }
                    SearchEvent::Scanning(dir) => {
                        scanned_dirs += 1;
                        if last_emit.elapsed().as_millis() >= 120 {
                            emit(
                                std::mem::take(&mut batch),
                                scanned_dirs,
                                dir.display().to_string(),
                            );
                            last_emit = std::time::Instant::now();
                        }
                    }
                    SearchEvent::Error { .. } => {}
                });
            // Deliver any buffered matches before the final summary so the UI
            // never misses entries when the last batch was partial.
            let outcome = match result {
                Ok(mut outcome) => {
                    if !batch.is_empty() {
                        emit(std::mem::take(&mut batch), scanned_dirs, String::new());
                    }
                    outcome.scanned_dirs = outcome.scanned_dirs.max(scanned_dirs);
                    Ok(outcome)
                }
                Err(err) => Err(err.to_string()),
            };
            sender.input(AppMsg::SearchFinished {
                tab_id,
                pane: pane_id,
                generation,
                outcome,
            });
        })
        .ok();
    if spawned.is_none() {
        let state = model.tabs[tab_index].pane_mut(pane_id);
        state.search.searching = false;
        state.search.cancel = None;
        state.search.error = Some("Could not start the search worker".to_string());
        state.search_results = None;
        state.content_changed();
    }
}
