//! Hardened archive extraction with limits, cancellation and safe targets.

use crate::list::{map_7z, map_tar, map_zip, open_tar_reader};
use crate::paths::{
    normalize_entry_name, safe_destination, safe_relative_path, safe_symlink_target,
};
use crate::{ArchiveError, ArchiveFormat, detect_format};
use std::collections::VecDeque;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

static EXTRACT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Options controlling extraction.
#[derive(Clone, Debug)]
pub struct ArchiveOptions {
    /// Password for encrypted ZIP or 7Z entries.
    pub password: Option<String>,
    /// When set, only these normalized entry names are extracted (directories
    /// that are ancestors of a selected entry are still created).
    pub selected: Option<Vec<String>>,
    /// Allow replacing existing files. Defaults to `false`: existing targets
    /// produce a per-entry conflict error and are left untouched.
    pub overwrite: bool,
    /// Restore file modification times. Defaults to `true`.
    pub preserve_mtime: bool,
    /// Maximum number of entries visited in one archive. The default is large
    /// enough for icon-theme archives with hundreds of thousands of entries.
    pub max_entries: u64,
    /// Maximum total number of uncompressed bytes written.
    pub max_total_bytes: u64,
    /// Maximum size of a single extracted file.
    pub max_entry_bytes: u64,
    /// Maximum allowed uncompressed/compressed ratio for entries larger than
    /// 4 MiB when the compressed size is known.
    pub max_ratio: u64,
}

impl Default for ArchiveOptions {
    fn default() -> Self {
        Self {
            password: None,
            selected: None,
            overwrite: false,
            preserve_mtime: true,
            // Icon themes and similar asset archives legitimately contain a
            // very large number of entries (mostly relative symlinks).
            max_entries: 500_000,
            max_total_bytes: 8 * 1024 * 1024 * 1024,
            max_entry_bytes: 4 * 1024 * 1024 * 1024,
            max_ratio: 10_000,
        }
    }
}

/// One archive member that could not be extracted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryError {
    pub path: String,
    pub message: String,
}

/// Result of an extraction run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractReport {
    pub entries_processed: u64,
    pub total_entries: u64,
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub errors: Vec<EntryError>,
    pub cancelled: bool,
}

impl ExtractReport {
    /// True when nothing failed and nothing was skipped.
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty() && self.skipped == 0 && !self.cancelled
    }
}

/// Progress snapshot emitted after every processed entry.
#[derive(Clone, Debug)]
pub struct ExtractProgress {
    pub processed_entries: u64,
    pub total_entries: u64,
    pub extracted_bytes: u64,
    pub current_entry: String,
}

/// Extract an archive into `dest` (created if missing).
pub fn extract_archive(
    path: &Path,
    dest: &Path,
    options: &ArchiveOptions,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ExtractProgress),
) -> Result<ExtractReport, ArchiveError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(ArchiveError::Cancelled);
    }
    let format = detect_format(path)
        .ok_or_else(|| ArchiveError::UnsupportedFormat(path.display().to_string()))?;
    let mut ctx = ExtractCtx::new(dest, options, cancel, progress)?;
    match format {
        ArchiveFormat::Zip => extract_zip(&mut ctx, path)?,
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz => {
            extract_tar(&mut ctx, path, format)?
        }
        ArchiveFormat::SevenZip => extract_7z(&mut ctx, path)?,
    }
    ctx.finish();
    let mut report = ctx.report;
    report.cancelled = cancel.load(Ordering::SeqCst);
    Ok(report)
}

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

#[derive(Clone)]
enum PathPart {
    Normal(std::ffi::OsString),
    Parent,
}

