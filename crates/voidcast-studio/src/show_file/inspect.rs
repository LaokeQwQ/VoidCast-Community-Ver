//! Offline show inspection. Inventory-only mode uses existing link results;
//! it never applies a workspace or opens a decoder. Explicit contact sheets
//! use a private offscreen renderer without opening any control/output ports.
mod collection;
#[cfg(test)]
pub(crate) mod compatibility;
#[cfg(feature = "gpui-ui")]
mod contact;
#[cfg(any(feature = "gpui-ui", test))]
mod frames;
use super::LoadedShow;
use crate::resolume::plain_path;
use crate::smart_assist::AssetKind;
use serde::Serialize;
use std::{
    borrow::Cow,
    io::{self, Write},
    path::Path,
};
use tempfile::NamedTempFile;

const USAGE: &str = "Usage: voidcast-studio --inspect-show FILE.voidshow [--collect-plan | --report OUT.json | [--frames PLAN.json] --contact-sheet NEW.png | --frames PLAN.json --still INDEX WIDTH NEW.png]";
// Explicit plans have their own fixed capacity, independent of the Deck count.
const MAX_FRAMES: usize = 20;

#[derive(Serialize)]
struct Report<'a> {
    version: u16,
    show_version: u16,
    // Legacy inventories retain their exact wire shape. A v8 inventory
    // states the real extent even if its last pages contain no media.
    #[serde(skip_serializing_if = "Option::is_none")]
    deck_count: Option<usize>,
    bpm: f32,
    fx_count: usize,
    clips: Vec<Clip<'a>>,
}

#[derive(Serialize)]
struct Clip<'a> {
    layer: u16,
    column: u16,
    kind: &'static str,
    online: bool,
    label: Cow<'a, str>,
}

// Some imported labels are full paths, even when the media link is relative.
fn public_label(label: &str, layer: u16, column: u16) -> Cow<'_, str> {
    let trimmed = label.trim();
    let candidate =
        if trimmed.starts_with(['/', '\\']) || trimmed.contains(":/") || trimmed.contains(":\\") {
            trimmed.rsplit(['/', '\\']).next().unwrap_or_default()
        } else {
            label
        };
    // Keep the public label non-empty without falling back to a private path.
    let end = candidate
        .char_indices()
        .nth(320)
        .map_or(candidate.len(), |(i, _)| i);
    let visible = &candidate[..end];
    if visible.trim().is_empty() || label.chars().any(char::is_control) {
        Cow::Owned(format!("L{layer} C{column}"))
    } else {
        Cow::Borrowed(visible)
    }
}

impl<'a> Report<'a> {
    fn from_show(show: &'a LoadedShow) -> Self {
        let mut clips = Vec::with_capacity(show.clip_count());
        for (pad, link) in show.show.clips.iter().zip(&show.links) {
            // A built-in effect pad also carries a shader id. Only file-backed
            // clips depend on link status; this does not verify decoding.
            let (kind, online) = if show.show.parked(pad) {
                ("parked", false)
            } else {
                match pad.kind() {
                    AssetKind::Video | AssetKind::Image => (
                        "media",
                        link.as_ref().is_some_and(|source| source.path().is_some()),
                    ),
                    AssetKind::Lyrics => ("lyrics", true),
                    AssetKind::Audio => ("audio_input", false),
                    AssetKind::Effect => ("effect", true),
                    AssetKind::Generator => ("shader", true),
                }
            };
            let (layer, column) = (pad.row + 1, pad.col + 1);
            clips.push(Clip {
                layer,
                column,
                kind,
                online,
                label: public_label(&pad.label, layer, column),
            });
        }
        clips.sort_by_key(|clip| (clip.layer, clip.column));
        Self {
            version: 1,
            show_version: show.version(),
            deck_count: show.show.decks.as_ref().map(Vec::len),
            bpm: show.bpm(),
            fx_count: show.fx_count(),
            clips,
        }
    }
}

fn write_report(path: &Path, data: &[u8]) -> io::Result<()> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        || !plain_path(path)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a new local .json file without symlinks",
        ));
    }
    let path = std::path::absolute(path)?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

/// Reserve the inspection switches even in a malformed invocation. In
/// particular a mixed command must never fall through to the Studio GUI.
pub(crate) fn requested(args: &[String]) -> bool {
    args.iter().any(|arg| {
        arg.starts_with("--inspect-show")
            || arg.starts_with("--collect-plan")
            || arg.starts_with("--report")
            || arg.starts_with("--contact-sheet")
            || arg.starts_with("--frames")
    })
}

