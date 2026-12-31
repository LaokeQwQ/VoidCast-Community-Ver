//! Explicit, local quick reference. The selected topic lives only as long as
//! the card. Answers read existing snapshots, never the chat draft or provider.
use super::*;
use crate::real_midi::DrumLoopMode;
use crate::workspace::TallyBarState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Topic {
    Borrow,
    Glide,
    Midi,
    Output,
}

fn arrangement(
    mode: StudioMode,
    layout: Layout,
    tally: TallyBarState,
    outputs: bool,
    dj_live: bool,
) -> bool {
    mode == StudioMode::Authoring
        && layout != Layout::Perform
        && !tally.on_air
        && !tally.structural_locked
        && !outputs
        && !dj_live
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BorrowInput {
    Off,
    Muted,
    Waiting,
    Routed,
}

fn borrow_input(active: bool, sensitivity: u16, fresh: bool) -> BorrowInput {
    match (active, sensitivity, fresh) {
        (false, _, _) => BorrowInput::Off,
        (_, 0, _) => BorrowInput::Muted,
        (_, _, false) => BorrowInput::Waiting,
        _ => BorrowInput::Routed,
    }
}

fn phrase_note(kind: MidiMsgKind, target: MidiTarget) -> bool {
    kind == MidiMsgKind::NoteOn
        && matches!(
            target,
            MidiTarget::PhrasePlay(0..=3) | MidiTarget::PhraseFill(0..=3)
        )
}

impl VoidCastStudioView {
    // Recheck during paint and on click. In particular the popover is also
    // used on stage and while outputs are open, when there is no chat.
    pub(super) fn domo_help_scroll(&self) -> Option<&gpui::ScrollHandle> {
        let scroll = if self.domo.expanded && self.domo_available() {
            &self.domo.panel_scroll
        } else {
            {
                return None;
            }
        };
        if self.on_air_hold.armed()
            || self.on_air_hold.remaining(Instant::now()).is_some()
            || self.beginner_practice
            || self.coach.active
            || !arrangement(
                self.workspace.mode,
                self.prefs.desk_kind(),
                self.workspace.tally,
                self.has_outputs(),
                self.net_snapshot
                    .decks
                    .iter()
                    .any(|d| d.online && d.playing && d.on_air),
            )
        {
            return None;
        }
        Some(scroll)
    }

    fn domo_borrow_input(&self) -> BorrowInput {
        #[cfg(any(windows, target_os = "macos"))]
        {
            // Match Borrow's raw, timestamped route, not Domo's animation
            // source. An open, warm device must not be called a live input.
            let host = &self.network_panel.audio;
            borrow_input(
                !host.warm() && host.source().is_some(),
                self.workspace.arena.beat_response.sensitivity,
                host.metronome_sample().is_some(),
            )
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            borrow_input(false, 0, false)
        }
    }

    fn domo_answer(&self, topic: Topic) -> (SharedString, &'static str) {
        let a = &self.workspace.arena;
        let desk = if self.editing_phrases() {
            self.tr(crate::msg::companion::BACK_PHRASES)
        } else {
            self.tr(crate::msg::companion::CLOSE_DOMO_PRESS_J_PHRASES)
        };
        if matches!(topic, Topic::Borrow | Topic::Glide)
            && matches!(
                a.drum.loop_mode(),
                DrumLoopMode::Armed | DrumLoopMode::Recording
            )
        {
            return (
                self.tr(crate::msg::companion::RECORDING_ARMED_RUNNING)
                    .into(),
                self.tr(crate::msg::companion::FINISH_STOP_RECORDING_BEFORE_OPENING_PHRASES),
            );
        }
        match topic {
            Topic::Borrow => {
                let tip = match self.domo_borrow_input() {
                    BorrowInput::Off => self.tr(crate::msg::companion::BORROW_PICK_FOUR_BEATS_FROM_LOCAL),
                    BorrowInput::Muted => self.tr(crate::msg::companion::SENSITIVITY_ZERO_RAISE_F8_CHOOSE_LOCAL),
                    BorrowInput::Waiting => self.tr(crate::msg::companion::NO_FRESH_INPUT_YET_CHECK_LEVELS),
                    BorrowInput::Routed => self.tr(crate::msg::companion::CHOOSE_BORROW_CATCH_GROOVE_HOLD_4),
                };
                (desk.into(), tip)
            }
            Topic::Glide if !self.drums_enabled() => (
                self.tr(crate::msg::companion::FX_PADS_PAUSED).into(),
                self.tr(crate::msg::companion::GLIDE_PAUSES_TOO_CHECK_BLACKOUT_FREEZE),
            ),
            Topic::Glide => (
                desk.into(),
                self.tr(crate::msg::companion::CHOOSE_GLIDE_TWO_PADS_DRAG_SIDEWAYS),
            ),
            Topic::Midi if self.midi_host.active_input_name().is_none() => (
                self.tr(crate::msg::companion::NO_ACTIVE_MIDI_INPUT).into(),
                self.tr(crate::msg::companion::CLOSE_DOMO_PRESS_M_CHOOSE_INPUT),
            ),
            Topic::Midi => {
                let Some(note) = self
                    .midi_router
                    .bindings()
                    .iter()
                    .find(|b| phrase_note(b.kind, b.target))
                else {
                    return (
                        self.tr(crate::msg::companion::NO_PHRASE_TRIGGER_MAPPED).into(),
                        self.tr(crate::msg::companion::CLOSE_DOMO_PRESS_M_CHOOSE_PLAY),
                    );
                };
                let target = note.target.label_ui(self.prefs.english);
                (
                    format!("{target}  ·  CH{} N{:02}", note.channel, note.number).into(),
                    self.tr(crate::msg::companion::STUDIO_NOTES_WORK_ONLY_PHRASES_EXIT),
                )
            }
            Topic::Output => {
                let [w, h] = a.program_size();
                let label = self.tr(crate::msg::shared::PROGRAM);
                let tip = if a.blackout {
                    self.tr(crate::msg::companion::BLACKOUT_PROGRAM_STAYS_BLACK_EVEN_WHILE)
                } else if a.freeze_hold {
                    self.tr(crate::msg::companion::PROGRAM_FROZEN_CLIPS_KEEP_PLAYING_BEHIND)
                } else if a.master_opacity <= 0.001 {
                    self.tr(crate::msg::companion::MASTER_AT_ZERO_CHECK_PICTURE_PREVIEW)
                } else if a.show_test_card {
                    self.tr(crate::msg::companion::TEST_CARD_COVERING_PROGRAM_CLIPS_WILL)
                } else if u64::from(w) * u64::from(h) > 1920 * 1080 && self.prefs.monitor_quality != 1 {
                    self.tr(crate::msg::companion::LESS_GPU_LOAD_SET_PREVIEW_DECODING)
                } else {
                    self.tr(crate::msg::companion::CLICK_RESOLUTION_BESIDE_PROGRAM_CHECK_OUTPUT)
                };
                (format!("{label}  ·  {w} × {h}").into(), tip)
            }
        }
    }

    pub(in crate::gpui_app) fn domo_quick_help(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.domo_help_scroll()?;
        let selected = self.domo.quick_help;
        let p = self.theme.palette;
        let mut row = h_flex().w_full().items_center().gap(px(5.)).child(
            self.body_text(self.tr(crate::msg::companion::HELP))
                .flex_shrink_0()
                .mr(px(3.)),
        );
        for (topic, id, label) in [
            (Topic::Borrow, "domo-ref-borrow", self.tr(crate::msg::shared::BORROW)),
            (Topic::Glide, "domo-ref-glide", self.tr(crate::msg::shared::GLIDE)),
            (Topic::Midi, "domo-ref-midi", "MIDI"),
            (Topic::Output, "domo-ref-out", self.tr(crate::msg::shared::OUTPUT)),
        ] {
            let active = selected == Some(topic);
            row = row.child(
                self.keycap(id, label, active)
                    .flex_1()
                    .min_w_0()
                    .px_0()
                    .h(px(29.))
                    .on_click(cx.listener(move |v, event: &gpui::ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if !w.is_window_active()
                            || event.click_count() > 1
                            || v.domo.quick_help != selected
                        {
                            return;
                        }
                        let Some(scroll) = v.domo_help_scroll() else {
                            return;
                        };
                        if !active {
                            scroll.scroll_to_bottom();
                        }
                        v.domo.quick_help = (!active).then_some(topic);
                        cx.notify();
                    })),
            );
        }
        let mut card = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(7.))
            .child(row);
        if let Some(topic) = selected {
            let (title, tip) = self.domo_answer(topic);
            card = card.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded(px(8.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .p(px(10.))
                    .gap(px(4.))
                    .whitespace_normal()
                    .line_height(px(19.))
                    .child(
                        self.heading(title)
                            .text_size(crate::theme::ui_px(12.))
                            .text_color(to_gpui_rgb(p.arena_teal_bright())),
                    )
                    .child(self.body_text(tip).text_color(to_gpui_rgb(p.arena_text()))),
            );
        }
        Some(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_help_never_follows_the_operator_on_stage() {
        let tally = TallyBarState {
            on_air: false,
            structural_locked: false,
            exit_hotkey_inhibited: false,
            control_hit_target_px: 32.,
        };
        use StudioMode::{Authoring, OnAir};
        for layout in [Layout::Beginner, Layout::Studio] {
            assert!(arrangement(Authoring, layout, tally, false, false));
            assert!(!arrangement(OnAir, layout, tally, false, false));
            assert!(!arrangement(Authoring, layout, tally, true, false));
            assert!(!arrangement(Authoring, layout, tally, false, true));
            for locked in [
                TallyBarState {
                    on_air: true,
                    ..tally
                },
                TallyBarState {
                    structural_locked: true,
                    ..tally
                },
            ] {
                assert!(!arrangement(Authoring, layout, locked, false, false));
            }
        }
        assert!(!arrangement(
            Authoring,
            Layout::Perform,
            tally,
            false,
            false
        ));
    }

    #[test]
    fn midi_help_names_only_a_note_that_can_trigger_a_phrase() {
        use MidiMsgKind::{ControlChange, NoteOn};
        use MidiTarget::{DrumPad, PhraseFill, PhrasePlay, PhraseStop};
        assert!(phrase_note(NoteOn, PhrasePlay(0)));
        assert!(phrase_note(NoteOn, PhraseFill(3)));
        assert!(!phrase_note(NoteOn, PhrasePlay(4)));
        assert!(!phrase_note(NoteOn, PhraseStop));
        assert!(!phrase_note(NoteOn, DrumPad(0)));
        assert!(!phrase_note(ControlChange, PhraseFill(1)));
    }

    #[test]
    fn borrow_help_does_not_confuse_warm_muted_or_expired_samples_with_a_route() {
        assert_eq!(borrow_input(false, 100, true), BorrowInput::Off);
        assert_eq!(borrow_input(true, 0, true), BorrowInput::Muted);
        assert_eq!(borrow_input(true, 0, false), BorrowInput::Muted);
        assert_eq!(borrow_input(true, 100, false), BorrowInput::Waiting);
        assert_eq!(borrow_input(true, 1, true), BorrowInput::Routed);
    }
}
