//! Only the explicitly selected local sync folder gets a ciphertext file.
//! Reject remote aliases, non-files and data-less placeholders. The key
//! is kept outside the shared tree. No settings or network client here.
use super::{decode, validate, Issue, LocalAffinityHistory, Plan, MAX_BYTES};
use crate::{resolume, smart_assist::portable};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, File, Metadata},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

const HEADER: &[u8; 8] = b"VCMEM\x01\r\n";
const KEY_HEADER: &[u8; 8] = b"VCKEY\x01\r\n";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const MAX_DISK: u64 = MAX_BYTES + (HEADER.len() + NONCE_LEN + 16) as u64;
type Key = aead::LessSafeKey;

// A ready local cloud placeholder is not a symlink. Do not allow generic
// reparse points (including junctions), or any placeholder for key files.
#[cfg(windows)]
fn hydrated_cloud(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::{
            Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW},
            System::SystemServices::{IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_CLOUD_MASK},
        },
    };
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) || name.contains(&42) {
        return false;
    }
    name.push(0);
    let mut entry = WIN32_FIND_DATAW::default();
    // SAFETY: The input is an owned NUL-terminated path and the output is
    // a live WIN32_FIND_DATAW for the duration of the synchronous call.
    unsafe {
        let Ok(find) = FindFirstFileW(PCWSTR(name.as_ptr()), &mut entry) else {
            return false;
        };
        let _ = FindClose(find);
    }
    entry.dwReserved0 & !IO_REPARSE_TAG_CLOUD_MASK == IO_REPARSE_TAG_CLOUD
}

fn allowed(meta: &Metadata, _path: &Path, _shared: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attr = meta.file_attributes();
        // No device, offline file or recall on open/data access.
        if attr & (0x40 | 0x1000 | 0x40000 | 0x400000) != 0 {
            return false;
        }
        if resolume::is_link(meta) {
            return _shared && hydrated_cloud(_path);
        }
    }
    #[cfg(target_os = "macos")]
    if std::os::macos::fs::MetadataExt::st_flags(meta) & 0x4000_0000 != 0 {
        return false;
    }
    !resolume::is_link(meta)
}

fn directory(path: &Path, shared: bool) -> Result<PathBuf, Issue> {
    if !path.is_absolute() || !portable::local_mount(path) || path.components().count() > 48 {
        return Err(Issue::Folder);
    }
    let mut part = PathBuf::new();
    for c in path.components() {
        if matches!(c, Component::ParentDir | Component::CurDir) {
            return Err(Issue::Folder);
        }
        part.push(c.as_os_str());
        if matches!(c, Component::Normal(_)) {
            let m = resolume::ancestor_metadata(&part).map_err(|_| Issue::Folder)?;
            if !m.is_dir() || !allowed(&m, &part, shared) {
                return Err(Issue::Folder);
            }
        }
    }
    fs::canonicalize(path).map_err(|_| Issue::Folder)
}

fn contains(dir: &Path, child: &Path) -> bool {
    // Also disallow case-only aliases on case-insensitive APFS and Windows.
    let dir = dir.to_string_lossy().to_lowercase();
    child
        .ancestors()
        .any(|p| p.to_string_lossy().to_lowercase() == dir)
}

pub(super) struct Files {
    key: PathBuf,
    pub(super) store: PathBuf,
}

impl Files {
    pub(super) fn check(plan: &Plan) -> Result<Self, Issue> {
        let shared = directory(&plan.folder, true)?;
        let private = directory(&plan.profile, false)?;
        if shared.parent().is_none() || contains(&shared, &private) || contains(&private, &shared) {
            return Err(Issue::Separate);
        }
        if !plan
            .key
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vckey"))
            || !portable::local_mount(&plan.key)
        {
            return Err(Issue::Key);
        }
        let parent =
            directory(plan.key.parent().ok_or(Issue::Key)?, false).map_err(|_| Issue::Key)?;
        if contains(&shared, &parent) {
            return Err(Issue::Separate);
        }
        let key = parent.join(plan.key.file_name().ok_or(Issue::Key)?);
        let store = shared.join("VoidCast.vcmemory");
        if (plan.protected)(&shared) || (plan.protected)(&key) {
            return Err(Issue::Folder);
        }
        Ok(Self { key, store })
    }

