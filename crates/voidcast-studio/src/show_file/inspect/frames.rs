//! Explicit, independent stage selections for offline reference sheets.
//! Times label frames only: they never drive a clock, seek or transport.
use super::{plain_path, Path, MAX_FRAMES};
#[cfg(test)]
use crate::smart_assist::TrackRole;
use crate::workspace::{StudioWorkspace, STAGE_LAYERS};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{fs, io::Read};

const LIMIT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan<'a> {
    version: u8,
    #[serde(borrow)]
    frames: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frame {
    at_ms: u32,
    columns: [u16; 4],
    opacity: [Option<f64>; 4],
    master: Option<f64>,
    crossfader: Option<f64>,
    bpm: Option<f64>,
}

pub(super) fn read(path: &Path, stage_columns: u16) -> Result<Vec<Frame>, String> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || !plain_path(path)
        || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= LIMIT)
    {
        return Err("Expected a local .json frame plan ≤64 KiB without links".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Cannot read frame plan: {e}"))?;
    parse(&bytes, stage_columns)
}

fn parse(bytes: &[u8], stage_columns: u16) -> Result<Vec<Frame>, String> {
    // Struct sequences are not part of this protocol. Keep raw objects so
    // serde can reject duplicate keys rather than losing them in a Value.
    if bytes.len() as u64 > LIMIT || bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{')
    {
        return Err("Expected a frame plan JSON object ≤64 KiB".into());
    }
    let plan: Plan<'_> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Invalid frame plan JSON ({}:{})", e.line(), e.column()))?;
    if plan.version != 1 || !(1..=MAX_FRAMES).contains(&plan.frames.len()) {
        return Err(format!(
            "Expected frame plan version 1 and 1–{MAX_FRAMES} frames"
        ));
    }
    let mut frames = Vec::with_capacity(plan.frames.len());
    let mut previous = 0;
    for (i, raw) in plan.frames.into_iter().enumerate() {
        let bad_frame = || format!("Invalid frame {} in frame plan", i + 1);
        let frame: Frame = serde_json::from_str(raw.get()).map_err(|_| bad_frame())?;
        if !raw.get().starts_with('{')
            || !(previous..=86_400_000).contains(&frame.at_ms)
            || frame
                .opacity
                .iter()
                .copied()
                .chain([frame.master, frame.crossfader])
                .flatten()
                .any(|v| !(0.0..=1.0).contains(&v))
            || frame.bpm.is_some_and(|v| !(40.0..=240.0).contains(&v))
        {
            return Err(bad_frame());
        }
        // Validate the entire plan before selecting a still. An out-of-show
        // address is an error, not an empty slot or an offline source.
        frame
            .check_columns(stage_columns)
            .map_err(|error| format!("{}: {error}", bad_frame()))?;
        previous = frame.at_ms;
        frames.push(frame);
    }
    Ok(frames)
}

impl Frame {
    fn check_columns(&self, stage_columns: u16) -> Result<(), String> {
        for (row, &column) in self.columns.iter().enumerate() {
            if column > stage_columns {
                return Err(format!(
                    "layer {} requests column {column}, but this show has {stage_columns} columns",
                    row + 1
                ));
            }
        }
        Ok(())
    }

    /// None marks a missing source, never an instruction to reuse a prior
    /// picture. Only a zero column means an intentionally empty layer.
    pub(super) fn scene(
        &self,
        project: &StudioWorkspace,
    ) -> Result<Option<StudioWorkspace>, String> {
        self.check_columns(project.stage_columns())?;
        let mut ws = project.clone();
        ws.eject_all_arena_layers();
        for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
            if let Some(value) = self.opacity[i] {
                ws.clip_matrix
                    .set_layer_opacity(layer, value as f32)
                    .map_err(|e| e.to_string())?;
            }
            let Some(col) = self.columns[i].checked_sub(1) else {
                continue;
            };
            if !ws.can_trigger_remote_clip(layer, col) {
                return Ok(None);
            }
            ws.clip_matrix
                .trigger_slot(layer, col)
                .map_err(|e| e.to_string())?;
        }
        if let Some(value) = self.master {
            ws.arena.master_opacity = value as f32;
        }
        if let Some(value) = self.crossfader {
            ws.arena.crossfader = value as f32;
        }
        if let Some(value) = self.bpm {
            ws.arena.bpm = value as f32;
        }
        Ok(Some(ws))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{MAX_DECKS, STAGE_COLUMNS};
    use serde_json::{json, Value};
    use tempfile::tempdir;

    fn frame() -> Value {
        json!({"at_ms":0, "columns":[1,2,0,0], "opacity":[null,0.7,null,null], "master":0.8, "crossfader":0.5, "bpm":128})
    }

    fn plan(frames: Vec<Value>) -> Value {
        json!({"version":1,"frames":frames})
    }

    fn invalid(value: Value) {
        assert!(
            parse(&serde_json::to_vec(&value).unwrap(), STAGE_COLUMNS).is_err(),
            "{value}"
        );
    }

    #[test]
    fn frame_plan_requires_exact_shape_bounds_and_order() {
        for count in [0, 21] {
            invalid(plan(vec![frame(); count]));
        }
        let valid = plan(vec![frame(); 20]);
        assert_eq!(
            parse(valid.to_string().as_bytes(), STAGE_COLUMNS)
                .unwrap()
                .len(),
            20
        );
        invalid(json!([1, [frame()]]));
        invalid(json!({"version":1, "frames":[frame()], "extra":true}));
        invalid(json!({"version":2, "frames":[frame()]}));
        invalid(plan(vec![json!([
            0,
            [1, 2, 0, 0],
            [null, null, null, null],
            null,
            null,
            null
        ])]));
        invalid(plan(vec![Value::Null]));
        let duplicate = r#"{"version":1,"frames":[{"at_ms":0,"at_ms":0,"columns":[0,0,0,0],"opacity":[0,0,0,0]}]}"#;
        assert!(parse(duplicate.as_bytes(), STAGE_COLUMNS).is_err());
        let mut late = frame();
        late["at_ms"] = json!(86_400_000);
        invalid(plan(vec![late, frame()]));
        for key in ["at_ms", "columns", "opacity"] {
            let mut bad = frame();
            bad.as_object_mut().unwrap().remove(key);
            invalid(plan(vec![bad]));
        }
        for (key, value) in [
            ("extra", json!(0)),
            ("at_ms", json!(-1)),
            ("at_ms", json!(1.1)),
            ("at_ms", json!(86_400_001)),
            ("columns", json!([0, 0, 0])),
            ("columns", json!([0, 0, 0, 21])),
            ("columns", json!([-1, 0, 0, 1])),
            ("columns", json!([1, null, 1, 1])),
            ("opacity", json!(null)),
            ("opacity", json!([null, null, null])),
            ("opacity", json!([null, 0, 1.00000001, 1])),
            ("opacity", json!([null, 0, -0.1, 1])),
            ("master", json!(1.01)),
            ("crossfader", json!(-0.01)),
            ("bpm", json!(39.9)),
            ("bpm", json!(240.01)),
            ("master", json!("1")),
        ] {
            let mut bad = frame();
            bad[key] = value;
            invalid(plan(vec![bad]));
        }
    }

    #[test]
    fn frame_plan_uses_the_actual_deck_count_but_keeps_twenty_frames() {
        let mut project = StudioWorkspace::new();
        for decks in 2..=MAX_DECKS {
            if decks > 2 {
                project.add_deck().unwrap();
            }
            let last = project.stage_columns();
            project.assign_slot_shader(0, last - 1, 1, "Last").unwrap();
            let request = |column: u16, count| {
                let mut selected = frame();
                selected["columns"] = json!([column, 0, 0, 0]);
                let bytes = serde_json::to_vec(&plan(vec![selected; count])).unwrap();
                parse(&bytes, last)
            };
            let valid = request(last, 20).unwrap();
            let scene = valid[19].scene(&project).unwrap().unwrap();
            assert!(scene.clip_matrix.slot(0, last - 1).unwrap().active);
            assert!(request(last, 21).is_err());
            let error = request(last + 1, 1).err().unwrap();
            assert!(error.contains(&format!("column {}", last + 1)), "{error}");
            assert!(error.contains(&format!("{last} columns")), "{error}");
            // Don't silently treat the last Deck as offline if a plan is
            // accidentally reused with a shorter show.
            if decks > 2 {
                assert!(valid[0].scene(&StudioWorkspace::new()).is_err());
            }
        }
    }

    #[test]
    fn read_only_regular_json_up_to_64_kib() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("frames.JSON");
        let mut data = serde_json::to_vec(&plan(vec![frame()])).unwrap();
        data.resize(LIMIT as usize, b' ');
        fs::write(&path, &data).unwrap();
        assert_eq!(read(&path, STAGE_COLUMNS).unwrap().len(), 1);
        let other = dir.path().join("frames.txt");
        fs::write(&other, &data).unwrap();
        assert!(read(&other, STAGE_COLUMNS).is_err());
        let linked = dir.path().join("linked.json");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&path, &linked).unwrap();
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(&path, &linked);
        if linked.exists() {
            assert!(read(&linked, STAGE_COLUMNS).is_err());
        }
        data.push(b' ');
        fs::write(&path, data).unwrap();
        assert!(read(&path, STAGE_COLUMNS).is_err());
        let folder = dir.path().join("folder.json");
        fs::create_dir(&folder).unwrap();
        assert!(read(&folder, STAGE_COLUMNS).is_err());
    }

    #[test]
    fn explicit_frames_never_launch_manual_or_parked_sources() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 10, 0, "source").unwrap();
        ws.set_track_role(0, TrackRole::Effect).unwrap();
        ws.set_track_role(1, TrackRole::Lyrics).unwrap();
        let visual = crate::lyrics::LyricVisual::new(crate::lyrics::parse_lrc("[00:00]A").unwrap());
        ws.assign_slot_lyrics(1, 10, visual, "LRC").unwrap();
        for columns in [[11, 0, 0, 0], [0, 11, 0, 0]] {
            let mut selected = frame();
            selected["columns"] = json!(columns);
            let plan = parse(
                &serde_json::to_vec(&plan(vec![selected])).unwrap(),
                ws.stage_columns(),
            )
            .unwrap();
            assert!(plan[0].scene(&ws).unwrap().is_none());
        }
    }

    #[test]
    fn frame_selections_are_independent_and_inherit_the_project_mix() {
        let mut project = StudioWorkspace::new();
        project.set_track_role(4, TrackRole::Material).unwrap();
        for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
            project
                .assign_slot_shader(layer, [0, 1, 19, 10][i], 1, "source")
                .unwrap();
            project.clip_matrix.set_layer_opacity(layer, 0.4).unwrap();
        }
        project.arena.selected_clip = None;
        project.arena.master_opacity = 0.6;
        project.arena.crossfader = 0.2;
        project.arena.bpm = 128.;
        let mut first = frame();
        first["bpm"] = json!(40);
        let second = json!({"at_ms":0,"columns":[0,0,20,11],"opacity":[null,null,0,1],"master":null,"crossfader":null,"bpm":null});
        let last = json!({"at_ms":86400000,"columns":[0,0,0,0],"opacity":[null,null,null,null]});
        let frames = parse(
            &serde_json::to_vec(&plan(vec![first, second, last])).unwrap(),
            project.stage_columns(),
        )
        .unwrap();
        let a = frames[0].scene(&project).unwrap().unwrap();
        let b = frames[1].scene(&project).unwrap().unwrap();
        let c = frames[2].scene(&project).unwrap().unwrap();
        assert_eq!(
            (a.arena.master_opacity, a.arena.crossfader, a.arena.bpm),
            (0.8, 0.5, 40.)
        );
        assert_eq!(a.clip_matrix.layer_opacity[1], 0.7);
        assert!(a.clip_matrix.slot(0, 0).unwrap().active);
        assert!(a.clip_matrix.slot(1, 1).unwrap().active);
        assert!(b.clip_matrix.slot(3, 19).unwrap().active);
        assert!(b.clip_matrix.slot(4, 10).unwrap().active);
        assert_eq!(b.clip_matrix.active_slot_per_layer[..3], [None; 3]);
        assert_eq!(b.clip_matrix.layer_opacity[3], 0.);
        assert_eq!(b.clip_matrix.layer_opacity[4], 1.);
        for ws in [&b, &c, &project] {
            assert_eq!(
                (ws.arena.master_opacity, ws.arena.crossfader, ws.arena.bpm),
                (0.6, 0.2, 128.)
            );
            assert_eq!(ws.clip_matrix.layer_opacity[1], 0.4);
        }
        assert_eq!(
            c.clip_matrix.layer_opacity,
            project.clip_matrix.layer_opacity
        );
        assert!(project
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
        assert_eq!(
            c.clip_matrix.active_slot_per_layer,
            project.clip_matrix.active_slot_per_layer
        );
    }
}
