use hyprfiles_archive::{
    ArchiveError, ArchiveFormat, ArchiveOptions, CreateOptions, create_archive, detect_format,
    extract_all, extract_archive, format_from_name, list_archive, safe_relative_path,
};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

fn sample_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/sub")).unwrap();
    fs::write(root.join("hello.txt"), b"hello archive world\n").unwrap();
    fs::write(root.join("docs/readme.md"), b"# Readme\n").unwrap();
    fs::write(root.join("docs/sub/data.bin"), vec![42u8; 40_000]).unwrap();
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn roundtrip(format: ArchiveFormat, password: Option<&str>) {
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    sample_tree(&src);
    let archive = work.path().join(format!("bundle.{}", format.extension()));
    let options = CreateOptions {
        password: password.map(str::to_string),
        ..Default::default()
    };
    let cancel = no_cancel();
    let mut ticks = 0usize;
    let report = create_archive(
        format,
        &archive,
        std::slice::from_ref(&src),
        &options,
        &cancel,
        &mut |p| {
            ticks = ticks.max(p.entries_done as usize);
            assert!(p.entries_done <= p.total_entries);
        },
    )
    .unwrap_or_else(|e| panic!("create {format:?} failed: {e}"));
    assert_eq!(report.files, 3);
    assert_eq!(report.dirs, 3, "src, src/docs, src/docs/sub");
    assert!(report.skipped.is_empty());
    assert!(archive.exists());
    assert!(ticks > 0);

    let entries =
        list_archive(&archive, password).unwrap_or_else(|e| panic!("list {format:?} failed: {e}"));
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"src/hello.txt"), "{names:?}");
    assert!(names.contains(&"src/docs/sub/data.bin"), "{names:?}");
    assert!(entries.iter().all(|e| e.safe));

    // Encrypted archives: ZIP exposes names in the central directory (flagged
    // encrypted) while 7Z hides them unless the correct password is given.
    if password.is_some() {
        match list_archive(&archive, None) {
            Ok(listed) => {
                assert_eq!(format, ArchiveFormat::Zip);
                assert!(
                    listed.iter().any(|e| e.encrypted),
                    "data entries must be flagged encrypted"
                );
                assert!(listed.iter().filter(|e| !e.is_dir).all(|e| e.encrypted));
            }
            Err(ArchiveError::PasswordRequired)
            | Err(ArchiveError::InvalidPassword(_))
            | Err(ArchiveError::Format(_))
            | Err(ArchiveError::Io(_)) => {}
            other => panic!("unexpected listing result without password: {other:?}"),
        }
        let dest = work.path().join("dest-bad");
        let bad = ArchiveOptions {
            password: Some("wrong-password".into()),
            ..Default::default()
        };
        match extract_all(&archive, &dest, &bad, &no_cancel(), &mut |_| {}) {
            Err(_) => {}
            Ok(report) => {
                // ZipCrypto/AES entries must not be extracted as valid data with a wrong key.
                assert!(
                    !report.is_clean(),
                    "wrong password must not extract cleanly: {report:?}"
                );
            }
        }
        assert!(
            !dest.join("src/hello.txt").exists()
                || fs::read(dest.join("src/hello.txt")).unwrap() != b"hello archive world\n"
        );
        let _ = fs::remove_dir_all(&dest);
    }

    let dest = work.path().join("dest");
    let extract_options = ArchiveOptions {
        password: password.map(str::to_string),
        ..Default::default()
    };
    let mut last = 0u64;
    let extracted = extract_archive(&archive, &dest, &extract_options, &cancel, &mut |p| {
        last = p.extracted_bytes.max(last);
    })
    .unwrap_or_else(|e| panic!("extract {format:?} failed: {e}"));
    assert!(extracted.is_clean(), "{:?}", extracted.errors);
    assert_eq!(extracted.files, 3);
    assert_eq!(
        last,
        b"hello archive world\n".len() as u64 + b"# Readme\n".len() as u64 + 40_000
    );
    assert_eq!(
        fs::read(dest.join("src/hello.txt")).unwrap(),
        b"hello archive world\n"
    );
    assert_eq!(
        fs::read(dest.join("src/docs/readme.md")).unwrap(),
        b"# Readme\n"
    );
    assert_eq!(
        fs::read(dest.join("src/docs/sub/data.bin")).unwrap(),
        vec![42u8; 40_000]
    );
    assert!(dest.join("src/docs/sub").is_dir());

    // Existing destination files are never overwritten by default.
    fs::write(dest.join("src/hello.txt"), b"keep me").unwrap();
    let again = extract_archive(&archive, &dest, &extract_options, &cancel, &mut |_| {}).unwrap();
    assert!(!again.is_clean());
    assert_eq!(
        again.errors.len(),
        3,
        "every existing target must conflict: {:?}",
        again.errors
    );
    assert!(again.errors.iter().any(|e| e.path == "src/hello.txt"));
    assert_eq!(fs::read(dest.join("src/hello.txt")).unwrap(), b"keep me");

    // Selecting a single entry extracts only that file (plus ancestor dirs).
    let dest2 = work.path().join("dest-selected");
    let selected = ArchiveOptions {
        password: password.map(str::to_string),
        selected: Some(vec!["src/docs/readme.md".to_string()]),
        ..Default::default()
    };
    let report = extract_archive(&archive, &dest2, &selected, &cancel, &mut |_| {}).unwrap();
    assert_eq!(report.files, 1);
    assert!(dest2.join("src/docs/readme.md").exists());
    assert!(!dest2.join("src/hello.txt").exists());
    assert!(!dest2.join("src/docs/sub/data.bin").exists());
}

