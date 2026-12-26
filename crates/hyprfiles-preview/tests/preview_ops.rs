use hyprfiles_archive::{ArchiveFormat, CreateOptions, create_archive};
use hyprfiles_preview::{MediaKind, PreviewContent, PreviewOptions, preview};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const TINY_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 248, 207, 80, 15, 0, 3,
    134, 1, 128, 90, 52, 125, 107, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn run(path: &Path, options: &PreviewOptions, cache: &Path) -> PreviewContent {
    preview(path, options, &AtomicBool::new(false), cache)
}

fn minimal_pdf() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
        "stream\n0 0 1 RG 10 w 10 10 m 190 190 l S\nendstream",
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        if i == 3 {
            out.extend_from_slice(b"<< /Length 37 >>\n");
        }
        out.extend_from_slice(body.as_bytes());
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn wav_files() -> Vec<u8> {
    let sample_rate = 8000u32;
    let samples: Vec<i16> = (0..4000)
        .map(|i| ((i as f64 * 0.05).sin() * 8000.0) as i16)
        .collect();
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[test]
fn text_preview_and_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let file = dir.path().join("notes.md");
    fs::write(&file, "# Title\n\nSome text with accents: éàü\n").unwrap();
    match run(&file, &PreviewOptions::default(), &cache) {
        PreviewContent::Text(text) => {
            assert_eq!(text.language.as_deref(), Some("Markdown"));
            assert!(text.text.contains("éàü"));
            assert!(!text.truncated);
            assert_eq!(text.total_bytes, fs::metadata(&file).unwrap().len());
        }
        other => panic!("expected text, got {other:?}"),
    }

    // Truncation must not split a multi-byte character and must remain valid UTF-8.
    let unicode = dir.path().join("unicode.txt");
    fs::write(&unicode, "aé".repeat(100)).unwrap();
    let options = PreviewOptions {
        max_text_bytes: 11,
        ..Default::default()
    };
    match run(&unicode, &options, &cache) {
        PreviewContent::Text(text) => {
            assert!(text.truncated);
            assert!(text.text.len() <= 11);
            assert!(text.text.chars().all(|c| c == 'a' || c == 'é'));
            assert!(
                text.text.len() >= 9,
                "should use the available budget: {:?}",
                text.text
            );
        }
        other => panic!("expected text, got {other:?}"),
    }
}

#[test]
fn binary_and_empty_files() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let binary = dir.path().join("data.bin");
    fs::write(&binary, [0u8, 1, 2, 3, 0, 255, 128]).unwrap();
    match run(&binary, &PreviewOptions::default(), &cache) {
        PreviewContent::File(file) => assert!(file.binary, "binary flag expected"),
        other => panic!("expected binary file card, got {other:?}"),
    }
    // Even with a text extension, NUL bytes make the file binary.
    let disguised = dir.path().join("fake.txt");
    fs::write(&disguised, b"hello\0world").unwrap();
    match run(&disguised, &PreviewOptions::default(), &cache) {
        PreviewContent::File(file) => assert!(file.binary),
        other => panic!("expected binary file card, got {other:?}"),
    }
    let empty = dir.path().join("empty.txt");
    fs::write(&empty, b"").unwrap();
    assert!(matches!(
        run(&empty, &PreviewOptions::default(), &cache),
        PreviewContent::Empty
    ));
}

#[test]
fn image_preview_validates_header() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let png = dir.path().join("pixel.png");
    fs::write(&png, TINY_PNG).unwrap();
    match run(&png, &PreviewOptions::default(), &cache) {
        PreviewContent::Image(image) => {
            assert_eq!((image.dimensions.width, image.dimensions.height), (1, 1));
            assert_eq!(image.format, "PNG");
            assert_eq!(image.bytes, TINY_PNG.len() as u64);
        }
        other => panic!("expected image, got {other:?}"),
    }
    let broken = dir.path().join("broken.png");
    fs::write(&broken, b"this is not a png").unwrap();
    match run(&broken, &PreviewOptions::default(), &cache) {
        PreviewContent::File(file) => assert!(file.binary),
        other => panic!("expected file card for corrupt image, got {other:?}"),
    }
    // Oversized images are not decoded/parsed.
    let options = PreviewOptions {
        max_image_bytes: 4,
        ..Default::default()
    };
    match run(&png, &options, &cache) {
        PreviewContent::File(file) => assert!(file.note.unwrap().contains("too large")),
        other => panic!("expected size refusal, got {other:?}"),
    }
}

