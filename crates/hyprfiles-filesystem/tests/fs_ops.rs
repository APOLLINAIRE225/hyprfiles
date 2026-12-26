use gio::prelude::*;
use hyprfiles_core::Location;
use hyprfiles_filesystem::{
    FsError, OpenOutcome, create_directory, create_file, create_symlink, delete_permanently,
    directory_size, duplicate, exists, is_directory, list_directory, open_entry, query_entry,
    rename, restore_from_trash, trash, unique_location, validate_name,
};
use std::fs;
use std::os::unix::fs::symlink;

fn loc(path: &std::path::Path) -> Location {
    Location::from_path(path)
}

fn names(entries: &[hyprfiles_core::FileEntry]) -> Vec<String> {
    let mut names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn listing_filters_hidden_and_resolves_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("visible.txt"), b"hello").unwrap();
    fs::write(dir.path().join(".hidden"), b"secret").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    symlink(dir.path().join("sub"), dir.path().join("link-to-dir")).unwrap();
    symlink(
        dir.path().join("visible.txt"),
        dir.path().join("link-to-file"),
    )
    .unwrap();
    symlink(dir.path().join("nowhere"), dir.path().join("broken")).unwrap();

    let base = loc(dir.path());
    let all = list_directory(&base, true, None).unwrap();
    assert_eq!(
        names(&all),
        [
            "broken",
            "link-to-dir",
            "link-to-file",
            "sub",
            "visible.txt",
            ".hidden"
        ]
        .iter()
        .map(|s| s.to_string())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
    );

    let visible = list_directory(&base, false, None).unwrap();
    assert!(!visible.iter().any(|e| e.name == ".hidden"));

    let by_name = |name: &str| all.iter().find(|e| e.name == name).unwrap().clone();
    let link_dir = by_name("link-to-dir");
    assert!(link_dir.is_symlink && link_dir.is_dir && !link_dir.is_broken_symlink);
    assert_eq!(
        link_dir.symlink_target.as_deref(),
        Some(dir.path().join("sub").to_str().unwrap())
    );
    let link_file = by_name("link-to-file");
    assert!(link_file.is_symlink && !link_file.is_dir && link_file.size == Some(5));
    let broken = by_name("broken");
    assert!(broken.is_symlink && broken.is_broken_symlink && !broken.is_dir);
    let file = by_name("visible.txt");
    assert_eq!(file.size, Some(5));
    assert_eq!(file.kind, hyprfiles_core::FileKind::Text);
    assert!(file.modified.is_some());
    let _ = loc(dir.path());
}

#[test]
fn create_rename_and_conflict_protection() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());

    let file = create_file(&base, "notes.txt").unwrap();
    assert!(exists(&file));
    assert!(matches!(
        create_file(&base, "notes.txt"),
        Err(FsError::AlreadyExists(_))
    ));

    let folder = create_directory(&base, "docs").unwrap();
    assert!(is_directory(&folder).unwrap());
    assert!(matches!(
        create_directory(&base, "docs"),
        Err(FsError::AlreadyExists(_))
    ));

    let renamed = rename(&file, "renamed.txt").unwrap();
    assert!(!exists(&file));
    assert_eq!(renamed.basename().as_deref(), Some("renamed.txt"));

    fs::write(dir.path().join("taken.txt"), b"x").unwrap();
    let err = rename(&renamed, "taken.txt").unwrap_err();
    assert!(matches!(err, FsError::AlreadyExists(_)));
    assert!(
        exists(&renamed),
        "source must be untouched after a failed rename"
    );
    assert_eq!(fs::read(dir.path().join("taken.txt")).unwrap(), b"x");

    let unique = unique_location(&base, "taken.txt", false).unwrap();
    assert_eq!(unique.basename().as_deref(), Some("taken (1).txt"));

    assert!(validate_name("../escape").is_err());
}

#[test]
fn duplicate_creates_unique_copy() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());
    let file = create_file(&base, "report.txt").unwrap();
    fs::write(dir.path().join("report.txt"), b"data").unwrap();

    let first = duplicate(&file).unwrap();
    assert_eq!(first.basename().as_deref(), Some("report (copy).txt"));
    let second = duplicate(&file).unwrap();
    assert_eq!(second.basename().as_deref(), Some("report (copy) (1).txt"));
    assert_eq!(
        fs::read(dir.path().join("report (copy).txt")).unwrap(),
        b"data"
    );

    let dir_loc = create_directory(&base, "folder").unwrap();
    assert!(matches!(duplicate(&dir_loc), Err(FsError::Unsupported(_))));
}

