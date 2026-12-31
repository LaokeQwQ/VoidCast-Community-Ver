//! v5 stores authored controls, not the playhead, decoder state or live bounce phase.
use super::{id, unit};
use crate::workspace::{ClipPlayMode, ClipTransport};
use serde::{Deserialize, Deserializer, Serialize};

const MODES: [ClipPlayMode; 4] = [
    ClipPlayMode::Loop,
    ClipPlayMode::Bounce,
    ClipPlayMode::OneShot,
    ClipPlayMode::Pause,
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ClipControls {
    pub(super) row: u16,
    pub(super) col: u16,
    in_norm: f32,
    out_norm: f32,
    mode: u8,
    speed: f32,
    reverse: bool,
    cues: [Option<f32>; 6],
    #[serde(deserialize_with = "Option::deserialize")]
    beat_loopr: Option<u8>,
    fit_mode: u8,
    opacity: f32,
    scale: f32,
    pos_x: f32,
    pos_y: f32,
    rotation_deg: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) dot_bounce: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    video_gain_pct: Option<u16>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

// Missing is reserved for v1–4. Explicit null is not an array in any version.
pub(super) fn records<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ClipControls>>, D::Error> {
    Vec::deserialize(d).map(Some)
}

impl ClipControls {
    fn settings(row: u16, col: u16, t: ClipTransport) -> Self {
        Self {
            row,
            col,
            in_norm: t.in_norm,
            out_norm: t.out_norm,
            mode: id(t.mode, &MODES),
            speed: t.speed,
            reverse: t.start_reverse,
            cues: t.cues,
            beat_loopr: t.beat_loopr,
            fit_mode: t.fit_mode,
            opacity: t.opacity,
            scale: t.scale,
            pos_x: t.pos_x,
            pos_y: t.pos_y,
            rotation_deg: t.rotation_deg,
            dot_bounce: t.dot_bounce,
            video_gain_pct: t.video_gain_pct,
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::settings(self.row, self.col, ClipTransport::default())
    }

    pub(super) fn capture(row: u16, col: u16, t: ClipTransport) -> Option<Self> {
        let record = Self::settings(row, col, t);
        (!record.is_default()).then_some(record)
    }

    pub(super) fn valid(&self, file: bool) -> bool {
        let Some(mode) = MODES.get(usize::from(self.mode)) else {
            return false;
        };
        !self.is_default()
            && !(file && (self.reverse || *mode == ClipPlayMode::Bounce))
            && (0.0..=0.95).contains(&self.in_norm)
            && (0.05..=1.0).contains(&self.out_norm)
            // Decimal endpoints such as 0.40 and 0.45 round independently to f32.
            && self.out_norm - self.in_norm >= 0.05 - f32::EPSILON / 2.
            && (0.1..=4.).contains(&self.speed)
            && self.cues.iter().flatten().all(|&cue| unit(cue))
            && matches!(self.beat_loopr, None | Some(1..=4))
            && self.fit_mode <= 2
            && self
                .video_gain_pct
                .is_none_or(|pct| file && ClipTransport::VIDEO_GAIN_RANGE.contains(&pct))
            && unit(self.opacity)
            && (0.25..=3.).contains(&self.scale)
            && (-0.5..=0.5).contains(&self.pos_x)
            && (-0.5..=0.5).contains(&self.pos_y)
            && (-180.0..=180.).contains(&self.rotation_deg)
    }

    /// Only called after Show::validate. Preserve the slot's local generation:
    /// opening a show invalidates old frames even when the filename is unchanged.
    pub(super) fn apply(&self, t: &mut ClipTransport, file: bool) {
        t.in_norm = self.in_norm;
        t.out_norm = self.out_norm;
        t.mode = MODES[usize::from(self.mode)];
        t.speed = self.speed;
        t.start_reverse = self.reverse;
        t.reverse = self.reverse;
        t.cues = self.cues;
        t.beat_loopr = self.beat_loopr;
        t.fit_mode = self.fit_mode;
        t.opacity = self.opacity;
        t.scale = self.scale;
        t.pos_x = self.pos_x;
        t.pos_y = self.pos_y;
        t.rotation_deg = self.rotation_deg;
        t.dot_bounce = self.dot_bounce;
        t.video_gain_pct = self.video_gain_pct.filter(|_| file);
        t.launch(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        show_file::{save, LoadedShow, Reconnect, Show},
        workspace::{StudioWorkspace, STAGE_COLUMNS, STAGE_LAYERS},
    };
    use serde_json::{json, Value};
    use std::fs;
    use tempfile::tempdir;

    fn parse(data: &Value) -> Result<Show, String> {
        Show::parse(&serde_json::to_vec(data).unwrap())
    }

    #[test]
    fn selected_shader_settings_round_trip_without_runtime_state() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        let key = (3, 15);
        ws.assign_slot_shader(key.0, key.1, 2, "Wave").unwrap();
        assert!(ws.set_clip_play_mode(ClipPlayMode::Bounce));
        assert!(ws.set_clip_reverse(true));
        ws.arena.clip_in_norm = 0.4;
        ws.arena.clip_out_norm = 0.45;
        ws.arena.beat_loopr = Some(2);
        ws.arena.clip_speed = 4.;
        ws.arena.clip_cues = [Some(0.), None, Some(1.), Some(0.8), None, Some(0.18)];
        ws.arena.clip_fit_mode = 0;
        ws.arena.clip_opacity = 0.68;
        ws.arena.clip_scale = 3.;
        ws.arena.clip_pos_x = -0.5;
        ws.arena.clip_pos_y = 0.5;
        ws.arena.clip_rot_deg = -180.;
        // No selection change: edits are still in the inspector, not the backing slot.
        let before = Show::capture(&ws, dir.path()).unwrap();
        ws.arena.clip_playing = false;
        ws.arena.clip_playhead = 0.49;
        ws.arena.clip_duration_sec = 57.;
        ws.arena.clip_reverse = false; // bounce is on its return leg
        ws.arena.active_cue = 5;
        let t = &mut ws.clip_matrix.slot_mut(key.0, key.1).unwrap().transport;
        t.generation = 62;
        t.wraps = 51;
        let path = dir.path().join("controls.voidshow");
        let saved = save(&ws, &path, None).unwrap();
        assert_eq!(saved.show, before);
        let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["version"], crate::show_file::CURRENT_VERSION);
        assert_eq!(
            value["clip_controls"],
            json!([{
                "row": 2, "col": 15, "in_norm": 0.4, "out_norm": 0.45, "beat_loopr": 2,
                "mode": 1, "speed": 4.0, "reverse": true,
                "cues": [0.0, null, 1.0, 0.8, null, 0.18], "fit_mode": 0,
                "opacity": 0.68, "scale": 3.0, "pos_x": -0.5, "pos_y": 0.5, "rotation_deg": -180.0
            }])
        );

        let mut restored = StudioWorkspace::new();
        restored
            .clip_matrix
            .slot_mut(key.0, key.1)
            .unwrap()
            .transport
            .generation = 900;
        saved.apply(&mut restored, true).unwrap();
        assert_eq!(restored.arena.selected_clip, None);
        assert!(restored
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
        let t = restored.clip_transport(key).unwrap();
        assert!(t.generation > 900);
        assert_eq!(t.wraps, 0);
        assert!(t.playing && t.reverse && t.start_reverse);
        assert_eq!(t.head, t.range().1);
        assert_eq!(Show::capture(&restored, dir.path()).unwrap(), before);
        restored.trigger_clip_live(key.0, key.1).unwrap();
        assert_eq!(restored.arena.clip_cues, ws.arena.clip_cues);
        assert_eq!(restored.arena.clip_playhead, t.range().1);
        assert_eq!(restored.arena.clip_opacity, 0.68);
        assert_eq!(restored.arena.clip_rot_deg, -180.);
    }

    #[test]
    fn video_gain_is_optional_validated_and_does_not_change_the_legacy_records() {
        let mut t = ClipTransport::default();
        t.fit_mode = 1;
        let original = ClipControls::capture(1, 3, t).unwrap();
        let mut json = serde_json::to_value(&original).unwrap();
        assert!(json.get("video_gain_pct").is_none());
        assert_eq!(serde_json::from_value::<ClipControls>(json.clone()).unwrap(), original);
        for pct in [69, 70, 100, 154, 180, 181] {
            json["video_gain_pct"] = json!(pct);
            let record: ClipControls = serde_json::from_value(json.clone()).unwrap();
            assert!(!record.valid(false));
            assert_eq!(record.valid(true), (70..=180).contains(&pct));
            if record.valid(true) {
                record.apply(&mut t, true);
                assert_eq!(t.video_gain_pct, Some(pct));
                assert_eq!(ClipControls::capture(1, 3, t), Some(record));
            }
        }
        original.apply(&mut t, true);
        assert_eq!(t.video_gain_pct, None);
    }

    #[test]
    fn video_gain_show_round_trip_and_reset_preserve_the_source() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("gain.mov");
        fs::write(&file, b"source").unwrap();
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(
            0, 6, file.to_str().unwrap().into(), "Clip".into(), "H264".into(), (8, 8),
        ).unwrap();
        let original = Show::capture(&ws, dir.path()).unwrap();
        ws.clip_matrix.slot_mut(0, 6).unwrap().transport.video_gain_pct = Some(137);
        let project = dir.path().join("gain.voidshow");
        let saved = save(&ws, &project, None).unwrap();
        assert_ne!(saved.show, original);
        let mut restored = StudioWorkspace::new();
        LoadedShow::open(&project, None).unwrap().apply(&mut restored, true).unwrap();
        assert_eq!(restored.clip_transport((0, 6)).unwrap().video_gain_pct, Some(137));
        restored.clip_matrix.slot_mut(0, 6).unwrap().transport.video_gain_pct = None;
        assert_eq!(Show::capture(&restored, dir.path()).unwrap(), original);
        assert_eq!(fs::read(file).unwrap(), b"source");
    }

    #[test]
    fn online_and_offline_file_controls_survive_resave_and_relink() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        let path = dir.path().join("take.png");
        fs::write(&path, []).unwrap();
        ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
            .unwrap();
        ws.assign_slot_media(
            4,
            19,
            path.to_str().unwrap().into(),
            "Take".into(),
            "PNG".into(),
            (1, 1),
        )
        .unwrap();
        ws.arena.clip_in_norm = 0.95;
        ws.arena.clip_out_norm = 1.;
        ws.arena.clip_speed = 0.1;
        ws.arena.clip_scale = 0.25;
        ws.arena.clip_opacity = 0.;
        ws.arena.clip_rot_deg = 180.;
        assert!(ws.set_clip_play_mode(ClipPlayMode::Pause));
        let project = dir.path().join("online.voidshow");
        let saved = save(&ws, &project, None).unwrap();
        assert_eq!(saved.missing(), 0);
        let mut restored = StudioWorkspace::new();
        saved.apply(&mut restored, true).unwrap();
        let t = restored.clip_transport((4, 19)).unwrap();
        assert_eq!((t.head, t.speed, t.fit_mode), (0.95, 0.1, 1));
        assert!(!t.playing);
        let media = dir.path().join("moved");
        fs::create_dir(&media).unwrap();
        fs::rename(&path, media.join("take.png")).unwrap();
        let offline = LoadedShow::open(&project, None).unwrap();
        assert_eq!(offline.missing(), 1);
        offline.apply(&mut restored, true).unwrap();
        let resaved = save(&restored, &dir.path().join("offline.voidshow"), None).unwrap();
        assert_eq!(resaved.show, saved.show);
        let changes = Reconnect::scan(&restored, &media).unwrap();
        assert_eq!(changes.changes().len(), 1);
        changes.apply(&mut restored).unwrap();
        restored.trigger_clip_live(4, 19).unwrap();
        assert!(!restored.arena.clip_playing);
        assert_eq!(restored.arena.clip_playhead, 0.95);
        assert_eq!(restored.arena.clip_speed, 0.1);
        assert_eq!(restored.arena.clip_scale, 0.25);
        assert_eq!(restored.arena.clip_rot_deg, 180.);
        assert_eq!(restored.arena.clip_opacity, 0.);
    }

    #[test]
    fn controls_are_sparse_and_cover_both_decks() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
            .unwrap();
        let capture = |ws: &StudioWorkspace| Show::capture(ws, dir.path()).unwrap();
        assert!(capture(&ws).clip_controls.unwrap().is_empty());
        for l in STAGE_LAYERS {
            for c in 0..STAGE_COLUMNS {
                ws.assign_slot_shader(l, c, 0, "Wave").unwrap();
                ws.arena.clip_play_mode = ClipPlayMode::OneShot;
            }
        }
        let full = capture(&ws);
        assert_eq!(full.clip_controls.as_ref().unwrap().len(), 80);
        assert_eq!(
            Show::parse(&serde_json::to_vec(&full).unwrap()).unwrap(),
            full
        );
        let mut too_many = full.clone();
        let controls = too_many.clip_controls.as_mut().unwrap();
        controls.push(controls[0].clone());
        assert!(too_many.validate().is_err());
    }

    #[test]
    fn rejects_invalid_version_coordinates_shapes_and_combinations() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(3, 15, 1, "Wave").unwrap();
        ws.arena.clip_speed = 2.;
        let mut show = Show::capture(&ws, dir.path()).unwrap();
        show.clips.retain(|p| (p.row, p.col) == (2, 15));
        let valid = serde_json::to_value(&show).unwrap();
        let record = &valid["clip_controls"][0];
        assert!(parse(&valid).is_ok());
        let mut legacy = valid.clone();
        legacy["version"] = 4.into();
        for track in legacy.pointer_mut("/track_layout/tracks").unwrap().as_array_mut().unwrap() {
            track.as_object_mut().unwrap().remove("role");
        }
        for controls in [json!([]), Value::Null, valid["clip_controls"].clone()] {
            legacy["clip_controls"] = controls;
            assert!(parse(&legacy).is_err());
        }
        legacy.as_object_mut().unwrap().remove("clip_controls");
        assert!(parse(&legacy).is_ok());
        for controls in [
            Value::Null,
            json!({}),
            json!([record, record]),
            json!([null]),
            json!([ClipControls::settings(2, 15, ClipTransport::default())]),
        ] {
            let mut invalid = valid.clone();
            invalid["clip_controls"] = controls;
            assert!(parse(&invalid).is_err());
        }
        for (field, value) in [
            ("row", json!(4)),
            ("col", json!(20)),
            ("col", json!(14)),
            ("mode", json!(4)),
            ("speed", json!(0.09)),
            ("speed", json!(4.1)),
            ("in_norm", json!(-0.1)),
            ("in_norm", json!(0.96)),
            ("out_norm", json!(0.049)),
            ("out_norm", json!(1.01)),
            ("beat_loopr", json!(0)),
            ("beat_loopr", json!(5)),
            ("cues", json!([0, null])),
            ("cues", json!([0, 1, null, 0, 1.1, 0])),
            ("fit_mode", json!(3)),
            ("opacity", json!(-0.1)),
            ("scale", json!(0.24)),
            ("scale", json!(3.1)),
            ("pos_x", json!(0.51)),
            ("pos_y", json!(-0.51)),
            ("rotation_deg", json!(181)),
            ("playing", json!(false)),
            ("head", json!(0)),
            ("reverse", json!(1)),
        ] {
            let mut invalid = valid.clone();
            invalid["clip_controls"][0][field] = value;
            assert!(parse(&invalid).is_err(), "accepted {field}");
        }
        for field in record.as_object().unwrap().keys() {
            let mut invalid = valid.clone();
            invalid["clip_controls"][0]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(parse(&invalid).is_err(), "missing {field}");
        }
        let mut invalid = valid.clone();
        invalid["clip_controls"][0]["in_norm"] = json!(0.4);
        invalid["clip_controls"][0]["out_norm"] = json!(0.449);
        assert!(parse(&invalid).is_err());
        invalid = valid.clone();
        invalid["clips"][0]["effect"] = json!(1);
        assert!(parse(&invalid).is_err());
        let mut file = valid;
        file["clips"][0]["shader"] = Value::Null;
        file["clips"][0]["file"] = json!("media.png");
        assert!(parse(&file).is_ok());
        for (field, value) in [("mode", json!(1)), ("reverse", json!(true))] {
            let mut invalid = file.clone();
            invalid["clip_controls"][0][field] = value;
            assert!(parse(&invalid).is_err(), "{field} on file");
        }
        show.clip_controls.as_mut().unwrap()[0].cues[3] = Some(f32::NAN);
        assert!(show.validate().is_err());
    }
}
