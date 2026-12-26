//! Archive creation for ZIP, TAR, TAR.GZ, TAR.XZ and 7Z.
//!
//! The archive is first written to a hidden temporary file next to the
//! destination and renamed into place only after it is complete, so a crash or
//! cancellation never leaves a truncated archive at the target path.

use crate::list::{map_7z, map_zip};
use crate::{ArchiveError, ArchiveFormat};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static CREATE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Options for creating an archive.
#[derive(Clone, Debug, Default)]
pub struct CreateOptions {
    /// Password. Supported for ZIP (AES-256) and 7Z (AES-256); rejected for
    /// TAR variants.
    pub password: Option<String>,
    /// Replace an existing file at the destination path.
    pub overwrite: bool,
    /// Compress files as stored (no compression) when supported.
    pub store_only: bool,
}

/// Result of an archive creation run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateReport {
    pub entries_written: u64,
    pub files: u64,
    pub dirs: u64,
    pub bytes_read: u64,
    /// Items that were not added because they are symlinks or special files.
    pub skipped: Vec<String>,
    pub archive_size: u64,
}

/// Progress callback payload.
#[derive(Clone, Debug)]
pub struct CreateProgress {
    pub entries_done: u64,
    pub total_entries: u64,
    pub bytes_read: u64,
    pub current: String,
}

struct Planned {
    path: PathBuf,
    name: String,
    is_dir: bool,
    size: u64,
    mode: u32,
    mtime: Option<SystemTime>,
}

/// Create an archive at `dest` containing every item in `sources` (files and
/// directories, recursively). Symlinks and special files are skipped and
/// reported in `CreateReport::skipped`; symlinks are never followed.
pub fn create_archive(
    format: ArchiveFormat,
    dest: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CreateProgress),
) -> Result<CreateReport, ArchiveError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(ArchiveError::Cancelled);
    }
    if dest.exists() && !options.overwrite {
        return Err(ArchiveError::Conflict(dest.display().to_string()));
    }
    let password = options.password.as_deref().filter(|pw| !pw.is_empty());
    if password.is_some()
        && matches!(
            format,
            ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz
        )
    {
        return Err(ArchiveError::Format(
            "TAR archives cannot be encrypted".to_string(),
        ));
    }
    if sources.is_empty() {
        return Err(ArchiveError::Format(
            "no input items were selected".to_string(),
        ));
    }

    let mut planned = Vec::new();
    let mut skipped = Vec::new();
    let mut seen_names = std::collections::HashSet::new();
    for source in sources {
        let name = source_name(source)?;
        let name = unique_root_name(&mut seen_names, name);
        plan_path(source, &name, cancel, &mut planned, &mut skipped)?;
    }
    if planned.is_empty() {
        return Err(ArchiveError::Format("nothing to archive".to_string()));
    }

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let seq = CREATE_SEQ.fetch_add(1, Ordering::SeqCst);
    let file_name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".into());
    let tmp_path = parent.join(format!(
        ".{file_name}.hyprfiles-create-{}-{seq}",
        std::process::id()
    ));
    let guard = TempGuard(Some(tmp_path.clone()));
    let mut ctx = WriteCtx {
        password,
        store_only: options.store_only,
        cancel,
        total_entries: planned.len() as u64,
        bytes_read: 0,
        entries_done: 0,
        progress,
    };
    match format {
        ArchiveFormat::Zip => write_zip(&tmp_path, &planned, &mut ctx)?,
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz => {
            write_tar(format, &tmp_path, &planned, &mut ctx)?
        }
        ArchiveFormat::SevenZip => write_7z(&tmp_path, &planned, &mut ctx)?,
    }
    crate::extract::set_archive_permissions(&tmp_path)?;
    fs::rename(&tmp_path, dest)?;
    guard.disarm();
    let archive_size = fs::metadata(dest)?.len();
    Ok(CreateReport {
        entries_written: planned.len() as u64,
        files: planned.iter().filter(|p| !p.is_dir).count() as u64,
        dirs: planned.iter().filter(|p| p.is_dir).count() as u64,
        bytes_read: ctx.bytes_read,
        skipped,
        archive_size,
    })
}

struct TempGuard(Option<PathBuf>);

impl TempGuard {
    fn disarm(mut self) {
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

fn source_name(source: &Path) -> Result<String, ArchiveError> {
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            ArchiveError::Format(format!(
                "cannot derive an archive name for {}",
                source.display()
            ))
        })?;
    crate::paths::safe_relative_path(&name)?;
    Ok(name)
}

