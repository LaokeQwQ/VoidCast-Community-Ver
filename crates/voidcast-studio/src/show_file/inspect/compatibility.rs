//! Golden reports are also consumed by Pro's Go score / preflight tests.
//! Rust produces them from actual saved projects, not hand-built reports.
use crate::{
    show_file::{inspect, save, LoadedShow},
    workspace::{StudioWorkspace, STAGE_LAYERS},
};
use serde_json::Value;
use tempfile::tempdir;

pub(crate) fn fixture(name: &str, decks: usize, column: u16) -> StudioWorkspace {
    let mut ws = StudioWorkspace::new();
    while ws.deck_count() < decks {
        ws.add_deck().unwrap();
    }
    // Strip starter slots and FX so changing a demo does not rewrite a
    // protocol fixture. Count allocated pages, not populated columns.
    ws.arena.effects_stack.clear();
    for row in STAGE_LAYERS {
        for col in 0..ws.stage_columns() {
            ws.clear_slot(row, col).unwrap();
        }
    }
    if name == "renamed" {
        ws.set_deck_metadata(1, Some("Encore"), None).unwrap();
    }
    ws.arena.bpm = 128.;
    ws.assign_slot_shader(0, column - 1, 2, "Intro").unwrap();
    ws
}

#[test]
fn public_reports_match_pro_across_versions_and_stage_extents() {
    for (name, report, decks, column, size) in [
        ("v7", include_str!("testdata/v7.json"), 2, 20, [1920, 1080]),
        (
            "renamed",
            include_str!("testdata/renamed.json"),
            2,
            20,
            [4096, 1080],
        ),
        (
            "deck3",
            include_str!("testdata/deck3.json"),
            3,
            21,
            [1080, 1920],
        ),
        (
            "deck6",
            include_str!("testdata/deck6.json"),
            6,
            60,
            [2160, 4096],
        ),
    ] {
        let dir = tempdir().unwrap();
        let path = dir.path().join(format!("{name}.voidshow"));
        let ws = fixture(name, decks, column);
        save(&ws, &path, None).unwrap();
        let args = ["--inspect-show".into(), path.to_str().unwrap().to_owned()];
        let mut out = Vec::new();
        inspect::run(&args, &mut out).unwrap();
        let actual: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            actual,
            serde_json::from_str::<Value>(report).unwrap(),
            "{name}"
        );

        // Output routing stays local; loading a show never starts playback.
        let mut dest = StudioWorkspace::new();
        assert!(dest.set_program_size(size));
        for bad in [[63, 2160], [8193, 64], [2161, 4096], [u32::MAX, u32::MAX]] {
            assert!(!dest.set_program_size(bad));
        }
        LoadedShow::open(&path, None)
            .unwrap()
            .apply(&mut dest, true)
            .unwrap();
        assert_eq!(dest.arena.program_size(), size);
        assert_eq!(dest.deck_count(), decks);
        assert_eq!(dest.current_scene_column(), None);
        if name == "renamed" {
            assert_eq!(dest.deck_name(1), Some("Encore"));
        }
        dest.trigger_arena_column(column - 1).unwrap();
        assert_eq!(dest.current_scene_column(), Some(column - 1));
        assert!(dest.clip_matrix.slot(0, column - 1).unwrap().active);
        assert!(dest.trigger_arena_column(dest.stage_columns()).is_err());
        assert_eq!(dest.current_scene_column(), Some(column - 1));
    }
}

#[test]
fn empty_last_deck_is_part_of_the_inventory() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("empty-tail.voidshow");
    let mut ws = StudioWorkspace::new();
    while ws.deck_count() < 6 {
        ws.add_deck().unwrap();
    }
    let saved = save(&ws, &path, None).unwrap();
    let report = serde_json::to_value(super::Report::from_show(&saved)).unwrap();
    assert_eq!(report["deck_count"], 6);
    assert!(report["clips"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["column"].as_u64().unwrap() <= 20));
}
