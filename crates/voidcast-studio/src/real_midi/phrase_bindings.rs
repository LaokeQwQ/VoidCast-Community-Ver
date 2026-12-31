//! Edge-triggered phrase controls. Other NoteOn bindings (notably drum pads)
//! can still re-strike without NoteOff, just as before.
use super::{MidiBindMode, MidiBinding, MidiMsgKind, MidiTarget, ParsedMidi};

const SLOTS: [char; 4] = ['A', 'B', 'C', 'D'];

impl MidiTarget {
    pub(crate) fn is_phrase(self) -> bool {
        matches!(
            self,
            Self::PhrasePlay(_) | Self::PhraseFill(_) | Self::PhraseStop
        )
    }

    pub(super) fn valid_phrase_index(self) -> bool {
        match self {
            Self::PhrasePlay(i) | Self::PhraseFill(i) => i < SLOTS.len(),
            _ => true,
        }
    }

    pub(super) fn phrase_label(self, index: usize, english: bool, invalid: &str) -> String {
        let Some(slot) = SLOTS.get(index) else {
            return invalid.into();
        };
        let fill = matches!(self, Self::PhraseFill(_));
        if english {
            format!("Phrase {slot} · {}", if fill { "Fill" } else { "Play" })
        } else {
            format!("乐句 {slot} · {}", if fill { "加花" } else { "播放" })
        }
    }
}

pub(super) fn slot_index(raw: &str) -> Result<usize, String> {
    match raw.as_bytes() {
        [digit @ b'0'..=b'3'] => Ok(usize::from(digit - b'0')),
        _ => Err("Invalid phrase index (expected 0–3)".into()),
    }
}

// Older mappings could omit the number. Require an actual number (including
// note 0) on new phrase controls; don't silently assign a truncated field.
pub(super) fn explicit_number<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<u8>, D::Error> {
    <u8 as serde::Deserialize>::deserialize(d).map(Some)
}

impl MidiBinding {
    pub(super) fn valid_phrase_button(&self) -> bool {
        self.target.valid_phrase_index()
            && self.kind == MidiMsgKind::NoteOn
            && self.mode == MidiBindMode::Piano
            && (1..=16).contains(&self.channel)
            && self.number <= 127
            && !self.invert
            && !self.pickup
            && self.min == 0.
            && self.max == 1.
            && self.led_active_vel <= 127
            && self.led_idle_vel <= 127
    }

    pub(super) fn phrase_conflict(&self, other: &Self) -> bool {
        (self.target.is_phrase() || other.target.is_phrase())
            && self.target != other.target
            && self.kind == MidiMsgKind::NoteOn
            && other.kind == MidiMsgKind::NoteOn
            && self.channel == other.channel
            && self.number == other.number
    }
}

/// Track physical notes independently from the current map. A held key may
/// be unbound now and become a phrase (or Blackout) on a later bank recall.
/// Fixed-size masks. Only check the pad binding on preview edges.
#[derive(Clone, Debug, Default)]
pub(super) struct PhraseButtons {
    down: [u128; 16],
    mapped: [u128; 16],
    wait_for_up: [u128; 16],
    preview_down: [u128; 16],
    #[cfg(any(feature = "gpui-ui", test))]
    last_exit: Option<std::time::Instant>,
}

