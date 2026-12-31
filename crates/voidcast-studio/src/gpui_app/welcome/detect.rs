//! First-run hints, not a composition index. Only stat well-known local paths;
//! never start Resolume or open an AVC, preferences file or media on discovery.
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Hint {
    #[default]
    None,
    Installed,
    Saved,
    Previous,
}

#[cfg(windows)]
fn fixed_disk(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [u16::from(letter), 58, 92, 0];
    // SAFETY: this is a terminated drive root, alive throughout the call.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 3 }
}

fn metadata(path: &Path) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_symlink() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and cloud placeholders are neither traversed nor hydrated.
        let skip = 0x400 | 0x1000 | 0x40000 | 0x400000;
        if meta.file_attributes() & skip != 0 {
            return None;
        }
    }
    Some(meta)
}

fn root_available(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    #[cfg(windows)]
    if !fixed_disk(path) {
        return false;
    }
    path.ancestors()
        .collect::<Vec<_>>()
        .iter()
        .rev()
        .all(|p| directory(p))
}

fn directory(path: &Path) -> bool {
    metadata(path).is_some_and(|meta| meta.is_dir())
}

fn regular(path: &Path) -> bool {
    metadata(path).is_some_and(|meta| meta.is_file())
}

fn installed(apps: &Path, edition: &str, product: &str) -> bool {
    let root = apps.join(product);
    #[cfg(target_os = "macos")]
    {
        let bundle = |dir: &Path| {
            let contents = dir.join("Contents");
            directory(dir) && directory(&contents) && regular(&contents.join("Info.plist"))
        };
        bundle(&apps.join(format!("{product}.app")))
            || (directory(&root)
                && [edition, product]
                    .iter()
                    .any(|name| bundle(&root.join(format!("{name}.app")))))
    }
    #[cfg(not(target_os = "macos"))]
    {
        directory(&root)
            && [edition, product]
                .iter()
                .any(|name| regular(&root.join(format!("{name}.exe"))))
    }
}

fn has_saved_composition(document_root: &Path, product: &str) -> bool {
    let parent = document_root.join(product);
    if !directory(&parent) {
        return false;
    }
    let folder = parent.join("Compositions");
    if !directory(&folder) {
        return false;
    }
    let Ok(entries) = fs::read_dir(&folder) else {
        return false;
    };
    // A hint is optional: stop after a small, non-recursive sample. Never
    // retain the file name or try to open a composition based on this hint.
    entries.take(96).flatten().any(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|ext| {
            ["avc", "avc6", "avc7"]
                .iter()
                .any(|suffix| ext.eq_ignore_ascii_case(suffix))
        }) && regular(&path)
    })
}

fn detect(roots: &[PathBuf], documents: Option<&Path>, support: Option<&Path>) -> Hint {
    const PRODUCTS: [(&str, &str); 2] =
        [("Arena", "Resolume Arena"), ("Avenue", "Resolume Avenue")];
    for apps in roots.iter().filter(|root| root_available(root)) {
        if PRODUCTS
            .iter()
            .any(|(edition, product)| installed(apps, edition, product))
        {
            return Hint::Installed;
        }
    }
    if let Some(docs) = documents.filter(|path| root_available(path)) {
        if PRODUCTS
            .iter()
            .any(|(_, product)| has_saved_composition(docs, product))
        {
            return Hint::Saved;
        }
    }
    if let Some(settings) = support.filter(|path| root_available(path)) {
        if PRODUCTS
            .iter()
            .any(|(_, product)| directory(&settings.join(product)))
        {
            return Hint::Previous;
        }
    }
    Hint::None
}

#[cfg(windows)]
fn documents() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY},
    };
    // SAFETY: the shell returns an allocated, nul-terminated path. Copy it
    // before freeing it. DONT_VERIFY avoids creating folders or testing shares.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DONT_VERIFY, None).ok()?;
        if p.is_null() {
            return None;
        }
        let result = std::ffi::OsString::from_wide(p.as_wide());
        CoTaskMemFree(Some(p.0.cast()));
        Some(PathBuf::from(result))
    }
}