/// Check that a validated symbolic-link target, interpreted relative to the
/// destination root, cannot escape through pre-existing symlinks. Existing
/// symlink chains are followed manually with a hop limit; a dangling target is
/// checked lexically so a later archive entry still stays inside the root.
fn target_stays_within_root(root: &Path, rel: &Path) -> bool {
    let mut queue: VecDeque<PathPart> = VecDeque::new();
    for component in rel.components() {
        match component {
            Component::Normal(name) => queue.push_back(PathPart::Normal(name.to_os_string())),
            Component::ParentDir => queue.push_back(PathPart::Parent),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    let mut current = root.to_path_buf();
    let mut hops = 0usize;
    while let Some(part) = queue.pop_front() {
        match part {
            PathPart::Parent => {
                if current == root || !current.pop() || !current.starts_with(root) {
                    return false;
                }
            }
            PathPart::Normal(name) => {
                let next = current.join(&name);
                match fs::symlink_metadata(&next) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        hops += 1;
                        if hops > 40 {
                            return false;
                        }
                        let Ok(target) = fs::read_link(&next) else {
                            return false;
                        };
                        let mut parts: Vec<PathPart> = Vec::new();
                        for component in target.components() {
                            match component {
                                Component::Normal(name) => {
                                    parts.push(PathPart::Normal(name.to_os_string()))
                                }
                                Component::ParentDir => parts.push(PathPart::Parent),
                                Component::CurDir => {}
                                Component::RootDir | Component::Prefix(_) => return false,
                            }
                        }
                        for part in parts.into_iter().rev() {
                            queue.push_front(part);
                        }
                    }
                    Ok(meta) => {
                        if !meta.is_dir() && !queue.is_empty() {
                            return false;
                        }
                        current = next;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        // The remaining path does not exist yet; no symlink can
                        // be hidden below it, so only lexical confinement remains.
                        for part in queue {
                            match part {
                                PathPart::Normal(name) => current.push(name),
                                PathPart::Parent => {
                                    if current == root
                                        || !current.pop()
                                        || !current.starts_with(root)
                                    {
                                        return false;
                                    }
                                }
                            }
                        }
                        return current.starts_with(root);
                    }
                    Err(_) => return false,
                }
            }
        }
    }
    current.starts_with(root)
}

struct ExtractCtx<'a> {
    root: PathBuf,
    options: &'a ArchiveOptions,
    cancel: &'a AtomicBool,
    selected: Option<Vec<String>>,
    total_entries: u64,
    report: ExtractReport,
    progress: &'a mut dyn FnMut(ExtractProgress),
    entries_seen: u64,
    dir_modes: Vec<(PathBuf, u32)>,
}

impl<'a> ExtractCtx<'a> {
    fn new(
        dest: &Path,
        options: &'a ArchiveOptions,
        cancel: &'a AtomicBool,
        progress: &'a mut dyn FnMut(ExtractProgress),
    ) -> Result<Self, ArchiveError> {
        fs::create_dir_all(dest)?;
        let root = fs::canonicalize(dest)?;
        let selected = options
            .selected
            .as_ref()
            .map(|list| list.iter().map(|name| normalize_entry_name(name)).collect());
        Ok(Self {
            root,
            options,
            cancel,
            selected,
            total_entries: 0,
            report: ExtractReport::default(),
            progress,
            entries_seen: 0,
            dir_modes: Vec::new(),
        })
    }

