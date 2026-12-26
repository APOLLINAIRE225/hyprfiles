//! Bounded text decoding and binary detection.

use crate::TextPreview;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) enum TextOutcome {
    Text(TextPreview),
    Binary,
    Empty,
    Cancelled,
    Error(String),
}

pub(crate) enum SniffOutcome {
    Text(Option<String>),
    Binary,
    Cancelled,
    Error(String),
}

const SNIFF_BYTES: usize = 16 * 1024;

pub(crate) fn language_for_extension(ext: &str) -> Option<Option<String>> {
    let label = match ext {
        "txt" | "text" | "log" | "nfo" | "readme" => None,
        "md" | "markdown" => Some("Markdown"),
        "rs" => Some("Rust"),
        "toml" => Some("TOML"),
        "json" => Some("JSON"),
        "yaml" | "yml" => Some("YAML"),
        "xml" | "svg" | "xhtml" => Some("XML"),
        "html" | "htm" => Some("HTML"),
        "css" => Some("CSS"),
        "js" | "mjs" | "cjs" => Some("JavaScript"),
        "ts" => Some("TypeScript"),
        "tsx" | "jsx" => Some("TSX/JSX"),
        "py" => Some("Python"),
        "sh" | "bash" | "zsh" | "fish" => Some("Shell"),
        "c" | "h" => Some("C"),
        "cc" | "cpp" | "cxx" | "hpp" => Some("C++"),
        "go" => Some("Go"),
        "java" => Some("Java"),
        "rb" => Some("Ruby"),
        "php" => Some("PHP"),
        "lua" => Some("Lua"),
        "sql" => Some("SQL"),
        "ini" | "cfg" | "conf" | "desktop" | "service" => Some("INI/Config"),
        "csv" => Some("CSV"),
        "tsv" => Some("TSV"),
        "diff" | "patch" => Some("Diff"),
        "dockerfile" | "makefile" | "mk" => Some("Build"),
        _ => return None,
    };
    Some(label.map(str::to_string))
}

/// True when the sample looks like text rather than binary data.
fn sample_is_text(sample: &[u8]) -> bool {
    if sample.is_empty() {
        return true;
    }
    if sample.contains(&0) {
        return false;
    }
    let mut suspicious = 0usize;
    for &byte in sample {
        if byte < 0x09 || (byte > 0x0d && byte < 0x20) || byte == 0x7f {
            suspicious += 1;
        }
    }
    if suspicious * 10 > sample.len() {
        return false;
    }
    // Valid UTF-8 (allowing an incomplete trailing sequence when the sample was cut).
    match std::str::from_utf8(sample) {
        Ok(_) => true,
        Err(err) => err.error_len().is_none() && err.valid_up_to() + 4 >= sample.len(),
    }
}

pub(crate) fn sniff_text(path: &Path, size: u64, cancel: &AtomicBool) -> SniffOutcome {
    let limit = (size as usize).min(SNIFF_BYTES);
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => return SniffOutcome::Error(format!("Cannot open file: {err}")),
    };
    let mut sample = vec![0u8; limit.max(1)];
    let mut filled = 0usize;
    while filled < limit {
        if cancel.load(Ordering::Relaxed) {
            return SniffOutcome::Cancelled;
        }
        match file.read(&mut sample[filled..limit]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return SniffOutcome::Error(format!("Cannot read file: {err}")),
        }
    }
    if size == 0 || filled == 0 {
        return SniffOutcome::Text(None);
    }
    sample.truncate(filled);
    if sample_is_text(&sample) {
        SniffOutcome::Text(None)
    } else {
        SniffOutcome::Binary
    }
}

pub(crate) fn build_text_preview(
    path: &Path,
    size: u64,
    max_bytes: u64,
    language: Option<String>,
    cancel: &AtomicBool,
) -> TextOutcome {
    if size == 0 {
        return TextOutcome::Empty;
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => return TextOutcome::Error(format!("Cannot open file: {err}")),
    };
    let limit = max_bytes.min(size);
    let mut bytes = Vec::with_capacity(limit.min(1024 * 1024) as usize);
    let mut chunk = vec![0u8; 32 * 1024];
    while (bytes.len() as u64) < limit {
        if cancel.load(Ordering::Relaxed) {
            return TextOutcome::Cancelled;
        }
        let want = ((limit - bytes.len() as u64) as usize).min(chunk.len());
        match file.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return TextOutcome::Error(format!("Cannot read file: {err}")),
        }
    }
    let truncated = bytes.len() as u64 >= limit && size > limit;
    let check_len = bytes.len().min(SNIFF_BYTES);
    if !sample_is_text(&bytes[..check_len]) {
        return TextOutcome::Binary;
    }
    // Trim a partial UTF-8 sequence at the truncation boundary.
    let mut end = bytes.len();
    while end > 0 && std::str::from_utf8(&bytes[..end]).is_err() {
        let err = std::str::from_utf8(&bytes[..end]).unwrap_err();
        if err.error_len().is_none() {
            end = err.valid_up_to();
        } else {
            // Replace invalid sequences inside the body rather than failing.
            let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
            return TextOutcome::Text(TextPreview {
                text,
                truncated,
                total_bytes: size,
                language,
            });
        }
    }
    let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
    TextOutcome::Text(TextPreview {
        text,
        truncated,
        total_bytes: size,
        language,
    })
}