#[test]
fn directory_archive_symlink_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let folder = dir.path().join("folder");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("a.txt"), b"aaa").unwrap();
    fs::write(folder.join("b.txt"), b"bb").unwrap();
    match run(&folder, &PreviewOptions::default(), &cache) {
        PreviewContent::Directory(summary) => {
            assert_eq!(summary.entries_counted, 3);
            assert_eq!(summary.directories, 1);
            assert_eq!(summary.files, 2);
            assert!(!summary.more_entries);
        }
        other => panic!("expected directory, got {other:?}"),
    }

    let archive = dir.path().join("pack.zip");
    create_archive(
        ArchiveFormat::Zip,
        &archive,
        &[folder.join("a.txt"), folder.join("b.txt")],
        &CreateOptions::default(),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    match run(&archive, &PreviewOptions::default(), &cache) {
        PreviewContent::Archive(preview) => {
            assert_eq!(preview.format, ArchiveFormat::Zip);
            assert_eq!(preview.total_entries, 2);
            assert!(preview.entries.iter().any(|e| e.name == "a.txt"));
            assert!(!preview.truncated);
        }
        other => panic!("expected archive, got {other:?}"),
    }
    let small = PreviewOptions {
        max_archive_entries: 1,
        ..Default::default()
    };
    match run(&archive, &small, &cache) {
        PreviewContent::Archive(preview) => {
            assert_eq!(preview.entries.len(), 1);
            assert_eq!(preview.total_entries, 2);
            assert!(preview.truncated);
        }
        other => panic!("expected archive, got {other:?}"),
    }

    // Symlink to a text file previews the target; broken link reports metadata only.
    let link = dir.path().join("link.txt");
    symlink(folder.join("a.txt"), &link).unwrap();
    match run(&link, &PreviewOptions::default(), &cache) {
        PreviewContent::Text(text) => assert_eq!(text.text, "aaa"),
        other => panic!("expected target text, got {other:?}"),
    }
    let broken = dir.path().join("broken-link");
    symlink(dir.path().join("missing"), &broken).unwrap();
    match run(&broken, &PreviewOptions::default(), &cache) {
        PreviewContent::File(file) => {
            assert!(file.is_symlink);
            assert!(file.note.unwrap().contains("Broken"));
        }
        other => panic!("expected broken link file card, got {other:?}"),
    }

    // Pre-cancelled token short-circuits everything.
    let cancelled = preview(
        &link,
        &PreviewOptions::default(),
        &AtomicBool::new(true),
        &cache,
    );
    assert!(matches!(cancelled, PreviewContent::Cancelled));

    // Missing path is a clean error.
    match run(&dir.path().join("nope"), &PreviewOptions::default(), &cache) {
        PreviewContent::Error { .. } => {}
        other => panic!("expected error, got {other:?}"),
    }
}

#[test]
fn pdf_metadata_and_render() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let pdf = dir.path().join("sample.pdf");
    fs::write(&pdf, minimal_pdf()).unwrap();
    let has_tools = std::process::Command::new("pdfinfo")
        .arg("-v")
        .output()
        .is_ok();
    match run(&pdf, &PreviewOptions::default(), &cache) {
        PreviewContent::Pdf(preview) => {
            assert_eq!(preview.pages, Some(1));
            if has_tools {
                assert!(
                    preview.rendered_page.is_some(),
                    "render error: {:?}",
                    preview.render_error
                );
                let page = preview.rendered_page.unwrap();
                assert!(page.is_file());
                assert!(fs::metadata(&page).unwrap().len() > 100);
                // Cached second call reuses the file.
                let before = fs::metadata(&page).unwrap().modified().unwrap();
                if let PreviewContent::Pdf(second) = run(&pdf, &PreviewOptions::default(), &cache) {
                    assert_eq!(second.rendered_page, Some(page));
                    let _ = before;
                } else {
                    panic!("expected cached pdf preview");
                }
            }
        }
        PreviewContent::Unsupported { .. } => {
            assert!(!has_tools, "tools present but preview unsupported")
        }
        other => panic!("expected pdf preview, got {other:?}"),
    }
    let corrupt = dir.path().join("corrupt.pdf");
    fs::write(&corrupt, b"%PDF-1.4 garbage").unwrap();
    match run(&corrupt, &PreviewOptions::default(), &cache) {
        PreviewContent::Pdf(preview) => {
            assert!(preview.render_error.is_some() || preview.rendered_page.is_none())
        }
        PreviewContent::Error { .. } => {}
        PreviewContent::Unsupported { .. } => {}
        other => panic!("unexpected corrupt pdf result: {other:?}"),
    }
}

#[test]
fn audio_metadata_from_wav() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let wav = dir.path().join("tone.wav");
    fs::write(&wav, wav_files()).unwrap();
    let has_tools = std::process::Command::new("ffprobe")
        .arg("-version")
        .output()
        .is_ok();
    match run(&wav, &PreviewOptions::default(), &cache) {
        PreviewContent::Media(media) => {
            assert_eq!(media.kind, MediaKind::Audio);
            let duration = media.info.duration_secs.expect("duration");
            assert!((duration - 0.5).abs() < 0.05, "duration was {duration}");
            assert_eq!(media.info.audio_codec.as_deref(), Some("pcm_s16le"));
            assert!(media.info.bitrate_bps.unwrap_or(0) > 0);
        }
        PreviewContent::File(file) => {
            assert!(!has_tools, "ffprobe present but failed: {:?}", file.note)
        }
        other => panic!("expected media preview, got {other:?}"),
    }
}
