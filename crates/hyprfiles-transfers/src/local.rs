//! Local filesystem transfer implementation: streaming copy through a hidden
//! temporary file, atomic rename, pause/cancel checkpoints and safe moves.

use crate::control::{ConflictDecision, JobControl};
use crate::engine::EngineInner;
use crate::{
    ItemError, JobId, TransferEvent, TransferItem, TransferKind, TransferOptions, TransferReport,
    TransferRequest,
};
use hyprfiles_core::Location;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);
const EXDEV: i32 = 18;

/// Number of entries and bytes a job is expected to transfer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub items: u64,
    pub bytes: u64,
}

pub(crate) fn scan_totals(request: &TransferRequest) -> Totals {
    let mut totals = Totals::default();
    for source in &request.sources {
        if let Some(path) = source.to_file_path() {
            scan_path(&path, &mut totals);
        }
    }
    totals
}

fn scan_path(path: &Path, totals: &mut Totals) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    totals.items += 1;
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        if let Ok(read) = fs::read_dir(path) {
            for entry in read.flatten() {
                scan_path(&entry.path(), totals);
            }
        }
    } else if meta.is_file() {
        totals.bytes = totals.bytes.saturating_add(meta.len());
    }
}

enum CopyError {
    Cancelled,
    Io(String),
}

/// Removes a temporary file unless disarmed after a successful rename.
struct TempGuard(Option<PathBuf>);

impl TempGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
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

/// `photo.png` -> `photo (1).png`, skipping names that already exist.
fn unique_dest(dest: &Path) -> PathBuf {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = split_name(&name);
    for counter in 1..=10_000u32 {
        let candidate = parent.join(format!("{stem} ({counter}){ext}"));
        if !exists(&candidate) {
            return candidate;
        }
    }
    parent.join(format!("{stem} ({}){ext}", glib::real_time()))
}

fn temp_path(dest: &Path) -> PathBuf {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    parent.join(format!(
        ".{name}.hyprfiles-part-{}-{seq}",
        std::process::id()
    ))
}

struct Runner<'a> {
    job_id: JobId,
    control: &'a JobControl,
    options: &'a TransferOptions,
    emit: &'a mut dyn FnMut(TransferEvent),
    report: &'a mut TransferReport,
    total_bytes: u64,
    total_items: u64,
    done_bytes: u64,
    done_items: u64,
    started: Instant,
    paused_total: Duration,
    last_emit: Instant,
    /// Replace existing destinations for the current top-level source.
    replace_existing: bool,
    cancelled: bool,
    /// Actual destination chosen for the current top-level source and whether
    /// it was newly created (safe to remove when undoing a copy).
    current_destination: Option<PathBuf>,
    current_destination_created: bool,
}