    fn check_cancel(&self) -> Result<(), ArchiveError> {
        if self.cancel.load(Ordering::SeqCst) {
            Err(ArchiveError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn count_entry(&mut self) -> Result<(), ArchiveError> {
        self.entries_seen += 1;
        if self.entries_seen > self.options.max_entries {
            return Err(ArchiveError::LimitExceeded(format!(
                "more than {} entries",
                self.options.max_entries
            )));
        }
        Ok(())
    }

    fn selected_allows(&self, name: &str, is_dir: bool) -> bool {
        let Some(selected) = &self.selected else {
            return true;
        };
        selected.iter().any(|item| {
            item == name
                || (is_dir
                    && item
                        .strip_prefix(name)
                        .is_some_and(|rest| rest.starts_with('/')))
        })
    }

    fn emit(&mut self, name: &str) {
        let progress = ExtractProgress {
            processed_entries: self.report.entries_processed,
            total_entries: self.total_entries,
            extracted_bytes: self.report.bytes,
            current_entry: name.to_string(),
        };
        (self.progress)(progress);
    }

    fn done_entry(&mut self, name: &str, is_dir: bool, bytes: u64) {
        self.report.entries_processed += 1;
        if is_dir {
            self.report.dirs += 1;
        } else {
            self.report.files += 1;
            self.report.bytes = self.report.bytes.saturating_add(bytes);
        }
        self.emit(name);
    }

    fn skip_entry(&mut self, name: &str, count_as_skipped: bool) {
        if count_as_skipped {
            self.report.skipped += 1;
        }
        self.report.entries_processed += 1;
        self.emit(name);
    }

    fn skip_unselected(&mut self, name: &str) {
        self.report.entries_processed += 1;
        self.emit(name);
    }

    fn note_error(&mut self, name: &str, err: ArchiveError) -> Result<(), ArchiveError> {
        if err.is_fatal() {
            return Err(err);
        }
        self.report.errors.push(EntryError {
            path: name.to_string(),
            message: err.to_string(),
        });
        self.report.entries_processed += 1;
        self.emit(name);
        Ok(())
    }

    fn make_dir(&mut self, _name: &str, rel: &Path, mode: Option<u32>) -> Result<(), ArchiveError> {
        let dest = safe_destination(&self.root, rel)?;
        match fs::symlink_metadata(&dest) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(ArchiveError::UnsafePath(dest.display().to_string()));
            }
            Ok(meta) if meta.is_dir() => return Ok(()),
            Ok(_) => return Err(ArchiveError::Conflict(dest.display().to_string())),
            Err(_) => {}
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir(&dest)?;
        if let Some(mode) = mode {
            self.dir_modes.push((dest, mode & 0o777));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn write_file(
        &mut self,
        name: &str,
        rel: &Path,
        reader: &mut dyn Read,
        expected_size: Option<u64>,
        compressed_size: Option<u64>,
        mode: Option<u32>,
        mtime: Option<i64>,
    ) -> Result<u64, ArchiveError> {
        self.check_cancel()?;
        if let Some(expected) = expected_size {
            if expected > self.options.max_entry_bytes {
                return Err(ArchiveError::LimitExceeded(format!(
                    "{name} declares {expected} bytes (limit {})",
                    self.options.max_entry_bytes
                )));
            }
            if let Some(compressed) = compressed_size {
                let threshold = 4 * 1024 * 1024u64;
                if expected > threshold && self.options.max_ratio > 0 {
                    let ratio = expected / compressed.max(1);
                    if ratio > self.options.max_ratio {
                        return Err(ArchiveError::LimitExceeded(format!(
                            "{name} has a suspicious compression ratio ({ratio}:1)"
                        )));
                    }
                }
            }
        }
        let dest = safe_destination(&self.root, rel)?;
        if let Ok(existing) = fs::symlink_metadata(&dest) {
            if !self.options.overwrite {
                return Err(ArchiveError::Conflict(dest.display().to_string()));
            }
            if existing.is_dir() {
                return Err(ArchiveError::Conflict(format!(
                    "{} is a directory",
                    dest.display()
                )));
            }
        }
        let parent = dest
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root.clone());
        fs::create_dir_all(&parent)?;
        let file_name = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let seq = EXTRACT_TEMP.fetch_add(1, Ordering::SeqCst);
        let tmp_path = parent.join(format!(
            ".{file_name}.hyprfiles-extract-{}-{seq}",
            std::process::id()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(ArchiveError::Io)?;
        let mut guard = TempGuard(Some(tmp_path.clone()));
        let mut buffer = vec![0u8; 64 * 1024];
        let mut entry_bytes = 0u64;
        loop {
            self.check_cancel()?;
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            entry_bytes = entry_bytes.saturating_add(read as u64);
            if entry_bytes > self.options.max_entry_bytes {
                return Err(ArchiveError::LimitExceeded(format!(
                    "{name} exceeds the per-file limit"
                )));
            }
            if self.report.bytes.saturating_add(entry_bytes) > self.options.max_total_bytes {
                return Err(ArchiveError::LimitExceeded(format!(
                    "total extracted size exceeds {} bytes",
                    self.options.max_total_bytes
                )));
            }
            file.write_all(&buffer[..read])?;
        }
        if let Some(expected) = expected_size
            && expected != entry_bytes
        {
            return Err(ArchiveError::Corrupt(format!(
                "{name}: header declares {expected} bytes but {entry_bytes} were extracted"
            )));
        }
        file.flush()?;
        fs::set_permissions(
            &tmp_path,
            fs::Permissions::from_mode(mode.unwrap_or(0o644) & 0o777),
        )?;
        if self.options.preserve_mtime
            && let Some(mtime) = mtime
        {
            let when = UNIX_EPOCH + Duration::from_secs(mtime.max(0) as u64);
            let _ = file.set_times(FileTimes::new().set_modified(when));
        }
        drop(file);
        fs::rename(&tmp_path, &dest)?;
        guard.disarm();
        Ok(entry_bytes)
    }

    fn write_symlink(
        &mut self,
        name: &str,
        rel: &Path,
        target: &str,
        resolved_rel: &Path,
    ) -> Result<(), ArchiveError> {
        self.check_cancel()?;
        if !target_stays_within_root(&self.root, resolved_rel) {
            return Err(ArchiveError::UnsafePath(format!(
                "{name}: symbolic link target escapes the destination"
            )));
        }
        let dest = safe_destination(&self.root, rel)?;
        match fs::symlink_metadata(&dest) {
            Ok(meta) => {
                if !self.options.overwrite {
                    return Err(ArchiveError::Conflict(dest.display().to_string()));
                }
                if meta.is_dir() {
                    return Err(ArchiveError::Conflict(format!(
                        "{} is a directory",
                        dest.display()
                    )));
                }
                fs::remove_file(&dest)?;
            }
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
            Err(_) => {}
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        symlink(target, &dest)?;
        Ok(())
    }

    fn place_symlink(
        &mut self,
        display: &str,
        rel: &Path,
        target: &str,
    ) -> Result<(), ArchiveError> {
        let Ok(resolved_rel) = safe_symlink_target(rel, target) else {
            // Unsafe link targets are skipped, never materialized.
            self.skip_entry(display, true);
            return Ok(());
        };
        match self.write_symlink(display, rel, target, &resolved_rel) {
            Ok(()) => self.done_entry(display, false, 0),
            Err(ArchiveError::UnsafePath(_)) => self.skip_entry(display, true),
            Err(err) => self.note_error(display, err)?,
        }
        Ok(())
    }

    /// Apply deferred directory permissions deepest-first.
    fn finish(&mut self) {
        let modes = std::mem::take(&mut self.dir_modes);
        for (path, mode) in modes.into_iter().rev() {
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
        }
    }
}

fn extract_zip(ctx: &mut ExtractCtx, path: &Path) -> Result<(), ArchiveError> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(map_zip)?;
    ctx.total_entries = archive.len() as u64;
    let password = ctx.options.password.clone().filter(|p| !p.is_empty());
    for index in 0..archive.len() {
        ctx.check_cancel()?;
        ctx.count_entry()?;
        let (raw_name, is_dir, is_symlink, encrypted, expected, compressed, mode) = {
            let meta = archive.by_index_data(index).map_err(map_zip)?;
            let raw_name = meta.name().map_err(map_zip)?.into_owned();
            let mode = meta.unix_mode();
            let is_symlink = meta.is_symlink() || mode.is_some_and(|m| m & 0o170000 == 0o120000);
            (
                raw_name,
                meta.is_dir(),
                is_symlink,
                meta.encrypted(),
                meta.size(),
                meta.compressed_size(),
                mode,
            )
        };
        let rel = safe_relative_path(&raw_name)?;
        let display = normalize_entry_name(&raw_name);
        if !ctx.selected_allows(&display, is_dir) {
            ctx.skip_unselected(&display);
            continue;
        }
        if is_dir {
            match ctx.make_dir(&display, &rel, mode) {
                Ok(()) => ctx.done_entry(&display, true, 0),
                Err(err) => ctx.note_error(&display, err)?,
            }
            continue;
        }
        let mut entry = if encrypted {
            let Some(pw) = password.as_deref() else {
                return Err(ArchiveError::PasswordRequired);
            };
            archive
                .by_index_decrypt(index, pw.as_bytes())
                .map_err(map_zip)?
        } else {
            archive.by_index(index).map_err(map_zip)?
        };
        if is_symlink {
            let limit = ctx.options.max_entry_bytes.min(64 * 1024);
            if expected > limit {
                ctx.skip_entry(&display, true);
                continue;
            }
            let mut target_bytes = Vec::with_capacity(expected.min(4096) as usize);
            (&mut entry)
                .take(limit + 1)
                .read_to_end(&mut target_bytes)?;
            if target_bytes.len() as u64 > limit {
                ctx.skip_entry(&display, true);
                continue;
            }
            let Ok(target) = String::from_utf8(target_bytes) else {
                ctx.skip_entry(&display, true);
                continue;
            };
            ctx.place_symlink(&display, &rel, &target)?;
            continue;
        }
        let result = ctx.write_file(
            &display,
            &rel,
            &mut entry,
            Some(expected),
            Some(compressed),
            mode,
            None,
        );
        match result {
            Ok(bytes) => ctx.done_entry(&display, false, bytes),
            Err(err) => ctx.note_error(&display, err)?,
        }
    }
    Ok(())
}

fn tar_is_dir(kind: tar::EntryType) -> bool {
    matches!(kind, tar::EntryType::Directory)
}

fn tar_is_hard_link(kind: tar::EntryType) -> bool {
    matches!(kind, tar::EntryType::Link)
}

fn tar_is_symlink(kind: tar::EntryType) -> bool {
    matches!(kind, tar::EntryType::Symlink)
}

fn tar_is_regular(kind: tar::EntryType) -> bool {
    matches!(kind, tar::EntryType::Regular | tar::EntryType::Continuous)
}

fn extract_tar(
    ctx: &mut ExtractCtx,
    path: &Path,
    format: ArchiveFormat,
) -> Result<(), ArchiveError> {
    let mut archive = tar::Archive::new(open_tar_reader(path, format)?);
    let entries = archive.entries().map_err(map_tar)?;
    for item in entries {
        ctx.check_cancel()?;
        ctx.count_entry()?;
        let mut entry = item.map_err(map_tar)?;
        let raw_name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let kind = entry.header().entry_type();
        let mode = entry.header().mode().ok();
        let mtime = entry.header().mtime().ok().map(|value| value as i64);
        let size = entry.size();
        let rel = safe_relative_path(&raw_name)?;
        let display = normalize_entry_name(&raw_name);
        if tar_is_hard_link(kind) {
            // Hard links are not materialized; only regular files, directories
            // and confined relative symlinks are extracted.
            ctx.skip_entry(&display, true);
            continue;
        }
        let is_dir = tar_is_dir(kind);
        let is_symlink = tar_is_symlink(kind);
        if !is_dir && !is_symlink && !tar_is_regular(kind) {
            // FIFOs, devices and other special entries are never extracted.
            ctx.skip_entry(&display, true);
            continue;
        }
        if !ctx.selected_allows(&display, is_dir) {
            ctx.skip_unselected(&display);
            continue;
        }
        if is_dir {
            match ctx.make_dir(&display, &rel, mode) {
                Ok(()) => ctx.done_entry(&display, true, 0),
                Err(err) => ctx.note_error(&display, err)?,
            }
            continue;
        }
        if is_symlink {
            let target = entry
                .link_name_bytes()
                .and_then(|bytes| String::from_utf8(bytes.into_owned()).ok());
            match target {
                Some(target) => ctx.place_symlink(&display, &rel, &target)?,
                None => ctx.skip_entry(&display, true),
            }
            continue;
        }
        let result = ctx.write_file(&display, &rel, &mut entry, Some(size), None, mode, mtime);
        match result {
            Ok(bytes) => ctx.done_entry(&display, false, bytes),
            Err(err) => ctx.note_error(&display, err)?,
        }
    }
    Ok(())
}

fn extract_7z(ctx: &mut ExtractCtx, path: &Path) -> Result<(), ArchiveError> {
    use sevenz_rust2::{ArchiveReader, Error as SzError, Password};
    let password = ctx
        .options
        .password
        .clone()
        .filter(|p| !p.is_empty())
        .map(|pw| Password::new(&pw))
        .unwrap_or_else(Password::empty);
    let mut reader = ArchiveReader::open(path, password).map_err(map_7z)?;
    ctx.total_entries = reader.archive().files.len() as u64;
    let mut fatal: Option<ArchiveError> = None;
    let result = reader.for_each_entries(|entry, data| match process_7z_entry(ctx, entry, data) {
        Ok(()) => Ok(true),
        Err(err) => {
            fatal = Some(err);
            Err(SzError::Other(std::borrow::Cow::Borrowed(
                "aborted by HyprFiles",
            )))
        }
    });
    if let Some(err) = fatal {
        return Err(err);
    }
    result.map_err(|err| {
        if ctx.cancel.load(Ordering::SeqCst) {
            ArchiveError::Cancelled
        } else {
            map_7z(err)
        }
    })
}

fn process_7z_entry(
    ctx: &mut ExtractCtx,
    entry: &sevenz_rust2::ArchiveEntry,
    data: &mut dyn Read,
) -> Result<(), ArchiveError> {
    ctx.check_cancel()?;
    ctx.count_entry()?;
    if entry.is_anti_item() {
        ctx.report.entries_processed += 1;
        return Ok(());
    }
    let raw_name = entry.name().to_string();
    let is_dir = entry.is_directory();
    let rel = safe_relative_path(&raw_name)?;
    let display = normalize_entry_name(&raw_name);
    if !ctx.selected_allows(&display, is_dir) {
        ctx.skip_unselected(&display);
        return Ok(());
    }
    if is_dir {
        match ctx.make_dir(&display, &rel, None) {
            Ok(()) => ctx.done_entry(&display, true, 0),
            Err(err) => ctx.note_error(&display, err)?,
        }
        return Ok(());
    }
    let ticks = u64::from(entry.last_modified_date());
    let mtime = (ticks > 0).then(|| (ticks / 10_000_000) as i64 - 11_644_473_600);
    let result = ctx.write_file(&display, &rel, data, Some(entry.size()), None, None, mtime);
    match result {
        Ok(bytes) => ctx.done_entry(&display, false, bytes),
        Err(err) => ctx.note_error(&display, err)?,
    }
    Ok(())
}

/// Restrict a freshly written archive to regular file permissions.
pub(crate) fn set_archive_permissions(path: &Path) -> Result<(), ArchiveError> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    Ok(())
}
