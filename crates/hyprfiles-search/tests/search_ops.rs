use hyprfiles_core::Location;
use hyprfiles_search::{
    MimeFilter, SearchEvent, SearchIndex, SearchQuery, SizeBound, TimeBound, index_path, search,
};
use std::sync::atomic::AtomicBool;

fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("docs/2025")).unwrap();
    std::fs::write(root.join("report.txt"), b"hello world").unwrap();
    std::fs::write(root.join("docs/notes.txt"), b"notes").unwrap();
    std::fs::write(root.join("docs/2025/final.pdf"), b"%PDF-1.4 fake").unwrap();
    std::fs::write(root.join("docs/2025/photo.png"), b"\x89PNG\r\n").unwrap();
    std::fs::write(root.join(".secret.txt"), b"hidden").unwrap();
    std::fs::create_dir_all(root.join(".hidden_dir")).unwrap();
    std::fs::write(root.join(".hidden_dir/inside.txt"), b"inside hidden").unwrap();
    dir
}

#[test]
fn recursive_search_with_filters() {
    let dir = tree();
    let cancel = AtomicBool::new(false);

    let q = SearchQuery {
        pattern: ".txt".into(),
        recursive: true,
        include_hidden: false,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let mut names: Vec<String> = outcome.matches.iter().map(|e| e.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["notes.txt", "report.txt"]);
    assert_eq!(outcome.scanned_dirs, 3);

    let q = SearchQuery {
        pattern: ".txt".into(),
        recursive: true,
        include_hidden: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let mut names: Vec<String> = outcome.matches.iter().map(|e| e.name.clone()).collect();
    names.sort();
    assert_eq!(
        names,
        [".secret.txt", "inside.txt", "notes.txt", "report.txt"]
    );

    let q = SearchQuery {
        pattern: String::new(),
        recursive: true,
        size: Some(SizeBound::AtLeast(10)),
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    assert_eq!(outcome.matches.len(), 2, "report.txt and final.pdf");
}

#[test]
fn non_recursive_and_directories_and_kinds() {
    let dir = tree();
    let cancel = AtomicBool::new(false);
    let q = SearchQuery {
        pattern: String::new(),
        recursive: false,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let names: Vec<&str> = outcome.matches.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["report.txt"]);

    let q = SearchQuery {
        pattern: String::new(),
        recursive: false,
        include_directories: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let mut names: Vec<String> = outcome.matches.iter().map(|e| e.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["docs", "report.txt"]);

    let q = SearchQuery {
        kind: Some(hyprfiles_core::FileKind::Pdf),
        recursive: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    assert_eq!(outcome.matches.len(), 1);
    assert_eq!(outcome.matches[0].name, "final.pdf");
}

#[test]
fn regex_case_and_extension_rules() {
    let dir = tree();
    let cancel = AtomicBool::new(false);
    let q = SearchQuery {
        pattern: "^R.*TXT$".into(),
        regex: true,
        case_sensitive: false,
        recursive: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    assert_eq!(outcome.matches.len(), 1);
    assert_eq!(outcome.matches[0].name, "report.txt");

    let q = SearchQuery {
        pattern: "^R.*TXT$".into(),
        regex: true,
        case_sensitive: true,
        recursive: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    assert!(outcome.matches.is_empty());

    let q = SearchQuery {
        pattern: "(".into(),
        regex: true,
        ..Default::default()
    };
    assert!(search(dir.path(), &q, &cancel, |_| {}).is_err());

    let q = SearchQuery {
        extensions: vec!["PDF".into(), ".png".into()],
        recursive: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let mut names: Vec<String> = outcome.matches.iter().map(|e| e.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["final.pdf", "photo.png"]);

    let q = SearchQuery {
        mime: Some(MimeFilter::Group("image".into())),
        recursive: true,
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    assert_eq!(outcome.matches.len(), 1);
    assert_eq!(outcome.matches[0].name, "photo.png");
}

#[test]
fn excluded_paths_time_and_cancellation_and_events() {
    let dir = tree();
    let cancel = AtomicBool::new(false);
    let excluded = dir.path().join("docs").to_string_lossy().into_owned();
    let q = SearchQuery {
        pattern: "txt".into(),
        recursive: true,
        excluded_paths: vec![excluded],
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let names: Vec<&str> = outcome.matches.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["report.txt"]);

    let q = SearchQuery {
        pattern: String::new(),
        recursive: true,
        modified: Some(TimeBound::After(0)),
        ..Default::default()
    };
    let outcome = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    assert_eq!(outcome.matches.len(), 4);

    let mut events = 0;
    let outcome = search(
        dir.path(),
        &SearchQuery {
            pattern: "txt".into(),
            recursive: true,
            ..Default::default()
        },
        &cancel,
        |e| {
            if matches!(e, SearchEvent::Match(_)) {
                events += 1;
            }
        },
    )
    .unwrap();
    assert_eq!(events, outcome.matches.len());

    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let outcome = search(dir.path(), &SearchQuery::all(), &cancel, |_| {}).unwrap();
    assert!(outcome.cancelled || outcome.scanned_entries == 0);
}

#[test]
fn index_roundtrip_matches_live_search() {
    let dir = tree();
    let cancel = AtomicBool::new(false);
    let index = SearchIndex::build(
        &[dir.path().to_path_buf()],
        &[],
        500,
        false,
        &cancel,
        |_| {},
    );
    let path = index_path(&dir.path().join("cache"));
    index.save(&path).unwrap();
    let loaded = SearchIndex::load(&path).unwrap();
    let q = SearchQuery {
        pattern: "txt".into(),
        recursive: true,
        include_hidden: false,
        ..Default::default()
    };
    let from_index = loaded.search(&q).unwrap();
    let live = search(dir.path(), &q, &cancel, |_| {}).unwrap();
    let mut a: Vec<_> = from_index.iter().map(|e| e.path.clone()).collect();
    let mut b: Vec<_> = live
        .matches
        .iter()
        .map(|e| e.location.to_file_path().unwrap())
        .collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
    let _ = Location::root();
}
