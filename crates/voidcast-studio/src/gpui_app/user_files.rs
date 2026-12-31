//! A sample or lesson may live inside the app. Its parent is not a
//! suitable directory for the artist's files, even if it is writable.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn windows_client() -> Option<&'static [PathBuf; 2]> {
    static ROOT: OnceLock<Option<[PathBuf; 2]>> = OnceLock::new();
    ROOT.get_or_init(|| {
        if !cfg!(windows) {
            return None;
        }
        let executable = std::env::current_exe().ok()?;
        let dir = executable.parent()?;
        if dir.parent().is_none() || !dir.join("Runtime").is_dir() || !dir.join("Lessons").is_dir()
        {
            return None;
        }
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
        Some([dir.to_owned(), canonical])
    })
    .as_ref()
}

/// Queueing a batch must not stat each of the artist's source paths on
/// the UI thread. The worker also checks the resolved destination.
pub(super) fn in_app(path: &Path) -> bool {
    path.ancestors()
        .any(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        || windows_client().is_some_and(|roots| roots.iter().any(|r| path.starts_with(r)))
}

// Resolve the existing parent too: a new export does not yet have a
// canonical path. Never perform these filesystem checks in a paint loop.
pub(super) fn protected(path: &Path) -> bool {
    if in_app(path) {
        return true;
    }
    if !cfg!(target_os = "macos") && windows_client().is_none() {
        return false;
    }
    for ancestor in path.ancestors().take(2) {
        if std::fs::canonicalize(ancestor).is_ok_and(|real| in_app(&real)) {
            return true;
        }
    }
    false
}

pub(super) fn save_folder(current: Option<&Path>) -> PathBuf {
    preferred(current, crate::file_browser::user_home_dir().as_deref())
        .unwrap_or_else(crate::preferences::studio_dir)
}

fn preferred(current: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let ok = |path: &Path| path.parent().is_some() && !protected(path) && path.is_dir();
    if let Some(folder) = current.and_then(Path::parent).filter(|dir| ok(dir)) {
        return Some(folder.to_owned());
    }
    let home = home?;
    let docs = home.join("Documents");
    if ok(&docs) {
        return Some(docs);
    }
    ok(home).then(|| home.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protect_resources_even_if_the_selected_file_does_not_exist() {
        assert!(protected(Path::new(
            "VJ.app/Contents/Resources/Lessons/光球/my cut.mov"
        )));
        assert!(protected(Path::new("Applications/VJ.APP/Contents/MacOS")));
        assert!(!protected(Path::new("artist.app.media/夜场.mov")));
        assert!(!protected(Path::new("DJ/应用.app.voidshow")));
    }

    #[test]
    fn first_save_does_not_depend_on_the_launch_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let docs = dir.join("Documents");
        let folder = dir.join("VoidCast Community.app");
        let own = dir.join("舞池");
        assert_eq!(preferred(None, Some(&dir)), Some(dir.clone()));
        for path in [&docs, &folder, &own] {
            std::fs::create_dir(path).unwrap();
        }
        assert_eq!(preferred(None, Some(&dir)), Some(docs.clone()));
        assert_eq!(
            preferred(Some(&folder.join("example.voidshow")), Some(&dir)),
            Some(docs.clone())
        );
        assert_eq!(
            preferred(Some(&own.join("friday.voidshow")), Some(&dir)),
            Some(own.clone())
        );
    }
}
