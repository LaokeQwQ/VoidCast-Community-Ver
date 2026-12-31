//! Explicit local hand-off only. Inventory, reports and contact sheets must
//! never include the source paths in this plan.
use super::LoadedShow;
use crate::{
    resolume::{allowed_file, is_link, plain_path, Source},
    show_file::Show,
};
use serde::Serialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
struct Plan {
    version: u8,
    project: String,
    files: Vec<Media>,
}

#[derive(Serialize)]
struct Media {
    source: PathBuf,
    target: String,
    bytes: u64,
}

// Check the original path before canonicalizing: otherwise a link could
// silently become a valid-looking regular file. Use one key for aliases.
fn local_source(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !plain_path(path) || !allowed_file(path) {
        return None;
    }
    let resolved = fs::canonicalize(path).ok()?;
    let name = resolved.to_str()?;
    // Windows canonicalization produces a verbatim prefix. Only accept the
    // ordinary absolute drive form after removing it; UNC remains disallowed.
    #[cfg(windows)]
    let name = name.strip_prefix(r"\\?\").unwrap_or(name);
    let source = Path::new(name);
    (source.is_absolute() && plain_path(source) && allowed_file(source)).then(|| source.to_owned())
}

fn check_media(source: PathBuf, number: usize) -> Option<Media> {
    let meta = fs::symlink_metadata(&source).ok()?;
    if !meta.is_file() || is_link(&meta) || meta.len() == 0 {
        return None;
    }
    // Inventory only checks resolution. Collection also requires readable
    // media, but need not load an entire video or open a decoder.
    let mut file = fs::File::open(&source).ok()?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() || is_link(&opened) || opened.len() != meta.len() {
        return None;
    }
    file.read_exact(&mut [0]).ok()?;
    let ext = source.extension()?.to_str()?.to_ascii_lowercase();
    Some(Media {
        source,
        target: format!("media/{number:03}.{ext}"),
        bytes: opened.len(),
    })
}

pub(super) fn encode(loaded: LoadedShow) -> Result<Vec<u8>, String> {
    // Rewrite the validated show itself, not a workspace recapture (which
    // would upgrade older versions and could change authored settings).
    let mut show = loaded.show;
    let mut files = Vec::<Media>::new();
    for (index, pad) in show.clips.iter_mut().enumerate() {
        let Some(reference) = &mut pad.file else {
            continue;
        };
        let (layer, column) = (pad.row + 1, pad.col + 1);
        let failed = || {
            format!("L{layer} C{column}: collection requires a readable, nonempty local media file without links")
        };
        let source = loaded
            .links
            .get(index)
            .and_then(Option::as_ref)
            .and_then(Source::path)
            .and_then(local_source)
            .ok_or_else(failed)?;
        // First occurrence in the stored clip order determines numbering.
        if let Some(existing) = files.iter().find(|f| f.source == source) {
            reference.clone_from(&existing.target);
        } else {
            let media = check_media(source, files.len() + 1).ok_or_else(failed)?;
            reference.clone_from(&media.target);
            files.push(media);
        }
    }
    let project = serde_json::to_string(&show).map_err(|e| e.to_string())?;
    // Parse also enforces the .voidshow byte limit on the rewritten JSON.
    if Show::parse(project.as_bytes())? != show {
        return Err("Collected show failed round-trip verification".into());
    }
    serde_json::to_vec(&Plan {
        version: 1,
        project,
        files,
    })
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fx,
        show_file::{inspect, Pad},
        workspace::StudioWorkspace,
    };
    use serde_json::{json, Value};
    use tempfile::tempdir;

    fn fixture(dir: &Path, files: &[&str]) -> Show {
        let mut ws = StudioWorkspace::new();
        ws.arena.clip_speed = 1.75;
        ws.arena.layer_effects[2].push(fx::new_slot(4).unwrap());
        ws.clip_matrix
            .slot_mut(1, 7)
            .unwrap()
            .clip_effects
            .push(fx::new_slot(7).unwrap());
        let mut show = Show::capture(&ws, dir).unwrap();
        for (index, file) in files.iter().enumerate() {
            show.clips.push(Pad {
                lyrics: None,
                audio_input: None,
                row: 3,
                col: 19 - index as u16,
                label: format!("镜头 {index}"),
                pinned: true,
                shader: None,
                effect: None,
                file: Some((*file).into()),
            });
        }
        show
    }

    fn run(path: &Path, out: &mut Vec<u8>) -> Result<(), String> {
        let args = [
            "--inspect-show".into(),
            path.to_str().unwrap().into(),
            "--collect-plan".into(),
        ];
        assert!(inspect::requested(&args));
        inspect::run(&args, out)
    }

    #[test]
    fn collect_rewrites_only_file_references_and_deduplicates_actual_paths() {
        let dir = tempdir().unwrap();
        let dir = dir.path();
        let path = dir.join("演出.voidshow");
        let a = dir.join("甲/同名.PnG");
        let b = dir.join("乙/同名.PnG");
        for media in [&a, &b] {
            fs::create_dir(media.parent().unwrap()).unwrap();
        }
        fs::write(&a, b"abc").unwrap();
        fs::write(&b, b"12345").unwrap();
        let mut show = fixture(
            dir,
            &[
                r"乙\同名.PnG",
                "甲/同名.PnG",
                b.to_str().unwrap(),
                "乙/../甲/同名.PnG",
            ],
        );
        let original = serde_json::to_vec_pretty(&show).unwrap();
        fs::write(&path, &original).unwrap();

        let mut out = Vec::new();
        run(&path, &mut out).unwrap();
        let mut again = Vec::new();
        run(&path, &mut again).unwrap();
        assert_eq!(out, again);
        assert_eq!(out.iter().filter(|&&c| c == b'\n').count(), 1);
        let plan: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(plan["version"], 1);
        assert_eq!(plan.as_object().unwrap().len(), 3);
        let files = plan["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        for (item, expected, target, size) in [
            (&files[0], &b, "media/001.png", 5),
            (&files[1], &a, "media/002.png", 3),
        ] {
            let source = Path::new(item["source"].as_str().unwrap());
            assert!(source.is_absolute() && plain_path(source));
            assert_eq!(
                fs::canonicalize(source).unwrap(),
                fs::canonicalize(expected).unwrap()
            );
            assert_eq!(item, &json!({"source":source,"target":target,"bytes":size}));
        }
        for (pad, target) in show.clips.iter_mut().filter(|p| p.file.is_some()).zip([
            "media/001.png",
            "media/002.png",
            "media/001.png",
            "media/002.png",
        ]) {
            pad.file = Some(target.into());
        }
        let project = plan["project"].as_str().unwrap();
        assert_eq!(Show::parse(project.as_bytes()).unwrap(), show);
        assert_eq!(project, serde_json::to_string(&show).unwrap());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!dir.join("media").exists());

        // The normal report remains an inventory, even on the same show.
        out.clear();
        inspect::run(
            &["--inspect-show".into(), path.to_str().unwrap().into()],
            &mut out,
        )
        .unwrap();
        let inventory: Value = serde_json::from_slice(&out).unwrap();
        assert!(inventory.get("files").is_none() && inventory.get("project").is_none());
        assert!(!String::from_utf8(out).unwrap().contains("同名"));
    }

    #[test]
    fn collect_does_not_upgrade_legacy_shows_or_require_media() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("old.voidshow");
        let mut show = fixture(dir.path(), &[]);
        show.version = 1;
        show.track_layout = None;
        show.layer_effects = None;
        show.clip_effects = None;
        show.clip_controls = None;
        fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
        let mut out = Vec::new();
        run(&path, &mut out).unwrap();
        let plan: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(plan["files"], json!([]));
        assert_eq!(
            Show::parse(plan["project"].as_str().unwrap().as_bytes()).unwrap(),
            show
        );
    }

    #[test]
    fn collect_fails_without_partial_output_for_any_unusable_file() {
        let dir = tempdir().unwrap();
        let dir = dir.path();
        let path = dir.join("bad.voidshow");
        let real = dir.join("good.mov");
        fs::write(&real, b"fake video").unwrap();
        fs::write(dir.join("empty.png"), b"").unwrap();
        fs::create_dir(dir.join("folder.jpg")).unwrap();
        let linked = dir.join("link.mov");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(&real, &linked);
        for bad in [
            "absent.mov",
            "empty.png",
            "folder.jpg",
            "link.mov",
            "file:bad.png",
            "bad.txt",
            "//invalid/bad.mov",
        ] {
            let show = fixture(dir, &["good.mov", bad]);
            fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
            let mut out = Vec::new();
            assert!(run(&path, &mut out).is_err(), "{bad}");
            assert!(out.is_empty(), "{bad}");
        }
    }
}