#[cfg(windows)]
fn system_hint() -> Hint {
    let mut roots = Vec::new();
    for name in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(name).map(PathBuf::from) {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    // Local app data may remain after an uninstall. Only check the product
    // directory itself; no logs, caches or previous sessions are read.
    let support = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    if let Some(root) = &support {
        roots.push(root.join("Programs"));
    }
    let docs = documents()
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Documents")));
    detect(&roots, docs.as_deref(), support.as_deref())
}

#[cfg(target_os = "macos")]
fn system_hint() -> Hint {
    // Avoid eliciting a Documents permission dialog before the user opts in.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(path) = &home {
        roots.push(path.join("Applications"));
    }
    let support = home.map(|path| path.join("Library/Application Support"));
    detect(&roots, None, support.as_deref())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system_hint() -> Hint {
    let docs = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"));
    detect(&[], docs.as_deref(), None)
}

/// A portable or test profile must not inspect another user's Documents
/// or system-wide install. Its Applications directory may contain local hints.
pub(super) fn local_hint() -> Hint {
    if let Some(path) = std::env::var_os("VOIDCAST_STUDIO_HOME").filter(|v| !v.is_empty()) {
        let Ok(home) = std::path::absolute(path) else { return Hint::None; };
        return detect(
            &[home.join("Applications")],
            Some(&home.join("Documents")),
            Some(&home.join("Application Support")),
        );
    }
    system_hint()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_parent_paths_never_start_discovery() {
        assert!(!root_available(Path::new("Resolume Arena")));
        assert!(!root_available(&std::env::temp_dir().join("../fake")));
        #[cfg(windows)]
        assert!(!root_available(Path::new(
            r"\\invalid.invalid\share\Programs"
        )));
    }

    #[test]
    fn common_install_and_local_file_hints_are_separate_and_read_only() {
        let dir = std::env::temp_dir().join(format!(
            "vc-first-run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        // Mac's system temporary directory may itself be an alias.
        fs::create_dir(&dir).unwrap();
        #[cfg(not(windows))]
        let fixture = dir.canonicalize().unwrap();
        #[cfg(windows)]
        let fixture = dir.clone();
        let apps = fixture.join("Programs");
        let product = apps.join("Resolume Avenue");
        fs::create_dir_all(&product).unwrap();
        let roots = [apps.clone()];
        let folder = fixture.join("Resolume Arena/Compositions");
        fs::create_dir_all(&folder).unwrap();
        let ignored = folder.join("cover.avc.jpg");
        fs::write(&ignored, b"not a project").unwrap();
        assert_eq!(detect(&roots, Some(&fixture), None), Hint::None);
        assert_eq!(detect(&[], None, Some(&fixture)), Hint::Previous);
        let file = folder.join("夜场.AVC7");
        fs::write(&file, b"not even XML").unwrap();
        assert_eq!(detect(&roots, Some(&fixture), None), Hint::Saved);
        assert_eq!(detect(&roots, Some(&fixture), Some(&fixture)), Hint::Saved);
        #[cfg(target_os = "macos")]
        let app = product.join("Avenue.app/Contents/Info.plist");
        #[cfg(not(target_os = "macos"))]
        let app = product.join("Avenue.exe");
        fs::create_dir_all(app.parent().unwrap()).unwrap();
        fs::write(&app, b"application placeholder").unwrap();
        assert_eq!(detect(&roots, None, None), Hint::Installed);
        assert_eq!(
            detect(&roots, Some(&fixture), Some(&fixture)),
            Hint::Installed
        );
        assert_eq!(fs::read(&file).unwrap(), b"not even XML");
        for item in [app, file, ignored] {
            fs::remove_file(item).unwrap();
        }
        #[cfg(target_os = "macos")]
        {
            fs::remove_dir(product.join("Avenue.app/Contents")).unwrap();
            fs::remove_dir(product.join("Avenue.app")).unwrap();
        }
        fs::remove_dir(product).unwrap();
        fs::remove_dir(apps).unwrap();
        fs::remove_dir(folder).unwrap();
        fs::remove_dir(fixture.join("Resolume Arena")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
