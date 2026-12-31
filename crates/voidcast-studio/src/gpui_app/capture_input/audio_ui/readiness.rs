//! Read-only checks. Never enumerate devices, request permission or change
//! the routing of the one active analysis bus during preflight.
use super::*;

#[cfg(target_os = "macos")]
pub(super) fn can_enable_bound_output(
    ws: &StudioWorkspace,
    panel: &audio::Panel,
    pad: (u16, u16),
    binding: &Profile,
    previous: Option<&Profile>,
) -> bool {
    let (layer, col) = pad;
    ws.mode == StudioMode::Authoring
        && ws.edit_pad().or(ws.arena.selected_clip) == Some(pad)
        && (ws.deck_start()..ws.deck_start() + DECK_COLUMNS).contains(&col)
        && ws.track_role(layer) == Some(TrackRole::Audio)
        && ws.can_trigger_clip(layer, col)
        && !ws.arena.layer_strips[usize::from(layer)].bypassed
        && ws.clip_matrix.slot(layer, col).is_some_and(|s| {
            !s.active && s.audio_input.as_ref().and_then(|a| a.source.as_ref()) == Some(binding)
        })
        && panel.source() == previous
        && panel.needs_output_start(binding)
        && panel.blocked(binding, false).is_none()
}

/// Only warn about a known constraint, not about the absence of audio in a
/// quiet room. A disconnected device cannot be diagnosed by opening it here.
fn pad_hint(panel: &audio::Panel, source: &Profile) -> Option<Issue> {
    if let Some(reason) = panel.blocked(source, true) {
        return Some(reason);
    }
    #[cfg(target_os = "macos")]
    if !source.continuous && matches!(source.backend, Backend::AppOutput | Backend::SystemOutput) {
        return Some(Issue::translated(crate::msg::inputs::EJECT_BYPASS_RELEASES_INPUT_USE_CONTINUOUS));
    }
    None
}

fn pad_notes(ws: &StudioWorkspace, panel: &audio::Panel, english: bool) -> Vec<String> {
    let mut groups: Vec<(Issue, Vec<String>)> = Vec::new();
    for (row, layer) in STAGE_LAYERS.into_iter().enumerate() {
        if ws.track_role(layer) != Some(TrackRole::Audio) {
            continue;
        }
        for col in 0..ws.stage_columns() {
            let Some(source) = ws
                .clip_matrix
                .slot(layer, col)
                .and_then(|s| s.audio_input.as_ref())
                .and_then(|a| a.source.as_ref())
            else {
                continue;
            };
            let Some(reason) = pad_hint(panel, source) else {
                continue;
            };
            // Only stage coordinates go into the review. No app, file or
            // device names. Group identical notices across pages.
            let label = format!(
                "D{} L{} C{:02}",
                col / DECK_COLUMNS + 1,
                row + 1,
                col % DECK_COLUMNS + 1
            );
            if let Some((_, cells)) = groups.iter_mut().find(|(r, _)| *r == reason) {
                cells.push(label);
            } else {
                groups.push((reason, vec![label]));
            }
        }
    }
    groups
        .into_iter()
        .map(|(reason, cells)| {
            let count = cells.len();
            let mut places = cells[..count.min(3)].join(" · ");
            if count > 3 {
                places.push_str(&format!(" +{}", count - 3));
            }
            let hint = if english { reason.1 } else { reason.0 };
            format!("{places}  {hint}")
        })
        .collect()
}


impl VoidCastStudioView {

    pub(in crate::gpui_app) fn preflight_audio_pads(&self) -> Vec<String> {
        pad_notes(
            &self.workspace,
            &self.network_panel.audio,
            self.prefs.english,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    fn tap() -> Profile {
        Profile {
            backend: Backend::SystemOutput,
            host: "Private speakers".into(),
            device: "macos:system".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            channel_pair: 0,
            auto_gain: false,
            buffer_frames: 0,
            continuous: false,
        }
    }

    #[test]
    fn preflight_never_starts_an_input_and_skips_unbound_or_parked_pads() {
        let panel = audio::Panel::default();
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        let source = tap();
        // The first page contains protected demo pads.
        for col in DECK_COLUMNS..DECK_COLUMNS + 5 {
            ws.assign_slot_audio(4, col, source.clone()).unwrap();
        }
        let notes = pad_notes(&ws, &panel, false);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(notes.len(), 1);
            assert!(notes[0].contains("D2 L4 C01") && notes[0].contains("+2"));
            assert!(!notes[0].contains("Private") && !notes[0].contains("macos:"));
        }
        #[cfg(windows)]
        assert!(notes.is_empty());
        ws.set_track_role(4, TrackRole::Material).unwrap();
        assert!(pad_notes(&ws, &panel, false).is_empty());
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        ws.unbind_audio_source(&source);
        assert!(pad_notes(&ws, &panel, false).is_empty());
        assert!(panel.source().is_none() && !panel.scanning());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn output_arm_rechecks_binding_selection_route_and_bypass() {
        let mut ws = StudioWorkspace::new();
        let mut panel = audio::Panel::default();
        let profile = tap();
        ws.select_deck(1);
        let pad = (4, DECK_COLUMNS + 1);
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        ws.assign_slot_audio(pad.0, pad.1, profile.clone()).unwrap();
        ws.arena.selected_layer = 4;
        ws.arena.edit_pad = Some(pad);
        ws.arena.selected_clip = Some(pad);
        assert!(can_enable_bound_output(&ws, &panel, pad, &profile, None));
        ws.arena.layer_strips[4].bypassed = true;
        assert!(!can_enable_bound_output(&ws, &panel, pad, &profile, None));
        ws.arena.layer_strips[4].bypassed = false;
        ws.arena.edit_pad = Some((4, DECK_COLUMNS + 2));
        assert!(!can_enable_bound_output(&ws, &panel, pad, &profile, None));
        ws.arena.edit_pad = None;
        let mut other = profile.clone();
        other.backend = Backend::AppOutput;
        other.device = "macos:app:com.example.dj".into();
        assert!(!can_enable_bound_output(&ws, &panel, pad, &other, None));
        panel.enable(&other, true);
        assert!(!can_enable_bound_output(&ws, &panel, pad, &profile, None));
        assert!(can_enable_bound_output(
            &ws,
            &panel,
            pad,
            &profile,
            Some(&other)
        ));
        panel.enable(&profile, true);
        assert!(!can_enable_bound_output(
            &ws,
            &panel,
            pad,
            &profile,
            Some(&profile)
        ));
        assert!(pad_notes(&ws, &panel, true)[0].contains("Continuous"));
        let mut warm = profile.clone();
        warm.continuous = true;
        ws.update_audio_source(&warm);
        assert!(pad_notes(&ws, &panel, true).is_empty());
        ws.mode = StudioMode::OnAir;
        panel.stop();
        assert!(!can_enable_bound_output(&ws, &panel, pad, &warm, None));
    }
}
