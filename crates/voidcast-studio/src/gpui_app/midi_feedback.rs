//! Resolve already-requested latch feedback after the desk handled the action.
use crate::real_midi::{MidiMsgKind, MidiTarget, UserMidiRouter};
use crate::workspace::{track_index_for_layer, StudioWorkspace};

pub(super) fn led_velocity(
    router: &UserMidiRouter,
    ws: &StudioWorkspace,
    status: u8,
    data1: u8,
    requested: u8,
) -> u8 {
    if status & 0xf0 != 0x90 || data1 >= 128 {
        return requested;
    }
    let channel = (status & 0x0f) + 1;
    let mut bindings = router
        .bindings()
        .iter()
        .filter(|b| b.kind == MidiMsgKind::NoteOn && b.channel == channel && b.number == data1);
    let Some(binding) = bindings.next() else {
        return requested;
    };
    // A mouse, hotkey or emergency cut can change the actual latch between
    // MIDI presses. Legacy Value notes have no toggle state at all.
    let on = match binding.target {
        target if !target.available_in(ws.stage_columns()) => false,
        MidiTarget::Blackout => ws.arena.blackout,
        MidiTarget::Freeze => ws.arena.freeze_hold,
        MidiTarget::LayerBypass(layer) if track_index_for_layer(layer).is_some() => {
            ws.arena.layer_strips[layer].bypassed
        }
        _ => return requested,
    };
    // Explicit presets may share a note. The LED action carries no target
    // identity, so never recolor a second owner's feedback on that note.
    if bindings.next().is_some() {
        return requested;
    }
    if on {
        binding.led_active_vel
    } else {
        binding.led_idle_vel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::{MidiBindMode, MidiBinding};
    use crate::workspace::STAGE_LAYERS;

    fn note(target: MidiTarget) -> MidiBinding {
        MidiBinding {
            channel: 16,
            kind: MidiMsgKind::NoteOn,
            number: 82,
            mode: MidiBindMode::Toggle,
            pickup: false,
            invert: false,
            min: 0.,
            max: 1.,
            target,
            led_active_vel: 96,
            led_idle_vel: 7,
        }
    }

    #[test]
    fn legacy_blackout_and_learned_freeze_follow_the_actual_desk() {
        let mut ws = StudioWorkspace::new();
        let mut router = UserMidiRouter::new();
        router.upsert_binding(MidiBinding {
            mode: MidiBindMode::Value,
            ..note(MidiTarget::Blackout)
        });
        router.upsert_binding(MidiBinding {
            channel: 1,
            ..note(MidiTarget::Freeze)
        });
        ws.arena.blackout = true;
        ws.arena.freeze_hold = false;
        assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 7), 96);
        assert_eq!(led_velocity(&router, &ws, 0x90, 82, 96), 7);
        ws.arena.blackout = false;
        ws.arena.freeze_hold = true;
        assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 96), 7);
        assert_eq!(led_velocity(&router, &ws, 0x90, 82, 7), 96);
    }

    #[test]
    fn unmapped_deck_notes_remain_idle_until_the_page_exists() {
        let mut ws = StudioWorkspace::new();
        for target in [MidiTarget::ClipTrigger(4, 20), MidiTarget::ColumnTrigger(20)] {
            let mut router = UserMidiRouter::new();
            router.upsert_binding(MidiBinding {
                mode: MidiBindMode::Piano,
                ..note(target)
            });
            assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 96), 7);
        }
        ws.add_deck().unwrap();
        let mut router = UserMidiRouter::new();
        router.upsert_binding(MidiBinding {
            mode: MidiBindMode::Piano,
            ..note(MidiTarget::ColumnTrigger(20))
        });
        assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 96), 96);
    }

    #[test]
    fn bypass_reads_the_sparse_model_index_not_the_ui_row() {
        let mut ws = StudioWorkspace::new();
        for layer in STAGE_LAYERS.map(usize::from) {
            let mut router = UserMidiRouter::new();
            router.upsert_binding(note(MidiTarget::LayerBypass(layer)));
            ws.arena.layer_strips[layer].bypassed = true;
            assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 7), 96);
            ws.arena.layer_strips[layer].bypassed = false;
            assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 96), 7);
        }
    }

    #[test]
    fn unrelated_hidden_and_ambiguous_feedback_is_passed_through() {
        let ws = StudioWorkspace::new();
        for target in [
            MidiTarget::LayerBypass(2),
            MidiTarget::LayerBypass(usize::MAX),
            MidiTarget::ClipTrigger(3, 1),
            MidiTarget::DrumPad(0),
        ] {
            let mut router = UserMidiRouter::new();
            router.upsert_binding(note(target));
            assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 45), 45);
        }
        let mut router = UserMidiRouter::new();
        router.upsert_binding(note(MidiTarget::Blackout));
        for (status, number) in [(0x8f, 82), (0xbf, 82), (0x91, 82), (0x9f, 83)] {
            assert_eq!(led_velocity(&router, &ws, status, number, 45), 45);
        }
        router.upsert_binding(MidiBinding {
            mode: MidiBindMode::Value,
            ..note(MidiTarget::BpmTap)
        });
        assert_eq!(led_velocity(&router, &ws, 0x9f, 82, 45), 45);
    }
}
