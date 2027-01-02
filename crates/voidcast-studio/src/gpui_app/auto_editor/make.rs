use super::*;

use crate::scene_packs::vacant_page;

/// Called on a private workspace candidate only. Avoid select_deck and
/// assign_slot_media: neither the cue nor the operator's viewport should move.
pub(super) fn file_page(
    ws: &mut StudioWorkspace,
    batch: &MediaBatch,
    english: bool,
) -> Result<std::ops::Range<u16>, String> {
    let fail = || crate::msg::get(english, m::AUTO_NO_DECK).to_owned();
    if batch.paths.is_empty() || batch.paths.len() > VISIBLE_COLS {
        return Err(crate::msg::get(english, m::AUTO_NO_CLIPS).into());
    }
    let deck = match vacant_page(ws) {
        Some(index) => index,
        None => {
            ws.add_deck().map_err(|_| fail())?;
            vacant_page(ws).ok_or_else(fail)?
        }
    };
    let mut layers = ws
        .layer_order()
        .into_iter()
        .filter(|&l| {
            matches!(
                ws.track_role(l),
                Some(TrackRole::Material | TrackRole::Overlay)
            )
        })
        .collect::<Vec<_>>();
    layers.sort_by_key(|&l| ws.track_role(l) != Some(TrackRole::Material));
    let Some(&base) = layers.first() else {
        return Err(fail());
    };
    let start = deck as u16 * DECK_COLUMNS;
    ws.set_deck_metadata(deck, Some("AutoShow"), None)
        .map_err(|_| fail())?;
    for (offset, path) in batch.paths.iter().enumerate() {
        if !MediaBatch::supported(path) {
            return Err(fail());
        }
        // Even a tiny batch has two background alternatives before an
        // additional layer takes a clip. No duplicate references or filler.
        let layer = if offset % 3 == 2 {
            layers.get(1).copied().unwrap_or(base)
        } else {
            base
        };
        let name = path.file_name().and_then(|s| s.to_str()).ok_or_else(fail)?;
        let codec = path.extension().and_then(|s| s.to_str()).ok_or_else(fail)?;
        ws.place_slot_media(
            layer,
            start + offset as u16,
            path.to_string_lossy().into_owned(),
            name.into(),
            codec.to_uppercase(),
            (0, 0),
        )
        .map_err(|_| fail())?;
    }
    Ok(start..start + DECK_COLUMNS)
}