impl Runner<'_> {
    fn emit_progress(&mut self, force: bool) {
        let now = Instant::now();
        if !force && now.duration_since(self.last_emit) < PROGRESS_INTERVAL {
            return;
        }
        self.last_emit = now;
        let active = self
            .started
            .elapsed()
            .saturating_sub(self.paused_total)
            .as_secs_f64();
        let speed = if active > 0.001 {
            self.done_bytes as f64 / active
        } else {
            0.0
        };
        let total_bytes = self.total_bytes.max(self.done_bytes);
        let remaining = total_bytes.saturating_sub(self.done_bytes);
        let eta = if speed > 1.0 {
            (remaining as f64 / speed).round() as u64
        } else {
            0
        };
        (self.emit)(TransferEvent::Progress {
            job_id: self.job_id,
            done_bytes: self.done_bytes,
            total_bytes,
            done_items: self.done_items,
            total_items: self.total_items.max(self.done_items),
            speed_bps: speed,
            eta_secs: eta,
        });
    }

    fn checkpoint(&mut self) -> bool {
        if self.cancelled || self.control.is_cancelled() {
            self.cancelled = true;
            return false;
        }
        if self.control.is_paused() {
            let paused_at = Instant::now();
            (self.emit)(TransferEvent::Paused {
                job_id: self.job_id,
            });
            while self.control.is_paused() && !self.control.is_cancelled() {
                self.control.wait_pause_change(Duration::from_millis(50));
            }
            self.paused_total += paused_at.elapsed();
            if self.control.is_cancelled() {
                self.cancelled = true;
                return false;
            }
            (self.emit)(TransferEvent::Resumed {
                job_id: self.job_id,
            });
        }
        true
    }

    fn add_bytes(&mut self, bytes: u64) {
        self.done_bytes += bytes;
        self.emit_progress(false);
    }

    fn finish_file(&mut self) {
        self.done_items += 1;
        self.emit_progress(false);
    }

    fn add_error(&mut self, path: &Path, message: impl Into<String>) {
        let message = message.into();
        (self.emit)(TransferEvent::ItemError {
            job_id: self.job_id,
            path: path.display().to_string(),
            message: message.clone(),
        });
        self.report.errors.push(ItemError {
            path: path.display().to_string(),
            message,
        });
    }

    fn ask_conflict(&mut self, source: &Path, dest: &Path, is_dir: bool) -> ConflictDecision {
        let emit = &mut *self.emit;
        let decision = self.control.ask_conflict(
            &source.display().to_string(),
            &dest.display().to_string(),
            is_dir,
            &mut |event| emit(event),
        );
        if decision == ConflictDecision::Cancel {
            self.cancelled = true;
        }
        decision
    }

    /// Resolve an existing destination. Returns `Ok(None)` to skip the item,
    /// `Err(())` when cancelled and `Ok(Some(path))` with the destination to
    /// use otherwise. When `replace_existing` was already chosen for the
    /// current source tree, nested conflicts are replaced without asking.
    fn resolve_dest(
        &mut self,
        source: &Path,
        dest: PathBuf,
        is_dir: bool,
        top_level: bool,
    ) -> Result<Option<PathBuf>, ()> {
        if top_level {
            self.current_destination = None;
            self.current_destination_created = false;
        }
        if !exists(&dest) {
            if top_level {
                self.current_destination = Some(dest.clone());
                self.current_destination_created = true;
            }
            return Ok(Some(dest));
        }
        if !top_level && self.replace_existing {
            return Ok(Some(dest));
        }
        match self.ask_conflict(source, &dest, is_dir) {
            ConflictDecision::Replace => {
                self.replace_existing = true;
                if top_level {
                    self.current_destination = Some(dest.clone());
                    self.current_destination_created = false;
                }
                Ok(Some(dest))
            }
            ConflictDecision::Skip => Ok(None),
            ConflictDecision::Rename => {
                self.replace_existing = false;
                let renamed = unique_dest(&dest);
                if top_level {
                    self.current_destination = Some(renamed.clone());
                    self.current_destination_created = true;
                }
                Ok(Some(renamed))
            }
            ConflictDecision::Cancel => Err(()),
        }
    }

    fn record_completed(&mut self, source: &Location, errors_before: usize, skipped_before: u64) {
        if self.cancelled
            || !self.current_destination_created
            || self.report.errors.len() != errors_before
            || self.report.skipped != skipped_before
        {
            return;
        }
        let Some(destination) = self.current_destination.take() else {
            return;
        };
        self.current_destination_created = false;
        if exists(&destination) {
            self.report.completed.push(TransferItem {
                source: source.clone(),
                destination: Location::from_path(&destination),
            });
        }
    }

    fn copy_entry(
        &mut self,
        source: &Path,
        dest: PathBuf,
        top_level: bool,
        dir_modes: &mut Vec<(PathBuf, u32)>,
    ) -> bool {
        if !self.checkpoint() {
            return false;
        }
        let meta = match fs::symlink_metadata(source) {
            Ok(meta) => meta,
            Err(err) => {
                self.add_error(source, err.to_string());
                self.finish_file();
                return true;
            }
        };
        if meta.file_type().is_symlink() {
            self.copy_symlink(source, dest, top_level)
        } else if meta.is_dir() {
            self.copy_dir(source, dest, top_level, &meta, dir_modes)
        } else if meta.is_file() {
            self.copy_file(source, dest, top_level, &meta)
        } else {
            (self.emit)(TransferEvent::Warning {
                job_id: self.job_id,
                message: format!("skipped special file {}", source.display()),
            });
            self.finish_file();
            true
        }
    }

    fn copy_dir(
        &mut self,
        source: &Path,
        dest: PathBuf,
        top_level: bool,
        meta: &fs::Metadata,
        dir_modes: &mut Vec<(PathBuf, u32)>,
    ) -> bool {
        let mut dest = match self.resolve_dest(source, dest, true, top_level) {
            Err(()) => return false,
            Ok(None) => {
                self.report.skipped += 1;
                self.finish_file();
                return true;
            }
            Ok(Some(dest)) => dest,
        };
        match fs::symlink_metadata(&dest) {
            Ok(existing) if existing.is_dir() => {
                // Merge into the existing directory; nested files are handled
                // according to `replace_existing`.
            }
            Ok(_) => {
                if let Err(err) = remove_any(&dest) {
                    self.add_error(&dest, err.to_string());
                    self.finish_file();
                    return true;
                }
                if let Err(err) = fs::create_dir(&dest) {
                    self.add_error(&dest, err.to_string());
                    self.finish_file();
                    return true;
                }
                dir_modes.push((dest.clone(), meta.mode() & 0o7777));
            }
            Err(_) => {
                if let Err(err) = fs::create_dir(&dest) {
                    self.add_error(&dest, err.to_string());
                    self.finish_file();
                    return true;
                }
                dir_modes.push((dest.clone(), meta.mode() & 0o7777));
            }
        }
        let read = match fs::read_dir(source) {
            Ok(read) => read,
            Err(err) => {
                self.add_error(source, err.to_string());
                self.finish_file();
                return true;
            }
        };
        for entry in read {
            if !self.checkpoint() {
                return false;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    self.add_error(source, err.to_string());
                    continue;
                }
            };
            let child_dest = dest.join(entry.file_name());
            if !self.copy_entry(&entry.path(), child_dest, false, dir_modes) {
                return false;
            }
        }
        let _ = &mut dest;
        self.finish_file();
        true
    }

    fn copy_file(
        &mut self,
        source: &Path,
        mut dest: PathBuf,
        top_level: bool,
        meta: &fs::Metadata,
    ) -> bool {
        match self.resolve_dest(source, dest.clone(), false, top_level) {
            Err(()) => return false,
            Ok(None) => {
                self.done_bytes += meta.len();
                self.report.skipped += 1;
                self.finish_file();
                return true;
            }
            Ok(Some(resolved)) => dest = resolved,
        }
        if self.replace_existing && exists(&dest) {
            let is_dir = fs::symlink_metadata(&dest)
                .map(|m| m.is_dir())
                .unwrap_or(false);
            if is_dir && let Err(err) = fs::remove_dir_all(&dest) {
                self.add_error(&dest, err.to_string());
                self.finish_file();
                return true;
            }
        }
        match copy_regular_file(self, source, &dest, meta) {
            Ok(()) => {
                self.finish_file();
                true
            }
            Err(CopyError::Cancelled) => {
                self.cancelled = true;
                false
            }
            Err(CopyError::Io(message)) => {
                self.add_error(&dest, message);
                self.finish_file();
                true
            }
        }
    }

    fn copy_symlink(&mut self, source: &Path, dest: PathBuf, top_level: bool) -> bool {
        let dest = match self.resolve_dest(source, dest, false, top_level) {
            Err(()) => return false,
            Ok(None) => {
                self.report.skipped += 1;
                self.finish_file();
                return true;
            }
            Ok(Some(dest)) => dest,
        };
        if exists(&dest)
            && let Err(err) = remove_any(&dest)
        {
            self.add_error(&dest, err.to_string());
            self.finish_file();
            return true;
        }
        let target = match fs::read_link(source) {
            Ok(target) => target,
            Err(err) => {
                self.add_error(source, err.to_string());
                self.finish_file();
                return true;
            }
        };
        match symlink(&target, &dest) {
            Ok(()) => {
                self.finish_file();
                true
            }
            Err(err) => {
                self.add_error(&dest, err.to_string());
                self.finish_file();
                true
            }
        }
    }
}