fn unique_root_name(seen: &mut std::collections::HashSet<String>, name: String) -> String {
    if seen.insert(name.clone()) {
        return name;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(idx) if idx > 0 => (name[..idx].to_string(), name[idx..].to_string()),
        _ => (name.clone(), String::new()),
    };
    let mut counter = 1;
    loop {
        let candidate = format!("{stem} ({counter}){ext}");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        counter += 1;
    }
}

fn plan_path(
    path: &Path,
    name: &str,
    cancel: &AtomicBool,
    planned: &mut Vec<Planned>,
    skipped: &mut Vec<String>,
) -> Result<(), ArchiveError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(ArchiveError::Cancelled);
    }
    let meta = fs::symlink_metadata(path)?;
    let file_type = meta.file_type();
    if file_type.is_symlink() || !(file_type.is_file() || file_type.is_dir()) {
        skipped.push(name.to_string());
        return Ok(());
    }
    let mtime = meta.modified().ok();
    planned.push(Planned {
        path: path.to_path_buf(),
        name: name.to_string(),
        is_dir: file_type.is_dir(),
        size: if file_type.is_dir() { 0 } else { meta.len() },
        mode: meta.mode() & 0o777,
        mtime,
    });
    if file_type.is_dir() {
        let mut children: Vec<PathBuf> = fs::read_dir(path)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        children.sort();
        for child in children {
            let child_name = format!(
                "{name}/{}",
                child
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            plan_path(&child, &child_name, cancel, planned, skipped)?;
        }
    }
    Ok(())
}

struct WriteCtx<'a> {
    password: Option<&'a str>,
    store_only: bool,
    cancel: &'a AtomicBool,
    total_entries: u64,
    bytes_read: u64,
    entries_done: u64,
    progress: &'a mut dyn FnMut(CreateProgress),
}

impl WriteCtx<'_> {
    fn check_cancel(&self) -> Result<(), ArchiveError> {
        if self.cancel.load(Ordering::SeqCst) {
            Err(ArchiveError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn emit(&mut self, current: &str) {
        let snapshot = CreateProgress {
            entries_done: self.entries_done,
            total_entries: self.total_entries,
            bytes_read: self.bytes_read,
            current: current.to_string(),
        };
        (self.progress)(snapshot);
    }
}

fn map_io(err: io::Error) -> ArchiveError {
    if err.kind() == io::ErrorKind::Other && err.to_string().contains("hyprfiles-cancelled") {
        ArchiveError::Cancelled
    } else {
        ArchiveError::Io(err)
    }
}

fn zip_datetime(mtime: Option<SystemTime>) -> zip::DateTime {
    let secs = mtime
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (year, month, day, hour, minute, second) = civil_from_unix(secs);
    let year = year.clamp(1980, 2107) as u16;
    zip::DateTime::from_date_and_time(
        year,
        month.clamp(1, 12) as u8,
        day.clamp(1, 31) as u8,
        hour.clamp(0, 23) as u8,
        minute.clamp(0, 59) as u8,
        second.clamp(0, 59) as u8,
    )
    .unwrap_or_default()
}

/// Convert a UNIX timestamp to a civil UTC date/time without external crates.
fn civil_from_unix(secs: i64) -> (i64, i64, i64, i64, i64, i64) {
    let secs = secs.max(0);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn write_zip(path: &Path, planned: &[Planned], ctx: &mut WriteCtx) -> Result<(), ArchiveError> {
    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    let file = File::create(path)?;
    let mut writer = zip::ZipWriter::new(file);
    for item in planned {
        ctx.check_cancel()?;
        let method = if item.is_dir || ctx.store_only {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let mut opts = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(zip_datetime(item.mtime))
            .unix_permissions(item.mode);
        if item.is_dir {
            let dir_name = if item.name.ends_with('/') {
                item.name.clone()
            } else {
                format!("{}/", item.name)
            };
            let dir_opts = if let Some(pw) = ctx.password {
                opts.with_aes_encryption(zip::AesMode::Aes256, pw)
            } else {
                opts
            };
            writer
                .add_directory(dir_name.as_str(), dir_opts)
                .map_err(map_zip)?;
            ctx.entries_done += 1;
            ctx.emit(&item.name);
        } else {
            if let Some(pw) = ctx.password {
                opts = opts.with_aes_encryption(zip::AesMode::Aes256, pw);
            }
            writer
                .start_file(item.name.as_str(), opts)
                .map_err(map_zip)?;
            let mut file = File::open(&item.path)?;
            copy_into(&mut file, &mut writer, ctx, &item.name)?;
            ctx.entries_done += 1;
            ctx.emit(&item.name);
        }
    }
    let file = writer.finish().map_err(map_zip)?;
    file.sync_all()?;
    Ok(())
}

fn copy_into<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    ctx: &mut WriteCtx,
    name: &str,
) -> Result<(), ArchiveError> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        ctx.check_cancel()?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        let written = writer.write(&buffer[..read]).map_err(map_io)?;
        if written < read {
            writer.write_all(&buffer[written..read]).map_err(map_io)?;
            total += read as u64;
        } else {
            total += read as u64;
        }
        ctx.bytes_read = ctx.bytes_read.saturating_add(read as u64);
    }
    writer.flush().map_err(map_io)?;
    let _ = total;
    ctx.emit(name);
    Ok(())
}

fn write_tar(
    format: ArchiveFormat,
    path: &Path,
    planned: &[Planned],
    ctx: &mut WriteCtx,
) -> Result<(), ArchiveError> {
    let file = File::create(path)?;
    let sink: Box<dyn Write> = match format {
        ArchiveFormat::Tar => Box::new(file),
        ArchiveFormat::TarGz => Box::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::default(),
        )),
        ArchiveFormat::TarXz => Box::new(xz2::write::XzEncoder::new(file, 6)),
        other => return Err(ArchiveError::UnsupportedFormat(other.label().to_string())),
    };
    let mut builder = tar::Builder::new(sink);
    for item in planned {
        ctx.check_cancel()?;
        let meta = fs::symlink_metadata(&item.path)?;
        let mut header = tar::Header::new_gnu();
        header.set_mode(item.mode);
        header.set_uid(meta.uid() as u64);
        header.set_gid(meta.gid() as u64);
        header.set_mtime(
            item.mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        );
        if item.is_dir {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_cksum();
            builder.append_data(
                &mut header,
                format!("{}/", item.name.trim_end_matches('/')),
                io::empty(),
            )?;
            ctx.entries_done += 1;
            ctx.emit(&item.name);
        } else {
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(item.size);
            header.set_cksum();
            let mut file = File::open(&item.path)?;
            let mut limited = (&mut file).take(item.size);
            builder.append_data(&mut header, &item.name, &mut limited)?;
            ctx.bytes_read = ctx.bytes_read.saturating_add(item.size);
            ctx.entries_done += 1;
            ctx.emit(&item.name);
        }
    }
    let mut sink = builder.into_inner()?;
    sink.flush()?;
    drop(sink);
    Ok(())
}

