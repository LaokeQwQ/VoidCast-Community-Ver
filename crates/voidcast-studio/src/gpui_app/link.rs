//! Link is a per-run choice. The deck strip, controller ports and local
//! metronome stay usable whether or not the DJ listeners are armed.
use super::*;

const CONFIRM_WINDOW: Duration = Duration::from_secs(5);
const RELEASE_GAP: Duration = Duration::from_millis(420);

#[derive(Default)]
pub(super) struct LinkArm(Option<(u64, Instant)>);

impl LinkArm {
    fn pending(&self, project: u64, now: Instant) -> bool {
        self.0.is_some_and(|(id, at)| {
            project == id && now.saturating_duration_since(at) < CONFIRM_WINDOW
        })
    }

    // A double click is not a confirmation. The operator needs time to see
    // the new label and a second, deliberate press.
    fn confirm(&mut self, project: u64, now: Instant) -> bool {
        if !self.pending(project, now) {
            self.0 = Some((project, now));
            return false;
        }
        if self
            .0
            .is_some_and(|(_, at)| now.saturating_duration_since(at) < RELEASE_GAP)
        {
            return false;
        }
        self.0 = None;
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn live_link_caption(&self) -> &'static str {
        if self.workspace.arena.pro_link.lock_to_master_bpm {
            self.tr(crate::msg::shared::STOP_LINK)
        } else if self.net_sync.is_none() {
            self.tr(crate::msg::shared::LOCAL)
        } else if self
            .network_panel
            .link_arm
            .pending(self.workspace.arena.project_generation, Instant::now())
        {
            self.tr(crate::msg::link::CONFIRM)
        } else {
            self.tr(crate::msg::link::SYNC)
        }
    }

    pub(super) fn disconnect_dj_link(&mut self) {
        self.network_panel.link_arm = LinkArm::default();
        self.clear_dj_reference();
        let booth = &mut self.workspace.arena.pro_link;
        booth.lock_to_master_bpm = false;
        booth.decks = crate::workspace::ProDjLinkBoothState::default().decks;
        booth.link_peers = 0;
        if let Some(hub) = self.net_sync.as_mut() {
            hub.set_dj_enabled(false);
            self.net_snapshot = hub.snapshot(false);
        } else {
            self.net_snapshot = LiveNetSyncSnapshot::offline();
        }
        self.dj_coach.prime(&self.net_snapshot.decks);
    }

    pub(super) fn toggle_dj_link(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.workspace.arena.pro_link.lock_to_master_bpm {
            self.disconnect_dj_link();
            self.flash(self.tr(crate::msg::link::LINK_OFF));
            return;
        }
        if self.net_sync.is_none()
            || self.midi_routing() != MidiRouting::Perform
            || self.on_air_hold.armed()
        {
            self.network_panel.link_arm = LinkArm::default();
            self.flash(self.tr(crate::msg::link::LINK_UNAVAILABLE));
            return;
        }
        if self.workspace.mode == StudioMode::OnAir
            && !self
                .network_panel
                .link_arm
                .confirm(self.workspace.arena.project_generation, Instant::now())
        {
            return;
        }
        self.network_panel.link_arm = LinkArm::default();
        let Some(hub) = self.net_sync.as_mut() else {
            return;
        };
        if !hub.set_dj_enabled(true) {
            self.flash(self.tr(crate::msg::link::LINK_UNAVAILABLE_CHECK_ADAPTER_PORTS_F8));
            return;
        }
        self.net_snapshot = hub.snapshot(false);
        self.dj_coach.prime(&self.net_snapshot.decks);
        self.clear_dj_reference();
        self.tap_times.clear();
        self.workspace.arena.pro_link.lock_to_master_bpm = true;
        let ports = &self.net_snapshot.ports;
        if !ports.prolink_50000.is_listening()
            || !ports.prolink_50001.is_listening()
            || !ports.prolink_50002.is_listening()
            || !ports.stagelinq_51337.is_listening()
        {
            self.flash(self.tr(crate::msg::link::SOME_DJ_PORTS_ARE_UNAVAILABLE_CHECK));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_confirmation_needs_two_distinct_presses_in_the_same_show() {
        let now = Instant::now();
        let mut arm = LinkArm::default();
        assert!(!arm.confirm(1, now));
        assert!(!arm.confirm(1, now + Duration::from_millis(180)));
        assert!(!arm.confirm(2, now + RELEASE_GAP));
        assert!(!arm.confirm(2, now + RELEASE_GAP + CONFIRM_WINDOW));
        let confirmed = now + CONFIRM_WINDOW + RELEASE_GAP * 2;
        assert!(arm.confirm(2, confirmed));
        assert!(!arm.pending(2, confirmed));
    }
}
