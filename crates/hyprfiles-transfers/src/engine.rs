//! Transfer queue, concurrency gate and worker management.

use crate::control::{ConflictDecision, ConflictMode, JobControl};
use crate::local;
use crate::remote;
use crate::{
    HistoryEntry, JobId, TransferError, TransferEvent, TransferKind, TransferOptions,
    TransferReport, TransferRequest,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const HISTORY_LIMIT: usize = 100;

struct SemState {
    limit: usize,
    active: usize,
}

/// Counting gate that limits how many jobs run at once. The limit can be
/// changed while jobs are running; active jobs are allowed to finish.
struct Semaphore {
    state: Mutex<SemState>,
    cv: Condvar,
}

impl Semaphore {
    fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(SemState {
                limit: limit.max(1),
                active: 0,
            }),
            cv: Condvar::new(),
        }
    }

    fn acquire(&self, control: &JobControl) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.active >= state.limit {
            if control.is_cancelled() {
                return false;
            }
            let (guard, _) = self
                .cv
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
        }
        if control.is_cancelled() {
            return false;
        }
        state.active += 1;
        true
    }

    fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active = state.active.saturating_sub(1);
        self.cv.notify_all();
    }

    fn set_limit(&self, limit: usize) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.limit = limit.max(1);
        self.cv.notify_all();
    }
}

pub(crate) struct EngineInner {
    tx: Sender<TransferEvent>,
    jobs: Mutex<HashMap<JobId, Arc<JobControl>>>,
    requests: Mutex<HashMap<JobId, (TransferRequest, TransferOptions)>>,
    history: Mutex<VecDeque<HistoryEntry>>,
    sem: Arc<Semaphore>,
    next_id: AtomicU64,
}

impl EngineInner {
    fn emit(&self, event: TransferEvent) {
        let _ = self.tx.send(event);
    }

    fn record(&self, entry: HistoryEntry) {
        let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        history.push_front(entry);
        history.truncate(HISTORY_LIMIT);
    }

    fn remove_job(&self, job_id: JobId) {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&job_id);
    }
}

/// Handle to the transfer engine. Cheap to clone; all clones share the queue.
#[derive(Clone)]
pub struct TransferEngine {
    inner: Arc<EngineInner>,
}

impl TransferEngine {
    /// Create an engine emitting events on `tx` with up to `max_concurrent`
    /// running jobs (clamped to 1..=8).
    pub fn new(tx: Sender<TransferEvent>, max_concurrent: usize) -> Self {
        Self {
            inner: Arc::new(EngineInner {
                tx,
                jobs: Mutex::new(HashMap::new()),
                requests: Mutex::new(HashMap::new()),
                history: Mutex::new(VecDeque::new()),
                sem: Arc::new(Semaphore::new(max_concurrent.clamp(1, 8))),
                next_id: AtomicU64::new(1),
            }),
        }
    }

    /// Change the number of jobs allowed to run simultaneously.
    pub fn set_max_concurrent(&self, limit: usize) {
        self.inner.sem.set_limit(limit);
    }

    /// Submit a job with default options.
    pub fn submit(&self, request: TransferRequest) -> Result<JobId, TransferError> {
        self.submit_with_options(request, TransferOptions::default())
    }

    /// Validate and enqueue a job. Events are delivered asynchronously.
    pub fn submit_with_options(
        &self,
        request: TransferRequest,
        options: TransferOptions,
    ) -> Result<JobId, TransferError> {
        validate_request(&request)?;
        let job_id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let control = Arc::new(JobControl::new(job_id, options.conflict_mode));
        self.inner
            .jobs
            .lock()
            .unwrap()
            .insert(job_id, control.clone());
        self.inner
            .requests
            .lock()
            .unwrap()
            .insert(job_id, (request.clone(), options.clone()));
        self.inner.emit(TransferEvent::Queued {
            job_id,
            description: request.description(),
        });
        let inner = self.inner.clone();
        let worker_request = request.clone();
        let spawn = thread::Builder::new()
            .name(format!("hyprfiles-transfer-{job_id}"))
            .spawn(move || run_job(inner, job_id, control, worker_request, options));
        if let Err(err) = spawn {
            let mut report = TransferReport {
                kind: request.kind,
                ..Default::default()
            };
            report.errors.push(crate::ItemError {
                path: String::new(),
                message: format!("could not start worker: {err}"),
            });
            self.inner.remove_job(job_id);
            self.inner.emit(TransferEvent::Finished { job_id, report });
            return Err(TransferError::InvalidDestination(format!(
                "could not start worker: {err}"
            )));
        }
        Ok(job_id)
    }

    /// Pause a job. The worker stops between chunks and emits `Paused`.
    pub fn pause(&self, job_id: JobId) -> Result<(), TransferError> {
        self.control(job_id).map(|control| control.pause())
    }

    /// Resume a paused job.
    pub fn resume(&self, job_id: JobId) -> Result<(), TransferError> {
        self.control(job_id).map(|control| control.resume())
    }

    /// Cancel a job. Running workers clean up temporary files and emit
    /// `Finished` with `cancelled = true`.
    pub fn cancel(&self, job_id: JobId) -> Result<(), TransferError> {
        self.control(job_id).map(|control| control.cancel())
    }

    /// Cancel every active and queued job.
    pub fn cancel_all(&self) {
        let controls: Vec<Arc<JobControl>> = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for control in controls {
            control.cancel();
        }
    }

