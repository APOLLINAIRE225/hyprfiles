//! GIO fallback for transfers involving remote locations (SFTP, SMB, ...).
//!
//! Pause and mid-file cancellation are not available through `GFile::copy`;
//! cancellation is honoured between files and conflicts are asked normally.

use crate::control::{ConflictDecision, JobControl};
use crate::engine::EngineInner;
use crate::local::Totals;
use crate::{
    ItemError, TransferEvent, TransferItem, TransferKind, TransferOptions, TransferReport,
    TransferRequest,
};
use gio::prelude::*;
use std::time::Instant;

pub(crate) fn scan_totals(_request: &TransferRequest) -> Totals {
    Totals::default()
}

fn file_exists(file: &gio::File) -> bool {
    file.query_info(
        "standard::type",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    )
    .is_ok()
}

fn query_is_dir(file: &gio::File, follow: bool) -> bool {
    let flags = if follow {
        gio::FileQueryInfoFlags::NONE
    } else {
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS
    };
    file.query_info("standard::type", flags, gio::Cancellable::NONE)
        .map(|info| info.file_type() == gio::FileType::Directory)
        .unwrap_or(false)
}

fn query_size(file: &gio::File) -> u64 {
    file.query_info(
        "standard::size",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    )
    .map(|info| info.size().max(0) as u64)
    .unwrap_or(0)
}

fn split_name(name: &str) -> (&str, &str) {
    if name.starts_with('.') && name.matches('.').count() == 1 {
        return (name, "");
    }
    match name.rfind('.') {
        Some(index) if index > 0 => name.split_at(index),
        _ => (name, ""),
    }
}

fn unique_remote(parent: &gio::File, name: &str) -> gio::File {
    let (stem, ext) = split_name(name);
    for counter in 1..=10_000u32 {
        let candidate = parent.child(format!("{stem} ({counter}){ext}"));
        if !file_exists(&candidate) {
            return candidate;
        }
    }
    parent.child(format!("{stem} ({}){ext}", glib::real_time()))
}

pub(crate) fn execute(
    _inner: &EngineInner,
    control: &JobControl,
    request: &TransferRequest,
    _options: &TransferOptions,
    report: &mut TransferReport,
    emit: &mut dyn FnMut(TransferEvent),
) {
    let job_id = control.job_id;
    let dest_dir = gio::File::for_uri(request.destination.uri());
    let started = Instant::now();
    let total_items = request.sources.len() as u64;
    let mut done_items: u64 = 0;
    let mut done_bytes: u64 = 0;

    for source_loc in &request.sources {
        if control.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let source = gio::File::for_uri(source_loc.uri());
        let name = source_loc
            .basename()
            .unwrap_or_else(|| source_loc.display_name());
        let mut dest = dest_dir.child(&name);
        let mut overwrite = false;
        let mut skip = false;
        if file_exists(&dest) {
            let is_dir = query_is_dir(&dest, false);
            let decision =
                control.ask_conflict(source_loc.uri(), dest.uri().as_ref(), is_dir, emit);
            match decision {
                ConflictDecision::Replace => overwrite = true,
                ConflictDecision::Skip => skip = true,
                ConflictDecision::Rename => dest = unique_remote(&dest_dir, &name),
                ConflictDecision::Cancel => {
                    report.cancelled = true;
                    break;
                }
            }
        }
        if skip {
            report.skipped += 1;
            done_items += 1;
            continue;
        }
        let created_new_destination = !overwrite && !file_exists(&dest);
        let mut flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA;
        if overwrite {
            flags |= gio::FileCopyFlags::OVERWRITE;
        }
        let cancellable = gio::Cancellable::new();
        let mut progress_cb = |current: i64, total: i64| {
            let current = current.max(0) as u64;
            let total = total.max(0) as u64;
            let done = done_bytes.saturating_add(current);
            let total_all = done_bytes.saturating_add(total.max(current));
            let elapsed = started.elapsed().as_secs_f64();
            let speed = if elapsed > 0.001 {
                done as f64 / elapsed
            } else {
                0.0
            };
            let eta = if speed > 1.0 {
                ((total_all.saturating_sub(done)) as f64 / speed).round() as u64
            } else {
                0
            };
            emit(TransferEvent::Progress {
                job_id,
                done_bytes: done,
                total_bytes: total_all,
                done_items,
                total_items,
                speed_bps: speed,
                eta_secs: eta,
            });
        };
        let result = match request.kind {
            TransferKind::Copy => {
                source.copy(&dest, flags, Some(&cancellable), Some(&mut progress_cb))
            }
            TransferKind::Move => {
                source.move_(&dest, flags, Some(&cancellable), Some(&mut progress_cb))
            }
        };
        drop(progress_cb);
        let size = query_size(&dest);
        match result {
            Ok(()) => {
                done_items += 1;
                done_bytes += size;
                if created_new_destination {
                    report.completed.push(TransferItem {
                        source: source_loc.clone(),
                        destination: hyprfiles_core::Location::from_uri(dest.uri().as_str()),
                    });
                }
                emit(TransferEvent::Progress {
                    job_id,
                    done_bytes,
                    total_bytes: done_bytes,
                    done_items,
                    total_items,
                    speed_bps: 0.0,
                    eta_secs: 0,
                });
            }
            Err(err) => {
                if control.is_cancelled() {
                    report.cancelled = true;
                    break;
                }
                let message = err.to_string();
                emit(TransferEvent::ItemError {
                    job_id,
                    path: source_loc.uri().to_string(),
                    message: message.clone(),
                });
                report.errors.push(ItemError {
                    path: source_loc.uri().to_string(),
                    message,
                });
                done_items += 1;
            }
        }
    }
    report.items_total = total_items;
    report.items_done = done_items;
    report.bytes_transferred = done_bytes;
    if control.is_cancelled() {
        report.cancelled = true;
    }
}