#[test]
fn zip_roundtrip() {
    roundtrip(ArchiveFormat::Zip, None);
}

#[test]
fn zip_encrypted_roundtrip() {
    roundtrip(ArchiveFormat::Zip, Some("s3cret-pw"));
}

#[test]
fn tar_roundtrip() {
    roundtrip(ArchiveFormat::Tar, None);
}

#[test]
fn tar_gz_roundtrip() {
    roundtrip(ArchiveFormat::TarGz, None);
}

#[test]
fn tar_xz_roundtrip() {
    roundtrip(ArchiveFormat::TarXz, None);
}

#[test]
fn sevenz_roundtrip() {
    roundtrip(ArchiveFormat::SevenZip, None);
}

#[test]
fn sevenz_encrypted_roundtrip() {
    roundtrip(ArchiveFormat::SevenZip, Some("another-pw"));
}

#[test]
fn format_detection() {
    assert_eq!(format_from_name("a.zip"), Some(ArchiveFormat::Zip));
    assert_eq!(format_from_name("A.ZIP"), Some(ArchiveFormat::Zip));
    assert_eq!(format_from_name("a.tar.gz"), Some(ArchiveFormat::TarGz));
    assert_eq!(format_from_name("a.tgz"), Some(ArchiveFormat::TarGz));
    assert_eq!(format_from_name("a.tar.xz"), Some(ArchiveFormat::TarXz));
    assert_eq!(format_from_name("a.txz"), Some(ArchiveFormat::TarXz));
    assert_eq!(format_from_name("a.tar"), Some(ArchiveFormat::Tar));
    assert_eq!(format_from_name("a.7z"), Some(ArchiveFormat::SevenZip));
    assert_eq!(format_from_name("a.txt"), None);
    assert_eq!(
        detect_format(Path::new("/tmp/x/a.7z")),
        Some(ArchiveFormat::SevenZip)
    );
    assert!(matches!(
        list_archive(Path::new("/nonexistent/a.zzz"), None),
        Err(ArchiveError::UnsupportedFormat(_))
    ));
}