impl PhraseButtons {
    pub(super) fn reset_input(&mut self) {
        self.down.fill(0);
        self.wait_for_up.fill(0);
        self.preview_down.fill(0);
        #[cfg(any(feature = "gpui-ui", test))]
        {
            self.last_exit = None;
        }
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(super) fn end_preview(&mut self, now: std::time::Instant) {
        self.last_exit = Some(now);
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(super) fn before_exit(&self, arrival: std::time::Instant) -> bool {
        self.last_exit.is_some_and(|until| arrival <= until)
    }

    /// A queued strike cannot change destination when the editor disappears.
    /// A held Note Repeat belongs to its original hand until the physical
    /// release. Keep releases flowing to avoid stranding a Program voice.
    pub(super) fn guard_pad(
        &mut self,
        note: &ParsedMidi,
        preview: bool,
        stale: bool,
        is_pad: impl FnOnce() -> bool,
    ) -> bool {
        let held = &mut self.preview_down[usize::from(note.channel - 1)];
        let bit = 1u128 << note.number;
        if !note.is_pressed() {
            *held &= !bit;
            return false;
        }
        if (preview || stale) && is_pad() {
            *held |= bit;
            return stale;
        }
        *held & bit != 0
    }

    pub(super) fn bind(&mut self, binding: &MidiBinding, enabled: bool) {
        if !binding.target.is_phrase() {
            return;
        }
        let channel = usize::from(binding.channel - 1);
        let bit = 1u128 << binding.number;
        self.wait_for_up[channel] |= self.down[channel] & bit;
        if enabled {
            self.mapped[channel] |= bit;
        } else {
            self.mapped[channel] &= !bit;
        }
    }

    /// Returns (may dispatch, repeated note-on). Observe even while learning
    /// or suspended; a test gesture must never carry over to the stage.
    pub(super) fn observe(&mut self, note: &ParsedMidi, monitoring: bool) -> (bool, bool) {
        let channel = usize::from(note.channel - 1);
        let bit = 1u128 << note.number;
        let down = self.down[channel] & bit != 0;
        let phrase = self.mapped[channel] & bit != 0;
        let blocked = self.wait_for_up[channel] & bit != 0;
        if note.is_pressed() {
            self.down[channel] |= bit;
            if monitoring && phrase {
                self.wait_for_up[channel] |= bit;
            }
            (!blocked && (!phrase || !down), down)
        } else {
            self.down[channel] &= !bit;
            self.wait_for_up[channel] &= !bit;
            (!blocked && (!phrase || down), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::{MidiAction, MidiLearnIssue, MidiRouting, UserMidiRouter};
    use MidiTarget::{PhraseFill, PhrasePlay, PhraseStop};

    fn button(target: MidiTarget) -> MidiBinding {
        MidiBinding {
            channel: 16,
            kind: MidiMsgKind::NoteOn,
            number: 127,
            mode: MidiBindMode::Piano,
            pickup: false,
            invert: false,
            min: 0.,
            max: 1.,
            target,
            led_active_vel: 127,
            led_idle_vel: 0,
        }
    }

    #[test]
    fn queued_practice_never_falls_through_to_program_even_on_reopen_or_note_repeat() {
        use super::super::LiveMidiPacket;
        use std::time::{Duration, Instant};
        let mut router = UserMidiRouter::new();
        let pad = MidiTarget::DrumPad(2);
        router.upsert_binding(button(pad));
        router.upsert_binding(MidiBinding {
            number: 126,
            ..button(MidiTarget::BpmTap)
        });
        let before = Instant::now();
        let exit = before + Duration::from_millis(1);
        let after = exit + Duration::from_millis(1);
        let send = |router: &mut UserMidiRouter, received_at, raw, preview| {
            router.ingest_packet(
                LiveMidiPacket {
                    received_at,
                    timestamp_us: 1,
                    raw,
                },
                MidiRouting::Perform,
                preview,
            )
        };
        router.end_pad_preview(exit);
        for arrival in [before, exit] {
            assert!(send(&mut router, arrival, DOWN, false).is_empty());
            assert!(send(&mut router, arrival, REPEAT, true).is_empty());
        }
        assert!(send(&mut router, after, REPEAT, false).is_empty());
        assert!(matches!(
            send(&mut router, before, [0x9f, 126, 100], false).first(),
            Some(MidiAction::Trigger {
                target: MidiTarget::BpmTap,
                pressed: true
            })
        ));
        assert!(matches!(
            send(&mut router, after, UP, false).first(),
            Some(MidiAction::Drum {
                pad: 2,
                velocity: 0
            })
        ));
        // Normal hardware re-strikes without releases keep working.
        for strike in [DOWN, REPEAT] {
            assert!(matches!(
                send(&mut router, after, strike, false).first(),
                Some(MidiAction::Drum {
                    pad: 2,
                    velocity: 1..=127
                })
            ));
        }
    }

    #[test]
    fn private_key_repeats_rearm_only_on_release_or_new_device() {
        use super::super::LiveMidiPacket;
        use std::time::{Duration, Instant};
        let mut router = UserMidiRouter::new();
        router.upsert_binding(button(MidiTarget::DrumPad(0)));
        let before = Instant::now();
        let after = before + Duration::from_millis(1);
        let packet = |raw, received_at| LiveMidiPacket {
            received_at,
            raw,
            timestamp_us: 0,
        };
        for raw in [DOWN, REPEAT] {
            assert!(
                !router
                    .ingest_packet(packet(raw, before), MidiRouting::Perform, true)
                    .is_empty()
            );
        }
        router.end_pad_preview(before);
        assert!(
            router
                .ingest_packet(packet(REPEAT, after), MidiRouting::Perform, false)
                .is_empty()
        );
        router.ingest_packet(packet(ZERO, after), MidiRouting::Suspended, false);
        assert!(
            !router
                .ingest_packet(packet(DOWN, after), MidiRouting::Perform, false)
                .is_empty()
        );
        router.ingest_packet(packet(DOWN, after), MidiRouting::Perform, true);
        router.reset_input_state();
        assert!(
            !router
                .ingest_packet(packet(DOWN, after), MidiRouting::Perform, false)
                .is_empty()
        );
    }

    const DOWN: [u8; 3] = [0x9f, 127, 1];
    const REPEAT: [u8; 3] = [0x9f, 127, 126];
    const UP: [u8; 3] = [0x8f, 127, 47];
    const ZERO: [u8; 3] = [0x9f, 127, 0];

    fn edge(target: MidiTarget, pressed: bool) -> [MidiAction; 2] {
        [
            MidiAction::Trigger { target, pressed },
            MidiAction::LedFeedback {
                status: 0x9f,
                data1: 127,
                velocity: if pressed { 127 } else { 0 },
            },
        ]
    }

    fn map(target: MidiTarget) -> String {
        let mut r = UserMidiRouter::new();
        r.upsert_binding(button(target));
        r.export_json()
    }

    #[test]
    fn note_only_learn_swallows_the_test_gesture_and_emits_one_edge_per_press_and_release() {
        let mut defaults = UserMidiRouter::new();
        defaults.bind_default_drums();
        assert!(defaults.bindings().iter().all(|b| !b.target.is_phrase()));
        for target in (0..4)
            .flat_map(|slot| [PhrasePlay(slot), PhraseFill(slot)])
            .chain([PhraseStop])
        {
            let mut router = UserMidiRouter::new();
            router.arm_learn(target);
            for raw in [ZERO, UP, [0x9f, 127, 128]] {
                assert!(router.ingest_bytes(raw).is_empty());
                assert!(router.learn_issue().is_none());
            }
            for raw in [[0xb0, 127, 127], [0xe0, 0, 64]] {
                assert!(router.ingest_bytes(raw).is_empty());
                assert_eq!(router.learn_issue(), Some(MidiLearnIssue::NeedNote));
                assert!(router.learn_issue_hint(false).unwrap().contains("音符"));
                assert!(router.learn_issue_hint(true).unwrap().contains("note"));
            }
            assert!(router.ingest_bytes(DOWN).is_empty());
            assert_eq!(router.bindings(), &[button(target)]);
            assert_eq!(router.armed_target(), None);
            for raw in [REPEAT, DOWN, UP, ZERO, UP, [0x90, 127, 105]] {
                assert!(router.ingest_bytes(raw).is_empty());
            }
            for release in [UP, ZERO] {
                assert_eq!(router.ingest_bytes(DOWN), edge(target, true));
                assert!(router.ingest_bytes(REPEAT).is_empty());
                assert_eq!(router.ingest_bytes(release), edge(target, false));
                assert!(router.ingest_bytes(release).is_empty());
            }
            assert_eq!(router.export_json(), map(target));
        }
    }

    #[test]
    fn held_key_is_not_a_new_phrase_or_blackout_after_bank_swap_undo_or_unbind() {
        let mut router = UserMidiRouter::new();
        let a = map(PhrasePlay(0));
        let b = map(PhraseFill(3));
        let cut = map(MidiTarget::Blackout);
        let blank = UserMidiRouter::new().export_json();
        router.ingest_bytes(DOWN); // initially unbound
        for bank in [&a, &blank, &b, &a, &cut, &b] {
            router.import_json_preserving_edges(bank).unwrap();
            assert!(router.ingest_bytes(REPEAT).is_empty());
        }
        assert!(router.ingest_bytes(ZERO).is_empty());
        assert_eq!(router.ingest_bytes(DOWN), edge(PhraseFill(3), true));
        router.import_json_preserving_edges(&cut).unwrap();
        assert!(router.ingest_bytes(REPEAT).is_empty());
        assert!(router.ingest_bytes(UP).is_empty());
        assert_eq!(router.ingest_bytes(DOWN), edge(MidiTarget::Blackout, true));
        router.import_json_preserving_edges(&a).unwrap();
        assert!(router.ingest_bytes(REPEAT).is_empty());
        assert!(router.ingest_bytes(UP).is_empty());
        assert_eq!(router.ingest_bytes(DOWN), edge(PhrasePlay(0), true));
        router.remove_binding(&PhrasePlay(0));
        router.upsert_binding(button(PhraseStop));
        assert!(router.ingest_bytes(REPEAT).is_empty());
        assert!(router.ingest_bytes(UP).is_empty());
        assert_eq!(router.ingest_bytes(DOWN), edge(PhraseStop, true));
        // A genuinely reconnected controller has a fresh physical session.
        router.reset_input_state();
        assert_eq!(router.ingest_bytes(DOWN), edge(PhraseStop, true));
        router.import_json(&a).unwrap();
        assert_eq!(router.ingest_bytes(DOWN), edge(PhrasePlay(0), true));
    }

    #[test]
    fn suspension_learning_and_simultaneous_channels_are_independent() {
        for mode in [MidiRouting::Suspended, MidiRouting::LearnOnly] {
            let mut router = UserMidiRouter::new();
            router.upsert_binding(button(PhraseStop));
            router.upsert_binding(MidiBinding {
                channel: 1,
                ..button(PhrasePlay(1))
            });
            assert!(router.ingest_routed(DOWN, mode).is_empty());
            assert!(router.ingest_bytes(REPEAT).is_empty());
            assert!(matches!(
                router.ingest_bytes([0x90, 127, 127])[0],
                MidiAction::Trigger {
                    target: MidiTarget::PhrasePlay(1),
                    pressed: true
                }
            ));
            assert!(router.ingest_bytes(ZERO).is_empty());
            assert_eq!(router.ingest_bytes(DOWN), edge(PhraseStop, true));
            assert!(router.ingest_bytes([0x90, 127, 23]).is_empty());
            assert!(router.ingest_routed(UP, mode).is_empty());
            assert!(router.ingest_bytes(UP).is_empty());
        }
        let mut router = UserMidiRouter::new();
        router.ingest_bytes(DOWN);
        router.arm_learn(PhraseFill(2));
        assert!(router.ingest_bytes(REPEAT).is_empty());
        assert!(router.bindings().is_empty());
        assert_eq!(router.armed_target(), Some(PhraseFill(2)));
        assert!(router.ingest_bytes(UP).is_empty());
        assert!(router.ingest_bytes(DOWN).is_empty());
        assert_eq!(router.bindings(), &[button(PhraseFill(2))]);
    }

    #[test]
    fn learn_programmatic_and_json_collisions_leave_existing_owner_intact_in_both_orders() {
        for other in [
            MidiTarget::Blackout,
            MidiTarget::DrumPad(1),
            MidiTarget::BpmTap,
            PhraseFill(1),
            PhraseStop,
        ] {
            for (owner, target) in [(other, PhrasePlay(1)), (PhrasePlay(1), other)] {
                let mut router = UserMidiRouter::new();
                router.upsert_binding(button(owner));
                router.upsert_binding(button(target));
                assert_eq!(router.bindings(), &[button(owner)]);
                router.arm_learn(target);
                assert!(router.ingest_bytes(DOWN).is_empty());
                assert_eq!(router.learn_issue(), Some(MidiLearnIssue::InUse(owner)));
                assert_eq!(router.armed_target(), Some(target));
                assert!(router.ingest_bytes(UP).is_empty());
                assert_eq!(router.learn_issue(), Some(MidiLearnIssue::InUse(owner)));
                let mut preset: serde_json::Value = serde_json::from_str(&map(owner)).unwrap();
                let extra: serde_json::Value = serde_json::from_str(&map(target)).unwrap();
                preset["bindings"]
                    .as_array_mut()
                    .unwrap()
                    .push(extra["bindings"][0].clone());
                assert!(
                    router
                        .import_json_preserving_edges(&preset.to_string())
                        .is_err()
                );
                assert_eq!(router.bindings(), &[button(owner)]);
                assert_eq!(router.armed_target(), Some(target));
                router.cancel_learn();
                assert!(router.ingest_bytes([0x90, 127, 99]).is_empty());
            }
        }
    }

    #[test]
    fn canonical_new_and_legacy_presets_keep_labels_zero_based_tags_and_led_colors() {
        assert_eq!(PhrasePlay(0).label_ui(false), "乐句 A · 播放");
        assert_eq!(PhraseFill(3).label_ui(true), "Phrase D · Fill");
        assert_eq!(PhraseStop.label_ui(false), "停止乐句");
        let mut router = UserMidiRouter::new();
        let legacy = r#"{"bindings":[{"channel":2,"kind":"PitchBend","mode":"Absolute","target":"Crossfader"}]}"#;
        router.import_json(legacy).unwrap();
        let old = router.export_json();
        router.upsert_binding(MidiBinding {
            number: 0,
            led_active_vel: 91,
            led_idle_vel: 2,
            ..button(PhrasePlay(0))
        });
        router.upsert_binding(MidiBinding {
            number: 1,
            ..button(PhraseFill(3))
        });
        router.upsert_binding(button(PhraseStop));
        let preset = router.export_json();
        for tag in ["PhrasePlay:0", "PhraseFill:3", "PhraseStop"] {
            assert!(preset.contains(tag));
        }
        let mut restored = UserMidiRouter::new();
        restored.import_json(&preset).unwrap();
        assert_eq!(restored.bindings(), router.bindings());
        assert_eq!(restored.export_json(), preset);
        restored.arm_learn(PhrasePlay(0));
        restored.ingest_bytes([0x9f, 0, 124]);
        restored.ingest_bytes([0x9f, 0, 0]);
        assert_eq!(restored.export_json(), preset);
        for (velocity, led) in [(1, 91), (0, 2)] {
            assert_eq!(
                restored.ingest_bytes([0x9f, 0, velocity])[1],
                MidiAction::LedFeedback {
                    status: 0x9f,
                    data1: 0,
                    velocity: led
                }
            );
        }
        for target in [PhrasePlay(0), PhraseFill(3), PhraseStop] {
            restored.remove_binding(&target);
        }
        assert_eq!(restored.export_json(), old);
    }

    #[test]
    fn invalid_targets_modes_and_truncated_numbers_never_replace_a_live_map_or_consume_an_edge() {
        let mut r = UserMidiRouter::new();
        for bad in [
            PhrasePlay(4),
            PhraseFill(4),
            PhraseFill(usize::MAX),
            PhrasePlay(usize::MAX),
        ] {
            assert_eq!(bad.label_ui(true), "Invalid target");
            assert_eq!(bad.label_ui(false), "无效目标");
            r.arm_learn(bad);
            assert!(r.armed_target().is_none());
            r.upsert_binding(button(bad));
            assert!(r.bindings().is_empty());
        }
        let original = map(PhraseFill(2));
        r.import_json(&original).unwrap();
        assert_eq!(r.ingest_bytes(DOWN), edge(PhraseFill(2), true));
        for replacement in [
            "PhraseFill:4",
            "PhrasePlay:00",
            "PhraseFill:+1",
            "PhraseStop:0",
            "PhrasePlay:-1",
            "PhraseFill:1:2",
        ] {
            assert!(
                r.import_json(&original.replace("PhraseFill:2", replacement))
                    .is_err()
            );
        }
        for (from, to) in [
            ("NoteOn", "ControlChange"),
            ("NoteOn", "PitchBend"),
            ("Piano", "Toggle"),
            ("Piano", "Value"),
            ("Piano", "Absolute"),
            ("\"number\":127,", ""),
            ("\"number\":127", "\"number\":null"),
            ("\"number\":127", "\"number\":128"),
            ("\"channel\":16", "\"channel\":0"),
            ("\"invert\":false", "\"invert\":true"),
            ("\"pickup\":false", "\"pickup\":true"),
        ] {
            assert!(r.import_json(&original.replace(from, to)).is_err());
        }
        assert_eq!(r.export_json(), original);
        assert!(r.ingest_bytes(REPEAT).is_empty());
        assert_eq!(r.ingest_bytes(ZERO), edge(PhraseFill(2), false));
    }
}
