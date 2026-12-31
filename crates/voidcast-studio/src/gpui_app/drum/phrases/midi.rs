//! Learned transport notes, not drum voices. Playback reads committed
//! favorites only. A batch crossing a context boundary is deliberately
//! swallowed, with no replay when the gate opens.
use super::transport::Transport;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seat {
    generation: u64,
    live: bool,
}

#[derive(Default)]
pub(super) struct MidiSeat(Option<Seat>);

impl MidiSeat {
    fn enter(&mut self, generation: u64, live: bool, available: bool) -> bool {
        let now = available.then_some(Seat { generation, live });
        let last = std::mem::replace(&mut self.0, now);
        now.is_some() && now == last
    }
}

#[derive(Default)]
pub(in crate::gpui_app) struct Batch {
    ready: bool,
    used: bool,
}

impl Batch {
    /// A chord on several pads cannot start one loop and silently queue
    /// another. Stop always wins, in either packet order.
    fn action(&mut self, target: MidiTarget) -> Option<Transport> {
        let action = match target {
            MidiTarget::PhraseStop => Transport::Stop,
            MidiTarget::PhrasePlay(i) if i < 4 && self.ready && !self.used => {
                Transport::Start(i, false)
            }
            MidiTarget::PhraseFill(i) if i < 4 && self.ready && !self.used => {
                Transport::Start(i, true)
            }
            _ => return None,
        };
        self.used = true;
        Some(action)
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn phrase_focus(&mut self, focused: bool) {
        if focused != self.phrases.owns_focus {
            self.phrases.owns_focus = focused;
            self.fence_phrase_control();
        }
    }

    pub(in crate::gpui_app) fn fence_phrase_control(&mut self) {
        self.phrases.seat = MidiSeat::default();
    }

    pub(in crate::gpui_app) fn phrase_notes(&mut self, route: MidiRouting) -> Batch {
        let live = self.workspace.mode == StudioMode::OnAir;
        let generation = self.workspace.arena.project_generation;
        let open = route == MidiRouting::Perform
            && self.midi_host.active_input_name().is_some()
            && self.desk_active
            && self.phrases.owns_focus
            && !self.domo.expanded
            && self.phrases.project == generation
            && (live || self.editing_phrases())
            && self.command_surface.is_none()
            && self.phrase_surface_allowed()
            && !self.on_air_hold.armed()
            && self.drums_enabled()
            && !self.stage_disconnected
            && !self.auto_drum.enabled();
        Batch {
            ready: self.phrases.seat.enter(generation, live, open),
            used: false,
        }
    }

    pub(in crate::gpui_app) fn handle_phrase_note(
        &mut self,
        target: MidiTarget,
        batch: &mut Batch,
    ) -> bool {
        let Some(action) = batch.action(target) else {
            return false;
        };
        if !self.transport_ready(action) {
            return false;
        }
        // Do not run a new note through a menu, a disabled gate or a
        // transition initiated earlier in this same hardware batch.
        if matches!(action, Transport::Start(_, _))
            && (!(self.editing_phrases() || self.workspace.mode == StudioMode::OnAir)
                || self.workspace.arena.take_active
                || self.phrases.project != self.workspace.arena.project_generation)
        {
            return false;
        }
        self.fire_phrase_transport(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phrase_notes_need_a_stable_seat_and_cannot_spill_across_a_project_or_mode_switch() {
        let mut seat = MidiSeat::default();
        assert!(!seat.enter(7, false, false));
        assert!(!seat.enter(7, false, true));
        assert!(seat.enter(7, false, true));
        assert!(!seat.enter(7, true, true));
        assert!(seat.enter(7, true, true));
        assert!(!seat.enter(8, true, true));
        assert!(seat.enter(8, true, true));
        assert!(!seat.enter(8, true, false));
        assert!(!seat.enter(8, true, true));
    }
    #[test]
    fn operator_stop_and_book_commit_reject_preexisting_start_packets() {
        let mut desk = PhraseDesk::default();
        for action in 0..3 {
            desk.seat.enter(1, true, true);
            assert!(desk.seat.enter(1, true, true));
            match action {
                0 => desk.seat = MidiSeat::default(),
                1 => desk.committed(Write::Save(0)),
                _ => desk.align_book(),
            }
            assert!(!desk.seat.enter(1, true, true));
            assert!(desk.seat.enter(1, true, true));
        }
    }
    #[test]
    fn phrase_stop_wins_over_a_chord_and_releases_never_launch_a_second_loop() {
        use MidiTarget::*;
        let mut batch = Batch::default();
        assert_eq!(batch.action(PhrasePlay(2)), None);
        assert_eq!(batch.action(PhraseStop), Some(Transport::Stop));
        let mut batch = Batch {
            ready: true,
            used: false,
        };
        assert_eq!(batch.action(PhraseFill(4)), None);
        assert_eq!(batch.action(PhraseFill(1)), Some(Transport::Start(1, true)));
        assert_eq!(batch.action(PhrasePlay(0)), None);
        assert_eq!(batch.action(PhraseStop), Some(Transport::Stop));
        assert_eq!(batch.action(PhrasePlay(0)), None);
        let mut batch = Batch {
            ready: true,
            used: false,
        };
        assert_eq!(batch.action(PhraseStop), Some(Transport::Stop));
        assert_eq!(batch.action(PhrasePlay(0)), None);
    }
}
