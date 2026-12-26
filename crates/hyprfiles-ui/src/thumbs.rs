//! Background thumbnail generation with an on-disk cache.
//!
//! Thumbnails are only requested lazily when a grid cell is bound (so only
//! visible items trigger work), decoded off the main thread with a small
//! worker pool, and cached under `$XDG_CACHE_HOME/hyprfiles/thumbnails`.

use crate::model::{ThumbEntry, ThumbRegistry, ThumbRequest};
use crate::{AppModel, AppMsg};
use crossbeam_channel::{Receiver, Sender, unbounded};
use hyprfiles_core::{FileEntry, FileKind};
use relm4::ComponentSender;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WORKERS: usize = 3;
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(10);
static THUMB_TEMP: AtomicU64 = AtomicU64::new(0);

/// Handle shared by the widget layer (to request thumbnails) and the model.
#[derive(Clone)]
pub struct ThumbnailService {
    tx: Sender<ThumbRequest>,
    pub registry: ThumbRegistry,
    pub cache_dir: PathBuf,
    pub px: u32,
}

impl ThumbnailService {
    /// Create the service and spawn worker threads. The workers forward
    /// completion notifications to `sender` as [`AppMsg::ThumbDone`].
    pub fn start(cache_dir: PathBuf, px: u32, sender: ComponentSender<AppModel>) -> Self {
        let (tx, rx): (Sender<ThumbRequest>, Receiver<ThumbRequest>) = unbounded();
        let registry: ThumbRegistry = Arc::new(Mutex::new(HashMap::new()));
        for index in 0..WORKERS {
            let rx = rx.clone();
            let registry = registry.clone();
            let sender = sender.clone();
            let _ = std::thread::Builder::new()
                .name(format!("hyprfiles-thumb-{index}"))
                .spawn(move || worker_loop(rx, registry, sender));
        }
        Self {
            tx,
            registry,
            cache_dir,
            px,
        }
    }

    /// Compute the cache key, destination file and source path for an entry.
    pub fn key_and_path(&self, entry: &FileEntry) -> Option<(String, PathBuf, PathBuf)> {
        if !crate::icons::is_thumbnailable(entry) {
            return None;
        }
        let source = entry.location.to_file_path()?;
        let mut hasher = DefaultHasher::new();
        entry.location.uri().hash(&mut hasher);
        entry.modified.unwrap_or(0).hash(&mut hasher);
        entry.size.unwrap_or(0).hash(&mut hasher);
        self.px.hash(&mut hasher);
        let key = format!("{:016x}", hasher.finish());
        let target = self.cache_dir.join("thumbnails").join(format!("{key}.png"));
        Some((key, target, source))
    }

    /// Current status of an entry's thumbnail, if it was ever requested.
    pub fn status(&self, key: &str) -> Option<ThumbEntry> {
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// Queue thumbnail generation for an entry. Duplicate requests are
    /// ignored. Returns the cached file when it is already available.
    pub fn request(&self, entry: &FileEntry, uri: &str) -> Option<PathBuf> {
        let (key, target, source) = self.key_and_path(entry)?;
        {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = registry.get(&key) {
                return match existing {
                    ThumbEntry::Ready(path) => Some(path.clone()),
                    _ => None,
                };
            }
            registry.insert(key.clone(), ThumbEntry::Pending);
        }
        let request = ThumbRequest {
            key,
            uri: uri.to_string(),
            path: source,
            target,
            px: self.px,
            is_video: entry.kind == FileKind::Video,
        };
        if let Err(err) = self.tx.send(request) {
            let key = err.0.key;
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            registry.insert(key, ThumbEntry::Failed);
        }
        None
    }

    /// Path of the cached thumbnail if ready.
    pub fn ready_path(&self, key: &str) -> Option<PathBuf> {
        match self.status(key) {
            Some(ThumbEntry::Ready(path)) => Some(path),
            _ => None,
        }
    }
}

fn worker_loop(
    rx: Receiver<ThumbRequest>,
    registry: ThumbRegistry,
    sender: ComponentSender<AppModel>,
) {
    while let Ok(request) = rx.recv() {
        let outcome = generate(&request);
        {
            let mut registry = registry.lock().unwrap_or_else(|e| e.into_inner());
            match &outcome {
                Ok(path) => {
                    registry.insert(request.key.clone(), ThumbEntry::Ready(path.clone()));
                }
                Err(()) => {
                    registry.insert(request.key.clone(), ThumbEntry::Failed);
                }
            }
        }
        sender.input(AppMsg::ThumbDone {
            uri: request.uri.clone(),
        });
    }
}

fn temp_path(target: &Path) -> PathBuf {
    let seq = THUMB_TEMP.fetch_add(1, Ordering::Relaxed);
    target.with_extension(format!("png.tmp-{}-{seq}", std::process::id()))
}

fn generate(request: &ThumbRequest) -> Result<PathBuf, ()> {
    if request.target.is_file() {
        return Ok(request.target.clone());
    }
    let Some(parent) = request.target.parent() else {
        return Err(());
    };
    std::fs::create_dir_all(parent).map_err(|_| ())?;
    if request.is_video {
        return generate_video(request);
    }
    let px = request.px as i32;
    let pixbuf =
        gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&request.path, px, px, true).map_err(|_| ())?;
    let tmp = temp_path(&request.target);
    if pixbuf.savev(&tmp, "png", &[]).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(());
    }
    if std::fs::rename(&tmp, &request.target).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(());
    }
    Ok(request.target.clone())
}

