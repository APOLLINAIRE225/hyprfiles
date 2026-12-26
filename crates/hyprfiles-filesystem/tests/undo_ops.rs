use hyprfiles_core::Location;
use hyprfiles_filesystem::{
    CreatedEntry, FilePair, TrashPair, UndoAction, create_directory, create_file, create_symlink,
    exists, restore_from_trash, trash_with_record,
};
use std::fs;
use std::sync::atomic::AtomicBool;

fn loc(path: &std::path::Path) -> Location {
    Location::from_path(path)
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn create_rename_copy_move_undo_redo_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());
    let file = create_file(&base, "notes.txt").unwrap();
    let folder = create_directory(&base, "folder").unwrap();
    let target = create_file(&base, "target.txt").unwrap();
    let link = create_symlink(&target, &base, Some("link.txt")).unwrap();

    let mut create = UndoAction::Create {
        entries: vec![
            CreatedEntry::File(file.clone()),
            CreatedEntry::Directory(folder.clone()),
            CreatedEntry::Symlink {
                link: link.clone(),
                target: target.clone(),
            },
        ],
    };
    create.undo(&no_cancel()).unwrap();
    assert!(!exists(&file));
    assert!(!exists(&folder));
    assert!(!exists(&link));
    assert!(exists(&target), "symlink target must remain");
    create.redo(&no_cancel()).unwrap();
    assert!(exists(&file));
    assert!(exists(&folder));
    assert!(exists(&link));

    // Undoing a newly created non-empty folder refuses to delete user data.
    fs::write(dir.path().join("folder/keep.txt"), b"keep").unwrap();
    let mut non_empty = UndoAction::Create {
        entries: vec![CreatedEntry::Directory(folder.clone())],
    };
    assert!(non_empty.undo(&no_cancel()).is_err());
    assert!(exists(&folder));

    // Rename
    let old = base.join("notes.txt");
    let new = base.join("renamed.txt");
    fs::rename(old.to_file_path().unwrap(), new.to_file_path().unwrap()).unwrap();
    let mut rename = UndoAction::Rename {
        pairs: vec![FilePair {
            from: old.clone(),
            to: new.clone(),
        }],
    };
    rename.undo(&no_cancel()).unwrap();
    assert!(exists(&old) && !exists(&new));
    rename.redo(&no_cancel()).unwrap();
    assert!(exists(&new) && !exists(&old));

    // Copy undo removes the created destination; redo copies it again.
    let copied = base.join("renamed (copy).txt");
    fs::copy(new.to_file_path().unwrap(), copied.to_file_path().unwrap()).unwrap();
    let mut copy = UndoAction::Copy {
        pairs: vec![FilePair {
            from: new.clone(),
            to: copied.clone(),
        }],
    };
    copy.undo(&no_cancel()).unwrap();
    assert!(exists(&new) && !exists(&copied));
    copy.redo(&no_cancel()).unwrap();
    assert!(exists(&copied));

    // Copy directory tree undo/redo through GIO.
    fs::create_dir(dir.path().join("tree-src")).unwrap();
    fs::write(dir.path().join("tree-src/inner.txt"), b"tree").unwrap();
    let tree_src = base.join("tree-src");
    let tree_dst = base.join("tree-copy");
    let mut tree_copy = UndoAction::Copy {
        pairs: vec![FilePair {
            from: tree_src.clone(),
            to: tree_dst.clone(),
        }],
    };
    tree_copy.redo(&no_cancel()).unwrap();
    assert_eq!(
        fs::read(dir.path().join("tree-copy/inner.txt")).unwrap(),
        b"tree"
    );
    tree_copy.undo(&no_cancel()).unwrap();
    assert!(exists(&tree_src) && !exists(&tree_dst));
    tree_copy.redo(&no_cancel()).unwrap();
    assert!(exists(&tree_dst));

    // Move
    fs::create_dir(dir.path().join("dest")).unwrap();
    let moved = base.join("dest/renamed.txt");
    fs::rename(new.to_file_path().unwrap(), moved.to_file_path().unwrap()).unwrap();
    let mut move_action = UndoAction::Move {
        pairs: vec![FilePair {
            from: new.clone(),
            to: moved.clone(),
        }],
    };
    move_action.undo(&no_cancel()).unwrap();
    assert!(exists(&new) && !exists(&moved));
    move_action.redo(&no_cancel()).unwrap();
    assert!(exists(&moved) && !exists(&new));
}

#[test]
fn cancelled_undo_is_a_noop_before_changes() {
    let dir = tempfile::tempdir().unwrap();
    let base = loc(dir.path());
    let file = create_file(&base, "cancel.txt").unwrap();
    let mut action = UndoAction::Create {
        entries: vec![CreatedEntry::File(file.clone())],
    };
    let cancel = AtomicBool::new(true);
    assert!(action.undo(&cancel).is_err());
    assert!(exists(&file));
}

#[test]
fn trash_and_restore_actions_roundtrip_when_enabled() {
    if std::env::var("HYPRFILES_TEST_TRASH").ok().as_deref() != Some("1") {
        return;
    }
    let home = std::env::var("HOME").expect("HOME must be set");
    let dir = tempfile::Builder::new()
        .prefix(".hyprfiles-undo-trash-test-")
        .tempdir_in(home)
        .expect("temp dir in HOME");
    let base = loc(dir.path());
    let file = create_file(&base, "undo-trash-roundtrip.txt").unwrap();
    let pair: TrashPair = trash_with_record(&file)
        .expect("trash")
        .expect("trash location recorded");
    assert!(!exists(&file));
    let mut trash_action = UndoAction::Trash {
        pairs: vec![pair.clone()],
    };
    trash_action.undo(&no_cancel()).unwrap();
    assert!(exists(&file), "undo of trash restores the original file");
    trash_action.redo(&no_cancel()).unwrap();
    assert!(!exists(&file));
    trash_action.undo(&no_cancel()).unwrap();
    assert!(exists(&file));

    // Restore from Trash, then undo (re-trash) and redo (restore again).
    let pair = trash_with_record(&file)
        .expect("trash")
        .expect("trash location recorded");
    assert!(!exists(&file));
    let restored = restore_from_trash(&pair.trash).unwrap();
    assert_eq!(restored, file);
    assert!(exists(&file));
    let mut restore_action = UndoAction::RestoreTrash {
        pairs: vec![TrashPair {
            original: restored,
            trash: pair.trash,
        }],
    };
    restore_action.undo(&no_cancel()).unwrap();
    assert!(!exists(&file));
    restore_action.redo(&no_cancel()).unwrap();
    assert!(exists(&file));
}