fn copy_regular_file(
    runner: &mut Runner<'_>,
    source: &Path,
    dest: &Path,
    meta: &fs::Metadata,
) -> Result<(), CopyError> {
    let tmp_path = temp_path(dest);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|err| CopyError::Io(err.to_string()))?;
    let mut guard = TempGuard(Some(tmp_path.clone()));
    let result = (|| -> Result<(), CopyError> {
        let mut input = File::open(source).map_err(|err| CopyError::Io(err.to_string()))?;
        let chunk_size = runner.options.chunk_size.max(4096);
        let mut buffer = vec![0u8; chunk_size];
        loop {
            if !runner.checkpoint() {
                return Err(CopyError::Cancelled);
            }
            let read = input
                .read(&mut buffer)
                .map_err(|err| CopyError::Io(err.to_string()))?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])
                .map_err(|err| CopyError::Io(err.to_string()))?;
            runner.add_bytes(read as u64);
            if runner.options.chunk_delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(runner.options.chunk_delay_ms));
            }
        }
        file.flush().map_err(|err| CopyError::Io(err.to_string()))?;
        let times = FileTimes::new()
            .set_modified(meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH))
            .set_accessed(meta.accessed().unwrap_or(std::time::SystemTime::UNIX_EPOCH));
        let _ = file.set_times(times);
        drop(file);
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(meta.mode() & 0o7777));
        fs::rename(&tmp_path, dest).map_err(|err| CopyError::Io(err.to_string()))?;
        Ok(())
    })();
    if result.is_ok() {
        guard.disarm();
    }
    result
}

