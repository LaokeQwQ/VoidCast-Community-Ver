//! A route changes a draft's gesture, never the pad mapping or the live voices.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Lane {
    occupied: bool,
    effect: Option<u8>,
    config: DrumPadConfig,
}

impl Lane {
    fn snapshot(drum: &DrumState, phrase: Option<&DrumPhrase>) -> [Self; DRUM_PADS.len()] {
        let lanes = phrase.map_or([[0; 16]; DRUM_PADS.len()], DrumPhrase::lanes);
        std::array::from_fn(|pad| Self {
            occupied: lanes[pad].iter().any(|&v| v != 0),
            effect: drum.effect(pad),
            config: drum.config(pad),
        })
    }

    fn caption(&self, desk: &VoidCastStudioView, pad: usize) -> String {
        let key = &DRUM_PADS[pad];
        let name = self.effect.map_or_else(
            || key.label(desk.prefs.english),
            |id| desk.pad_effect_name(id),
        );
        format!("{}   {name}", key.key)
    }
}

// A patch can change independently of the draft revision. Do not silently
// retarget an open menu, or turn a move into a swap when a lane fills up.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MenuState {
    project: u64,
    deck: u16,
    slot: usize,
    revision: u64,
    lanes: [Lane; DRUM_PADS.len()],
}

impl MenuState {
    fn read(desk: &VoidCastStudioView) -> Option<Self> {
        let phrases = &desk.phrases;
        if !desk.context_editable()
            || !desk.editing_phrases()
            || !desk.phrase_surface_allowed()
            || phrases.page != Page::Steps
            || phrases.book.busy()
            || phrases.project != desk.workspace.arena.project_generation
        {
            return None;
        }
        Some(Self {
            project: phrases.project,
            deck: desk.workspace.deck_start(),
            slot: phrases.slot,
            revision: phrases.revision,
            lanes: Lane::snapshot(&desk.workspace.arena.drum, phrases.selected().phrase()),
        })
    }
}

pub(super) fn menu(
    menu: PopupMenu,
    entity: &Entity<VoidCastStudioView>,
    from: usize,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let desk = entity.read(cx);
    let Some(state) = MenuState::read(desk) else {
        return menu;
    };
    let Some(source) = state.lanes.get(from) else {
        return menu;
    };
    let drum = &desk.workspace.arena.drum;
    let p = desk.theme.palette;
    let mut menu = context_ui::panel(
        menu,
        p,
        source.caption(desk, from),
        format!("{} · {}", LETTERS[state.slot], desk.tr(crate::msg::performance::ROUTE_FX)),
    )
    .min_w(px(310.));
    if !drum.allows_automation(from) || !source.occupied {
        let reason = if !drum.allows_automation(from) {
            desk.tr(crate::msg::performance::PAD_ONLY_ACCEPTS_MANUAL_HITS)
        } else {
            desk.tr(crate::msg::performance::ADD_HIT_ROW_FIRST)
        };
        return menu.item(context_ui::action(p, "icons/lock.svg", reason, "").disabled(true));
    }

    // Keep the keyboard order inside each group. Identical peak diagrams
    // are not enough to rule out a swap: exact timing may still differ.
    let mut previous = None;
    for group in 0..3 {
        for (to, target) in state.lanes.iter().enumerate() {
            if to == from {
                continue;
            }
            let swap = target.occupied;
            let allowed = lane_destination_allowed(drum, from, to, swap);
            let section = if !allowed { 2 } else { usize::from(swap) };
            if section != group {
                continue;
            }
            if previous.is_some_and(|prev| prev != section) {
                menu = menu.separator();
            }
            previous = Some(section);
            let name = target.caption(desk, to);
            if !allowed {
                let reason = if !drum.allows_automation(to) {
                    desk.tr(crate::msg::performance::MANUAL_ONLY_ROUTE).to_owned()
                } else {
                    let silent = if target.config.strength == 0 {
                        to
                    } else {
                        from
                    };
                    format!(
                        "{} {} 0%",
                        DRUM_PADS[silent].key,
                        desk.tr(crate::msg::performance::STRENGTH)
                    )
                };
                menu =
                    menu.item(context_ui::action(p, "icons/lock.svg", name, reason).disabled(true));
                continue;
            }
            let (icon, action) = if swap {
                ("icons/repeat.svg", desk.tr(crate::msg::performance::SWAP_ROWS))
            } else {
                let icon = if to > from {
                    "icons/arrow-down.svg"
                } else {
                    "icons/arrow-up.svg"
                };
                (icon, desk.tr(crate::msg::performance::MOVE_HERE))
            };
            let weak = entity.downgrade();
            menu = menu.item(context_ui::action(p, icon, name, action).on_click(
                move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if window.is_window_active() && MenuState::read(this) == Some(state) {
                            this.edit_phrase(Edit::Route { from, to, swap }, window, cx);
                        }
                    });
                },
            ));
        }
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_can_rescue_a_silent_row_but_never_send_a_gesture_to_one() {
        let mut drum = DrumState::default();
        for bad in [DRUM_PADS.len(), usize::MAX] {
            assert!(!lane_destination_allowed(&drum, 0, bad, false));
            assert!(!lane_destination_allowed(&drum, bad, 0, true));
        }
        assert!(!lane_destination_allowed(&drum, 1, 1, false));
        assert!(lane_destination_allowed(&drum, 0, 1, true));
        let mut cfg = drum.config(0);
        cfg.strength = 0;
        drum.set_config(0, cfg);
        assert!(lane_destination_allowed(&drum, 0, 1, false));
        assert!(!lane_destination_allowed(&drum, 0, 1, true));
        assert!(!lane_destination_allowed(&drum, 1, 0, false));
        assert!(!lane_destination_allowed(&drum, 1, 0, true));
        assert!(drum.set_effect(2, Some(3)));
        for swap in [false, true] {
            assert!(!lane_destination_allowed(&drum, 1, 2, swap));
            assert!(!lane_destination_allowed(&drum, 2, 1, swap));
        }
    }

    #[test]
    fn snapshot_sees_held_rows_and_independent_changes_to_mapping_or_strength() {
        let mut drum = DrumState::default();
        let held = DrumPhrase::single_hold(0, 0, 16, 40).unwrap();
        let before = Lane::snapshot(&drum, Some(&held));
        assert!(before[0].occupied);
        assert!(!before[1].occupied);
        assert!(Lane::snapshot(&drum, None).iter().all(|l| !l.occupied));
        let filled = held.with_step(1, 10, 4).unwrap();
        assert!(Lane::snapshot(&drum, Some(&filled))[1].occupied);
        assert!(drum.set_effect(1, Some(20)));
        let changed = Lane::snapshot(&drum, Some(&held));
        assert!(changed != before);
        let mut cfg = drum.config(1);
        cfg.strength = 0;
        drum.set_config(1, cfg);
        assert!(Lane::snapshot(&drum, Some(&held)) != changed);
    }
}
