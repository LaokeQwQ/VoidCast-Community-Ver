//! Manual sync only. File tags identify sampled bytes, not exact file contents.
//! Never fall back to a filename, path hash or a different deck on a miss.
use super::materials::material_id;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{File, Metadata},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_FILES: usize = 80;
const FILE_BIT: u64 = 1 << 63;
const SAMPLES: u64 = 8;
const BLOCK: usize = 4096;

pub(crate) struct PortableMap {
    forward: HashMap<u64, u64>,
    reverse: HashMap<u64, u64>,
}

fn generator(id: u64) -> Option<u64> {
    material_id(None, Some(u8::try_from(id).ok()?))
}

impl PortableMap {
    pub(crate) fn to_portable(&self, local: u64) -> Option<u64> {
        generator(local).or_else(|| self.forward.get(&local).copied())
    }

    pub(crate) fn to_local(&self, portable: u64) -> Option<u64> {
        generator(portable).or_else(|| self.reverse.get(&portable).copied())
    }
}

/// Supply the current project only. Discard the entire operation on cancellation
/// or a time limit: a partial index can hide a duplicate.
pub(crate) fn build(files: &[(u64, PathBuf)], cancel: &AtomicBool) -> Option<PortableMap> {
    let start = Instant::now();
    let stopped = || cancel.load(Ordering::Acquire) || start.elapsed() >= Duration::from_secs(5);
    if files.len() > MAX_FILES || stopped() {
        return None;
    }
    // Repeated pads are one source. Two spellings for one local ID are
    // ambiguous even if one path turns out to be inaccessible.
    let mut paths = HashMap::new();
    for (id, path) in files {
        if *id & FILE_BIT != 0 {
            let entry = paths.entry(*id).or_insert(Some(path));
            if *entry != Some(path) {
                *entry = None;
            }
        }
    }
    let mut reverse = HashMap::new();
    for (local, source) in paths {
        if stopped() {
            return None;
        }
        let Some(path) = source else { continue };
        if path.as_os_str().len() > 4096 || material_id(path.to_str(), None) != Some(local) {
            continue;
        }
        if let Some(tag) = file_tag(path, &stopped) {
            reverse
                .entry(tag)
                .and_modify(|v| *v = None)
                .or_insert(Some(local));
        }
    }
    if stopped() {
        return None;
    }
    let reverse: HashMap<_, _> = reverse
        .into_iter()
        .filter_map(|(tag, local)| Some((tag, local?)))
        .collect();
    let forward = reverse.iter().map(|(&tag, &local)| (local, tag)).collect();
    Some(PortableMap { forward, reverse })
}

// Versioned, platform-independent layout. At most 32 KiB per file, never more
// than half of its length. Include both endpoints without multiplying u64s.
fn sample(reader: &mut (impl Read + Seek), len: u64, stopped: &impl Fn() -> bool) -> Option<u64> {
    if len < 64 {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"VoidCast/portable-material/v1\0");
    h.update(len.to_le_bytes());
    let mut buf = [0; BLOCK];
    let n = (len / (2 * SAMPLES)).min(BLOCK as u64);
    let tail = len - n;
    for i in 0..SAMPLES {
        let at = if i == SAMPLES - 1 {
            tail
        } else {
            (tail / (SAMPLES - 1)) * i
        };
        if stopped() || reader.seek(SeekFrom::Start(at)).ok()? != at || stopped() {
            return None;
        }
        let bytes = &mut buf[..n as usize];
        reader.read_exact(bytes).ok()?;
        h.update(bytes);
    }
    let hash = h.finalize();
    (!stopped()).then(|| u64::from_le_bytes(hash[..8].try_into().unwrap()) | FILE_BIT)
}

/// Both manual sync and audio inspection must validate the entire local path.
pub(crate) fn open_local_media(path: &Path, stopped: &impl Fn() -> bool) -> Option<File> {
    open_local_checked(path, stopped, crate::resolume::allowed_file)
}