pub(crate) fn execute(
    _inner: &EngineInner,
    control: &JobControl,
    request: &TransferRequest,
    options: &TransferOptions,
    totals: Totals,
    report: &mut TransferReport,
    emit: &mut dyn FnMut(TransferEvent),
) {
    report.items_total = totals.items;
    let Some(dest_dir) = request.destination.to_file_path() else {
        report.errors.push(ItemError {
            path: request.destination.uri().to_string(),
            message: "destination is not a local directory".to_string(),
        });
        return;
    };
    if !dest_dir.is_dir() {
        report.errors.push(ItemError {
            path: dest_dir.display().to_string(),
            message: "destination directory does not exist".to_string(),
        });
        return;
    }
    let mut runner = Runner {
        job_id: control.job_id,
        control,
        options,
        emit,
        report,
        total_bytes: totals.bytes,
        total_items: totals.items,
        done_bytes: 0,
        done_items: 0,
        started: Instant::now(),
        paused_total: Duration::ZERO,
        last_emit: Instant::now(),
        replace_existing: false,
        cancelled: false,
        current_destination: None,
        current_destination_created: false,
    };
    match request.kind {
        TransferKind::Copy => copy_all(&mut runner, request, &dest_dir),
        TransferKind::Move => move_all(&mut runner, request, &dest_dir, options),
    }
    runner.report.cancelled = runner.cancelled || runner.control.is_cancelled();
    runner.report.items_done = runner.done_items;
    runner.report.bytes_transferred = runner.done_bytes;
    runner.emit_progress(true);
}