#[test]
fn malicious_zip_traversal_is_rejected() {
    let work = tempfile::tempdir().unwrap();
    let archive_path = work.path().join("evil.zip");
    {
        let file = File::create(&archive_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("../escaped.txt", opts).unwrap();
        zip.write_all(b"evil").unwrap();
        zip.start_file("/abs/escaped2.txt", opts).unwrap();
        zip.write_all(b"evil").unwrap();
        zip.start_file("good.txt", opts).unwrap();
        zip.write_all(b"fine").unwrap();
        zip.finish().unwrap();
    }
    let entries = list_archive(&archive_path, None).unwrap();
    assert!(!entries[0].safe);
    assert!(!entries[1].safe);
    assert!(entries[2].safe);

    let dest = work.path().join("out");
    let res = extract_all(
        &archive_path,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    );
    assert!(
        matches!(res, Err(ArchiveError::UnsafePath(_))),
        "got {res:?}"
    );
    assert!(!work.path().join("escaped.txt").exists());
    assert!(
        !dest.join("good.txt").exists(),
        "extraction aborts at the malicious entry before later entries"
    );

    // Sanity: our safe path helper rejects the same names.
    assert!(safe_relative_path("../escaped.txt").is_err());
    assert!(safe_relative_path("/abs").is_err());
}

#[test]
fn malicious_tar_traversal_and_links_are_not_written() {
    let work = tempfile::tempdir().unwrap();
    let archive_path = work.path().join("evil.tar");
    {
        let file = File::create(&archive_path).unwrap();
        let mut builder = tar::Builder::new(file);
        let data = b"pwned";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        {
            let raw: &mut [u8; 100] = &mut header.as_gnu_mut().unwrap().name;
            raw[..11].copy_from_slice(b"../evil.txt");
        }
        header.set_cksum();
        builder.append(&header, &data[..]).unwrap();
        builder.finish().unwrap();
    }
    let entries = list_archive(&archive_path, None).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].safe);
    let dest = work.path().join("out");
    let res = extract_all(
        &archive_path,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    );
    assert!(
        matches!(res, Err(ArchiveError::UnsafePath(_))),
        "got {res:?}"
    );
    assert!(!work.path().join("evil.txt").exists());

    // Symlink entries in a tar are listed but skipped, never created.
    let link_archive = work.path().join("links.tar");
    {
        let file = File::create(&link_archive).unwrap();
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_path("link").unwrap();
        header.set_link_name("/etc/passwd").unwrap();
        header.set_cksum();
        builder.append(&header, std::io::empty()).unwrap();
        let body = b"regular";
        let mut file_header = tar::Header::new_gnu();
        file_header.set_size(body.len() as u64);
        file_header.set_mode(0o4755);
        file_header.set_path("safe.txt").unwrap();
        file_header.set_cksum();
        builder.append(&file_header, &body[..]).unwrap();
        builder.finish().unwrap();
    }
    let entries = list_archive(&link_archive, None).unwrap();
    assert!(entries[0].is_symlink || !entries[0].is_dir);
    let dest = work.path().join("links-out");
    let report = extract_archive(
        &link_archive,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(report.skipped, 1);
    assert!(
        !dest.join("link").exists(),
        "symlink entry must not be materialized"
    );
    assert_eq!(fs::read(dest.join("safe.txt")).unwrap(), b"regular");
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(dest.join("safe.txt"))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode & 0o7000, 0, "setuid/setgid bits must be stripped");
}

#[test]
fn tar_symlink_escapes_are_skipped_even_when_existing() {
    let work = tempfile::tempdir().unwrap();
    let dest = work.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    // Pre-existing symlink in destination pointing outside must not be written through.
    std::os::unix::fs::symlink(work.path(), dest.join("inner")).unwrap();
    let archive_path = work.path().join("through-link.tar");
    {
        let file = File::create(&archive_path).unwrap();
        let mut builder = tar::Builder::new(file);
        let body = b"must not escape";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_path("inner/escape.txt").unwrap();
        header.set_cksum();
        builder.append(&header, &body[..]).unwrap();
        builder.finish().unwrap();
    }
    let res = extract_all(
        &archive_path,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    );
    assert!(
        matches!(res, Err(ArchiveError::UnsafePath(_))),
        "got {res:?}"
    );
    assert!(!work.path().join("escape.txt").exists());
}

