//! Real OS Local Filesystem Media Browser (`std::fs::read_dir`).
//!
//! Shows local media, projects and lyrics. Only picture and video assets
//! enter bulk imports; lyrics open in the manual pad editor, and standalone
//! audio opens a local rhythm analysis, never a video pad or a live input.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Classification of an entry in the local media browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileEntryKind {
    Dir,
    Video,
    Image,
    Hap,
    Audio,
    Project,
    Lyrics,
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
    generation: u64,
    checking_file: bool,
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

        let mut browser = Self::unscanned(start_dir);
        let _ = browser.refresh();
        browser
    }

    // The desktop app starts its first scan only when the Files tab opens.
    pub(crate) fn unscanned(start_dir: PathBuf) -> Self {
        Self {
            current_dir: start_dir,
            entries: Vec::new(),
            last_error: None,
            generation: 0,
            checking_file: false,
        }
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

    pub(crate) fn invalidate_selection(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.checking_file = false;
    }

    // At most one file check per listing. Never let an old result unlock a
    // newer selection, even after navigating away and back to the same path.
    #[cfg(any(test, feature = "gpui-ui"))]
    pub(crate) fn begin_file_check(&mut self, row: usize, path: &Path) -> Option<u64> {
        if self.checking_file || self.entries.get(row)?.path.as_path() != path {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.checking_file = true;
        Some(self.generation)
    }

    #[cfg(any(test, feature = "gpui-ui"))]
    pub(crate) fn finish_file_check(&mut self, token: u64) -> bool {
        token == self.generation && std::mem::take(&mut self.checking_file)
    }

    /// Re-scans the current directory from disk.
    pub fn refresh(&mut self) -> Result<(), String> {
        self.invalidate_selection();
        self.apply_listing(self.current_dir.clone(), scan_directory(&self.current_dir))
    }

    pub(crate) fn apply_listing(
        &mut self,
        directory: PathBuf,
        result: Result<Vec<FileEntry>, String>,
    ) -> Result<(), String> {
        match result {
            Ok(items) => {
                self.current_dir = directory;
                self.entries = items;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                // Unavailable rows must not remain clickable after a failed reload.
                if self.current_dir == directory {
                    self.entries.clear();
                }
                self.last_error = Some(err.clone());
                Err(err)
            }
        }
    }

    /// Navigates into `path` if it is a readable directory, updating `entries`.
    pub fn navigate_to(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        self.invalidate_selection();
        let target = path.as_ref();
        if !target.is_dir() {
            let msg = format!("Not a directory: {}", target.display());
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        // Windows canonicalize adds a verbatim prefix rejected by local project
        // references. Keep ordinary drive paths in the browser and saved show.
        let directory = std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf());
        let result = scan_directory(&directory);
        self.apply_listing(directory, result)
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

        let samples = crate::workspace::samples_dir();
        if let Some(assets) = samples.parent().filter(|_| samples.is_dir()) {
            push_unique_root(&mut roots, "Project Assets", assets.to_owned());
        } else if let Some(cwd) = std::env::current_dir()
            .ok()
            .filter(|p| p.parent().is_some())
        {
            push_unique_root(&mut roots, "Workspace", cwd);
        }

        if let Some(home) = user_home_dir() {
            #[cfg(target_os = "macos")]
            {
                let movies = home.join("Movies");
                if movies.is_dir() {
                    push_unique_root(&mut roots, "Movies", movies);
                }
            }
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
                #[cfg(feature = "gpui-ui")]
                if !crate::smart_assist::portable::local_mount(&p) {
                    continue;
                }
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

pub(crate) fn user_home_dir() -> Option<PathBuf> {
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
        "avc" | "avc6" | "avc7" | "voidshow" => Some(FileEntryKind::Project),
        "lrc" => Some(FileEntryKind::Lyrics),
        "wav" | "mp3" | "m4a" | "flac" | "aac" | "aif" | "aiff" | "ogg" => {
            Some(FileEntryKind::Audio)
        }
        "hap" | "dxv" => Some(FileEntryKind::Hap),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "mpg" | "mpeg" | "mxf" | "wmv" => {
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
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tga" | "gif" | "exr" | "tif" | "tiff" => {
            Some(FileEntryKind::Image)
        }
        _ => None,
    }
}

/// A recursive import can run alongside an export. The encoder's hidden
/// partial file and verified-but-not-published in-place staging file are not clips.
pub(crate) fn conversion_artifact(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.starts_with('.')
        && ((name.starts_with(".voidcast-") && name.contains(".partial."))
            || name.contains(".voidcast-render-"))
}

/// Collects supported media files below a directory in stable path order.
///
/// The Studio import command uses this instead of treating a folder as a single
/// clip, so an artist can drop a prepared media folder into the selected deck.
/// Unreadable subdirectories are skipped and the caller receives the files that
/// were actually discoverable.
pub fn collect_media_files_recursive(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(root) = std::path::absolute(root) else {
        return files;
    };
    if !root
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !crate::resolume::is_link(&m))
    {
        return files;
    }
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(dir) = pending.pop() {
        // Only use canonical paths for cycle detection, not for media references.
        let Ok(canonical) = dir.canonicalize() else {
            continue;
        };
        if !visited.insert(canonical) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children = Vec::new();
        let start = files.len();
        for entry in entries.flatten() {
            // Windows junctions can look like ordinary directories to file_type.
            // DirEntry metadata does not follow links and is cached on Windows.
            let Ok(meta) = entry.metadata() else { continue };
            if crate::resolume::is_link(&meta) {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                children.push(path);
            } else if meta.is_file()
                && !conversion_artifact(&path)
                && crate::resolume::allowed_file(&path)
            {
                files.push(path);
            }
        }
        // Sort only the current directory; pop children in ascending order.
        let sort_key = |path: &PathBuf| path.file_name().unwrap_or_default().to_ascii_lowercase();
        files[start..].sort_by_cached_key(sort_key);
        children.sort_by_cached_key(sort_key);
        pending.extend(children.into_iter().rev());
    }
    files
}

fn scan_directory(dir: &Path) -> Result<Vec<FileEntry>, String> {
    scan_until(dir, || false)
}

pub(crate) fn scan_until(
    dir: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<FileEntry>, String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let read_dir =
        fs::read_dir(dir).map_err(|e| format!("Failed to read {}: {e}", dir.display()))?;

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry_res in read_dir {
        if cancelled() {
            return Err("cancelled".into());
        }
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

        if crate::resolume::is_link(&meta) {
            continue;
        }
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

    if cancelled() {
        return Err("cancelled".into());
    }
    dirs.sort_by_cached_key(|a| a.name.to_ascii_lowercase());
    files.sort_by_cached_key(|a| a.name.to_ascii_lowercase());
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
    fn lyric_files_open_individually_and_stay_out_of_picture_batches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let lyric = root.join("示例.LrC");
        let picture = root.join("still.png");
        fs::write(&lyric, "[00:00.1]A").unwrap();
        fs::write(&picture, []).unwrap();
        fs::write(root.join("ignored.lrc.bak"), []).unwrap();
        let browser = LocalFileBrowser::new(root);
        assert_eq!(browser.entries().len(), 2);
        let entry = browser.entries().iter().find(|e| e.path == lyric).unwrap();
        assert_eq!(entry.kind, FileEntryKind::Lyrics);
        assert_eq!(crate::lyrics::read_lrc(&entry.path).unwrap().lines.len(), 1);
        assert!(!crate::resolume::allowed_file(&lyric));
        assert_eq!(collect_media_files_recursive(root), [picture]);
    }

    #[test]
    fn standalone_audio_is_listed_individually_but_never_imported_as_visual_media() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let audio = ["WAV", "Mp3", "m4a", "flac", "aac", "aif", "AIFF", "ogg"];
        for ext in audio {
            let path = root.join(format!("节奏.{ext}"));
            fs::write(&path, [1, 2]).unwrap();
            assert!(!crate::resolume::allowed_file(&path));
            #[cfg(all(feature = "gpui-ui", any(windows, target_os = "macos")))]
            assert!(crate::smart_assist::portable::GROOVE_EXTENSIONS
                .iter()
                .any(|supported| supported.eq_ignore_ascii_case(ext)));
        }
        let picture = root.join("frame.png");
        fs::write(&picture, []).unwrap();
        fs::write(root.join(".voidcast-audio.partial.wav"), []).unwrap();
        fs::write(root.join("mix.wav.bak"), []).unwrap();
        let browser = LocalFileBrowser::new(root);
        assert_eq!(browser.entries().len(), audio.len() + 1);
        assert_eq!(
            browser
                .entries()
                .iter()
                .filter(|entry| entry.kind == FileEntryKind::Audio && entry.size_bytes == 2)
                .count(),
            audio.len()
        );
        assert_eq!(collect_media_files_recursive(root), [picture]);
    }

    #[test]
    fn folder_and_browser_paths_round_trip_as_project_media() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for child in ["B", "a", "a/nested"] {
            fs::create_dir(root.join(child)).unwrap();
        }
        let expected = [
            "bar.WMV",
            "test.mpg",
            "a/File.EXR",
            "a/nested/T.tif",
            "B/z.MXF",
        ]
        .map(|file| root.join(file));
        for file in &expected {
            fs::write(file, []).unwrap();
        }
        for name in [
            "ignore.voidshow",
            ".voidcast-012.partial.mp4",
            "a/.test.voidcast-render-123.mov",
            "a/File.EXR.voidcast.bak.1",
        ] {
            fs::write(root.join(name), []).unwrap();
        }
        let files = collect_media_files_recursive(root);
        assert_eq!(files, expected);
        let mut browser = LocalFileBrowser::new(root);
        browser.navigate_to(root.join("a")).unwrap();
        let entry = browser
            .entries()
            .iter()
            .find(|e| e.kind == FileEntryKind::Image)
            .unwrap();
        assert_eq!(entry.path, files[2]);
        let mut ws = crate::workspace::StudioWorkspace::new();
        for (col, media) in files.iter().enumerate() {
            ws.assign_slot_media(
                0,
                col as u16,
                media.to_string_lossy().into_owned(),
                "demo".into(),
                "fixture".into(),
                (1, 1),
            )
            .unwrap();
        }
        let show = crate::show_file::save(&ws, &root.join("fixture.voidshow"), None).unwrap();
        assert_eq!(show.files().count(), 5);
        assert_eq!(show.missing(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn recursive_import_skips_linked_files_and_directories() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        fs::create_dir(&root).unwrap();
        let outside = dir.path().join("outside.mp4");
        fs::write(&outside, []).unwrap();
        symlink(&outside, root.join("other.mp4")).unwrap();
        symlink(dir.path(), root.join("up")).unwrap();
        assert!(collect_media_files_recursive(&root).is_empty());
        assert!(collect_media_files_recursive(&root.join("up")).is_empty());
    }

    #[test]
    fn failed_refresh_invalidates_rows_but_navigation_failure_preserves_the_old_dir() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("clips");
        fs::create_dir(&folder).unwrap();
        let clip = folder.join("beat.mov");
        fs::write(&clip, []).unwrap();
        let mut browser = LocalFileBrowser::new(&folder);
        assert!(browser.navigate_to(folder.join("missing")).is_err());
        assert_eq!(browser.current_dir(), folder);
        assert_eq!(browser.entries()[0].path, clip);
        let ticket = browser.begin_file_check(0, &clip).unwrap();
        fs::rename(&folder, dir.path().join("renamed")).unwrap();
        assert!(browser.refresh().is_err());
        assert!(browser.entries().is_empty() && browser.last_error().is_some());
        assert!(!browser.finish_file_check(ticket));
        browser.navigate_up().unwrap();
        assert!(browser.last_error().is_none());
    }

    #[test]
    fn cancelled_scan_never_publishes_a_partial_listing() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..40 {
            fs::write(dir.path().join(format!("{i}.mov")), []).unwrap();
        }
        let checks = std::cell::Cell::new(0);
        let scan = scan_until(dir.path(), || {
            checks.set(checks.get() + 1);
            checks.get() > 7
        });
        assert!(scan.is_err());
        assert_eq!(checks.get(), 8);
        let mut browser = LocalFileBrowser::unscanned(dir.path().to_owned());
        assert!(browser.entries().is_empty());
        browser.refresh().unwrap();
        assert_eq!(browser.entries().len(), 40);
    }

    #[test]
    fn file_check_is_single_flight_and_bound_to_the_listing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("节奏.mov");
        fs::write(&path, []).unwrap();
        let mut browser = LocalFileBrowser::new(dir.path());
        assert!(browser
            .begin_file_check(0, &dir.path().join("other.mov"))
            .is_none());
        let old = browser.begin_file_check(0, &path).unwrap();
        assert!(browser.begin_file_check(0, &path).is_none());
        browser.refresh().unwrap();
        let new = browser.begin_file_check(0, &path).unwrap();
        assert!(!browser.finish_file_check(old));
        assert!(browser.finish_file_check(new));
        assert!(!browser.finish_file_check(new));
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
