use hyprfiles_core::Location;
use hyprfiles_transfers::{
    ConflictDecision, ConflictMode, TransferEngine, TransferEvent, TransferKind, TransferOptions,
    TransferReport, TransferRequest,
};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

fn loc(path: &Path) -> Location {
    Location::from_path(path)
}

fn make_engine(max: usize) -> (TransferEngine, Receiver<TransferEvent>) {
    let (tx, rx) = channel();
    (TransferEngine::new(tx, max), rx)
}

fn wait_for(rx: &Receiver<TransferEvent>, pred: impl Fn(&TransferEvent) -> bool) -> TransferEvent {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = rx
            .recv_timeout(left)
            .expect("timed out waiting for transfer event");
        if pred(&event) {
            return event;
        }
    }
}

fn wait_finished(rx: &Receiver<TransferEvent>) -> TransferReport {
    match wait_for(rx, |e| matches!(e, TransferEvent::Finished { .. })) {
        TransferEvent::Finished { report, .. } => report,
        _ => unreachable!(),
    }
}

fn submit(engine: &TransferEngine, kind: TransferKind, sources: Vec<&Path>, dest: &Path) -> u64 {
    let request = TransferRequest::new(kind, sources.into_iter().map(loc).collect(), loc(dest));
    engine
        .submit(request)
        .expect("submission should be accepted")
}

fn slow_options(chunk_size: usize, delay_ms: u64) -> TransferOptions {
    TransferOptions {
        chunk_size,
        chunk_delay_ms: delay_ms,
        ..Default::default()
    }
}

#[test]
fn copy_files_directories_permissions_and_symlinks() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    fs::write(src.path().join("plain.txt"), b"hello world").unwrap();
    let script = src.path().join("run.sh");
    fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o751)).unwrap();
    fs::create_dir_all(src.path().join("tree/deep")).unwrap();
    fs::write(src.path().join("tree/deep/data.bin"), vec![7u8; 100_000]).unwrap();
    symlink("plain.txt", src.path().join("relative-link")).unwrap();

    let (engine, rx) = make_engine(1);
    let job = submit(
        &engine,
        TransferKind::Copy,
        vec![
            &src.path().join("plain.txt"),
            &script,
            &src.path().join("tree"),
            &src.path().join("relative-link"),
        ],
        dst.path(),
    );
    let report = wait_finished(&rx);
    assert!(report.success, "unexpected errors: {:?}", report.errors);
    assert!(!report.cancelled);
    assert_eq!(report.kind, TransferKind::Copy);
    assert_eq!(report.items_done, report.items_total);
    assert_eq!(report.bytes_transferred, 11 + 18 + 100_000);
    assert_eq!(
        report.completed.len(),
        4,
        "newly created top-level items are recorded for undo"
    );
    assert!(report.completed.iter().any(|item| {
        item.source == loc(&src.path().join("tree"))
            && item.destination == loc(&dst.path().join("tree"))
    }));

    assert_eq!(
        fs::read(dst.path().join("plain.txt")).unwrap(),
        b"hello world"
    );
    assert_eq!(
        fs::read(dst.path().join("run.sh")).unwrap(),
        b"#!/bin/sh\necho hi\n"
    );
    let mode = fs::metadata(dst.path().join("run.sh"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o751, "permissions should be preserved");
    assert_eq!(
        fs::read(dst.path().join("tree/deep/data.bin")).unwrap(),
        vec![7u8; 100_000]
    );
    let link_meta = fs::symlink_metadata(dst.path().join("relative-link")).unwrap();
    assert!(link_meta.file_type().is_symlink());
    assert_eq!(
        fs::read_link(dst.path().join("relative-link")).unwrap(),
        Path::new("plain.txt")
    );
    // Source untouched, no temporary files left behind.
    assert!(src.path().join("plain.txt").exists());
    for entry in fs::read_dir(dst.path()).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.contains(".hyprfiles-part"),
            "leftover temp file: {name}"
        );
    }
    // History and cleanup of job registry.
    let history = engine.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].job_id, job);
    assert!(history[0].report.success);
    assert!(!engine.is_active(job));
    let retried = engine.retry(job).unwrap();
    assert_ne!(retried, job);
    let _conflict = wait_for(
        &rx,
        |e| matches!(e, TransferEvent::Conflict { job_id, .. } if *job_id == retried),
    );
    engine
        .resolve_conflict(retried, ConflictDecision::Cancel)
        .unwrap();
    let report = wait_finished(&rx);
    assert!(report.cancelled);
}