#[test]
fn symlink_creation_and_safe_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim.txt");
    fs::write(&victim, b"keep me").unwrap();

    let tree = create_directory(&base, "tree").unwrap();
    fs::write(dir.path().join("tree").join("inside.txt"), b"inside").unwrap();
    let link_in_tree = create_symlink(&loc(&victim), &tree, Some("link-out")).unwrap();
    assert_eq!(link_in_tree.basename().as_deref(), Some("link-out"));
    let entry = query_entry(&link_in_tree).unwrap();
    assert!(entry.is_symlink);
    assert_eq!(
        entry.symlink_target.as_deref(),
        Some(victim.to_str().unwrap())
    );

    // Deleting the tree must remove the link itself, never the target outside.
    delete_permanently(&tree).unwrap();
    assert!(!exists(&tree));
    assert!(
        victim.exists(),
        "symlink target outside the tree must survive"
    );
    assert_eq!(fs::read(&victim).unwrap(), b"keep me");

    let link_same_dir = create_symlink(&loc(&victim), &base, None).unwrap();
    assert_eq!(link_same_dir.basename().as_deref(), Some("victim.txt"));
    assert!(matches!(
        create_symlink(&loc(&victim), &base, None),
        Err(FsError::AlreadyExists(_))
    ));
}

#[test]
fn recursive_delete_handles_files_and_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());
    let file = create_file(&base, "a.txt").unwrap();
    let folder = create_directory(&base, "nested").unwrap();
    fs::create_dir_all(dir.path().join("nested/deep/deeper")).unwrap();
    fs::write(dir.path().join("nested/deep/deeper/f.txt"), b"1234").unwrap();

    assert_eq!(directory_size(&folder, None).unwrap(), 4);
    delete_permanently(&file).unwrap();
    assert!(!exists(&file));
    delete_permanently(&folder).unwrap();
    assert!(!exists(&folder));
    assert!(dir.path().exists());
}

#[test]
fn directory_size_does_not_follow_symlinked_directories() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());
    fs::create_dir(dir.path().join("real")).unwrap();
    fs::write(dir.path().join("real/big.bin"), vec![0u8; 10_000]).unwrap();
    fs::create_dir(dir.path().join("scan")).unwrap();
    symlink(dir.path().join("real"), dir.path().join("scan/link")).unwrap();
    fs::write(dir.path().join("scan/small.bin"), vec![0u8; 7]).unwrap();
    let total = directory_size(&loc(&dir.path().join("scan")), None).unwrap();
    assert_eq!(total, 7);
    assert_eq!(
        directory_size(&loc(&dir.path().join("real")), None).unwrap(),
        10_000
    );
    let _ = base;
}

#[test]
fn cancellation_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("file.txt"), b"x").unwrap();
    let cancellable = gio::Cancellable::new();
    cancellable.cancel();
    let result = list_directory(&loc(dir.path()), true, Some(&cancellable));
    assert!(matches!(
        result,
        Err(FsError::Cancelled) | Err(FsError::Gio(_))
    ));
}

#[test]
fn open_entry_reports_directories() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    assert_eq!(
        open_entry(&loc(&dir.path().join("sub"))).unwrap(),
        OpenOutcome::Directory
    );
    let missing = loc(&dir.path().join("missing"));
    assert!(open_entry(&missing).is_err());
}

#[test]
fn trash_roundtrip_when_enabled() {
    // Moving files to the desktop trash touches the user's trash directory.
    // Enable explicitly with HYPRFILES_TEST_TRASH=1 in an isolated session.
    if std::env::var("HYPRFILES_TEST_TRASH").ok().as_deref() != Some("1") {
        return;
    }
    let dir = trash_test_dir();
    let base = loc(dir.path());
    let trash_name = format!("to-trash-{}.txt", std::process::id());
    let file = create_file(&base, &trash_name).unwrap();
    let path = file.to_file_path().unwrap();
    trash(&file).unwrap();
    assert!(!exists(&file));
    // Clean up again so repeated test runs do not leave entries in the trash.
    let restored = restore_from_trash(&trash_location_for(&path)).unwrap();
    assert_eq!(restored, file);
    assert!(exists(&file));
}

/// Trash items are addressed as `trash:///<name>`; unique test file names make
/// the synthetic URI unambiguous without depending on GVFS's trash monitor.
fn trash_location_for(original: &std::path::Path) -> Location {
    let name = original
        .file_name()
        .expect("test file has a name")
        .to_string_lossy();
    Location::from_uri(&format!("trash:///{name}"))
}

#[test]
fn trash_and_restore_roundtrip_when_enabled() {
    if std::env::var("HYPRFILES_TEST_TRASH").ok().as_deref() != Some("1") {
        return;
    }
    let dir = trash_test_dir();
    let base = loc(dir.path());
    let restore_name = format!("restore-me-{}.txt", std::process::id());
    let file = create_file(&base, &restore_name).unwrap();
    let path = file.to_file_path().unwrap();
    fs::write(&path, b"restore content").unwrap();
    trash(&file).unwrap();
    assert!(!exists(&file));
    let restored = restore_from_trash(&trash_location_for(&path)).unwrap();
    assert_eq!(restored, file);
    assert!(exists(&file));
    assert_eq!(fs::read(&path).unwrap(), b"restore content");
}

/// GIO refuses to trash files on tmpfs/system-internal mounts such as /tmp,
/// so gated trash tests create their temporary folder inside $HOME.
fn trash_test_dir() -> tempfile::TempDir {
    let home = std::env::var("HOME").expect("HOME must be set for trash tests");
    tempfile::Builder::new()
        .prefix(".hyprfiles-trash-test-")
        .tempdir_in(home)
        .expect("create temporary directory in HOME")
}
