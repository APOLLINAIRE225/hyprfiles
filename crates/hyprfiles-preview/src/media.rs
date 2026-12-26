//! Audio/video metadata extraction via `ffprobe` (JSON output, bounded).

use crate::MediaInfo;
use crate::pdf::run_timeout;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// Media preview payload shown by the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaPreview {
    pub path: std::path::PathBuf,
    pub kind: MediaKind,
    pub info: MediaInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
}

pub(crate) enum MediaOutcome {
    Ready(MediaPreview),
    Unsupported(String),
    Cancelled,
    Error(String),
}

pub(crate) fn build_media_preview(path: &Path, ext: &str, cancel: &AtomicBool) -> MediaOutcome {
    let mut command = Command::new("ffprobe");
    command
        .arg("-v")
        .arg("error")
        .arg("-print_format")
        .arg("json")
        .arg("-show_format")
        .arg("-show_streams")
        .arg(path);
    let output = match run_timeout(&mut command, cancel, 8) {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return MediaOutcome::Unsupported("ffprobe is not installed".to_string());
        }
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
            return MediaOutcome::Cancelled;
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            return MediaOutcome::Error("ffprobe timed out".to_string());
        }
        Err(err) => return MediaOutcome::Error(format!("Failed to run ffprobe: {err}")),
    };
    if cancel.load(Ordering::Relaxed) {
        return MediaOutcome::Cancelled;
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr
            .lines()
            .last()
            .unwrap_or("ffprobe could not read this file")
            .trim()
            .to_string();
        return MediaOutcome::Error(message);
    }
    let value: serde_json::Value = match serde_json::from_slice(&output.stdout) {
        Ok(value) => value,
        Err(err) => return MediaOutcome::Error(format!("Unexpected ffprobe output: {err}")),
    };
    let info = parse_ffprobe(&value);
    let has_video = value
        .get("streams")
        .and_then(|s| s.as_array())
        .is_some_and(|streams| streams.iter().any(stream_is_video));
    let kind = if has_video || info.is_video || is_video_extension(ext) {
        MediaKind::Video
    } else {
        MediaKind::Audio
    };
    MediaOutcome::Ready(MediaPreview {
        path: path.to_path_buf(),
        kind,
        info,
    })
}

fn stream_is_video(stream: &serde_json::Value) -> bool {
    stream.get("codec_type").and_then(|v| v.as_str()) == Some("video")
        && stream
            .get("disposition")
            .and_then(|d| d.get("attached_pic"))
            .and_then(|v| v.as_i64())
            != Some(1)
}

fn is_video_extension(ext: &str) -> bool {
    matches!(
        ext,
        "mp4"
            | "m4v"
            | "mkv"
            | "webm"
            | "avi"
            | "mov"
            | "mpg"
            | "mpeg"
            | "ts"
            | "m2ts"
            | "3gp"
            | "ogv"
            | "flv"
            | "wmv"
    )
}

/// Parse the subset of ffprobe JSON used by the UI. Kept independent from
/// process spawning so it can be unit tested with fixed payloads.
pub fn parse_ffprobe(value: &serde_json::Value) -> MediaInfo {
    let mut info = MediaInfo::default();
    let format = value.get("format");
    if let Some(format) = format {
        info.duration_secs = format
            .get("duration")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d >= 0.0);
        info.bitrate_bps = format
            .get("bit_rate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(tags) = format.get("tags") {
            info.title = tag(tags, "title");
            info.artist = tag(tags, "artist");
            info.album = tag(tags, "album");
        }
    }
    if let Some(streams) = value.get("streams").and_then(|s| s.as_array()) {
        let mut audio_seen = false;
        let mut video_seen = false;
        for stream in streams {
            match stream.get("codec_type").and_then(|v| v.as_str()) {
                Some("video") if !video_seen && stream_is_video(stream) => {
                    video_seen = true;
                    info.is_video = true;
                    info.video_codec = stream
                        .get("codec_name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    info.width = stream
                        .get("width")
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u32);
                    info.height = stream
                        .get("height")
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u32);
                }
                Some("audio") if !audio_seen => {
                    audio_seen = true;
                    info.audio_codec = stream
                        .get("codec_name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                }
                _ => {}
            }
        }
    }
    info
}

fn tag(tags: &serde_json::Value, key: &str) -> Option<String> {
    // ffprobe preserves tag case as stored; match case-insensitively.
    tags.as_object()?.iter().find_map(|(name, value)| {
        if name.eq_ignore_ascii_case(key) {
            value
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_audio_metadata() {
        let payload: serde_json::Value = serde_json::from_str(
            r#"{
                "streams": [
                    {"codec_type": "audio", "codec_name": "flac"},
                    {"codec_type": "video", "codec_name": "mjpeg", "disposition": {"attached_pic": 1}}
                ],
                "format": {
                    "duration": "245.678",
                    "bit_rate": "1000000",
                    "tags": {"TITLE": "Song", "artist": "Someone", "Album": "Record"}
                }
            }"#,
        )
        .unwrap();
        let info = parse_ffprobe(&payload);
        assert!(!info.is_video);
        assert_eq!(info.audio_codec.as_deref(), Some("flac"));
        assert_eq!(
            info.video_codec, None,
            "attached cover art is not a video stream"
        );
        assert_eq!(info.duration_secs, Some(245.678));
        assert_eq!(info.bitrate_bps, Some(1_000_000));
        assert_eq!(info.title.as_deref(), Some("Song"));
        assert_eq!(info.artist.as_deref(), Some("Someone"));
        assert_eq!(info.album.as_deref(), Some("Record"));
    }

    #[test]
    fn parses_video_metadata() {
        let payload: serde_json::Value = serde_json::from_str(
            r#"{
                "streams": [
                    {"codec_type": "video", "codec_name": "vp9", "width": 1920, "height": 1080},
                    {"codec_type": "audio", "codec_name": "opus"}
                ],
                "format": {"duration": "12.5", "bit_rate": "2500000"}
            }"#,
        )
        .unwrap();
        let info = parse_ffprobe(&payload);
        assert!(info.is_video);
        assert_eq!(info.video_codec.as_deref(), Some("vp9"));
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));
        assert_eq!((info.width, info.height), (Some(1920), Some(1080)));
        assert_eq!(info.title, None);
    }

    #[test]
    fn handles_invalid_info() {
        let payload: serde_json::Value =
            serde_json::from_str(r#"{"format": {"duration": "n/a"}}"#).unwrap();
        let info = parse_ffprobe(&payload);
        assert_eq!(info.duration_secs, None);
        assert!(!info.is_video);
        assert!(
            parse_ffprobe(&serde_json::json!({}))
                .duration_secs
                .is_none()
        );
    }
}
