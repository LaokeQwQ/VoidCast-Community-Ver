//! Require a second distinct gesture only if a discrete control would
//! remove the last picture. Faders, intentional blackout and emergency cut
//! never pass through this guard. No dialogs or overlays on Program.
use super::*;

const WINDOW: Duration = Duration::from_secs(2);
const DEBOUNCE: Duration = Duration::from_millis(170);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Stop(u16),
    All,
    Bypass(u16, bool), // MIDI and pointer can't confirm each other
    Solo(u16),
    Bus(u16, CrossfaderBus),
    Clear(u16, u16),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    project: u64,
    mode: StudioMode,
    outputs: on_air::Sessions,
    pads: [Option<(u16, u64, u64)>; 4],
    visible: [bool; 4],
    live: Option<u16>,
}

#[derive(Default)]
pub(super) struct Guard {
    armed: Option<(Action, Snapshot, Instant)>,
}

impl Guard {
    pub(super) fn reset(&mut self) {
        self.armed = None;
    }

    fn permit(&mut self, action: Action, risk: Option<Snapshot>, now: Instant) -> bool {
        let Some(view) = risk else {
            self.reset();
            return true;
        };
        if let Some((key, last, start)) = self.armed {
            let elapsed = now.saturating_duration_since(start);
            if action == key && last == view && elapsed < WINDOW {
                if elapsed < DEBOUNCE {
                    return false;
                }
                self.reset();
                return true;
            }
        }
        self.armed = Some((action, view, now));
        false
    }
}

fn risk(
    ws: &StudioWorkspace,
    outputs: on_air::Sessions,
    live: Option<u16>,
    ready: [bool; 4],
    action: Action,
) -> Option<Snapshot> {
    let a = &ws.arena;
    if (ws.mode != StudioMode::OnAir && outputs == on_air::Sessions::default())
        || a.blackout
        || a.master_opacity <= 0.
        || a.show_test_card
    {
        return None;
    }
    let route = ws.picture_route();
    let routed = |i: usize, solo| route.visible_if(ws, i, solo, live == Some(STAGE_LAYERS[i]));
    let mut visible = std::array::from_fn(|i| routed(i, None) && ready[i]);
    let any_ready = visible.contains(&true);
    if !any_ready {
        // A failed or warming sole layer may still be holding Program pixels.
        visible = std::array::from_fn(|i| routed(i, None));
    }
    if !visible.contains(&true) {
        return None;
    }
    let last = |layer| {
        if live.is_none() && ws.would_remove_last_picture(layer) {
            return true;
        }
        track_index_for_layer(usize::from(layer))
            .is_some_and(|i| visible[i] && visible.iter().filter(|&&v| v).count() == 1)
    };
    let loses = match action {
        Action::Stop(l) => live != Some(l) && last(l),
        Action::All => !STAGE_LAYERS
            .iter()
            .zip(visible)
            .any(|(&l, shown)| shown && live == Some(l)),
        Action::Clear(l, c) => {
            live != Some(l) && last(l) && ws.running_slot(l).is_some_and(|s| s.column == c)
        }
        Action::Bypass(l, _) => last(l),
        Action::Solo(l) => !(0..4).any(|i| (!any_ready || ready[i]) && routed(i, Some(l))),
        Action::Bus(l, bus) => {
            last(l)
                && a.layer_strips[l as usize].bus != bus
                && ((bus == CrossfaderBus::A && a.crossfader >= 1.)
                    || (bus == CrossfaderBus::B && a.crossfader <= 0.))
        }
    };
    loses.then(|| Snapshot {
        project: a.project_generation,
        mode: ws.mode,
        outputs,
        visible,
        live,
        pads: STAGE_LAYERS.map(|l| {
            let s = ws.running_slot(l)?;
            Some((s.column, s.transport.media_epoch, s.transport.generation))
        }),
    })
}

impl VoidCastStudioView {
    fn risk_snapshot(&self, action: Action) -> Option<Snapshot> {
        let ws = &self.workspace;
        let output = self.output_sessions();
        if ws.mode == StudioMode::Authoring && output == on_air::Sessions::default() {
            return None;
        }
        risk(
            ws,
            output,
            self.gpu.live_stage_layer(ws),
            STAGE_LAYERS.map(|l| self.gpu.picture_uploaded(ws, l)),
            action,
        )
    }

    pub(super) fn picture_armed(&self, action: Action) -> bool {
        self.picture_guard.armed.is_some_and(|(key, view, start)| {
            key == action && start.elapsed() < WINDOW && self.risk_snapshot(key) == Some(view)
        })
    }

    pub(super) fn check_picture(&mut self, action: Action) -> bool {
        if self.midi_routing() != MidiRouting::Perform {
            return false;
        }
        let now = Instant::now();
        let view = self.risk_snapshot(action);
        self.picture_guard.permit(action, view, now)
    }

