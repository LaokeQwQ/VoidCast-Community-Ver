//! Real OS Local Filesystem Media Browser (`std::fs::read_dir`).
//!
//! Zero mock lists: reads real directories and media files (`Dir`, `Video`, `Image`, `Hap`)
//! from the local operating system.

use std::fs;
use std::path::{Path, PathBuf};

/// Classification of an entry in the local media browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileEntryKind {
    Dir,
    Video,
    Image,
    Hap,
}

/// A real filesystem entry discovered via `std::fs::read_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: FileEntryKind,
    pub size_bytes: u64,
}

/// A real existing quick-access root directory on the host OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickRoot {
    pub label: String,
    pub path: PathBuf,
}

/// Stateful local filesystem browser for VoidCast Studio media & deck asset picking.
#[derive(Debug, Clone)]
pub struct LocalFileBrowser {
    current_dir: PathBuf,
    entries: Vec<FileEntry>,
    last_error: Option<String>,
}

impl LocalFileBrowser {
    /// Creates a new browser rooted at `initial_dir` (falling back to current working directory
    /// if `initial_dir` does not exist) and immediately scans its contents.
    pub fn new(initial_dir: impl Into<PathBuf>) -> Self {
        let candidate = initial_dir.into();
        let start_dir = if candidate.is_dir() {
            candidate
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };

        let mut browser = Self {
            current_dir: start_dir,
            entries: Vec::new(),
            last_error: None,
        };
        let _ = browser.refresh();
        browser
    }

    /// Returns the active directory path.
    pub fn current_dir(&self) -> &Path {
        &self.current_dir
    }

    /// Returns the sorted entries inside `current_dir` (directories first, then media files).
    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    /// Returns the last I/O error message if a navigation or refresh failed.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Re-scans the current directory from disk.
    pub fn refresh(&mut self) -> Result<(), String> {
        match scan_directory(&self.current_dir) {
            Ok(items) => {
                self.entries = items;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                self.last_error = Some(err.clone());
                Err(err)
            }
        }
    }

    /// Navigates into `path` if it is a readable directory, updating `entries`.
    pub fn navigate_to(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        let target = path.as_ref();
        if !target.is_dir() {
            let msg = format!("Not a directory: {}", target.display());
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        let canonical = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        let items = match scan_directory(&canonical) {
            Ok(items) => items,
            Err(err) => {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        };

        self.current_dir = canonical;
        self.entries = items;
        self.last_error = None;
        Ok(())
    }

    /// Navigates to the parent directory of `current_dir` if one exists.
    pub fn navigate_up(&mut self) -> Result<(), String> {
        let Some(parent) = self.current_dir.parent().map(Path::to_path_buf) else {
            return Ok(());
        };
        self.navigate_to(parent)
    }

    /// Returns existing OS quick-access roots: project `assets`, User `Videos`, User `Desktop`,
    /// and existing drive roots (`C:\`, `E:\` on Windows or `/` on Unix).
    pub fn quick_roots() -> Vec<QuickRoot> {
        let mut roots = Vec::new();

        if let Ok(cwd) = std::env::current_dir() {
            let assets = cwd.join("assets");
            if assets.is_dir() {
                push_unique_root(&mut roots, "Project Assets", assets);
            } else {
                push_unique_root(&mut roots, "Workspace", cwd);
            }
        }

        if let Some(home) = user_home_dir() {
            let videos = home.join("Videos");
            if videos.is_dir() {
                push_unique_root(&mut roots, "Videos", videos);
            }
            let desktop = home.join("Desktop");
            if desktop.is_dir() {
                push_unique_root(&mut roots, "Desktop", desktop);
            }
        }

        #[cfg(target_os = "windows")]
        {
            for drive in ["C:\\", "D:\\", "E:\\", "F:\\"] {
                let p = PathBuf::from(drive);
                if p.is_dir() {
                    push_unique_root(&mut roots, drive.trim_end_matches('\\'), p);
                }
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            let root = PathBuf::from("/");
            if root.is_dir() {
                push_unique_root(&mut roots, "/", root);
            }
        }

        roots
    }
}

fn push_unique_root(roots: &mut Vec<QuickRoot>, label: &str, path: PathBuf) {
    if !roots.iter().any(|r| r.path == path) {
        roots.push(QuickRoot {
            label: label.to_string(),
            path,
        });
    }
}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// Classifies a file extension into a Studio-supported media type.
pub fn classify_media_extension(path: &Path) -> Option<FileEntryKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "hap" | "dxv" => Some(FileEntryKind::Hap),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if stem.contains("hap") && ext == "mov" {
                Some(FileEntryKind::Hap)
            } else {
                Some(FileEntryKind::Video)
            }
        }
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tga" | "gif" | "exr" => {
            Some(FileEntryKind::Image)
        }
        _ => None,
    }
}

fn scan_directory(dir: &Path) -> Result<Vec<FileEntry>, String> {
    let read_dir =
        fs::read_dir(dir).map_err(|e| format!("Failed to read {}: {e}", dir.display()))?;

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }

        let Ok(meta) = entry.metadata() else {
            continue;
        };

        if meta.is_dir() {
            dirs.push(FileEntry {
                name,
                path,
                kind: FileEntryKind::Dir,
                size_bytes: 0,
            });
        } else if meta.is_file() {
            if let Some(kind) = classify_media_extension(&path) {
                files.push(FileEntry {
                    name,
                    path,
                    kind,
                    size_bytes: meta.len(),
                });
            }
        }
    }

    dirs.sort_by_key(|a| a.name.to_ascii_lowercase());
    files.sort_by_key(|a| a.name.to_ascii_lowercase());
    dirs.extend(files);
    Ok(dirs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("voidcast_file_browser_{tag}_{nanos}"));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn scans_real_directories_and_classifies_media_kinds() {
        let root = make_temp_test_dir("scan");
        let sub = root.join("sub_folder");
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join("alpha.mp4"), b"12345").unwrap();
        fs::write(root.join("beta.png"), b"123").unwrap();
        fs::write(root.join("gamma_hap.mov"), b"1234567").unwrap();
        fs::write(root.join("delta.hap"), b"12").unwrap();
        fs::write(root.join("ignored.txt"), b"skip me").unwrap();

        let mut browser = LocalFileBrowser::new(&root);
        let entries = browser.entries();

        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].name, "sub_folder");
        assert_eq!(entries[0].kind, FileEntryKind::Dir);

        let alpha = entries.iter().find(|e| e.name == "alpha.mp4").unwrap();
        assert_eq!(alpha.kind, FileEntryKind::Video);
        assert_eq!(alpha.size_bytes, 5);

        let beta = entries.iter().find(|e| e.name == "beta.png").unwrap();
        assert_eq!(beta.kind, FileEntryKind::Image);
        assert_eq!(beta.size_bytes, 3);

        let gamma = entries.iter().find(|e| e.name == "gamma_hap.mov").unwrap();
        assert_eq!(gamma.kind, FileEntryKind::Hap);

        let delta = entries.iter().find(|e| e.name == "delta.hap").unwrap();
        assert_eq!(delta.kind, FileEntryKind::Hap);

        // Navigate down and back up
        browser.navigate_to(&sub).unwrap();
        assert!(browser.entries().is_empty());
        browser.navigate_up().unwrap();
        assert_eq!(browser.entries().len(), 5);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quick_roots_only_returns_existing_directories() {
        let roots = LocalFileBrowser::quick_roots();
        assert!(!roots.is_empty());
        for root in &roots {
            assert!(root.path.is_dir(), "root should exist: {:?}", root.path);
        }
    }
}