#[test]
fn conflict_skip_rename_replace_and_auto_policy() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    fs::write(src.path().join("note.txt"), b"new content").unwrap();
    fs::write(dst.path().join("note.txt"), b"old").unwrap();

    // Skip keeps the existing destination.
    let (engine, rx) = make_engine(2);
    submit(
        &engine,
        TransferKind::Copy,
        vec![&src.path().join("note.txt")],
        dst.path(),
    );
    let conflict = wait_for(&rx, |e| matches!(e, TransferEvent::Conflict { .. }));
    match &conflict {
        TransferEvent::Conflict {
            job_id,
            source,
            destination,
            is_dir,
            ..
        } => {
            assert!(!(*is_dir));
            assert!(source.ends_with("note.txt"));
            assert!(destination.ends_with("note.txt"));
            engine
                .resolve_conflict(*job_id, ConflictDecision::Skip)
                .unwrap();
        }
        _ => unreachable!(),
    }
    let report = wait_finished(&rx);
    assert!(report.success);
    assert_eq!(report.skipped, 1);
    assert_eq!(fs::read(dst.path().join("note.txt")).unwrap(), b"old");

    // Rename automatically writes next to the existing file.
    submit(
        &engine,
        TransferKind::Copy,
        vec![&src.path().join("note.txt")],
        dst.path(),
    );
    let conflict = wait_for(&rx, |e| matches!(e, TransferEvent::Conflict { .. }));
    engine
        .resolve_conflict(job_id_of(&conflict), ConflictDecision::Rename)
        .unwrap();
    let report = wait_finished(&rx);
    assert!(report.success, "{:?}", report.errors);
    assert_eq!(
        fs::read(dst.path().join("note (1).txt")).unwrap(),
        b"new content"
    );
    assert_eq!(fs::read(dst.path().join("note.txt")).unwrap(), b"old");
    assert_eq!(report.completed.len(), 1);
    assert_eq!(
        report.completed[0].destination,
        loc(&dst.path().join("note (1).txt"))
    );

    // Replace overwrites atomically.
    submit(
        &engine,
        TransferKind::Copy,
        vec![&src.path().join("note.txt")],
        dst.path(),
    );
    let job = job_id_of(&wait_for(&rx, |e| {
        matches!(e, TransferEvent::Conflict { .. })
    }));
    engine
        .resolve_conflict(job, ConflictDecision::Replace)
        .unwrap();
    let report = wait_finished(&rx);
    assert!(report.success);
    assert_eq!(
        fs::read(dst.path().join("note.txt")).unwrap(),
        b"new content"
    );
    assert!(
        report.completed.is_empty(),
        "replacing a destination is not undoable"
    );

    // Automatic Rename policy via options: no Conflict event is emitted.
    fs::write(dst.path().join("note.txt"), b"old again").unwrap();
    let request = TransferRequest::new(
        TransferKind::Copy,
        vec![loc(&src.path().join("note.txt"))],
        loc(dst.path()),
    );
    let options = TransferOptions {
        conflict_mode: ConflictMode::Rename,
        ..Default::default()
    };
    engine.submit_with_options(request, options).unwrap();
    let report = wait_finished(&rx);
    assert!(report.success);
    assert_eq!(
        fs::read(dst.path().join("note (2).txt")).unwrap(),
        b"new content"
    );
    assert_eq!(fs::read(dst.path().join("note.txt")).unwrap(), b"old again");
}

fn job_id_of(event: &TransferEvent) -> u64 {
    match event {
        TransferEvent::Conflict { job_id, .. } => *job_id,
        other => other.job_id(),
    }
}

#[test]
fn cancel_mid_copy_cleans_up_partial_file() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let big = src.path().join("big.bin");
    let data: Vec<u8> = (0..1_048_576u32).map(|i| (i % 251) as u8).collect();
    fs::write(&big, &data).unwrap();

    let (engine, rx) = make_engine(1);
    let request = TransferRequest::new(TransferKind::Copy, vec![loc(&big)], loc(dst.path()));
    let job = engine
        .submit_with_options(request, slow_options(4096, 5))
        .unwrap();
    loop {
        match rx
            .recv_timeout(Duration::from_secs(10))
            .expect("progress event")
        {
            TransferEvent::Progress {
                job_id, done_bytes, ..
            } if job_id == job && done_bytes > 0 => {
                engine.cancel(job).unwrap();
                break;
            }
            _ => {}
        }
    }
    let report = wait_finished(&rx);
    assert!(report.cancelled);
    assert!(!report.success);
    assert!(
        !dst.path().join("big.bin").exists(),
        "no truncated target file may remain"
    );
    let leftovers: Vec<String> = fs::read_dir(dst.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        leftovers.is_empty(),
        "partial temp files must be removed: {leftovers:?}"
    );
    assert_eq!(fs::read(&big).unwrap(), data, "source must be untouched");
    assert!(!engine.is_active(job));
    assert!(
        engine.pause(job).is_err(),
        "finished job is no longer controllable"
    );
}