#[test]
fn confined_symlinks_are_extracted_and_escaping_links_are_skipped() {
    let work = tempfile::tempdir().unwrap();
    let archive_path = work.path().join("symlinks.tar");
    {
        let file = File::create(&archive_path).unwrap();
        let mut builder = tar::Builder::new(file);
        let body = b"inside";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_path("dir/target.txt").unwrap();
        header.set_cksum();
        builder.append(&header, &body[..]).unwrap();
        for (name, target) in [
            ("dir/alias.txt", "target.txt"),
            ("dir/chain.txt", "alias.txt"),
            ("dir/up-alias.txt", "../dir/target.txt"),
            ("linkdir", "dir"),
            ("dir/escape-relative", "../../outside.txt"),
            ("escape-root", "../outside.txt"),
            ("escape-absolute", "/etc/passwd"),
            ("dir/escape-dotdot", ".."),
        ] {
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o777);
            link.set_path(name).unwrap();
            link.set_link_name(target).unwrap();
            link.set_cksum();
            builder.append(&link, std::io::empty()).unwrap();
        }
        builder.finish().unwrap();
    }
    let dest = work.path().join("out");
    let report = extract_archive(
        &archive_path,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.files, 5, "1 file + 4 confined symlinks");
    assert_eq!(report.dirs, 0);
    assert_eq!(report.skipped, 4, "4 escaping symlink targets skipped");
    assert!(
        fs::symlink_metadata(dest.join("dir/alias.txt"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_link(dest.join("dir/alias.txt")).unwrap(),
        std::path::PathBuf::from("target.txt")
    );
    assert_eq!(fs::read(dest.join("dir/alias.txt")).unwrap(), b"inside");
    assert_eq!(fs::read(dest.join("dir/chain.txt")).unwrap(), b"inside");
    assert_eq!(fs::read(dest.join("dir/up-alias.txt")).unwrap(), b"inside");
    assert_eq!(
        fs::read(dest.join("linkdir/target.txt")).unwrap(),
        b"inside"
    );
    for unsafe_path in [
        "dir/escape-relative",
        "escape-root",
        "escape-absolute",
        "dir/escape-dotdot",
    ] {
        assert!(
            fs::symlink_metadata(dest.join(unsafe_path)).is_err(),
            "{unsafe_path} must not be materialized"
        );
    }
}

#[test]
fn zip_symlink_targets_are_confined() {
    let work = tempfile::tempdir().unwrap();
    let archive_path = work.path().join("links.zip");
    {
        let file = File::create(&archive_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("dir/target.txt", opts).unwrap();
        zip.write_all(b"data").unwrap();
        zip.add_symlink("dir/alias.txt", "target.txt", opts)
            .unwrap();
        zip.add_symlink("escape.txt", "../outside.txt", opts)
            .unwrap();
        zip.finish().unwrap();
    }
    let dest = work.path().join("out");
    let report = extract_archive(
        &archive_path,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.files, 2);
    assert_eq!(report.skipped, 1);
    assert_eq!(fs::read(dest.join("dir/alias.txt")).unwrap(), b"data");
    assert!(fs::symlink_metadata(dest.join("escape.txt")).is_err());
}

#[test]
fn default_entry_limit_supports_large_icon_theme_archives() {
    assert!(ArchiveOptions::default().max_entries >= 500_000);
    let work = tempfile::tempdir().unwrap();
    let archive_path = work.path().join("entries.tar");
    {
        let file = File::create(&archive_path).unwrap();
        let mut builder = tar::Builder::new(file);
        for index in 0..5 {
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o777);
            link.set_path(format!("alias-{index}")).unwrap();
            link.set_link_name("missing-target").unwrap();
            link.set_cksum();
            builder.append(&link, std::io::empty()).unwrap();
        }
        builder.finish().unwrap();
    }
    let dest = work.path().join("out");
    let limited = ArchiveOptions {
        max_entries: 3,
        ..Default::default()
    };
    let res = extract_archive(&archive_path, &dest, &limited, &no_cancel(), &mut |_| {});
    assert!(
        matches!(res, Err(ArchiveError::LimitExceeded(_))),
        "got {res:?}"
    );
    // With the default limit all five confined symlinks extract.
    let dest2 = work.path().join("out-default");
    let report = extract_archive(
        &archive_path,
        &dest2,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(report.files, 5);
    assert_eq!(report.skipped, 0);
}

#[test]
fn overwrite_flag_and_limit_enforcement() {
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("big.txt");
    fs::write(&src, vec![b'a'; 200_000]).unwrap();
    let archive = work.path().join("big.zip");
    let report = create_archive(
        ArchiveFormat::Zip,
        &archive,
        std::slice::from_ref(&src),
        &CreateOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(report.files, 1);

    // Default extraction refuses to overwrite.
    let dest = work.path().join("out");
    let first = extract_archive(
        &archive,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert!(first.is_clean());
    fs::write(dest.join("big.txt"), b"existing").unwrap();
    let second = extract_archive(
        &archive,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(second.errors.len(), 1);
    assert_eq!(fs::read(dest.join("big.txt")).unwrap(), b"existing");
    let third = extract_archive(
        &archive,
        &dest,
        &ArchiveOptions {
            overwrite: true,
            ..Default::default()
        },
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert!(third.is_clean());
    assert_eq!(fs::read(dest.join("big.txt")).unwrap().len(), 200_000);

    // Per-entry and total size limits abort extraction with LimitExceeded.
    let dest2 = work.path().join("out-limit");
    let limited = ArchiveOptions {
        max_entry_bytes: 1000,
        ..Default::default()
    };
    let res = extract_all(&archive, &dest2, &limited, &no_cancel(), &mut |_| {});
    assert!(
        matches!(res, Err(ArchiveError::LimitExceeded(_))),
        "got {res:?}"
    );
    assert!(!dest2.join("big.txt").exists());

    let dest3 = work.path().join("out-total");
    let total_limited = ArchiveOptions {
        max_total_bytes: 1000,
        ..Default::default()
    };
    let res = extract_all(&archive, &dest3, &total_limited, &no_cancel(), &mut |_| {});
    assert!(
        matches!(res, Err(ArchiveError::LimitExceeded(_))),
        "got {res:?}"
    );
    assert!(!dest3.join("big.txt").exists());
}

#[test]
fn create_conflict_cancel_and_symlink_skipping() {
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("file.txt"), b"data").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", src.join("link")).unwrap();
    let archive = work.path().join("out.tar.gz");
    fs::write(&archive, b"occupied").unwrap();

    // Existing destination is not overwritten by default.
    let err = create_archive(
        ArchiveFormat::TarGz,
        &archive,
        std::slice::from_ref(&src),
        &CreateOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, ArchiveError::Conflict(_)));
    assert_eq!(fs::read(&archive).unwrap(), b"occupied");

    let options = CreateOptions {
        overwrite: true,
        ..Default::default()
    };
    let report = create_archive(
        ArchiveFormat::TarGz,
        &archive,
        std::slice::from_ref(&src),
        &options,
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(report.skipped, vec!["src/link".to_string()]);
    assert_eq!(report.bytes_read, 4);

    // Cancellation leaves no partial archive and does not touch an existing target.
    let target = work.path().join("cancelled.zip");
    fs::write(&target, b"previous").unwrap();
    let cancel = AtomicBool::new(true);
    let err = create_archive(
        ArchiveFormat::Zip,
        &target,
        std::slice::from_ref(&src),
        &options,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, ArchiveError::Cancelled));
    assert_eq!(fs::read(&target).unwrap(), b"previous");
    let leftovers: Vec<String> = fs::read_dir(work.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("hyprfiles-create"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // TAR cannot be encrypted.
    let enc = CreateOptions {
        password: Some("pw".into()),
        ..Default::default()
    };
    let err = create_archive(
        ArchiveFormat::Tar,
        &work.path().join("x.tar"),
        std::slice::from_ref(&src),
        &enc,
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, ArchiveError::Format(_)));

    // Missing source yields a clear error instead of an empty archive.
    let res = create_archive(
        ArchiveFormat::Zip,
        &work.path().join("y.zip"),
        &[work.path().join("nope")],
        &CreateOptions::default(),
        &no_cancel(),
        &mut |_| {},
    );
    assert!(res.is_err());
}

#[test]
fn corrupt_archives_are_reported() {
    let work = tempfile::tempdir().unwrap();
    let zip_path = work.path().join("broken.zip");
    fs::write(&zip_path, b"PK\x03\x04 not really a zip file").unwrap();
    let res = list_archive(&zip_path, None);
    assert!(
        matches!(
            res,
            Err(ArchiveError::Corrupt(_)) | Err(ArchiveError::Format(_))
        ),
        "got {res:?}"
    );

    let gz_path = work.path().join("broken.tar.gz");
    fs::write(&gz_path, b"\x1f\x8b\x08\x00garbage-garbage-garbage").unwrap();
    let dest = work.path().join("out");
    let res = extract_all(
        &gz_path,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    );
    assert!(res.is_err(), "corrupt gzip must fail: {res:?}");

    let seven_path = work.path().join("broken.7z");
    fs::write(&seven_path, b"7z\xbc\xaf\x27\x1c\x00\x04broken").unwrap();
    let res = list_archive(&seven_path, None);
    assert!(
        matches!(
            res,
            Err(ArchiveError::Corrupt(_)) | Err(ArchiveError::Format(_)) | Err(ArchiveError::Io(_))
        ),
        "got {res:?}"
    );
}

#[test]
fn cancellation_interrupts_extraction_without_partial_target() {
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("large.bin");
    fs::write(&src, vec![9u8; 300_000]).unwrap();
    let archive = work.path().join("large.tar");
    create_archive(
        ArchiveFormat::Tar,
        &archive,
        &[src],
        &CreateOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();

    let dest = work.path().join("cancel-out");
    let cancel = AtomicBool::new(false);
    let flag = &cancel;
    let res = extract_archive(
        &archive,
        &dest,
        &ArchiveOptions::default(),
        &cancel,
        &mut |p| {
            if p.extracted_bytes > 0 || p.processed_entries > 0 {
                flag.store(true, Ordering::SeqCst);
            }
        },
    );
    // The progress callback fires after the first entry completes; the tar has
    // a single entry, so the cancel check after the loop yields a clean report
    // or cancellation, but never a partial file.
    match res {
        Ok(report) => assert!(report.cancelled || report.files == 1),
        Err(ArchiveError::Cancelled) => {}
        other => panic!("unexpected result: {other:?}"),
    }
    let partials: Vec<String> = fs::read_dir(&dest)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("hyprfiles-extract"))
        .collect();
    assert!(partials.is_empty(), "{partials:?}");
}

#[test]
fn empty_and_weird_names_are_normalized() {
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("names.zip");
    {
        let file = File::create(&archive).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.add_directory("folder/", opts).unwrap();
        zip.start_file("folder/./hello world.txt", opts).unwrap();
        zip.write_all(b"hi").unwrap();
        zip.finish().unwrap();
    }
    let entries = list_archive(&archive, None).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["folder", "folder/hello world.txt"]);
    let dest = work.path().join("out");
    let report = extract_archive(
        &archive,
        &dest,
        &ArchiveOptions::default(),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
    assert_eq!(
        fs::read(dest.join("folder/hello world.txt")).unwrap(),
        b"hi"
    );
}
