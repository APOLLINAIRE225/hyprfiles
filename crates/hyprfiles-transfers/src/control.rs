//! Per-job control state: pause/cancel flags and pending conflict questions.

use crate::{JobId, TransferEvent};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Identifier of a pending conflict question.
pub type ConflictId = u64;

/// Default conflict policy for a job. `Ask` waits for the UI on every conflict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConflictMode {
    #[default]
    Ask,
    Replace,
    Skip,
    Rename,
}

/// Answer to a conflict question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictDecision {
    /// Overwrite the destination (files) or merge into it (directories).
    Replace,
    /// Keep the existing destination and skip the source item.
    Skip,
    /// Copy the source under a unique name next to the existing destination.
    Rename,
    /// Stop the whole job.
    Cancel,
}

impl ConflictDecision {
    pub fn label(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Skip => "Skip",
            Self::Rename => "Rename automatically",
            Self::Cancel => "Cancel",
        }
    }

    /// Convert to an \"apply to all\" policy, if meaningful.
    pub fn as_mode(self) -> Option<ConflictMode> {
        match self {
            Self::Replace => Some(ConflictMode::Replace),
            Self::Skip => Some(ConflictMode::Skip),
            Self::Rename => Some(ConflictMode::Rename),
            Self::Cancel => None,
        }
    }
}

/// A conflict currently waiting for a decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingConflict {
    pub id: ConflictId,
    pub source: String,
    pub destination: String,
    pub is_dir: bool,
}

#[derive(Default)]
struct ConflictState {
    pending: Option<PendingConflict>,
    decision: Option<ConflictDecision>,
    auto: Option<ConflictDecision>,
}

/// Shared control block for one transfer job.
pub struct JobControl {
    pub job_id: JobId,
    paused: Mutex<bool>,
    pause_cv: Condvar,
    cancel: AtomicBool,
    conflict: Mutex<ConflictState>,
    conflict_cv: Condvar,
    conflict_seq: AtomicU64,
}

impl JobControl {
    pub(crate) fn new(job_id: JobId, mode: ConflictMode) -> Self {
        let auto = match mode {
            ConflictMode::Ask => None,
            ConflictMode::Replace => Some(ConflictDecision::Replace),
            ConflictMode::Skip => Some(ConflictDecision::Skip),
            ConflictMode::Rename => Some(ConflictDecision::Rename),
        };
        Self {
            job_id,
            paused: Mutex::new(false),
            pause_cv: Condvar::new(),
            cancel: AtomicBool::new(false),
            conflict: Mutex::new(ConflictState {
                auto,
                ..Default::default()
            }),
            conflict_cv: Condvar::new(),
            conflict_seq: AtomicU64::new(0),
        }
    }

    pub fn pause(&self) {
        *self.paused.lock().unwrap() = true;
    }

    pub fn resume(&self) {
        *self.paused.lock().unwrap() = false;
        self.pause_cv.notify_all();
    }

    pub fn is_paused(&self) -> bool {
        *self.paused.lock().unwrap()
    }

    /// Wake-up helper used by workers waiting for a pause to end.
    pub fn wait_pause_change(&self, timeout: Duration) {
        let guard = self.paused.lock().unwrap();
        let _ = self.pause_cv.wait_timeout(guard, timeout);
    }

    /// Request cancellation. Wakes paused workers and pending conflict waits.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.resume();
        self.conflict_cv.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Default policy applied to conflicts without asking the UI.
    pub fn set_auto_conflict(&self, decision: Option<ConflictDecision>) {
        self.conflict.lock().unwrap().auto = decision;
    }

    /// Conflict currently waiting for an answer, if any.
    pub fn pending_conflict(&self) -> Option<PendingConflict> {
        self.conflict.lock().unwrap().pending.clone()
    }

    /// Answer the pending conflict. Ignored when nothing is pending.
    pub fn resolve(&self, decision: ConflictDecision) {
        let mut state = self.conflict.lock().unwrap();
        if state.pending.is_some() {
            state.decision = Some(decision);
            self.conflict_cv.notify_all();
        }
    }

    /// Ask how to resolve a conflict. Returns immediately when an automatic
    /// policy is set. Otherwise emits a `Conflict` event and blocks until
    /// [`JobControl::resolve`] or [`JobControl::cancel`] is called.
    pub fn ask_conflict(
        &self,
        source: &str,
        destination: &str,
        is_dir: bool,
        emit: &mut dyn FnMut(TransferEvent),
    ) -> ConflictDecision {
        let mut state = self.conflict.lock().unwrap();
        if let Some(auto) = state.auto {
            return auto;
        }
        if self.cancel.load(Ordering::SeqCst) {
            return ConflictDecision::Cancel;
        }
        let id = self.conflict_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let pending = PendingConflict {
            id,
            source: source.to_string(),
            destination: destination.to_string(),
            is_dir,
        };
        state.pending = Some(pending.clone());
        state.decision = None;
        drop(state);
        emit(TransferEvent::Conflict {
            job_id: self.job_id,
            conflict_id: id,
            source: pending.source.clone(),
            destination: pending.destination.clone(),
            is_dir: pending.is_dir,
        });
        let mut state = self.conflict.lock().unwrap();
        loop {
            if let Some(decision) = state.decision.take() {
                state.pending = None;
                return decision;
            }
            if self.cancel.load(Ordering::SeqCst) {
                state.pending = None;
                return ConflictDecision::Cancel;
            }
            state = self
                .conflict_cv
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}
