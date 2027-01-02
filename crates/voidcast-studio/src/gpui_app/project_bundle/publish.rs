//! A same-parent directory rename is the only publication point. In
//! particular, a plain Unix rename can replace an *empty* existing folder.
//! Use an exclusive rename even after checking the proposed display name.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn destination(parent: &Path) -> io::Result<PathBuf> {
    for index in 1..=999 {
        let name = if index == 1 {
            "VoidCast Show".to_owned()
        } else {
            format!("VoidCast Show {index}")
        };
        let path = parent.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(windows)]
pub(super) fn exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::MoveFileW};
    // Only normalized local absolute paths reach this function. Support long
    // drive paths even if the shell has not enabled long-path awareness.
    let wide = |path: &Path| -> Vec<u16> {
        r"\\?\"
            .encode_utf16()
            .chain(path.as_os_str().encode_wide())
            .chain(Some(0))
            .collect()
    };
    let from = wide(from);
    let to = wide(to);
    // SAFETY: both immutable NUL-terminated UTF-16 buffers outlive the call.
    unsafe { MoveFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr())) }
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    // SAFETY: both NUL-terminated path buffers remain live through renamex_np.
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let rc = {
        use std::ffi::{c_char, c_int, c_uint};
        unsafe extern "C" {
            fn renameat2(
                oldfd: c_int,
                old: *const c_char,
                newfd: c_int,
                new: *const c_char,
                flags: c_uint,
            ) -> c_int;
        }
        const AT_FDCWD: c_int = -100;
        const RENAME_NOREPLACE: c_uint = 1;
        // SAFETY: both NUL-terminated paths outlive this syscall.
        unsafe {
            renameat2(
                AT_FDCWD,
                from.as_ptr(),
                AT_FDCWD,
                to.as_ptr(),
                RENAME_NOREPLACE,
            )
        }
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(super) fn exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
