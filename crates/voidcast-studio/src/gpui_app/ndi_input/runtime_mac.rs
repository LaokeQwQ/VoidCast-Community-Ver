//! The original NDI installer is an optional, sealed application resource.
//! Called on a worker after a click in F8. Never install it on app startup.
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NAME: &str = "libNDI_for_Mac.pkg";
const SIZE: u64 = 4_794_396;
const SHA256: &str = "b6ee5bba56b561877ce8493cf14392fe9b20941428e2c54490cf37cec23e7a93";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Opened,
    NotBundled,
    Cancelled,
    Failed,
}

fn verified(exe: &Path, size: u64, digest: &str) -> Option<(PathBuf, File)> {
    let bin = exe.parent()?;
    let contents = bin.parent()?;
    let app = contents.parent()?;
    if !exe.is_absolute()
        || app.extension()? != "app"
        || contents.file_name()? != "Contents"
        || bin.file_name()? != "MacOS"
    {
        return None;
    }
    let resources = contents.join("Resources");
    let runtime = resources.join("Runtime");
    for directory in [app, contents, bin, &resources, &runtime] {
        if !directory.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }
    let package = runtime.join(NAME);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&package)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() != size {
        return None;
    }
    let mut hash = Sha256::new();
    if io::copy(&mut (&file).take(size + 1), &mut hash).ok()? != size
        || format!("{:x}", hash.finalize()) != digest
    {
        return None;
    }
    let current = package.symlink_metadata().ok()?;
    if current.dev() != meta.dev() || current.ino() != meta.ino() {
        return None;
    }
    Some((package, file))
}

pub(super) fn launch() -> Outcome {
    let Some((path, _file)) = std::env::current_exe()
        .ok()
        .and_then(|exe| verified(&exe, SIZE, SHA256))
    else {
        return Outcome::NotBundled;
    };
    // Request the interactive Apple Installer, not a file association or the
    // command-line installer. Dispatch does not imply successful installation.
    let result = Command::new("/usr/bin/open")
        .arg("-a")
        .arg("/System/Library/CoreServices/Installer.app")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match result {
        Ok(status) if status.success() => Outcome::Opened,
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Outcome::Cancelled,
        _ => Outcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    const DATA: &[u8] = b"installer fixture";

    fn fixture(dir: &Path) -> (PathBuf, PathBuf) {
        let contents = dir.join("模拟 Applications/VoidCast Community.app/Contents");
        let exe = contents.join("MacOS/voidcast-studio");
        let path = contents.join("Resources/Runtime").join(NAME);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&exe, b"test").unwrap();
        (exe, path)
    }

    fn accepted(exe: &Path) -> Option<PathBuf> {
        let digest = format!("{:x}", Sha256::digest(DATA));
        verified(exe, DATA.len() as u64, &digest).map(|(path, _)| path)
    }

    #[test]
    fn only_accepts_the_original_resource_in_its_application_bundle() {
        let temp = tempfile::tempdir().unwrap();
        let (exe, path) = fixture(temp.path());
        assert!(accepted(&exe).is_none());
        fs::write(&path, b"short").unwrap();
        assert!(accepted(&exe).is_none());
        fs::write(&path, [0; DATA.len()]).unwrap();
        assert!(accepted(&exe).is_none());
        fs::write(&path, DATA).unwrap();
        assert_eq!(accepted(&exe), Some(path));
        assert!(verified(&exe, SIZE, SHA256).is_none());
        assert!(accepted(&temp.path().join("voidcast-studio")).is_none());
    }

    #[test]
    fn rejects_a_link_to_another_package_or_runtime_directory() {
        let temp = tempfile::tempdir().unwrap();
        let (exe, path) = fixture(temp.path());
        let external = temp.path().join(NAME);
        fs::write(&external, DATA).unwrap();
        symlink(&external, &path).unwrap();
        assert!(accepted(&exe).is_none());
        fs::remove_file(&path).unwrap();
        let directory = path.parent().unwrap();
        fs::remove_dir(directory).unwrap();
        symlink(temp.path(), directory).unwrap();
        assert!(accepted(&exe).is_none());
    }
}