pub(crate) fn run(args: &[String], stdout: impl Write) -> Result<(), String> {
    let [cmd, file, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    let is_path = |s: &str| !s.trim().is_empty() && !s.starts_with('-');
    if cmd != "--inspect-show" || !is_path(file) {
        return Err(USAGE.into());
    }
    let open = || LoadedShow::open(Path::new(file), None);
    let (report, contact) = match rest {
        // This opt-in response contains private paths. It cannot be combined
        // with report files, frame plans or contact sheets.
        [flag] if flag == "--collect-plan" => {
            return write_stdout(stdout, collection::encode(open()?)?)
        }
        [] => (None, None),
        [flag, out] if flag == "--report" && is_path(out) => (Some(Path::new(out)), None),
        [flag, out] if flag == "--contact-sheet" && is_path(out) => {
            (None, Some((Path::new(out), None, None)))
        }
        [frames, plan, sheet, out]
            if frames == "--frames"
                && sheet == "--contact-sheet"
                && is_path(plan)
                && is_path(out) =>
        {
            (None, Some((Path::new(out), Some(Path::new(plan)), None)))
        }
        [frames, plan, still, index, width, out]
            if frames == "--frames" && still == "--still" && is_path(plan) && is_path(out) =>
        {
            let n = index
                .parse::<usize>()
                .ok()
                .filter(|i| (1..=MAX_FRAMES).contains(i))
                .ok_or_else(|| format!("Expected a frame number in 1..{MAX_FRAMES}"))?;
            let w = match width.as_str() {
                "1280" => 1280,
                "1920" => 1920,
                "3840" => 3840,
                _ => return Err("Expected a reference width of 1280, 1920 or 3840".into()),
            };
            (
                None,
                Some((Path::new(out), Some(Path::new(plan)), Some((n - 1, w)))),
            )
        }
        _ => return Err(USAGE.into()),
    };

    let show = open()?;
    let mut data = serde_json::to_vec(&Report::from_show(&show)).map_err(|e| e.to_string())?;
    if let Some((path, plan, still)) = contact {
        #[cfg(not(feature = "gpui-ui"))]
        {
            let _ = (path, plan, still);
            return Err("Contact sheets require a build with the gpui-ui feature".into());
        }
        #[cfg(feature = "gpui-ui")]
        contact::write(&show, path, plan, still)?;
    }
    if let Some(path) = report {
        data.push(b'\n');
        write_report(path, &data).map_err(|e| format!("Cannot create report: {e}"))
    } else {
        write_stdout(stdout, data)
    }
}

fn write_stdout(mut stdout: impl Write, mut data: Vec<u8>) -> Result<(), String> {
    data.push(b'\n');
    stdout
        .write_all(&data)
        .and_then(|_| stdout.flush())
        .map_err(|e| format!("Cannot write stdout: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fx,
        show_file::{Pad, Show, CURRENT_VERSION},
        workspace::StudioWorkspace,
    };
    use serde_json::json;
    use std::fs;
    use tempfile::tempdir;

    fn inspect(args: &[&str], stdout: &mut Vec<u8>) -> Result<(), String> {
        let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(requested(&args));
        run(&args, stdout)
    }

    fn fixture(dir: &Path) -> String {
        let path = dir.join("演出.voidshow");
        let media = dir.join("private.mov");
        // Link detection must not try to decode this deliberately invalid file.
        fs::write(&media, b"not video").unwrap();
        let mut ws = StudioWorkspace::new();
        ws.arena.bpm = 120.;
        ws.arena.effects_stack = vec![fx::new_slot(0).unwrap()];
        ws.arena.layer_effects[2] = vec![fx::new_slot(1).unwrap()];
        ws.clip_matrix.slot_mut(1, 7).unwrap().clip_effects = vec![fx::new_slot(2).unwrap()];
        let mut show = Show::capture(&ws, dir).unwrap();
        show.clips.clear();
        for (row, col, label, file, effect) in [
            (3, 0, "Mirror", None, Some(1)),
            (2, 19, "Missing", Some("offstage.mov".to_owned()), None),
            (0, 1, "开场", Some(media.to_str().unwrap().to_owned()), None),
            (0, 0, "Intro / A", None, None),
        ] {
            show.clips.push(Pad {
                lyrics: None,
                audio_input: None,
                row,
                col,
                label: label.into(),
                pinned: false,
                shader: file.is_none().then_some(1),
                effect,
                file,
            });
        }
        fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn strict_cli_does_not_fall_back_to_interactive_startup() {
        assert!(!requested(&["--self-test".into()]));
        assert!(!requested(&["--show=normal.voidshow".into()]));
        for args in [
            &["--inspect-show"][..],
            &["--inspect-show", ""],
            &["--inspect-show=file.voidshow"],
            &["--collect-plan"],
            &["--collect-plan=yes"],
            &["--inspect-show", "f.voidshow", "--collect-plan=yes"],
            &["--inspect-show", "f.voidshow", "--collect-plan", "extra"],
            &[
                "--inspect-show",
                "f.voidshow",
                "--collect-plan",
                "--report",
                "out.json",
            ],
            &[
                "--inspect-show",
                "f.voidshow",
                "--contact-sheet",
                "out.png",
                "--collect-plan",
            ],
            &[
                "--inspect-show",
                "f.voidshow",
                "--collect-plan",
                "--frames",
                "plan.json",
                "--contact-sheet",
                "out.png",
            ],
            &["--report", "out.json"],
            &["--contact-sheet", "out.png"],
            &["--frames", "plan.json"],
            &["--frames=plan.json"],
            &["--inspect-show", "f.voidshow", "--frames", "plan.json"],
            &[
                "--inspect-show",
                "f.voidshow",
                "--frames",
                "",
                "--contact-sheet",
                "out.png",
            ],
            &[
                "--inspect-show",
                "f.voidshow",
                "--frames",
                "plan.json",
                "--report",
                "out.json",
            ],
            &[
                "--inspect-show",
                "f.voidshow",
                "--contact-sheet",
                "out.png",
                "--frames",
                "plan.json",
            ],
            &[
                "--inspect-show",
                "f.voidshow",
                "--frames",
                "plan.json",
                "--contact-sheet",
                "out.png",
                "extra",
            ],
            &["--inspect-show", "file.voidshow", "--contact-sheet"],
            &["--inspect-show", "file.voidshow", "--contact-sheet", ""],
            &[
                "--inspect-show",
                "file.voidshow",
                "--report",
                "x.json",
                "--contact-sheet",
                "out.png",
            ],
            &["--self-test", "--inspect-show", "file.voidshow"],
            &["--inspect-show", "file.voidshow", "--demo-on-air"],
            &["--inspect-show", "file.voidshow", "--report"],
            &[
                "--inspect-show",
                "file.voidshow",
                "--report",
                "--not-a-path.json",
            ],
            &[
                "--inspect-show",
                "file.voidshow",
                "--report",
                "out.json",
                "extra",
            ],
        ] {
            let mut out = Vec::new();
            assert_eq!(inspect(args, &mut out).unwrap_err(), USAGE);
            assert!(out.is_empty());
        }
    }

    #[test]
    fn inspection_is_sorted_utf8_and_reports_links_without_decoding() {
        let dir = tempdir().unwrap();
        let path = fixture(dir.path());
        let mut out = Vec::new();
        inspect(&["--inspect-show", &path], &mut out).unwrap();
        let line = std::str::from_utf8(&out).unwrap();
        assert_eq!(line.lines().count(), 1);
        assert!(line.contains("开场"));
        assert!(!line.contains("private.mov"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&out).unwrap(),
            json!({
                "version": 1, "show_version": CURRENT_VERSION, "bpm": 120.0, "fx_count": 3,
                "clips": [
                    {"layer":1,"column":1,"kind":"shader","online":true,"label":"Intro / A"},
                    {"layer":1,"column":2,"kind":"media","online":true,"label":"开场"},
                    {"layer":3,"column":20,"kind":"media","online":false,"label":"Missing"},
                    {"layer":4,"column":1,"kind":"effect","online":true,"label":"Mirror"}
                ]
            })
        );
    }

    #[test]
    fn inspection_falls_back_to_visible_coordinates_for_unusable_labels() {
        let dir = tempdir().unwrap();
        let path = fixture(dir.path());
        let mut show: Show = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for (pad, label) in
            show.clips
                .iter_mut()
                .zip([r"C:\private\", "/", " \u{3000}", "/private/shader"])
        {
            pad.label = label.to_string();
        }
        fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
        let mut out = Vec::new();
        inspect(&["--inspect-show", &path], &mut out).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let labels: Vec<_> = report["clips"]
            .as_array()
            .unwrap()
            .iter()
            .map(|clip| clip["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels, ["shader", "L1 C2", "L3 C20", "L4 C1"]);
    }

    #[test]
    fn public_labels_preserve_unicode_and_hide_paths() {
        assert_eq!(public_label(r"C:\secret\clip.mov", 1, 1), "clip.mov");
        assert_eq!(public_label("/private/clip.mov", 1, 1), "clip.mov");
        for label in ["", "a\nb", "clip\u{7f}", "\t", r"\\host\folder\"] {
            assert_eq!(public_label(label, 2, 13), "L2 C13");
        }
        let long = "🎭".repeat(321);
        assert_eq!(public_label(&long, 1, 1), "🎭".repeat(320));
    }

    #[test]
    fn report_is_atomic_and_never_clobbers_existing_files() {
        let dir = tempdir().unwrap();
        let path = fixture(dir.path());
        let dest = dir.path().join("结果.json");
        let args = ["--inspect-show", &path, "--report", dest.to_str().unwrap()];
        let mut expected = Vec::new();
        inspect(&args[..2], &mut expected).unwrap();
        let mut out = Vec::new();
        inspect(&args, &mut out).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), expected);
        fs::write(&dest, b"keep").unwrap();
        assert!(inspect(&args, &mut out).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"keep");
        assert!(out.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn malformed_show_leaves_no_report_or_stdout() {
        let dir = tempdir().unwrap();
        let path = fixture(dir.path());
        let dest = dir.path().join("report.json");
        let args = ["--inspect-show", &path, "--report", dest.to_str().unwrap()];
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        data["version"] = 999.into();
        for invalid in [serde_json::to_vec(&data).unwrap(), b"{".to_vec()] {
            fs::write(&path, invalid).unwrap();
            let mut out = Vec::new();
            assert!(inspect(&args, &mut out).is_err());
            assert!(inspect(&args[..2], &mut out).is_err());
            assert!(!dest.exists());
            assert!(out.is_empty());
        }
    }
}
