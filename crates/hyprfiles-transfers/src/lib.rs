//! Asynchronous transfer engine for HyprFiles.
//!
//! Jobs run on worker threads and report progress through an `mpsc` channel.
//! The UI polls the receiver (e.g. from a GTK timeout) and sends control
//! commands back through [`TransferEngine`]. Jobs can be paused, resumed,
//! cancelled and asked how to resolve destination conflicts. Local copies are
//! streamed through a hidden temporary file and atomically renamed on
//! completion, so a cancelled or failed copy never leaves a truncated target.
//! Non-local (remote GIO) locations fall back to `GFile::copy`/`GFile::move_`.

pub mod control;
pub mod engine;
mod local;
mod remote;

pub use control::{ConflictDecision, ConflictId, ConflictMode, JobControl, PendingConflict};
pub use engine::TransferEngine;

use hyprfiles_core::Location;
use serde::{Deserialize, Serialize};
use std::time::SystemTime;
use thiserror::Error;

/// Unique identifier of a submitted transfer job.
pub type JobId = u64;

/// Errors returned when submitting or controlling a job.
#[derive(Debug, Error)]
pub enum TransferError {
    #[error("no sources were selected")]
    NoSources,
    #[error("invalid destination: {0}")]
    InvalidDestination(String),
    #[error("source and destination overlap: {0}")]
    Overlap(String),
    #[error("unknown transfer job {0}")]
    UnknownJob(JobId),
}

/// Direction of a transfer job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransferKind {
    #[default]
    Copy,
    Move,
}

impl TransferKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
        }
    }
}

/// What to transfer and where to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferRequest {
    pub kind: TransferKind,
    pub sources: Vec<Location>,
    pub destination: Location,
}

impl TransferRequest {
    pub fn new(kind: TransferKind, sources: Vec<Location>, destination: Location) -> Self {
        Self {
            kind,
            sources,
            destination,
        }
    }

    /// True when every location involved is a local `file://` path, enabling
    /// the streaming local copy path.
    pub fn is_fully_local(&self) -> bool {
        self.destination.is_local() && self.sources.iter().all(Location::is_local)
    }

    /// Short human readable description used in notifications and history.
    pub fn description(&self) -> String {
        let count = self.sources.len();
        let noun = if count == 1 { "item" } else { "items" };
        format!(
            "{} {count} {noun} to {}",
            self.kind.label(),
            self.destination.display_name()
        )
    }
}

/// Tuning knobs, mostly useful for tests and benchmarks.
#[derive(Clone, Debug)]
pub struct TransferOptions {
    /// Size of the streaming buffer in bytes (minimum 4 KiB).
    pub chunk_size: usize,
    /// Artificial delay after each chunk (0 in production).
    pub chunk_delay_ms: u64,
    /// Force the copy + delete path for moves even on the same filesystem.
    pub force_copy_fallback: bool,
    /// Default conflict policy; `Ask` emits conflict events and waits for the UI.
    pub conflict_mode: ConflictMode,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            chunk_size: 256 * 1024,
            chunk_delay_ms: 0,
            force_copy_fallback: false,
            conflict_mode: ConflictMode::Ask,
        }
    }
}

/// Per-item failure collected while a job continues with remaining items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemError {
    pub path: String,
    pub message: String,
}

/// A successfully transferred top-level item whose destination path can be
/// used for undo/redo. Replaced or merged destinations are omitted because
/// their previous contents cannot be restored safely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferItem {
    pub source: Location,
    pub destination: Location,
}

/// Final result of a transfer job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferReport {
    pub kind: TransferKind,
    /// True only when the job finished without cancellation or errors.
    pub success: bool,
    pub cancelled: bool,
    pub skipped: u64,
    pub items_done: u64,
    pub items_total: u64,
    pub bytes_transferred: u64,
    pub errors: Vec<ItemError>,
    pub completed: Vec<TransferItem>,
    pub duration_ms: u128,
}

impl Default for TransferReport {
    fn default() -> Self {
        Self {
            kind: TransferKind::Copy,
            success: false,
            cancelled: false,
            skipped: 0,
            items_done: 0,
            items_total: 0,
            bytes_transferred: 0,
            errors: Vec::new(),
            completed: Vec::new(),
            duration_ms: 0,
        }
    }
}

/// Events sent from workers to the UI.
#[derive(Clone, Debug)]
pub enum TransferEvent {
    Queued {
        job_id: JobId,
        description: String,
    },
    Started {
        job_id: JobId,
        total_bytes: u64,
        total_items: u64,
    },
    Progress {
        job_id: JobId,
        done_bytes: u64,
        total_bytes: u64,
        done_items: u64,
        total_items: u64,
        speed_bps: f64,
        eta_secs: u64,
    },
    Paused {
        job_id: JobId,
    },
    Resumed {
        job_id: JobId,
    },
    Conflict {
        job_id: JobId,
        conflict_id: ConflictId,
        source: String,
        destination: String,
        is_dir: bool,
    },
    ItemError {
        job_id: JobId,
        path: String,
        message: String,
    },
    Warning {
        job_id: JobId,
        message: String,
    },
    Finished {
        job_id: JobId,
        report: TransferReport,
    },
}

impl TransferEvent {
    pub fn job_id(&self) -> JobId {
        match self {
            Self::Queued { job_id, .. }
            | Self::Started { job_id, .. }
            | Self::Progress { job_id, .. }
            | Self::Paused { job_id }
            | Self::Resumed { job_id }
            | Self::Conflict { job_id, .. }
            | Self::ItemError { job_id, .. }
            | Self::Warning { job_id, .. }
            | Self::Finished { job_id, .. } => *job_id,
        }
    }
}

/// Finished job record kept in the engine's bounded history.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub job_id: JobId,
    pub description: String,
    pub kind: TransferKind,
    pub report: TransferReport,
    pub finished_at: SystemTime,
}
