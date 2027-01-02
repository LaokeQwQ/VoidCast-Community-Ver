//! Quick-start clock controls use the F8 follower's existing device epoch.
//! Never open a device or override a DJ selection to satisfy a click.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) enum Beat {
    Setup,
    Ready,
    Listening,
    Holding,
    Audio,
    Dj,
    Timecode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) struct Choice {
    pub(in crate::gpui_app) beat: Beat,
    input: follow::Target,
    master: Option<StageChoice>,
    pub(in crate::gpui_app) linked: bool,
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn starter_clock(&self) -> Choice {
        let m = &self.metronome;
        let f = &m.follow;
        let master = m.clock.source.map(StageChoice::from);
        let dj = master.is_some()
            || m.denon.is_some()
            || (self.workspace.arena.pro_link.lock_to_master_bpm
                && self.net_sync.is_some()
                && crate::real_net_sync::live_master(&self.net_snapshot.decks).is_some());
        let beat = if self.external_timecode_selected() {
            Beat::Timecode
        } else if dj {
            Beat::Dj
        } else if f.unavailable() || f.sample_rate.is_none() {
            Beat::Setup
        } else if f.holding() {
            Beat::Holding
        } else if f.locked() {
            Beat::Audio
        } else if f.enabled {
            Beat::Listening
        } else {
            Beat::Ready
        };
        Choice {
            input: f.target(),
            master,
            beat,
            linked: self.auto_follow_beat(),
        }
    }

    pub(in crate::gpui_app) fn arm_starter_audio(&mut self, seen: Choice) -> bool {
        if seen.beat != Beat::Ready || self.midi_routing() != MidiRouting::Perform {
            return false;
        }
        self.observe_metronome(Instant::now());
        if self.starter_clock() != seen || !self.metronome.follow.toggle(seen.input) {
            return false;
        }
        self.tap_times.clear();
        true
    }
}
