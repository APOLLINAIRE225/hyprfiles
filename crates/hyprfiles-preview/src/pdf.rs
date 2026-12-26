//! PDF metadata and first-page thumbnail rendering through poppler utilities.

use crate::{PreviewContent, PreviewOptions};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// PDF summary. `rendered_page` points to a cached PNG of page 1 when
/// rendering succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfPreview {
    pub path: PathBuf,
    pub pages: Option<u32>,
    pub title: Option<String>,
    pub rendered_page: Option<PathBuf>,
    pub render_error: Option<String>,
}

pub(crate) fn build_pdf_preview(
    path: &Path,
    options: &PreviewOptions,
    cancel: &AtomicBool,
    cache_dir: &Path,
) -> PreviewContent {
    let mut pages = None;
    let mut title = None;
    match run_timeout(Command::new("pdfinfo").arg(path), cancel, 8) {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("Pages:") {
                    pages = rest.trim().parse::<u32>().ok();
                } else if let Some(rest) = line.strip_prefix("Title:") {
                    let value = rest.trim();
                    if !value.is_empty() {
                        title = Some(value.to_string());
                    }
                }
            }
        }
        Ok(_) => {
            // pdfinfo exists but rejected the file: surfacing an error is more
            // useful than an empty card.
            if !options.render_pdf {
                return PreviewContent::Error {
                    message: "The PDF appears to be corrupt or unreadable".to_string(),
                };
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return PreviewContent::Unsupported {
                reason: "pdfinfo is not installed".to_string(),
            };
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            return PreviewContent::Error {
                message: "pdfinfo timed out".to_string(),
            };
        }
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
            return PreviewContent::Cancelled;
        }
        Err(err) => {
            return PreviewContent::Error {
                message: format!("Failed to run pdfinfo: {err}"),
            };
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return PreviewContent::Cancelled;
    }
    let mut rendered_page = None;
    let mut render_error = None;
    if options.render_pdf {
        match render_first_page(path, cache_dir, cancel) {
            Ok(page) => rendered_page = Some(page),
            Err(PageError::Cancelled) => return PreviewContent::Cancelled,
            Err(PageError::MissingTool) => {
                render_error = Some("pdftoppm is not installed".to_string())
            }
            Err(PageError::Timeout) => {
                render_error = Some("Rendering the first page timed out".to_string())
            }
            Err(PageError::Failed(message)) => render_error = Some(message),
        }
    }
    PreviewContent::Pdf(PdfPreview {
        path: path.to_path_buf(),
        pages,
        title,
        rendered_page,
        render_error,
    })
}

enum PageError {
    Cancelled,
    MissingTool,
    Timeout,
    Failed(String),
}

fn cache_key(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(meta) = fs::metadata(path) {
        meta.len().hash(&mut hasher);
        meta.modified().ok().hash(&mut hasher);
    }
    hasher.finish()
}

fn render_first_page(
    path: &Path,
    cache_dir: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, PageError> {
    fs::create_dir_all(cache_dir)
        .map_err(|err| PageError::Failed(format!("Cannot create cache directory: {err}")))?;
    let key = cache_key(path);
    let prefix = cache_dir.join(format!("pdf-page1-{key:016x}"));
    let output = prefix.with_extension("png");
    if output.is_file() {
        return Ok(output);
    }
    // Render into a private temporary prefix and rename on success so readers
    // never observe a half-written PNG.
    let tmp_prefix = cache_dir.join(format!("pdf-render-{}-{}", std::process::id(), key));
    let tmp_output = tmp_prefix.with_extension("png");
    let _ = fs::remove_file(&tmp_output);
    let mut command = Command::new("pdftoppm");
    command
        .arg("-f")
        .arg("1")
        .arg("-l")
        .arg("1")
        .arg("-png")
        .arg("-r")
        .arg("96")
        .arg("-singlefile")
        .arg(path)
        .arg(&tmp_prefix);
    let result = run_timeout(&mut command, cancel, 20);
    match result {
        Ok(out) if out.status.success() && tmp_output.is_file() => {
            match fs::rename(&tmp_output, &output) {
                Ok(()) => Ok(output),
                Err(_) if output.is_file() => {
                    let _ = fs::remove_file(&tmp_output);
                    Ok(output)
                }
                Err(err) => {
                    let _ = fs::remove_file(&tmp_output);
                    Err(PageError::Failed(format!(
                        "Cannot store rendered page: {err}"
                    )))
                }
            }
        }
        Ok(out) => {
            let _ = fs::remove_file(&tmp_output);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let message = stderr
                .lines()
                .last()
                .unwrap_or("pdftoppm failed")
                .trim()
                .to_string();
            Err(PageError::Failed(message))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let _ = fs::remove_file(&tmp_output);
            Err(PageError::MissingTool)
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            let _ = fs::remove_file(&tmp_output);
            Err(PageError::Timeout)
        }
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
            let _ = fs::remove_file(&tmp_output);
            Err(PageError::Cancelled)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_output);
            Err(PageError::Failed(err.to_string()))
        }
    }
}

/// Run a command with a hard timeout, polling cancellation while waiting.
pub(crate) fn run_timeout(
    command: &mut Command,
    cancel: &AtomicBool,
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let start = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait()? {
            Some(_) => return child.wait_with_output(),
            None => {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
                }
                if start.elapsed() >= limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
}
