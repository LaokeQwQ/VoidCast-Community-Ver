//! Only the original interactive NDI redistributable may be launched. This
//! runs on a worker after an explicit click, never on startup or discovery.
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_CANCELLED, RPC_E_CHANGED_MODE},
        Storage::FileSystem::{
            GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};

const NAME: &str = "NDI 6 Runtime.exe";
const SIZE: u64 = 11_277_792;
const SHA256: &str = "5972cca54649039318ff5f167fd9940270cafc09678b01e0c35695382270a144";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Opened,
    NotBundled,
    Cancelled,
    Failed,
}

// Refuse UNC, device names, mapped network drives and reparse points. Open
// each directory before descending, denying renames for the entire launch.
fn pin_local(directory: &Path) -> Option<Vec<File>> {
    let mut parts = directory.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let mut path = PathBuf::from(format!("{}:\\", char::from(drive)));
    // SAFETY: a NUL-terminated drive root, live for this call. Accept only
    // DRIVE_REMOVABLE, DRIVE_FIXED and DRIVE_RAMDISK.
    if !matches!(
        unsafe { GetDriveTypeW(&HSTRING::from(path.as_path())) },
        2 | 3 | 6
    ) {
        return None;
    }
    let mut pins = Vec::new();
    for part in parts {
        let Component::Normal(name) = part else {
            return None;
        };
        path.push(name);
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
            .ok()?;
        let meta = handle.metadata().ok()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return None;
        }
        pins.push(handle);
    }
    Some(pins)
}

fn verified(directory: &Path, size: u64, digest: &str) -> Option<Vec<File>> {
    let mut pins = pin_local(directory)?;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(directory.join(NAME))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || meta.len() != size
    {
        return None;
    }
    let mut hash = Sha256::new();
    if std::io::copy(&mut file, &mut hash).ok()? != size
        || format!("{:x}", hash.finalize()) != digest
    {
        return None;
    }
    pins.push(file);
    Some(pins)
}

pub(super) fn launch() -> Outcome {
    let Some(directory) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("Runtime")))
    else {
        return Outcome::NotBundled;
    };
    let Some(_pins) = verified(&directory, SIZE, SHA256) else {
        return Outcome::NotBundled;
    };
    let installer = HSTRING::from(directory.join(NAME).as_path());
    let cwd = HSTRING::from(directory.as_path());
    // SAFETY: the absolute executable and working directory remain live and
    // pinned until the shell returns. No arguments, quiet flags or elevation
    // override. Balance COM only when we initialized it on this worker.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if com.is_err() && com != RPC_E_CHANGED_MODE {
            return Outcome::Failed;
        }
        let result = ShellExecuteW(
            None,
            w!("open"),
            &installer,
            PCWSTR::null(),
            &cwd,
            SW_SHOWNORMAL,
        );
        let status = if result.0 as isize > 32 {
            Outcome::Opened
        } else if GetLastError() == ERROR_CANCELLED {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        };
        if com.is_ok() {
            CoUninitialize();
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::windows::fs::{symlink_dir, symlink_file},
    };

    const DATA: &[u8] = b"not an executable";

    fn verify_fixture(directory: &Path) -> Option<Vec<File>> {
        verified(
            directory,
            DATA.len() as u64,
            &format!("{:x}", Sha256::digest(DATA)),
        )
    }

    #[test]
    fn rejects_unqualified_network_and_parent_paths_before_use() {
        for path in [
            r"runtime",
            r"C:runtime",
            r"\\server\share\runtime",
            r"\\?\UNC\server\share\runtime",
            r"C:\..\runtime",
        ] {
            assert!(pin_local(Path::new(path)).is_none());
        }
    }

    #[test]
    fn missing_short_or_modified_bundle_cannot_launch() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path();
        let path = directory.join(NAME);
        assert!(verify_fixture(directory).is_none());
        fs::write(&path, b"short").unwrap();
        assert!(verify_fixture(directory).is_none());
        fs::write(&path, vec![0; DATA.len()]).unwrap();
        assert!(verify_fixture(directory).is_none());
        fs::write(&path, DATA).unwrap();
        assert!(verified(directory, SIZE, SHA256).is_none());
    }

    #[test]
    fn validated_file_and_parent_remain_pinned_until_dispatch_finishes() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("演出 runtime");
        fs::create_dir(&directory).unwrap();
        let path = directory.join(NAME);
        fs::write(&path, DATA).unwrap();
        let guards = verify_fixture(&directory).unwrap();
        assert_eq!(fs::read(&path).unwrap(), DATA);
        assert!(fs::write(&path, b"changed").is_err());
        assert!(fs::rename(&path, directory.join("replaced")).is_err());
        assert!(fs::rename(&directory, temp.path().join("moved")).is_err());
        drop(guards);
        fs::write(path, b"changed").unwrap();
    }

    #[test]
    fn aliases_are_not_accepted_even_if_the_target_bytes_match() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("runtime");
        fs::create_dir(&directory).unwrap();
        let real = directory.join(NAME);
        fs::write(&real, DATA).unwrap();
        let link = temp.path().join("alias");
        // Windows may require Developer Mode or a symlink privilege.
        if let Err(e) = symlink_dir(&directory, &link) {
            assert_eq!(e.raw_os_error(), Some(1314), "{e}");
            return;
        }
        assert!(verify_fixture(&link).is_none());
        symlink_file(real, temp.path().join(NAME)).unwrap();
        assert!(verify_fixture(temp.path()).is_none());
    }
}
