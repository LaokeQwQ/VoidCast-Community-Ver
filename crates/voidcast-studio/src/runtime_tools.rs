//! Studio helpers are bundled in Runtime/ or, in portable builds, beside Studio.
//! Never resolve a tool against PATH, the working directory or the open show.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Network,
    Transfer,
    #[cfg(any(test, feature = "gpui-ui"))]
    Spout,
}

impl Helper {
    pub(crate) fn path(self) -> io::Result<PathBuf> {
        let exe = env::current_exe()?;
        let root = exe
            .parent()
            .ok_or_else(|| io::Error::other("Missing Studio directory"))?;

        // Integration tests stage the video helpers separately or beside Cargo's deps/.
        #[cfg(test)]
        if matches!(self, Self::Spout | Self::Network) {
            if let Some(staged) = env::var_os("VOIDCAST_TEST_BIN_DIR") {
                return self.in_dir(Path::new(&staged));
            }
            if root.file_name() == Some(std::ffi::OsStr::new("deps")) {
                if let Some(profile) = root.parent() {
                    return self.in_dir(profile);
                }
            }
        }

        self.in_dir(root)
    }

    fn in_dir(self, root: &Path) -> io::Result<PathBuf> {
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an absolute Studio directory",
            ));
        }
        let stem = match self {
            Self::Network => "voidcast-network",
            Self::Transfer => "voidcast-transfer",
            #[cfg(any(test, feature = "gpui-ui"))]
            Self::Spout if cfg!(target_os = "macos") => "voidcast-syphon",
            #[cfg(any(test, feature = "gpui-ui"))]
            Self::Spout => "voidcast-spout",
        };
        let name = format!("{stem}{}", env::consts::EXE_SUFFIX);
        let runtime = root.join("Runtime");
        if plain_metadata(&runtime).is_some_and(|m| m.is_dir()) {
            let packaged = runtime.join(&name);
            if plain_metadata(&packaged).is_some_and(|m| m.is_file()) {
                return Ok(packaged);
            }
        }
        let portable = root.join(&name);
        if plain_metadata(&portable).is_some_and(|m| m.is_file()) {
            return Ok(portable);
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Missing {name} in Runtime or beside Studio"),
        ))
    }
}

fn plain_metadata(path: &Path) -> Option<fs::Metadata> {
    let meta = path.symlink_metadata().ok()?;
    #[cfg(windows)]
    {
        // Do not follow junctions or other reparse points out of the install.
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    Some(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_is_preferred_per_tool_with_portable_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("VoidCast 演出");
        let runtime = root.join("Runtime");
        fs::create_dir_all(&runtime).unwrap();
        for (tool, stem) in [
            (Helper::Network, "voidcast-network"),
            (Helper::Transfer, "voidcast-transfer"),
            #[cfg(target_os = "macos")]
            (Helper::Spout, "voidcast-syphon"),
            #[cfg(not(target_os = "macos"))]
            (Helper::Spout, "voidcast-spout"),
        ] {
            let name = format!("{stem}{}", env::consts::EXE_SUFFIX);
            let portable = root.join(&name);
            let packaged = runtime.join(&name);
            fs::write(&portable, b"").unwrap();
            fs::create_dir(&packaged).unwrap();
            assert_eq!(tool.in_dir(&root).unwrap(), portable);
            fs::remove_dir(&packaged).unwrap();
            assert_eq!(tool.in_dir(&root).unwrap(), portable);
            fs::write(&packaged, b"").unwrap();
            assert_eq!(tool.in_dir(&root).unwrap(), packaged);
            fs::remove_file(&portable).unwrap();
            assert_eq!(tool.in_dir(&root).unwrap(), packaged);
        }
    }

    #[test]
    fn no_relative_or_missing_tool_fallback() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(
            Helper::Network.in_dir(Path::new(".")).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            Helper::Network.in_dir(temp.path()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
