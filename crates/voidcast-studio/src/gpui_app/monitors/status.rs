//! Separate permanent obstacles from an asynchronous first-frame wait.
//! A valid composite can still contain none of the selected layer.
use super::*;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Obstacle {
    TestCard,
    Fault,
    Empty,
    Offline,
    WrongKind,
    Input,
    Invalid,
}

pub(super) fn obstacle(ws: &StudioWorkspace, input: Option<u16>, fault: bool) -> Option<Obstacle> {
    let a = &ws.arena;
    if a.show_test_card {
        return Some(Obstacle::TestCard);
    }
    if fault {
        return Some(Obstacle::Fault);
    }
    if a.audition.draft.is_some() || a.take_active {
        return None;
    }
    let (l, c) = a.selected_clip?;
    let Some(slot) = ws.clip_matrix.slot(l, c) else {
        return Some(Obstacle::Invalid);
    };
    if slot.offline_path.is_some() {
        Some(Obstacle::Offline)
    } else if !slot.has_media {
        Some(Obstacle::Empty)
    } else if !ws.slot_role_compatible(l, c) {
        Some(Obstacle::WrongKind)
    } else if input == Some(l) {
        Some(Obstacle::Input)
    } else if !ws.can_trigger_clip(l, c) {
        Some(Obstacle::Invalid)
    } else {
        None
    }
}

impl Obstacle {
    pub(super) fn label(self, view: &VoidCastStudioView) -> &'static str {
        match self {
            Self::TestCard => view.tr(crate::msg::outputs::TURN_OFF_TEST_CARD_PREVIEW),
            Self::Fault => view.tr(crate::msg::outputs::WAITING_PROGRAM_RECOVERY),
            Self::Empty => view.tr(crate::msg::outputs::EMPTY_PAD_SELECT_CLIP),
            Self::Offline => view.tr(crate::msg::outputs::OFFLINE_RELINK_CLIP),
            Self::WrongKind => view.tr(crate::msg::outputs::CLIP_LAYER_TYPES_DIFFER),
            Self::Input => view.tr(crate::msg::outputs::LIVE_INPUT_OWNS_LAYER),
            Self::Invalid => view.tr(crate::msg::outputs::CANNOT_PREVIEW_PAD),
        }
    }
}

// Only report a definite zero. Do not assume that a texture is visible
// just because the routing permits it, or confuse a master FX pad with media.
pub(super) fn hidden_layer(ws: &StudioWorkspace) -> bool {
    if ws.arena.audition.draft.is_some() || ws.arena.take_active {
        return false;
    }
    let Some((l, c)) = ws.arena.selected_clip else {
        return false;
    };
    let Some(i) = track_index_for_layer(usize::from(l)) else {
        return false;
    };
    if !ws.picture_pad(l, c) {
        return false;
    }
    let mut route = ws.picture_route();
    route.columns[i] = Some(c);
    !route.visible_if(ws, i, None, false)
}

pub(super) fn address(deck: u16, layer: u16, column: u16) -> String {
    let row = track_index_for_layer(usize::from(layer)).unwrap_or(0) + 1;
    let page = if deck / DECK_COLUMNS != column / DECK_COLUMNS {
        format!("D{} ", column / DECK_COLUMNS + 1)
    } else {
        String::new()
    };
    format!("{page}L{row}/{:02}", column % DECK_COLUMNS + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_permanent_loading_state_for_empty_offline_captured_or_test_card() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 1).unwrap();
        assert_eq!(obstacle(&ws, None, false), None);
        ws.arena.blackout = true;
        ws.arena.freeze_hold = true;
        assert_eq!(obstacle(&ws, Some(1), false), None);
        assert_eq!(obstacle(&ws, Some(0), false), Some(Obstacle::Input));
        assert_eq!(obstacle(&ws, None, true), Some(Obstacle::Fault));
        ws.clip_matrix.slot_mut(0, 1).unwrap().has_media = false;
        assert_eq!(obstacle(&ws, None, false), Some(Obstacle::Empty));
        ws.clip_matrix.slot_mut(0, 1).unwrap().offline_path = Some("missing.mov".into());
        assert_eq!(obstacle(&ws, None, false), Some(Obstacle::Offline));
        ws.arena.show_test_card = true;
        assert_eq!(obstacle(&ws, None, false), Some(Obstacle::TestCard));
    }

    #[test]
    fn candidate_routing_does_not_depend_on_the_live_column_or_mark_fx_as_missing_video() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.clip_matrix.layer_opacity[0] = 1.;
        ws.arena.crossfader = 0.5;
        ws.arena.layer_strips[0].bypassed = false;
        assert!(!hidden_layer(&ws));
        ws.arena.layer_strips[0].bypassed = true;
        assert!(hidden_layer(&ws));
        ws.select_clip_for_preview(4, 1).unwrap();
        assert!(!hidden_layer(&ws));
        assert!(ws.running_slot(0).is_none());
    }

    #[test]
    fn queued_preview_addresses_disambiguate_the_same_column_on_other_pages() {
        assert_eq!(address(0, 0, 0), "L1/01");
        assert_eq!(address(0, 3, DECK_COLUMNS), "D2 L3/01");
        assert_eq!(address(DECK_COLUMNS, 3, 0), "D1 L3/01");
    }
}