fn copy_all(runner: &mut Runner<'_>, request: &TransferRequest, dest_dir: &Path) {
    let mut dir_modes = Vec::new();
    for source_loc in &request.sources {
        if runner.cancelled || runner.control.is_cancelled() {
            runner.cancelled = true;
            break;
        }
        let Some(source) = source_loc.to_file_path() else {
            runner.add_error(Path::new(source_loc.uri()), "not a local path");
            continue;
        };
        let Some(name) = source.file_name().map(|n| n.to_os_string()) else {
            runner.add_error(&source, "cannot copy this location");
            continue;
        };
        runner.replace_existing = false;
        runner.current_destination = None;
        runner.current_destination_created = false;
        let errors_before = runner.report.errors.len();
        let skipped_before = runner.report.skipped;
        let dest = dest_dir.join(name);
        let ok = runner.copy_entry(&source, dest, true, &mut dir_modes);
        runner.record_completed(source_loc, errors_before, skipped_before);
        if !ok {
            break;
        }
    }
    for (path, mode) in dir_modes.iter().rev() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(*mode));
    }
}

fn move_all(
    runner: &mut Runner<'_>,
    request: &TransferRequest,
    dest_dir: &Path,
    options: &TransferOptions,
) {
    let mut dir_modes = Vec::new();
    for source_loc in &request.sources {
        if runner.cancelled || runner.control.is_cancelled() {
            runner.cancelled = true;
            break;
        }
        let Some(source) = source_loc.to_file_path() else {
            runner.add_error(Path::new(source_loc.uri()), "not a local path");
            continue;
        };
        let Some(name) = source.file_name().map(|n| n.to_os_string()) else {
            runner.add_error(&source, "cannot move this location");
            continue;
        };
        let source_meta = match fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(err) => {
                runner.add_error(&source, err.to_string());
                runner.finish_file();
                continue;
            }
        };
        let is_dir = source_meta.is_dir();
        runner.replace_existing = false;
        runner.current_destination = None;
        runner.current_destination_created = false;
        let errors_before = runner.report.errors.len();
        let skipped_before = runner.report.skipped;
        let dest = match runner.resolve_dest(&source, dest_dir.join(&name), is_dir, true) {
            Err(()) => break,
            Ok(None) => {
                runner.report.skipped += 1;
                runner.finish_file();
                continue;
            }
            Ok(Some(dest)) => dest,
        };
        if runner.replace_existing
            && exists(&dest)
            && let Err(err) = remove_any(&dest)
        {
            runner.add_error(&dest, err.to_string());
            runner.finish_file();
            continue;
        }
        if !options.force_copy_fallback {
            match fs::rename(&source, &dest) {
                Ok(()) => {
                    let mut moved = Totals::default();
                    scan_path(&dest, &mut moved);
                    runner.done_items += moved.items;
                    runner.done_bytes += moved.bytes;
                    runner.emit_progress(true);
                    runner.record_completed(source_loc, errors_before, skipped_before);
                    continue;
                }
                Err(err) if err.raw_os_error() == Some(EXDEV) => {
                    // Cross-filesystem move: fall through to copy + delete.
                }
                Err(err) => {
                    runner.add_error(&source, err.to_string());
                    runner.finish_file();
                    continue;
                }
            }
        }
        let dest_was_absent = !exists(&dest);
        if !runner.copy_entry(&source, dest.clone(), false, &mut dir_modes) {
            if dest_was_absent {
                let _ = remove_any(&dest);
            }
            break;
        }
        for (path, mode) in dir_modes.iter().rev() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(*mode));
        }
        dir_modes.clear();
        if runner.cancelled {
            if dest_was_absent {
                let _ = remove_any(&dest);
            }
            break;
        }
        if runner.report.errors.len() == errors_before
            && let Err(err) = remove_any(&source)
        {
            runner.add_error(
                &source,
                format!("copied, but could not remove source: {err}"),
            );
        }
        runner.record_completed(source_loc, errors_before, skipped_before);
    }
}