#[test]
fn pause_stops_progress_and_resume_completes() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let big = src.path().join("big.bin");
    let data: Vec<u8> = (0..262_144u32).map(|i| (i % 13) as u8).collect();
    fs::write(&big, &data).unwrap();

    let (engine, rx) = make_engine(1);
    let request = TransferRequest::new(TransferKind::Copy, vec![loc(&big)], loc(dst.path()));
    let job = engine
        .submit_with_options(request, slow_options(4096, 4))
        .unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(10)).expect("progress") {
            TransferEvent::Progress {
                job_id, done_bytes, ..
            } if job_id == job && done_bytes > 0 => {
                engine.pause(job).unwrap();
                break;
            }
            _ => {}
        }
    }
    let paused_bytes = match wait_for(&rx, |e| matches!(e, TransferEvent::Paused { .. })) {
        TransferEvent::Paused { .. } => 0u64,
        _ => unreachable!(),
    };
    let _ = paused_bytes;
    // Drain for a while: no progress may be emitted while paused.
    let drain_until = Instant::now() + Duration::from_millis(120);
    loop {
        let left = drain_until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(TransferEvent::Progress { .. }) => panic!("progress emitted while paused"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    engine.resume(job).unwrap();
    let report = wait_finished(&rx);
    assert!(report.success, "{:?}", report.errors);
    assert!(!report.cancelled);
    assert_eq!(fs::read(dst.path().join("big.bin")).unwrap(), data);
}

#[test]
fn move_same_device_and_copy_fallback() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let file = src.path().join("move-me.txt");
    fs::write(&file, b"payload").unwrap();
    let folder = src.path().join("dir");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("inner.txt"), b"inner payload").unwrap();

    // Same-device rename path.
    let (engine, rx) = make_engine(1);
    let request = TransferRequest::new(
        TransferKind::Move,
        vec![loc(&file), loc(&folder)],
        loc(dst.path()),
    );
    engine.submit(request).unwrap();
    let report = wait_finished(&rx);
    assert!(report.success, "{:?}", report.errors);
    assert_eq!(report.kind, TransferKind::Move);
    assert!(!file.exists() && !folder.exists());
    assert_eq!(
        fs::read(dst.path().join("move-me.txt")).unwrap(),
        b"payload"
    );
    assert_eq!(
        fs::read(dst.path().join("dir/inner.txt")).unwrap(),
        b"inner payload"
    );
    assert_eq!(report.bytes_transferred, 7 + 13);

    // Forced copy+delete path, as happens across filesystems.
    let src2 = tempfile::tempdir().unwrap();
    let dst2 = tempfile::tempdir().unwrap();
    let folder2 = src2.path().join("dir2");
    fs::create_dir_all(folder2.join("sub")).unwrap();
    fs::write(folder2.join("sub/a.txt"), b"aaaa").unwrap();
    fs::write(folder2.join("b.txt"), b"bb").unwrap();
    let options = TransferOptions {
        force_copy_fallback: true,
        ..Default::default()
    };
    let request = TransferRequest::new(TransferKind::Move, vec![loc(&folder2)], loc(dst2.path()));
    engine.submit_with_options(request, options).unwrap();
    let report = wait_finished(&rx);
    assert!(report.success, "{:?}", report.errors);
    assert!(!folder2.exists());
    assert_eq!(
        fs::read(dst2.path().join("dir2/sub/a.txt")).unwrap(),
        b"aaaa"
    );
    assert_eq!(fs::read(dst2.path().join("dir2/b.txt")).unwrap(), b"bb");
}

