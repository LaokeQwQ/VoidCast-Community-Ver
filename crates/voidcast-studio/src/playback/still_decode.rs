//! Optional still preheat. Only call on the dedicated worker. A miss never
//! supplies a replacement image or prevents an ordinary, explicit launch.
use super::{static_picture, Pixels};
use crate::resolume::{is_link, local_reference};
use image::{codecs::png::PngDecoder, codecs::webp::WebPDecoder, ImageDecoder, ImageFormat};
use std::{
    fs::{self, File},
    io::BufReader,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};
use voidcast_native::media::{
    LocalMediaPlayer, MediaKind, MediaMetadata, THUMB_HEIGHT, THUMB_WIDTH,
};

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SOURCE_PIXELS: u64 = 16 * 1024 * 1024;

#[cfg(windows)]
fn local_disk(name: &str) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let [letter, b':', b'/' | b'\\', ..] = name.as_bytes() else {
        return false;
    };
    if !letter.is_ascii_alphabetic() {
        return false;
    }
    let root = [u16::from(*letter), 58, 92, 0];
    // SAFETY: root is a live, NUL-terminated UTF-16 drive root. Only accept
    // removable/fixed drives; never stat the contents of a mapped share.
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3)
}

#[cfg(not(windows))]
fn local_disk(_: &str) -> bool {
    // As in On-Air preflight, skip mounts we cannot verify as local.
    false
}

fn local_path(raw: &str) -> Option<&Path> {
    let name = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if !static_picture(name)
        || !local_reference(&name.replace('\\', "/"))
        || name
            .split(['/', '\\'])
            .any(|part| part.ends_with(['.', ' ']))
        || !local_disk(name)
    {
        return None;
    }
    Some(Path::new(name))
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        match part {
            Component::ParentDir => return None,
            Component::Normal(_) => {
                let m = fs::symlink_metadata(&current).ok()?;
                if is_link(&m) {
                    return None;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    // Device, offline, recall on open, or recall on data access.
                    if m.file_attributes() & (0x40 | 0x1000 | 0x40000 | 0x400000) != 0 {
                        return None;
                    }
                }
                if current == path {
                    return (m.is_file() && (1..=MAX_FILE_BYTES).contains(&m.len()))
                        .then_some((m.len(), m.modified().ok()?));
                }
                if !m.is_dir() {
                    return None;
                }
            }
            _ => {}
        }
    }
    None
}