    pub(super) fn create_key(&self, stop: &AtomicBool) -> Result<(), Issue> {
        if read_blob(&self.store)?.is_some() {
            return Err(Issue::Existing);
        }
        let mut bytes = Zeroizing::new([0_u8; KEY_HEADER.len() + KEY_LEN]);
        bytes[..KEY_HEADER.len()].copy_from_slice(KEY_HEADER);
        SystemRandom::new()
            .fill(&mut bytes[KEY_HEADER.len()..])
            .map_err(|_| Issue::Key)?;
        let mut tmp = tempfile::NamedTempFile::new_in(self.key.parent().ok_or(Issue::Key)?)
            .map_err(|_| Issue::Key)?;
        tmp.write_all(bytes.as_ref())
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|_| Issue::Key)?;
        if stop.load(Ordering::Acquire) {
            return Err(Issue::Cancelled);
        }
        tmp.persist_noclobber(&self.key).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                Issue::Exists
            } else {
                Issue::Key
            }
        })?;
        Ok(())
    }

    pub(super) fn read_key(&self) -> Result<Key, Issue> {
        let size = (KEY_HEADER.len() + KEY_LEN) as u64;
        let mut file = regular(&self.key, false, size)
            .map_err(|_| Issue::Key)?
            .ok_or(Issue::Key)?;
        let mut bytes = Zeroizing::new([0_u8; KEY_HEADER.len() + KEY_LEN]);
        file.read_exact(bytes.as_mut()).map_err(|_| Issue::Key)?;
        if !bytes.starts_with(KEY_HEADER) || bytes[KEY_HEADER.len()..].iter().all(|b| *b == 0) {
            return Err(Issue::Key);
        }
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &bytes[KEY_HEADER.len()..])
            .map_err(|_| Issue::Key)?;
        Ok(Key::new(key))
    }
}

fn regular(path: &Path, shared: bool, cap: u64) -> Result<Option<File>, Issue> {
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Issue::Folder),
        Ok(m) => m,
    };
    if !m.is_file() || !allowed(&m, path, shared) {
        return Err(Issue::Folder);
    }
    if m.len() > cap {
        return Err(Issue::Damaged);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .share_mode(1)
            .custom_flags(0x0010_0000 | if shared { 0 } else { 0x0020_0000 });
    }
    let file = options.open(path).map_err(|_| Issue::Folder)?;
    let after = file.metadata().map_err(|_| Issue::Folder)?;
    if !after.is_file() || !allowed(&after, path, shared) || after.len() != m.len() {
        return Err(Issue::Changed);
    }
    Ok(Some(file))
}

pub(super) fn read_blob(path: &Path) -> Result<Option<Vec<u8>>, Issue> {
    let Some(file) = regular(path, true, MAX_DISK)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(MAX_DISK + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Issue::Folder)?;
    if bytes.len() as u64 > MAX_DISK {
        return Err(Issue::Damaged);
    }
    Ok(Some(bytes))
}

pub(super) fn seal(key: &Key, h: &LocalAffinityHistory) -> Result<Vec<u8>, Issue> {
    validate(h).map_err(|_| Issue::Damaged)?;
    let mut body = Zeroizing::new(serde_json::to_vec(h).map_err(|_| Issue::Damaged)?);
    if body.len() as u64 > MAX_BYTES || h.enabled {
        return Err(Issue::Damaged);
    }
    let mut nonce = [0_u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| Issue::Key)?;
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(HEADER),
        &mut *body,
    )
    .map_err(|_| Issue::Key)?;
    Ok([HEADER.as_slice(), &nonce, body.as_slice()].concat())
}

pub(super) fn open(key: &Key, raw: &[u8]) -> Result<LocalAffinityHistory, Issue> {
    if raw.len() as u64 > MAX_DISK
        || raw.len() < HEADER.len() + NONCE_LEN + 16
        || !raw.starts_with(HEADER)
    {
        return Err(Issue::Damaged);
    }
    let (nonce, ciphertext) = raw[HEADER.len()..].split_at(NONCE_LEN);
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| Issue::Damaged)?;
    let mut body = Zeroizing::new(ciphertext.to_vec());
    let bytes = key
        .open_in_place(nonce, aead::Aad::from(HEADER), body.as_mut_slice())
        .map_err(|_| Issue::Mismatch)?;
    let decoded = decode(bytes).map_err(|_| Issue::Damaged)?;
    if decoded.enabled {
        return Err(Issue::Damaged);
    }
    Ok(decoded)
}

pub(super) fn publish(
    path: &Path,
    prior: Option<&[u8]>,
    blob: &[u8],
    stop: &AtomicBool,
) -> Result<(), Issue> {
    if stop.load(Ordering::Acquire) {
        return Err(Issue::Cancelled);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or(Issue::Folder)?)
        .map_err(|_| Issue::Folder)?;
    // Never stage a byte of the plaintext in the sync folder.
    tmp.write_all(blob)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| Issue::Folder)?;
    if read_blob(path)?.as_deref() != prior {
        return Err(Issue::Changed);
    }
    if stop.load(Ordering::Acquire) {
        return Err(Issue::Cancelled);
    }
    if prior.is_none() {
        tmp.persist_noclobber(path).map_err(|_| Issue::Changed)?;
    } else {
        tmp.persist(path).map_err(|_| Issue::Folder)?;
    }
    Ok(())
}