#[test]
fn cancelled_move_fallback_keeps_source_and_rolls_back_new_destination() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let folder = src.path().join("tree");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("a.bin"), vec![1u8; 200_000]).unwrap();

    let (engine, rx) = make_engine(1);
    let options = TransferOptions {
        force_copy_fallback: true,
        chunk_size: 4096,
        chunk_delay_ms: 5,
        ..Default::default()
    };
    let request = TransferRequest::new(TransferKind::Move, vec![loc(&folder)], loc(dst.path()));
    let job = engine.submit_with_options(request, options).unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(10)).expect("progress") {
            TransferEvent::Progress { done_bytes, .. } if done_bytes > 0 => {
                engine.cancel(job).unwrap();
                break;
            }
            _ => {}
        }
    }
    let report = wait_finished(&rx);
    assert!(report.cancelled);
    assert!(
        folder.join("a.bin").exists(),
        "source must remain intact after a cancelled move"
    );
    assert!(
        !dst.path().join("tree").exists(),
        "fresh destination must be rolled back"
    );
}

#[test]
fn concurrency_limit_is_respected() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    for i in 0..4 {
        fs::write(src.path().join(format!("f{i}.bin")), vec![i as u8; 48_000]).unwrap();
    }
    let (engine, rx) = make_engine(2);
    let mut ids = HashSet::new();
    for i in 0..4 {
        let request = TransferRequest::new(
            TransferKind::Copy,
            vec![loc(&src.path().join(format!("f{i}.bin")))],
            loc(dst.path()),
        );
        let id = engine
            .submit_with_options(request, slow_options(4096, 3))
            .unwrap();
        ids.insert(id);
    }
    let mut started = HashSet::new();
    let mut finished = HashSet::new();
    let mut max_active = 0usize;
    let deadline = Instant::now() + Duration::from_secs(20);
    while finished.len() < 4 {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left).expect("events") {
            TransferEvent::Started { job_id, .. } => {
                started.insert(job_id);
                max_active = max_active.max(started.len() - finished.len());
            }
            TransferEvent::Finished { job_id, report } => {
                assert!(report.success, "{:?}", report.errors);
                finished.insert(job_id);
            }
            _ => {}
        }
    }
    assert!(
        max_active <= 2,
        "at most 2 jobs may run at once, saw {max_active}"
    );
    assert_eq!(started, ids);
    assert_eq!(finished, ids);
    // Lowering the limit works and does not deadlock later jobs.
    engine.set_max_concurrent(1);
    let request = TransferRequest::new(
        TransferKind::Copy,
        vec![loc(&src.path().join("f0.bin"))],
        loc(dst.path()),
    );
    let opts = TransferOptions {
        conflict_mode: ConflictMode::Rename,
        ..Default::default()
    };
    engine.submit_with_options(request, opts).unwrap();
    let report = wait_finished(&rx);
    assert!(report.success);
}

#[test]
fn missing_source_and_validation_errors() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let (engine, rx) = make_engine(2);
    let missing = src.path().join("does-not-exist");
    let present = src.path().join("present.txt");
    fs::write(&present, b"ok").unwrap();
    let request = TransferRequest::new(
        TransferKind::Copy,
        vec![loc(&missing), loc(&present)],
        loc(dst.path()),
    );
    engine.submit(request).unwrap();
    let report = wait_finished(&rx);
    assert!(!report.success);
    assert_eq!(report.errors.len(), 1);
    assert!(report.errors[0].path.contains("does-not-exist"));
    assert_eq!(
        fs::read(dst.path().join("present.txt")).unwrap(),
        b"ok",
        "other items still copy"
    );

    // Validation: no sources, bad destination, copying a directory into itself.
    let bad = TransferRequest::new(TransferKind::Copy, vec![], loc(dst.path()));
    assert!(engine.submit(bad).is_err());
    let bad = TransferRequest::new(
        TransferKind::Copy,
        vec![loc(&present)],
        loc(&dst.path().join("nope")),
    );
    assert!(engine.submit(bad).is_err());
    fs::create_dir(dst.path().join("inside")).unwrap();
    let overlap = TransferRequest::new(
        TransferKind::Copy,
        vec![loc(dst.path())],
        loc(&dst.path().join("inside")),
    );
    assert!(engine.submit(overlap).is_err());

    // Conflict Cancel terminates the job without touching the destination.
    let src_file = src.path().join("present.txt");
    fs::write(dst.path().join("present.txt"), b"keep").unwrap();
    submit(&engine, TransferKind::Copy, vec![&src_file], dst.path());
    let event = wait_for(&rx, |e| matches!(e, TransferEvent::Conflict { .. }));
    match event {
        TransferEvent::Conflict { job_id, .. } => engine
            .resolve_conflict(job_id, ConflictDecision::Cancel)
            .unwrap(),
        _ => unreachable!(),
    }
    let report = wait_finished(&rx);
    assert!(report.cancelled);
    assert_eq!(fs::read(dst.path().join("present.txt")).unwrap(), b"keep");
}