// Native's still loader returns frame zero even for APNG / animated WebP.
// Inspect the actual container first; a filename or is_animated alone is insufficient.
fn check_header(file: &File, path: &Path) -> Option<()> {
    let mut reader = image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let kind = reader.format()?;
    if kind != ImageFormat::from_path(path).ok()? {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let (w, h) = match kind {
        ImageFormat::Png => {
            let png = PngDecoder::with_limits(reader.into_inner(), limits).ok()?;
            if png.is_apng().ok()? {
                return None;
            }
            png.dimensions()
        }
        ImageFormat::WebP => {
            let webp = WebPDecoder::new(reader.into_inner()).ok()?;
            if webp.has_animation() {
                return None;
            }
            webp.dimensions()
        }
        ImageFormat::Jpeg | ImageFormat::Bmp => {
            reader.limits(limits);
            reader.into_dimensions().ok()?
        }
        _ => return None,
    };
    (w.max(h) <= 16384 && (1..=MAX_SOURCE_PIXELS).contains(&(u64::from(w) * u64::from(h))))
        .then_some(())
}

/// Metadata, the unletterboxed BGRA source, then the native browser thumbnail.
pub(super) fn decode(
    path: &str,
    width: u32,
    cancel: &AtomicBool,
) -> Option<(MediaMetadata, Pixels, Pixels)> {
    if cancel.load(Ordering::Acquire) || !matches!(width, 1280 | 1920 | 3840) {
        return None;
    }
    let local = local_path(path)?;
    let before = stamp(local)?;
    let mut opts = File::options();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Hold a shared-read handle so the native reopen can't race a writer
        // or a replacement of this file. A busy file is simply not warmed.
        opts.share_mode(1);
    }
    let file = opts.open(local).ok()?;
    let opened = file.metadata().ok()?;
    if cancel.load(Ordering::Acquire)
        || !opened.is_file()
        || (opened.len(), opened.modified().ok()?) != before
    {
        return None;
    }
    check_header(&file, local)?;
    let player = LocalMediaPlayer::open_reference_at(local, 0., width, cancel).ok()?;
    if cancel.load(Ordering::Acquire)
        || player.kind() != MediaKind::Image
        || stamp(local)? != before
    {
        return None;
    }
    let mut meta = player.metadata().clone();
    let (w, h, bytes) = player.initial_frame()?;
    let thumb = player.thumbnail()?;
    if meta.is_animated
        || (thumb.0, thumb.1) != (THUMB_WIDTH, THUMB_HEIGHT)
        || thumb.2.len() != (THUMB_WIDTH * THUMB_HEIGHT * 4) as usize
        || (meta.width, meta.height) != (w, h)
        || !(1..=width).contains(&w)
        || !(1..=width).contains(&h)
        || w * h > width * (width / 16 * 9)
        || bytes.len() != (w as usize).checked_mul(h as usize)?.checked_mul(4)?
        || cancel.load(Ordering::Acquire)
    {
        return None;
    }
    meta.path = path.to_owned();
    Some((meta, (w, h, bytes), thumb))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn native_still_keeps_transparent_bgra_and_original_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("透明 场景.PNG");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([9, 22, 83, 128]))
            .save(&path)
            .unwrap();
        let cancel = AtomicBool::new(false);
        for p in [path.clone(), path.canonicalize().unwrap()] {
            let raw = p.to_str().unwrap();
            let (meta, (w, h, data), (tw, th, thumbnail)) = decode(raw, 1920, &cancel).unwrap();
            assert_eq!((tw, th, thumbnail.len()), (256, 144, 256 * 144 * 4));
            assert_eq!(meta.path, raw);
            assert_eq!((w, h), (1, 1));
            assert_eq!(data.as_slice(), &[83, 22, 9, 128]);
        }
        assert!(decode(path.to_str().unwrap(), 4096, &cancel).is_none());
        cancel.store(true, Ordering::Release);
        assert!(decode(path.to_str().unwrap(), 1920, &cancel).is_none());
    }

    #[test]
    fn ordinary_local_still_formats_decode_in_process() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        for ext in ["jpeg", "jpg", "bmp", "webp"] {
            let path = dir.path().join(format!("still.{ext}"));
            image::RgbImage::new(4, 2).save(&path).unwrap();
            let (meta, (w, h, bytes), thumb) =
                decode(path.to_str().unwrap(), 1280, &cancel).unwrap();
            assert_eq!(thumb.2.len(), 256 * 144 * 4);
            assert_eq!((w, h, bytes.len()), (4, 2, 32), "{ext}");
            assert!(!meta.is_animated);
        }
    }

    #[test]
    fn rejects_animation_bad_data_and_disguised_types() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.png");
        let raw = path.to_str().unwrap();
        let cancel = AtomicBool::new(false);
        image::RgbaImage::new(1, 1).save(&path).unwrap();
        let mut png = fs::read(&path).unwrap();
        let fake = path.with_extension("jpg");
        fs::write(&fake, &png).unwrap();
        assert!(decode(fake.to_str().unwrap(), 1280, &cancel).is_none());
        // A one-frame APNG: acTL and fcTL for 1x1 after IHDR, including CRCs.
        png.splice(
            33..33,
            [
                0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 0, 180, 45, 233, 160, 0, 0, 0, 26,
                102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
                0, 10, 0, 0, 90, 127, 48, 208,
            ],
        );
        fs::write(&path, &png).unwrap();
        assert!(PngDecoder::new(std::io::Cursor::new(png))
            .unwrap()
            .is_apng()
            .unwrap());
        assert!(decode(raw, 1280, &cancel).is_none());
        fs::write(&path, b"not an image").unwrap();
        assert!(decode(raw, 1280, &cancel).is_none());
        fs::write(&path, []).unwrap();
        assert!(decode(raw, 1280, &cancel).is_none());
    }

    #[test]
    fn nonlocal_and_special_paths_are_rejected_before_open() {
        for path in [
            r"\\host\share\a.png",
            r"\\?\UNC\host\share\a.png",
            r"\\.\pipe\a.png",
            "https://host/a.png",
            r"relative\a.jpg",
            r"C:\x\..\a.png",
            r"C:\x\CON.png",
            r"C:\x\image:stream.png",
            r"C:\x\image.gif",
        ] {
            assert!(local_path(path).is_none(), "{path}");
        }
    }
}