    pub(super) fn picture_warning(&self) -> Option<&'static str> {
        let (action, _, _) = self.picture_guard.armed?;
        self.picture_armed(action).then(|| {
            self.tr(crate::msg::last_picture::LAST_PICTURE_PRESS_AGAIN_WITHIN_2)
        })
    }

    pub(super) fn stop_layer(&mut self, layer: u16) {
        self.cancel_take_on_press();
        if self.check_picture(Action::Stop(layer)) {
            self.workspace.eject_arena_layer(layer);
            #[cfg(any(windows, target_os = "macos"))]
            self.sync_audio_pad_event();
        }
    }

    pub(super) fn stop_all_layers(&mut self) {
        self.cancel_take_on_press();
        if self.workspace.mode == StudioMode::Authoring && self.check_picture(Action::All) {
            self.workspace.eject_all_arena_layers();
            #[cfg(any(windows, target_os = "macos"))]
            self.sync_audio_pad_event();
        }
    }

    pub(super) fn toggle_layer_bypass(&mut self, index: usize, midi: bool) {
        if track_index_for_layer(index).is_some()
            && self.check_picture(Action::Bypass(index as u16, midi))
        {
            let strip = &mut self.workspace.arena.layer_strips[index];
            strip.bypassed = !strip.bypassed;
            #[cfg(any(windows, target_os = "macos"))]
            self.sync_audio_pad_event();
        }
    }

    pub(super) fn clear_pad(&mut self, layer: u16, column: u16) {
        if self.workspace.mode == StudioMode::Authoring
            && !self.workspace.vacant_pad(layer, column)
            && self.check_picture(Action::Clear(layer, column))
            && self.workspace.clear_slot(layer, column).is_ok()
        {
            self.gpu.clear_slot_media(layer, column);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    fn single() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.assign_slot_shader(0, 8, 1, "Base").unwrap();
        ws.assign_slot_shader(3, 9, 2, "Overlay").unwrap();
        ws.arena.layer_strips[0].bus = CrossfaderBus::None;
        ws.trigger_clip_live(0, 8).unwrap();
        ws
    }

    #[test]
    fn only_protect_when_playing_out_and_the_control_will_go_dark() {
        let mut ws = single();
        let no = on_air::Sessions::default();
        let out = on_air::Sessions::test_stage(3);
        assert!(risk(&ws, no, None, [true; 4], Stop(0)).is_none());
        for a in [Stop(0), All, Clear(0, 8), Solo(3), Bypass(0, true)] {
            assert!(risk(&ws, out, None, [true; 4], a).is_some());
        }
        for a in [Stop(4), Clear(0, 7), Bypass(3, false), Solo(0)] {
            assert!(risk(&ws, out, None, [true; 4], a).is_none());
        }
        ws.enter_on_air().unwrap();
        assert!(risk(&ws, no, None, [true; 4], Stop(0)).is_some());
        ws.arena.blackout = true;
        assert!(risk(&ws, out, None, [true; 4], Stop(0)).is_none());
        ws.arena.blackout = false;
        ws.arena.crossfader = 1.;
        assert!(risk(&ws, out, None, [true; 4], Bus(0, CrossfaderBus::A)).is_some());
        assert!(risk(&ws, out, None, [true; 4], Bus(0, CrossfaderBus::B)).is_none());
        ws.arena.crossfader = 0.5;
        ws.trigger_clip_live(3, 9).unwrap();
        assert!(risk(&ws, out, None, [true; 4], Stop(0)).is_none());
        assert!(risk(&ws, out, None, [true, false, false, false], Stop(0)).is_some());
        ws.arena.layer_strips[3].bypassed = true;
        assert!(risk(&ws, out, None, [true; 4], Stop(0)).is_some());
        assert!(risk(&ws, out, Some(0), [true; 4], Stop(0)).is_none());
        assert!(risk(&ws, out, Some(0), [true; 4], Bypass(0, false)).is_some());
    }

    #[test]
    fn switch_output_pad_or_input_and_a_late_confirmation_cannot_cut() {
        let mut ws = single();
        let mut guard = Guard::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let shot = |ws: &StudioWorkspace, n| {
            risk(
                ws,
                on_air::Sessions::test_stage(n),
                None,
                [true; 4],
                Stop(0),
            )
        };
        let first = shot(&ws, 1);
        assert!(!guard.permit(Stop(0), first, t));
        assert!(!guard.permit(Stop(0), first, at(30)));
        assert!(!guard.permit(Stop(0), shot(&ws, 2), at(220)));
        ws.assign_slot_shader(0, 9, 3, "Next").unwrap();
        ws.trigger_clip_live(0, 9).unwrap();
        let next = shot(&ws, 2);
        assert!(!guard.permit(Stop(0), next, at(440)));
        assert!(!guard.permit(Bypass(0, true), next, at(660)));
        assert!(!guard.permit(Bypass(0, false), next, at(880)));
        assert!(!guard.permit(Bypass(0, false), next, at(2880)));
        assert!(guard.permit(Bypass(0, false), next, at(3110)));
        assert!(!guard.permit(Bypass(0, false), next, at(3600)));
        guard.reset();
        assert!(!guard.permit(Bypass(0, false), next, at(3900)));
    }
}
