//! Local preferences and playback history do not belong in a roaming profile.
//! All checks and the optional one-time import run on the history worker.
use super::*;
#[cfg(any(windows, target_os = "macos"))]
use crate::{resolume, smart_assist::portable};

pub(crate) fn directory() -> PathBuf {
    #[cfg(windows)]
    {
        if std::env::var_os("VOIDCAST_STUDIO_HOME").is_none_or(|v| v.is_empty()) {
            let base = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| {
                    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData/Local"))
                });
            if let Some(local) = base {
                let folder = local.join("VoidCast/Studio");
                let practice = std::env::args_os().skip(1).any(|arg| {
                    arg.to_str()
                        .is_some_and(crate::preferences::practice_argument)
                });
                return if practice {
                    folder.join("Practice")
                } else {
                    folder
                };
            }
        }
    }
    crate::preferences::studio_dir()
}

pub(super) fn local(path: &Path) -> io::Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        if !path.is_absolute() || path.components().count() > 48 || !portable::local_mount(path) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut part = PathBuf::new();
        for component in path.components() {
            use std::path::Component;
            if matches!(component, Component::ParentDir | Component::CurDir) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            part.push(component.as_os_str());
            if !matches!(component, Component::Normal(_)) {
                continue;
            }
            let meta = match resolume::ancestor_metadata(&part) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            #[cfg(windows)]
            let offline = {
                use std::os::windows::fs::MetadataExt;
                meta.file_attributes() & (0x40 | 0x1000 | 0x40000 | 0x400000) != 0
            };
            #[cfg(target_os = "macos")]
            let offline = std::os::macos::fs::MetadataExt::st_flags(&meta) & 0x4000_0000 != 0;
            if offline
                || resolume::is_link(&meta)
                || (if part == path {
                    !meta.is_file()
                } else {
                    !meta.is_dir()
                })
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = path;
    Ok(())
}

// The previous test build stored this one file next to studio.json.
// Preserve an existing local copy and the old version's file, never fetch
// a redirected profile. A cleared local history is a durable empty file.
pub(super) fn import_once(current: &Path, previous: &Path) {
    if current == previous
        || local(current).is_err()
        || !matches!(current.try_exists(), Ok(false))
        || local(previous).is_err()
        || !previous.is_file()
    {
        return;
    }
    let Ok(old) = load(previous) else {
        return;
    };
    let Some(dir) = current.parent() else {
        return;
    };
    let Ok(data) = serde_json::to_vec(&old) else {
        return;
    };
    if data.len() as u64 > MAX_BYTES || std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(mut tmp) = tempfile::NamedTempFile::new_in(dir) else {
        return;
    };
    if tmp
        .write_all(&data)
        .and_then(|_| tmp.as_file().sync_all())
        .is_ok()
    {
        let _ = tmp.persist_noclobber(current);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_file_is_read_only_and_never_reappears_after_clear() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join("old/profile.json");
        let new = t.path().join("new/profile.json");
        let mut history = LocalAffinityHistory {
            enabled: true,
            ..Default::default()
        };
        assert!(history.set_preference(&key(7), Some(Feedback::Favourite), 123));
        save(&old, &history).unwrap();
        let original = std::fs::read(&old).unwrap();
        import_once(&new, &old);
        assert_eq!(load(&new).unwrap(), history);
        history.clear();
        save(&new, &history).unwrap();
        import_once(&new, &old);
        assert_eq!(load(&new).unwrap(), history);
        assert_eq!(std::fs::read(&old).unwrap(), original);
    }
    #[test]
    fn no_file_is_created_just_by_opening_a_new_or_damaged_profile() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join("old.json");
        let new = t.path().join("new/profile.json");
        import_once(&new, &old);
        assert!(!new.exists());
        std::fs::write(&old, b"not history").unwrap();
        import_once(&new, &old);
        assert!(!new.exists());
    }
    #[cfg(windows)]
    #[test]
    fn local_history_rejects_unc_or_relative_paths_without_opening_them() {
        for name in [
            r"\\server\share\old.json",
            r"\\?\UNC\server\share\old.json",
            r"relative\old.json",
        ] {
            assert!(local(Path::new(name)).is_err());
        }
    }
}
