//! Discovery follows the applied control adapter, never a settings draft.
//! The user's opt-in expires with the listener; no startup preference.
use super::*;
use crate::real_net_sync::{artnet, ARTNET_DEFAULT_PORT};

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn dmx_discovery_supported(&self) -> bool {
        artnet::supported()
    }

    fn dmx_announcement(&self) -> Option<artnet::Announcement> {
        let net = self.net_sync.as_ref()?;
        if self.capture_path.is_some()
            || self.beginner_practice
            || self.emergency_cut_latched
            || net.ports_status().artnet_6454.bound_port() != Some(ARTNET_DEFAULT_PORT)
        {
            return None;
        }
        let ip = self.prefs.network.control;
        let mut adapters = self
            .network_panel
            .inventory
            .adapters
            .iter()
            .filter(|a| a.ip == ip);
        let current = adapters.next()?;
        if adapters.next().is_some() {
            return None;
        }
        artnet::Announcement::new(current, self.workspace.arena.project_generation, &self.dmx)
    }

    pub(in crate::gpui_app) fn dmx_discovery_available(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.show_panel.busy()
            && !self.network_panel.inspecting
            && self.dmx_announcement().is_some()
    }

    pub(in crate::gpui_app) fn dmx_discovery_enabled(&self) -> bool {
        self.net_sync
            .as_ref()
            .is_some_and(|hub| hub.discovery_active())
    }

    pub(in crate::gpui_app) fn set_dmx_discovery(&mut self, enabled: bool) -> bool {
        let Some(hub) = self.net_sync.as_ref() else {
            return !enabled;
        };
        if !enabled {
            hub.set_discovery(None, true);
            return true;
        }
        self.dmx_discovery_available() && hub.set_discovery(self.dmx_announcement(), true)
    }

    pub(in crate::gpui_app) fn refresh_dmx_discovery(&self) {
        if let Some(net) = &self.net_sync {
            if net.discovery_active() {
                net.set_discovery(self.dmx_announcement(), false);
            }
        }
    }
}