fn generate_video(request: &ThumbRequest) -> Result<PathBuf, ()> {
    let tmp = temp_path(&request.target);
    let px = request.px.clamp(16, 512);
    let result = ffmpeg_frame(&request.path, &tmp, px, "1")
        .or_else(|_| ffmpeg_frame(&request.path, &tmp, px, "0"));
    match result {
        Ok(()) => {
            if std::fs::rename(&tmp, &request.target).is_err() {
                let _ = std::fs::remove_file(&tmp);
                return Err(());
            }
            Ok(request.target.clone())
        }
        Err(message) => {
            let _ = std::fs::remove_file(&tmp);
            tracing::debug!(
                path = %request.path.display(),
                error = %message,
                "video thumbnail generation failed"
            );
            Err(())
        }
    }
}

fn ffmpeg_frame(input: &Path, output: &Path, px: u32, seek: &str) -> Result<(), String> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(output)
        .map_err(|err| format!("cannot create thumbnail temporary file: {err}"))?;
    let mut child = Command::new("ffmpeg")
        .arg("-nostdin")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-threads")
        .arg("1")
        .arg("-ss")
        .arg(seek)
        .arg("-i")
        .arg(input)
        .arg("-an")
        .arg("-sn")
        .arg("-dn")
        .arg("-frames:v")
        .arg("1")
        .arg("-vf")
        .arg(format!(
            "scale={px}:{px}:force_original_aspect_ratio=decrease"
        ))
        .arg("-f")
        .arg("image2pipe")
        .arg("-c:v")
        .arg("png")
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("cannot run ffmpeg: {err}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(format!("ffmpeg exited with {status}"));
                }
                return validate_png(output);
            }
            Ok(None) => {
                if started.elapsed() >= FFMPEG_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("ffmpeg timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("waiting for ffmpeg failed: {err}"));
            }
        }
    }
}

fn validate_png(path: &Path) -> Result<(), String> {
    let mut file = File::open(path).map_err(|err| format!("cannot open thumbnail: {err}"))?;
    let mut signature = [0u8; 8];
    file.read_exact(&mut signature)
        .map_err(|err| format!("thumbnail is incomplete: {err}"))?;
    if &signature != b"\x89PNG\r\n\x1a\n" {
        return Err("ffmpeg did not produce a PNG image".to_string());
    }
    if file.metadata().map(|meta| meta.len()).unwrap_or(0) == 0 {
        return Err("ffmpeg produced an empty thumbnail".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn video_thumbnail_is_generated_from_a_frame_and_cached() {
        if Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let base = TempDir(
            std::env::temp_dir().join(format!("hyprfiles-video-thumb-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&base.0);
        std::fs::create_dir_all(&base.0).unwrap();
        let video = base.0.join("clip.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=96x54:rate=5:duration=2",
                "-c:v",
                "mpeg4",
                "-q:v",
                "5",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ])
            .arg(&video)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "ffmpeg must create the test clip");
        let target = base.0.join("cache/thumb.png");
        let request = ThumbRequest {
            key: "video-key".to_string(),
            uri: "file:///clip.mp4".to_string(),
            path: video.clone(),
            target: target.clone(),
            px: 64,
            is_video: true,
        };
        generate(&request).expect("video thumbnail");
        let bytes = std::fs::read(&target).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        assert!(width > 0 && width <= 64);
        assert!(height > 0 && height <= 64);
        // A cached thumbnail is reused even if the source is gone.
        std::fs::remove_file(&video).unwrap();
        assert!(generate(&request).is_ok());
    }
}
