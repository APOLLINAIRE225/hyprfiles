//! Bounded image header validation and dimension parsing for common formats.

use crate::ImagePreview;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Pixel dimensions and format name parsed from an image header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageDimensions {
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
}

/// Parse width/height/format from the leading bytes of an image. Returns
/// `None` for unknown or truncated headers.
pub fn image_dimensions(bytes: &[u8]) -> Option<ImageDimensions> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR" {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        if width > 0 && height > 0 {
            return Some(ImageDimensions {
                width,
                height,
                format: "PNG",
            });
        }
    }
    if bytes.len() >= 10 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        if width > 0 && height > 0 {
            return Some(ImageDimensions {
                width,
                height,
                format: "GIF",
            });
        }
    }
    if bytes.len() >= 26 && &bytes[..2] == b"BM" {
        let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
        let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
        if width > 0 && height.unsigned_abs() > 0 {
            return Some(ImageDimensions {
                width: width as u32,
                height: height.unsigned_abs(),
                format: "BMP",
            });
        }
    }
    if bytes.len() >= 4 && &bytes[..4] == b"RIFF" && bytes.len() >= 30 && &bytes[8..12] == b"WEBP" {
        return webp_dimensions(bytes);
    }
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        return jpeg_dimensions(bytes);
    }
    None
}

fn webp_dimensions(bytes: &[u8]) -> Option<ImageDimensions> {
    match &bytes[12..16] {
        b"VP8 " if bytes.len() >= 30 && &bytes[23..26] == b"\x9d\x01\x2a" => {
            let width = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
            let height = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
            (width > 0 && height > 0).then_some(ImageDimensions {
                width,
                height,
                format: "WebP",
            })
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let width = (bits & 0x3fff) + 1;
            let height = ((bits >> 14) & 0x3fff) + 1;
            Some(ImageDimensions {
                width,
                height,
                format: "WebP",
            })
        }
        b"VP8X" if bytes.len() >= 30 => {
            let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            Some(ImageDimensions {
                width,
                height,
                format: "WebP",
            })
        }
        _ => None,
    }
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<ImageDimensions> {
    let mut index = 2usize;
    while index + 4 <= bytes.len() {
        if bytes[index] != 0xff {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        index += 2;
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if marker == 0xd9 || marker == 0xda {
            return None;
        }
        if index + 2 > bytes.len() {
            return None;
        }
        let segment_len = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
        if segment_len < 2 || index + segment_len > bytes.len() {
            return None;
        }
        let is_sof = matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf);
        if is_sof && segment_len >= 7 {
            let height = u16::from_be_bytes([bytes[index + 3], bytes[index + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
            if width > 0 && height > 0 {
                return Some(ImageDimensions {
                    width,
                    height,
                    format: "JPEG",
                });
            }
            return None;
        }
        index += segment_len;
    }
    None
}

pub(crate) fn build_image_preview(
    path: &Path,
    size: u64,
    cancel: &AtomicBool,
) -> std::io::Result<Option<ImagePreview>> {
    if cancel.load(Ordering::Relaxed) {
        return Err(std::io::Error::from(ErrorKind::Interrupted));
    }
    let mut file = File::open(path)?;
    // JPEG SOF markers may sit behind EXIF/ICC segments; 128 KiB covers normal files.
    let limit = (size as usize).min(128 * 1024);
    let mut bytes = vec![0u8; limit];
    let mut filled = 0usize;
    while filled < limit {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::from(ErrorKind::Interrupted));
        }
        match file.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    bytes.truncate(filled);
    Ok(image_dimensions(&bytes).map(|dimensions| {
        let format = dimensions.format.to_string();
        ImagePreview {
            path: path.to_path_buf(),
            dimensions,
            format,
            bytes: size,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_dimensions() {
        let mut png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let dims = image_dimensions(&png).unwrap();
        assert_eq!((dims.width, dims.height, dims.format), (640, 480, "PNG"));
    }

    #[test]
    fn gif_and_bmp_dimensions() {
        let gif = b"GIF89a\x20\x01\x58\x02";
        let dims = image_dimensions(gif).unwrap();
        assert_eq!((dims.width, dims.height), (0x120, 0x258));
        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&300i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-200i32).to_le_bytes());
        let dims = image_dimensions(&bmp).unwrap();
        assert_eq!((dims.width, dims.height), (300, 200));
    }

    #[test]
    fn jpeg_dimensions() {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0x00, 0x00];
        jpeg.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 0x08]);
        jpeg.extend_from_slice(&100u16.to_be_bytes());
        jpeg.extend_from_slice(&200u16.to_be_bytes());
        jpeg.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        let dims = image_dimensions(&jpeg).unwrap();
        assert_eq!((dims.width, dims.height, dims.format), (200, 100, "JPEG"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(image_dimensions(b"").is_none());
        assert!(image_dimensions(b"not an image at all").is_none());
        assert!(image_dimensions(b"\x89PNG\r\n\x1a\nshort").is_none());
    }
}