fn write_7z(path: &Path, planned: &[Planned], ctx: &mut WriteCtx) -> Result<(), ArchiveError> {
    use sevenz_rust2::encoder_options::AesEncoderOptions;
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod, Password};

    let mut writer = ArchiveWriter::create(path).map_err(map_7z)?;
    if let Some(pw) = ctx.password {
        writer.set_content_methods(vec![
            AesEncoderOptions::new(Password::new(pw)).into(),
            EncoderMethod::LZMA2.into(),
        ]);
        writer.set_encrypt_header(true);
    }
    for item in planned {
        ctx.check_cancel()?;
        if item.is_dir {
            let entry = ArchiveEntry::new_directory(&item.name);
            writer
                .push_archive_entry(entry, None::<io::Empty>)
                .map_err(map_7z)?;
            ctx.entries_done += 1;
            ctx.emit(&item.name);
        } else {
            let entry = ArchiveEntry::from_path(&item.path, item.name.clone());
            let file = File::open(&item.path)?;
            let reader = CancelReader { inner: file, ctx };
            writer
                .push_archive_entry(entry, Some(reader))
                .map_err(|err| {
                    if ctx.cancel.load(Ordering::SeqCst) {
                        ArchiveError::Cancelled
                    } else {
                        map_7z(err)
                    }
                })?;
            ctx.entries_done += 1;
            ctx.emit(&item.name);
        }
    }
    let mut file = writer.finish()?;
    file.flush()?;
    Ok(())
}

struct CancelReader<'a, 'b, R: Read> {
    inner: R,
    ctx: &'a mut WriteCtx<'b>,
}

impl<R: Read> Read for CancelReader<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ctx.cancel.load(Ordering::SeqCst) {
            return Err(io::Error::other("hyprfiles-cancelled"));
        }
        let read = self.inner.read(buf)?;
        self.ctx.bytes_read = self.ctx.bytes_read.saturating_add(read as u64);
        Ok(read)
    }
}