    /// Answer the conflict question sent for `job_id`.
    pub fn resolve_conflict(
        &self,
        job_id: JobId,
        decision: ConflictDecision,
    ) -> Result<(), TransferError> {
        self.control(job_id)
            .map(|control| control.resolve(decision))
    }

    /// Set an automatic conflict policy for the remaining conflicts of a job.
    pub fn set_auto_conflict(
        &self,
        job_id: JobId,
        decision: Option<ConflictDecision>,
    ) -> Result<(), TransferError> {
        self.control(job_id)
            .map(|control| control.set_auto_conflict(decision))
    }

    /// Pending conflict of a job, if it is currently waiting for an answer.
    pub fn pending_conflict(
        &self,
        job_id: JobId,
    ) -> Result<Option<crate::PendingConflict>, TransferError> {
        self.control(job_id)
            .map(|control| control.pending_conflict())
    }

    /// True while the job is queued, running or paused.
    pub fn is_active(&self, job_id: JobId) -> bool {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&job_id)
    }

    /// Snapshot of finished jobs, most recent first (bounded to 100 entries).
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.inner
            .history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Re-submit the most recent finished job with the same request.
    pub fn retry(&self, old_job_id: JobId) -> Result<JobId, TransferError> {
        let entry = self
            .inner
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&old_job_id)
            .cloned();
        let (request, options) = entry.ok_or(TransferError::UnknownJob(old_job_id))?;
        self.submit_with_options(request, options)
    }

    fn control(&self, job_id: JobId) -> Result<Arc<JobControl>, TransferError> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&job_id)
            .cloned()
            .ok_or(TransferError::UnknownJob(job_id))
    }
}

fn validate_request(request: &TransferRequest) -> Result<(), TransferError> {
    if request.sources.is_empty() {
        return Err(TransferError::NoSources);
    }
    if let Some(dest) = request.destination.to_file_path() {
        if !dest.is_dir() {
            return Err(TransferError::InvalidDestination(
                request.destination.display_path(),
            ));
        }
        for source in &request.sources {
            let Some(source) = source.to_file_path() else {
                continue;
            };
            if dest == source || dest.starts_with(&source) {
                return Err(TransferError::Overlap(format!(
                    "{} -> {}",
                    source.display(),
                    dest.display()
                )));
            }
        }
    }
    Ok(())
}

fn run_job(
    inner: Arc<EngineInner>,
    job_id: JobId,
    control: Arc<JobControl>,
    request: TransferRequest,
    options: TransferOptions,
) {
    let tx = inner.tx.clone();
    let mut emit = move |event: TransferEvent| {
        let _ = tx.send(event);
    };
    let started = Instant::now();
    let mut report = TransferReport {
        kind: request.kind,
        ..Default::default()
    };
    if !inner.sem.acquire(&control) {
        report.cancelled = true;
        finish(
            &inner, job_id, &control, &request, report, started, &mut emit,
        );
        return;
    }
    let local = request.is_fully_local();
    let totals = if local {
        local::scan_totals(&request)
    } else {
        remote::scan_totals(&request)
    };
    emit(TransferEvent::Started {
        job_id,
        total_bytes: totals.bytes,
        total_items: totals.items,
    });
    if local {
        local::execute(
            &inner,
            &control,
            &request,
            &options,
            totals,
            &mut report,
            &mut emit,
        );
    } else {
        remote::execute(&inner, &control, &request, &options, &mut report, &mut emit);
    }
    // Report completion before releasing the concurrency slot so observers
    // never see more than `max_concurrent` jobs marked as running.
    finish(
        &inner, job_id, &control, &request, report, started, &mut emit,
    );
    inner.sem.release();
}

fn finish(
    inner: &EngineInner,
    job_id: JobId,
    control: &JobControl,
    request: &TransferRequest,
    mut report: TransferReport,
    started: Instant,
    emit: &mut dyn FnMut(TransferEvent),
) {
    if control.is_cancelled() {
        report.cancelled = true;
    }
    report.duration_ms = started.elapsed().as_millis();
    report.success = !report.cancelled && report.errors.is_empty();
    emit(TransferEvent::Finished {
        job_id,
        report: report.clone(),
    });
    inner.remove_job(job_id);
    inner.record(HistoryEntry {
        job_id,
        description: request.description(),
        kind: request.kind,
        report,
        finished_at: SystemTime::now(),
    });
}

/// Convenience used by the UI: default conflict policy for a kind of job.
pub fn default_conflict_mode() -> ConflictMode {
    ConflictMode::Ask
}

/// Convenience used by the UI to label a report.
pub fn report_summary(report: &TransferReport) -> String {
    if report.cancelled {
        format!(
            "{} cancelled after {} items",
            report.kind.label(),
            report.items_done
        )
    } else if report.success {
        format!(
            "{} finished: {} items, {} in {:.1}s",
            report.kind.label(),
            report.items_done,
            hyprfiles_core::format_size(report.bytes_transferred),
            report.duration_ms as f64 / 1000.0
        )
    } else {
        format!(
            "{} finished with {} error(s)",
            report.kind.label(),
            report.errors.len()
        )
    }
}

/// Kind label helper used in tests.
pub fn kind_for_test(kind: TransferKind) -> &'static str {
    kind.label()
}