impl VoidCastStudioView {
    pub(super) fn make_auto_show(&mut self) -> Result<(), String> {
        let editor = &self.auto_editor;
        let creating_page = editor.pool != Pool::Deck;
        if editor.pool == Pool::Folder && !self.auto_pool_safe() {
            return Err(self.tr(m::POOL_LOCKED).into());
        }
        if editor.measured_grid().is_some() && !self.auto_grid_editable() {
            return Err(self.tr(m::AUTO_BAR_LOCKED).into());
        }
        if self.workspace.arena.take_active
            || self.workspace.arena.take_returning
            || self.workspace.tally.structural_locked
            || self.workspace.tally.on_air
            || self.launch.pending()
            || self.selecting()
            || self.midi_routing() != MidiRouting::Perform
            || creating_page && self.gpu.live_input_layer().is_some()
        {
            return Err(self.tr(m::AUTO_DESK_BUSY).into());
        }
        let english = self.prefs.english;
        let local = |e: String| crate::autoshow::message(&e, english).to_owned();
        let style = editor.style();
        let song = editor
            .measured_grid()
            .cloned()
            .or_else(|| {
                editor
                    .fixed
                    .map(|(bpm, sec)| SongAnalysis::preset(f32::from(bpm), u32::from(sec) * 1000))
            });
        // No await or re-entrant calls between staging and swapping. Failure
        // (including layout, references, and size) leaves no partial Deck.
        let mut ws = self.workspace.clone();
        let prior = ws.auto_show.take();
        let next = if editor.pool == Pool::Pack {
            crate::scene_packs::install_localized(&mut ws, style, song, english).map_err(local)?
        } else {
            let mut prefs = self.auto_show_preferences();
            if editor.pool == Pool::Folder {
                let (_, batch) = editor
                    .folder
                    .as_ref()
                    .ok_or_else(|| self.tr(m::AUTO_NO_CLIPS).to_owned())?;
                batch.install(
                    &mut ws,
                    &mut prefs,
                    &self.auto_folder_hints(),
                    style,
                    song.as_ref().map_or_else(|| style.bpm(), |s| s.bpm),
                    english,
                    editor.song_id(),
                )?;
            }
            let song = song.unwrap_or_else(|| SongAnalysis::preset(style.bpm(), 120_000));
            AutoShow::generate_with(&ws, song, style, &prefs).map_err(local)?
        };
        next.validate_workspace(&ws).map_err(local)?;
        ws.auto_show = Some(if let Some(mut previous) = prior {
            previous.replace(next).map_err(local)?;
            previous
        } else {
            next
        });
        crate::show_file::check_project_budget(&ws)?;
        let mut added = Vec::new();
        if creating_page {
            for layer in STAGE_LAYERS {
                for col in 0..ws.stage_columns() {
                    if ws.clip_matrix.slot(layer, col).is_some_and(|s| s.has_media)
                        && !self
                            .workspace
                            .clip_matrix
                            .slot(layer, col)
                            .is_some_and(|s| s.has_media)
                    {
                        added.push((layer, col));
                    }
                }
            }
        }
        self.auto_editor.folder_receipt = if editor.pool == Pool::Folder {
            ws.auto_show.as_ref().map(|show| pool::usage(show, &added, english))
        } else {
            None
        };
        self.workspace = ws;
        for (layer, col) in added {
            self.added_visual(layer, col);
        }
        self.auto_editor.builder = false;
        self.auto_editor.zoom = false;
        self.auto_editor.cursor_ms = 0;
        self.auto_editor.pool = Pool::Deck;
        self.auto_editor.folder = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_page_respects_custom_metadata_and_preview() {
        let mut ws = StudioWorkspace::new();
        let first = vacant_page(&ws).unwrap_or_else(|| ws.add_deck().unwrap());
        ws.set_deck_metadata(first, Some("Keep"), None).unwrap();
        assert_ne!(vacant_page(&ws), Some(first));
        let second = vacant_page(&ws).unwrap_or_else(|| ws.add_deck().unwrap());
        ws.arena.selected_clip = Some((STAGE_LAYERS[0], second as u16 * DECK_COLUMNS));
        assert_ne!(vacant_page(&ws), Some(second));
    }

    #[test]
    fn folder_uses_private_page_and_only_its_media_without_touching_preview() {
        let mut ws = StudioWorkspace::new();
        let before = (
            ws.arena.selected_clip,
            ws.arena.active_deck,
            ws.clip_matrix.active_slot_per_layer.clone(),
        );
        let paths = ["indigo_128.mov", "prism.png", "stage.jpg", "lines.mp4"]
            .map(PathBuf::from)
            .to_vec();
        let batch = MediaBatch {
            total: paths.len(),
            paths,
        };
        let columns = file_page(&mut ws, &batch, true).unwrap();
        let mut prefs = crate::autoshow::Preferences::default();
        prefs.columns = Some(columns.clone());
        let plan =
            AutoShow::generate_with(&ws, SongAnalysis::preset(128., 90_000), Style::Edm, &prefs)
                .unwrap();
        plan.validate_workspace(&ws).unwrap();
        assert!(plan
            .cues()
            .all(|cue| cue.columns.iter().flatten().all(|c| columns.contains(c))));
        assert_eq!(
            before,
            (
                ws.arena.selected_clip,
                ws.arena.active_deck,
                ws.clip_matrix.active_slot_per_layer
            )
        );
    }

    #[test]
    fn project_change_invalidates_pending_folder_and_old_selection() {
        let mut state = Editor::default();
        state.select(1, true);
        state.job = Some(Job::Picking(Arc::new(()), true));
        state.cursor_ms = 42_000;
        state.select(2, false);
        assert!(state.job.is_none());
        assert_eq!(state.cursor_ms, 0);
        assert!(!state.advanced);
    }
}

#[cfg(test)]
#[test]
fn changing_half_phase_or_doubling_is_relative_to_the_original_grid() {
    let mut state = Editor::default();
    assert!(state.set_grid(GridRate::Double).is_err());
    let song = SongAnalysis::preset(128., 90_000);
    state.audio = Some(Report { song: song.clone(), confidence: 0.9, tempo_changes: 0, longest_bridge_ms: None });
    for rate in [GridRate::HalfSecond, GridRate::HalfFirst, GridRate::Double, GridRate::Original] {
        state.set_grid(rate).unwrap();
        assert_eq!(state.measured_grid().unwrap(), &rate.apply(&song).unwrap());
        assert_eq!(state.audio.as_ref().unwrap().song, song);
    }
    assert!(state.adjusted.is_none());
}

#[cfg(test)]
#[test]
fn correcting_a_bar_is_reversible_and_relative_to_the_selected_grid() {
    let mut state = Editor::default();
    assert!(state.set_downbeat(Some(1)).is_err());
    let song = SongAnalysis::preset(120., 60_000);
    state.audio = Some(Report { song: song.clone(), confidence: 0.9, tempo_changes: 0, longest_bridge_ms: None });
    for rate in [GridRate::Original, GridRate::HalfSecond, GridRate::HalfFirst, GridRate::Double] {
        state.set_grid(rate).unwrap();
        let before = state.measured_grid().unwrap().clone();
        for phase in [3, 0, 1, 2] {
            state.set_downbeat(Some(phase)).unwrap();
            let grid = state.measured_grid().unwrap();
            assert_eq!(grid.beats_ms, before.beats_ms);
            assert_eq!(grid.bar_origin, Some(phase));
            assert_eq!(state.audio.as_ref().unwrap().song, song);
            assert!(state.set_downbeat(Some(4)).is_err());
            assert!(state.set_grid(GridRate::Original).is_err());
            assert_eq!(state.measured_grid().unwrap().bar_origin, Some(phase));
        }
        state.set_downbeat(None).unwrap();
        assert_eq!(state.measured_grid(), Some(&before));
    }
    state.set_grid(GridRate::Original).unwrap();
    assert!(state.adjusted.is_none());
}

#[cfg(test)]
#[test]
fn ruler_edges_and_locked_section_or_layer_are_protected() {
    assert_eq!(downbeat_window(&[], None), 0..0);
    assert_eq!(downbeat_window(&[100,400,600], Some(500)), 0..0);
    let beats = [80,500,974,1430,1830,2250,2670,3200,3600];
    assert_eq!(downbeat_window(&beats, None), 0..4);
    assert_eq!(downbeat_window(&beats, Some(1810)), 4..8);
    assert_eq!(downbeat_window(&beats, Some(u32::MAX)), 5..9);
    let mut ws = StudioWorkspace::new();
    let mut show = AutoShow::generate(&ws, SongAnalysis::preset(120., 60_000), Style::Techno).unwrap();
    show.sections[0].layer_locks[1] = true;
    ws.auto_show = Some(show);
    assert!(locked_music(&ws));
    let s = &mut ws.auto_show.as_mut().unwrap().sections[0];
    s.layer_locks[1] = false;
    s.locked = true;
    assert!(locked_music(&ws));
    ws.auto_show.as_mut().unwrap().sections[0].locked = false;
    assert!(!locked_music(&ws));
}