/// The explicit rhythm picker also accepts audio. The deck and portable
/// tags keep their original extension policy; still images aren't rhythm inputs.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) const GROOVE_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "flac", "aac", "aif", "aiff", "ogg", "mov", "mp4", "m4v", "mkv", "webm",
    "avi", "hap", "dxv", "mpg", "mpeg", "mxf", "wmv", "flv", "ts", "mts", "m2ts", "3gp", "ogv",
];

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn open_local_groove(path: &Path, stopped: &impl Fn() -> bool) -> Option<File> {
    open_local_checked(path, stopped, |p| {
        p.extension().and_then(|v| v.to_str()).is_some_and(|ext| {
            GROOVE_EXTENSIONS
                .iter()
                .any(|v| v.eq_ignore_ascii_case(ext))
        })
    })
}

pub(crate) fn open_local_checked(
    path: &Path,
    stopped: &impl Fn() -> bool,
    allowed: impl FnOnce(&Path) -> bool,
) -> Option<File> {
    if stopped()
        || path.as_os_str().len() > 4096
        || !allowed(path)
        || path.components().count() > 48
        || !local_mount(path)
        || stopped()
    {
        return None;
    }
    // macOS can return /var/folders or /tmp from its file picker. Expand
    // only Apple's known root alias, then do the same volume check and
    // descriptor walk without following any user-created links.
    #[cfg(target_os = "macos")]
    for root in [Path::new("/var"), Path::new("/tmp")] {
        if let Ok(rest) = path.strip_prefix(root) {
            if let Some(private) = crate::resolume::system_temp_root(root) {
                let real = private.join(rest);
                if !local_mount(&real) || stopped() {
                    return None;
                }
                return open_regular(&real, stopped);
            }
        }
    }
    open_regular(path, stopped)
}

fn file_tag(path: &Path, stopped: &impl Fn() -> bool) -> Option<u64> {
    let mut file = open_local_media(path, stopped)?;
    let before = file.metadata().ok()?;
    if !before.is_file() {
        return None;
    }
    let tag = sample(&mut file, before.len(), stopped)?;
    let after = file.metadata().ok()?;
    if !same(&before, &after) {
        return None;
    }
    Some(tag)
}

