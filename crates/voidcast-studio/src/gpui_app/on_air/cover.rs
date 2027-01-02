//! The two covers affect Program, not transport clocks or the output queue.
//! A pointer must act on the button the operator saw. Physical MIDI edges
//! and intentional keyboard taps remain independent of pointer repeat timing.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gpui_app) struct CoverPress {
    project: u64,
    mode: StudioMode,
    outputs: Sessions,
    learning: bool,
    armed: Option<MidiTarget>,
    black: bool,
    freeze: bool,
    card: bool,
    cut: bool,
}

impl CoverPress {
    fn accepts(self, current: Self, clicks: usize, focused: bool) -> bool {
        focused && clicks == 1 && self == current
    }
}

#[derive(Clone, Copy)]
enum Cover {
    Black,
    Freeze,
}

// Deliberately do not cancel a TAKE: blackout permits a change under cover,
// while Freeze pauses a dissolve. Both edges must retire queued FX even
// when two distinct controller presses arrive in one UI tick.
fn switch(ws: &mut StudioWorkspace, cover: Cover, cut: bool) -> bool {
    if cut {
        return false;
    }
    let a = &mut ws.arena;
    match cover {
        Cover::Black => a.blackout = !a.blackout,
        Cover::Freeze => a.freeze_hold = !a.freeze_hold,
    }
    ws.disarm_covered_fx();
    true
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn cover_press(&self) -> CoverPress {
        let a = &self.workspace.arena;
        CoverPress {
            project: a.project_generation,
            mode: self.workspace.mode,
            outputs: self.output_sessions(),
            learning: midi_mapping_active(&self.workspace, self.preflight.is_some()),
            armed: self.midi_router.armed_target(),
            black: a.blackout,
            freeze: a.freeze_hold,
            card: a.show_test_card,
            cut: self.emergency_cut_latched,
        }
    }

    pub(in crate::gpui_app) fn click_cover(
        &mut self,
        press: CoverPress,
        target: MidiTarget,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preflight.is_some()
            || self.show_guard.reviewing()
            || !press.accepts(
                self.cover_press(),
                event.click_count(),
                window.is_window_active(),
            )
        {
            return;
        }
        if !self.maybe_arm_midi(target) {
            match target {
                MidiTarget::Blackout => self.toggle_blackout(),
                MidiTarget::Freeze => self.toggle_freeze(),
                _ => return,
            }
        }
        cx.notify();
    }

    pub(in crate::gpui_app) fn toggle_blackout(&mut self) {
        self.switch_cover(Cover::Black);
    }

    pub(in crate::gpui_app) fn toggle_freeze(&mut self) {
        self.switch_cover(Cover::Freeze);
    }

    fn switch_cover(&mut self, cover: Cover) {
        self.auto_stop();
        let queued = self.workspace.arena.audition.next_beat;
        if !switch(&mut self.workspace, cover, self.emergency_cut_latched) {
            self.flash(self.tr(crate::msg::desk::RESET_EMERGENCY_CUT_FIRST));
            return;
        }
        self.launch.clear();
        self.picture_guard.reset();
        self.output_settings.cancel();
        self.stop_auto_drum();
        self.phrase_focus_lost();
        if queued {
            self.flash(self.tr(crate::msg::desk::NEXT_BEAT_CHANGE_CANCELLED_FX_STAY));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_cannot_reverse_a_cut_or_reinterpret_a_learn_click() {
        let s = CoverPress {
            project: 5,
            mode: StudioMode::Authoring,
            outputs: Sessions::test_stage(2),
            learning: false,
            armed: None,
            black: false,
            freeze: false,
            card: false,
            cut: false,
        };
        assert!(s.accepts(s, 1, true));
        assert!(!s.accepts(s, 2, true));
        assert!(!s.accepts(s, 1, false));
        for next in [
            CoverPress { project: 6, ..s },
            CoverPress {
                mode: StudioMode::OnAir,
                ..s
            },
            CoverPress {
                outputs: Sessions::test_stage(3),
                ..s
            },
            CoverPress {
                learning: true,
                ..s
            },
            CoverPress {
                armed: Some(MidiTarget::Blackout),
                ..s
            },
            CoverPress { black: true, ..s },
            CoverPress { freeze: true, ..s },
            CoverPress { card: true, ..s },
            CoverPress { cut: true, ..s },
        ] {
            assert!(!s.accepts(next, 1, true));
            assert!(!next.accepts(s, 1, true));
        }
    }

    #[test]
    fn distinct_midi_edges_without_a_clock_tick_retire_queued_fx_and_late_hits() {
        for cover in [Cover::Black, Cover::Freeze] {
            let mut ws = StudioWorkspace::new();
            let live = ws.arena.effects_stack.clone();
            let draft = vec![crate::fx::new_slot(0).unwrap()];
            assert!(ws.audition_rack(draft.clone()) && ws.arm_rack());
            ws.arena.drum.midi(0, 120);
            assert!(switch(&mut ws, cover, false));
            assert!(!ws.arena.drum.manual_active());
            assert!(!ws.arena.audition.next_beat);
            assert!(!ws.arm_rack());
            ws.arena.drum.automatic(3, 120);
            assert!(switch(&mut ws, cover, false));
            assert!(!ws.arena.drum.pad_busy(3));
            assert!(!ws.arena.blackout && !ws.arena.freeze_hold);
            ws.advance_playback(2.);
            assert_eq!(ws.arena.effects_stack, live);
            assert_eq!(ws.arena.audition.draft, Some(draft));
        }
    }

    #[test]
    fn freeze_pauses_blackout_allows_a_deliberate_take_and_cut_wins() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.layer_strips[0].auto_transition_sec = 1.;
        assert!(switch(&mut ws, Cover::Black, false));
        ws.start_take_transition();
        ws.advance_playback(0.25);
        assert!(ws.arena.take_active);
        let mix = ws.arena.take_mix;
        assert!(mix > 0.);
        assert!(switch(&mut ws, Cover::Freeze, false));
        ws.advance_playback(2.);
        assert_eq!(ws.arena.take_mix, mix);
        assert!(switch(&mut ws, Cover::Freeze, false));
        ws.advance_playback(2.);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
        assert!(ws.arena.blackout);
        assert!(switch(&mut ws, Cover::Black, false));
        assert!(!ws.arena.blackout);
        inhibit_performance(&mut ws);
        assert!(!switch(&mut ws, Cover::Black, true));
        assert!(!switch(&mut ws, Cover::Freeze, true));
        assert!(ws.arena.blackout && !ws.arena.freeze_hold);
    }
}