pub(crate) fn same(a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() || !a.modified().is_ok_and(|t| b.modified().ok() == Some(t)) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino(), a.ctime(), a.ctime_nsec())
            != (b.dev(), b.ino(), b.ctime(), b.ctime_nsec())
        {
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn drive_path(path: &Path) -> Option<&str> {
    let value = path.to_str()?;
    let value = value.strip_prefix(r"\\?\").unwrap_or(value);
    let [letter, b':', b'/' | b'\\', ..] = value.as_bytes() else {
        return None;
    };
    if !letter.is_ascii_alphabetic()
        || value.split(['\\', '/']).any(|s| s.ends_with([' ', '.']))
        || !crate::resolume::local_reference(&value.replace('\\', "/"))
    {
        return None;
    }
    Some(value)
}

/// Volume only. The caller must check ancestors, file type and cloud flags.
#[cfg(windows)]
pub(crate) fn local_mount(path: &Path) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryDosDeviceW(name: *const u16, out: *mut u16, count: u32) -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let Some(value) = drive_path(path) else {
        return false;
    };
    let drive = u16::from(value.as_bytes()[0].to_ascii_uppercase());
    let mut buf = [0u16; 512];
    // SAFETY: Both literals are NUL-terminated. The output length is in u16s.
    let n = unsafe { QueryDosDeviceW([drive, 58, 0].as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 {
        return false;
    }
    let Some(end) = buf.iter().position(|&c| c == 0) else {
        return false;
    };
    let target = String::from_utf16_lossy(&buf[..end]);
    // Exclude mappings and SUBST aliases before asking the filesystem.
    target
        .strip_prefix(r"\Device\HarddiskVolume")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        && matches!(unsafe { GetDriveTypeW([drive, 58, 92, 0].as_ptr()) }, 2 | 3)
}

#[cfg(windows)]
fn open_regular(path: &Path, stopped: &impl Fn() -> bool) -> Option<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    // DEVICE | REPARSE_POINT | OFFLINE | RECALL_ON_OPEN | UNPINNED | RECALL_ON_DATA_ACCESS
    const BLOCKED: u32 = 0x40 | 0x400 | 0x1000 | 0x40000 | 0x100000 | 0x400000;
    // OPEN_REPARSE_POINT | OPEN_NO_RECALL
    const FLAGS: u32 = 0x0020_0000 | 0x0010_0000;
    let path = Path::new(drive_path(path)?);
    let mut parents = Vec::new();
    let mut current = PathBuf::new();
    for part in path.components() {
        if stopped() {
            return None;
        }
        current.push(part.as_os_str());
        if !matches!(part, std::path::Component::Normal(_)) {
            continue;
        }
        let leaf = current == path;
        let valid = |m: &Metadata| {
            m.file_attributes() & BLOCKED == 0 && if leaf { m.is_file() } else { m.is_dir() }
        };
        if !valid(&current.symlink_metadata().ok()?) {
            return None;
        }
        let mut opts = File::options();
        if leaf {
            opts.read(true).share_mode(1).custom_flags(FLAGS);
        } else {
            // Keep every ancestor open without FILE_SHARE_DELETE until the
            // regular file is open. Do not follow a redirected component.
            opts.access_mode(0x80)
                .share_mode(3)
                .custom_flags(FLAGS | 0x0200_0000);
        }
        let file = opts.open(&current).ok()?;
        if !valid(&file.metadata().ok()?) {
            return None;
        }
        if leaf {
            return Some(file);
        }
        parents.push(file);
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn mac_local(path: &str, mounts: impl Iterator<Item = (String, bool)>) -> bool {
    let path = path.to_lowercase();
    let in_tree = |dir: &str| {
        path == dir
            || path
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    if !path.starts_with('/')
        || path.contains("//")
        || path.split('/').any(|s| matches!(s, "." | ".."))
        || [
            "/net",
            "/network",
            "/home",
            "/dev",
            "/automount",
            "/system/volumes",
        ]
        .into_iter()
        .any(in_tree)
    {
        return false;
    }
    let mut root = false;
    let mut volume = !in_tree("/volumes");
    for (mount, local) in mounts {
        if mount == "/" {
            root = local;
        } else if in_tree(&mount) {
            if !local {
                return false;
            }
            if mount.starts_with("/volumes/") {
                volume = true;
            }
        }
    }
    root && volume
}

#[cfg(target_os = "macos")]
pub(crate) fn local_mount(path: &Path) -> bool {
    let Some(name) = path.to_str() else {
        return false;
    };
    if !crate::resolume::local_reference(name) {
        return false;
    }
    // MNT_NOWAIT reads the kernel's mount list without refreshing remote stats.
    // SAFETY: A null buffer requests the count, not any records.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if !(1..=512).contains(&count) {
        return false;
    }
    let cap = count as usize + 8;
    let mut volumes: Vec<libc::statfs> = Vec::with_capacity(cap);
    let bytes = (cap * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    // SAFETY: getfsstat initializes at most cap records. Reject a full (possibly
    // truncated) buffer instead of guessing about a missing network mount.
    let n = unsafe { libc::getfsstat(volumes.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    if n <= 0 || n as usize >= cap {
        return false;
    }
    unsafe { volumes.set_len(n as usize) };
    let field = |raw: &[libc::c_char]| {
        raw.iter()
            .take_while(|&&v| v != 0)
            .map(|&v| v as u8)
            .collect::<Vec<_>>()
    };
    let mounts = volumes.iter().map(|v| {
        let flags = v.f_flags as libc::c_int;
        let disk = flags & libc::MNT_LOCAL != 0
            && flags & libc::MNT_AUTOMOUNTED == 0
            && matches!(
                field(&v.f_fstypename).as_slice(),
                b"apfs" | b"hfs" | b"exfat" | b"msdos" | b"ntfs" | b"udf" | b"cd9660"
            );
        (
            String::from_utf8_lossy(&field(&v.f_mntonname)).to_lowercase(),
            disk,
        )
    });
    mac_local(name, mounts)
}

/// A cloud stub can advertise a non-zero logical size. Reject it before
/// ranking a folder as well as on the actual open, without fetching data.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac_dataless(flags: u32) -> bool {
    flags & 0x4000_0000 != 0
}

#[cfg(target_os = "macos")]
fn open_regular(path: &Path, stopped: &impl Fn() -> bool) -> Option<File> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    };
    let mut current = File::open("/").ok()?;
    let mut parts = path.strip_prefix("/").ok()?.components().peekable();
    while let Some(part) = parts.next() {
        if stopped() {
            return None;
        }
        let std::path::Component::Normal(value) = part else {
            return None;
        };
        let leaf = parts.peek().is_none();
        let name = std::ffi::CString::new(value.as_encoded_bytes()).ok()?;
        let mut info = std::mem::MaybeUninit::uninit();
        // SAFETY: The parent descriptor and component remain valid for both
        // calls. fstatat initializes the stat only on success.
        let parent = current.as_raw_fd();
        if unsafe {
            libc::fstatat(
                parent,
                name.as_ptr(),
                info.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return None;
        }
        let before = unsafe { info.assume_init() };
        let kind = if leaf { libc::S_IFREG } else { libc::S_IFDIR };
        if before.st_mode & libc::S_IFMT != kind || mac_dataless(before.st_flags) {
            return None;
        }
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | libc::O_NOCTTY
            | if leaf { 0 } else { libc::O_DIRECTORY };
        let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        // SAFETY: openat returned a new descriptor; File is its sole owner.
        current = unsafe { File::from_raw_fd(fd) };
        let meta = current.metadata().ok()?;
        if meta.dev() != before.st_dev as u64
            || meta.ino() != before.st_ino
            || mac_dataless(std::os::macos::fs::MetadataExt::st_flags(&meta))
        {
            return None;
        }
    }
    Some(current)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn local_mount(_: &Path) -> bool {
    false
}

#[cfg(not(any(windows, target_os = "macos")))]
fn open_regular(_: &Path, _: &impl Fn() -> bool) -> Option<File> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mac_cloud_only_clips_do_not_take_up_preview_slots() {
        assert!(mac_dataless(0x4000_0000));
        assert!(mac_dataless(0x4000_0001));
        assert!(!mac_dataless(0));
        assert!(!mac_dataless(0x8000_0001));
    }

    #[test]
    fn versioned_samples_fit_the_budget_and_stop_between_reads() {
        let bytes: Vec<_> = (0..=255u8).cycle().take(256 * 1024).collect();
        let len = bytes.len() as u64;
        let mut reader = Cursor::new(&bytes);
        let id = sample(&mut reader, len, &|| false);
        assert_eq!(id, Some(0xfab3_0056_a932_3c2b));
        assert_eq!(reader.position(), len);
        assert_ne!(sample(&mut reader, len - 1, &|| false), id);
        assert_eq!(sample(&mut reader, 0, &|| false), None);
        assert_eq!(sample(&mut reader, len + 1, &|| false), None);
        let polls = std::cell::Cell::new(0);
        assert_eq!(
            sample(&mut reader, len, &|| {
                polls.set(polls.get() + 1);
                polls.get() > 3
            }),
            None
        );
        assert!(reader.position() < len);
    }

    #[test]
    fn generators_never_require_a_file_or_forward_unknown_ids() {
        let cancel = AtomicBool::new(false);
        let map = build(&[], &cancel).unwrap();
        for id in [0, 2, 11, u64::from(crate::workspace::BEAT_DOT_SHADER)] {
            assert_eq!(map.to_portable(id), Some(id));
            assert_eq!(map.to_local(id), Some(id));
        }
        for id in [4, 256, u64::MAX] {
            assert_eq!(map.to_portable(id), None);
            assert_eq!(map.to_local(id), None);
        }
        assert!(build(&vec![(FILE_BIT, PathBuf::new()); MAX_FILES + 1], &cancel).is_none());
        cancel.store(true, Ordering::Release);
        assert!(build(&[], &cancel).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_temp_alias_is_usable_but_nested_links_are_not() {
        use std::{fs, os::unix::fs::symlink};
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let real = dir.path().canonicalize().unwrap();
        let picture = real.join("示例.mov");
        fs::write(&picture, [23u8; 128]).unwrap();
        let alias = Path::new("/tmp").join(real.file_name().unwrap());
        let tag = file_tag(&alias.join("示例.mov"), &|| false);
        assert!(tag.is_some());
        assert_eq!(tag, file_tag(&picture, &|| false));
        symlink(&picture, real.join("shortcut.mov")).unwrap();
        assert!(open_local_media(&alias.join("shortcut.mov"), &|| false).is_none());
        symlink(&real, real.join("nested")).unwrap();
        assert!(open_local_media(&alias.join("nested/示例.mov"), &|| false).is_none());
        assert!(open_local_media(&alias.join("示例.mov"), &|| true).is_none());
    }

    #[test]
    fn a_network_volume_must_not_fall_through_to_the_local_root() {
        let allowed = |name| {
            mac_local(
                name,
                [
                    ("/".into(), true),
                    ("/volumes/set".into(), true),
                    ("/volumes/set/linked".into(), false),
                    ("/users/shared/show".into(), false),
                ]
                .into_iter(),
            )
        };
        assert!(allowed("/Volumes/Set/demo.mov"));
        assert!(allowed("/Users/shared/showcase/example.mp4"));
        for p in [
            "/Volumes/Set-SMB/clip.mp4",
            "/Volumes/Set/Linked/clip.mp4",
            "/Users/Shared/Show/clip.mp4",
            "/Network/local/foo.png",
            "/net/x",
            "/home/automount",
            "/Volumes/Set/../part",
            "//Share/a",
        ] {
            assert!(!allowed(p), "{p}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_rejects_devices_streams_and_network_lexically() {
        for p in [
            r"\\machine\share\file.mov",
            r"\\?\UNC\server\share\x.png",
            r"\\.\PhysicalDrive0",
            r"C:\aux.mp4",
            r"C:\x\LPT1.mov",
            r"C:\xy.png:stream.mp4",
            r"C:\offline \video.mov",
            r"C:\..\video.mov",
            "file:///remote.mov",
        ] {
            assert!(drive_path(Path::new(p)).is_none(), "{p}");
        }
        assert!(drive_path(Path::new(r"\\?\C:\show\素材.mov")).is_some());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn rhythm_pick_does_not_expand_deck_inspection_or_portable_file_tags() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let file = |ext: &str| {
            let path = root.join(format!("source.{ext}"));
            std::fs::write(&path, [1; 80]).unwrap();
            path
        };
        for ext in ["WAV", "mp3", "m4a", "flac", "aac", "aif", "aiff", "ogg"] {
            let path = file(ext);
            assert!(open_local_groove(&path, &|| false).is_some());
            assert!(open_local_groove(&path, &|| true).is_none());
            assert!(open_local_media(&path, &|| false).is_none());
            assert!(file_tag(&path, &|| false).is_none());
        }
        for ext in ["jpg", "png", "gif", "webp"] {
            let path = file(ext);
            assert!(open_local_media(&path, &|| false).is_some());
            assert!(open_local_groove(&path, &|| false).is_none());
        }
        let movie = file("mp4");
        assert!(open_local_media(&movie, &|| false).is_some());
        assert!(open_local_groove(&movie, &|| false).is_some());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn mapping_uses_only_current_unique_local_bindings_and_sampled_content() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let entry = |name: &str| {
            let path = dir.join(name);
            (material_id(path.to_str(), None).unwrap(), path)
        };
        let a = entry("clip.mov");
        let b = entry("renamed.png");
        let c = entry("other.mov");
        let cancelled = AtomicBool::new(false);
        let bytes: Vec<_> = (0..=255u8).cycle().take(256 * 1024).collect();
        for (_, p) in [&a, &b, &c] {
            fs::write(p, &bytes).unwrap();
        }
        let src = build(&[a.clone(), a.clone()], &cancelled).unwrap();
        let tag = src.to_portable(a.0).unwrap();
        assert_eq!(tag, 0xfab3_0056_a932_3c2b);
        let dst = build(std::slice::from_ref(&b), &cancelled).unwrap();
        assert_ne!(a.0, b.0);
        assert_eq!(dst.to_local(tag), Some(b.0));
        assert_eq!(dst.to_portable(a.0), None);
        let ambiguous = build(&[a.clone(), b.clone(), c.clone()], &cancelled).unwrap();
        assert_eq!(ambiguous.to_local(tag), None);
        assert_eq!(ambiguous.to_portable(a.0), None);
        let conflict = build(&[a.clone(), (a.0, b.1.clone())], &cancelled).unwrap();
        assert_eq!(conflict.to_local(tag), None);
        let mut changed = bytes;
        *changed.last_mut().unwrap() ^= 1;
        fs::write(&b.1, changed).unwrap();
        let dst = build(std::slice::from_ref(&b), &cancelled).unwrap();
        assert_eq!(dst.to_local(tag), None);
        assert_ne!(dst.to_portable(b.0), Some(tag));
        let missing = entry("missing.mov");
        assert_eq!(
            build(std::slice::from_ref(&missing), &cancelled)
                .unwrap()
                .to_portable(missing.0),
            None
        );
    }
}
