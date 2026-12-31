//! Sources, F8 and the inspector all control the same local analysis bus.
//! Editing a profile, binding a pad and opening a device are separate actions.
use super::*;
use crate::preferences::{AudioInputBackend as Backend, AudioInputSource as Profile};
#[cfg(test)]
use crate::gpui_app::reaction::picture_layer;
use voidcast_native::audio_analysis::{AudioFeatures, BandSelection};

mod bands;
mod controls;
mod readiness;
mod shelf;

fn audio_destination(ws: &StudioWorkspace) -> Option<(u16, u16)> {
    let start = ws.deck_start();
    let deck = start..start + DECK_COLUMNS;
    let available = |layer: u16, col: u16| {
        ws.track_role(layer) == Some(TrackRole::Audio)
            && ws.clip_matrix.slot(layer, col).is_some_and(|s| {
                !s.active
                    && !s.persistent
                    && s.offline_path.is_none()
                    && (!s.has_media || s.audio_input.as_ref().is_some_and(|a| a.source.is_none()))
            })
    };
    if let Some((l, c)) = ws.edit_pad() {
        if ws.vacant_pad(l, c) {
            return available(l, c).then_some((l, c));
        }
    }
    if let Some((l, c)) = ws.arena.selected_clip {
        if deck.contains(&c) && available(l, c) {
            return Some((l, c));
        }
    }
    let selected = ws.arena.selected_layer as u16;
    std::iter::once(selected)
        .chain(STAGE_LAYERS.into_iter().filter(|l| *l != selected))
        .find_map(|l| {
            deck.clone()
                .find(|&c| {
                    available(l, c) && ws.clip_matrix.slot(l, c).is_some_and(|s| !s.has_media)
                })
                .map(|c| (l, c))
        })
}

/// None denotes a legacy duration whose device clock is not yet known.
/// A former 48 kHz placeholder on a WASAPI profile was never the engine clock.
fn requested_samples(source: &Profile, clock: Option<u32>) -> Option<u32> {
    if source.backend == Backend::Asio || source.buffer_ms == 0 {
        return Some(source.buffer_frames);
    }
    let hz = if controls::follows_device(source.backend) || source.sample_rate_hz == 0 {
        clock.filter(|&rate| rate > 0)?
    } else {
        source.sample_rate_hz
    };
    Some(source.buffer_samples(hz))
}

fn source_details(source: &Profile, english: bool) -> String {
    let auto = crate::msg::get(english, crate::msg::shared::AUTO);
    let rate = if source.sample_rate_hz == 0 || controls::follows_device(source.backend) {
        auto.to_owned()
    } else {
        format!("{} kHz", source.sample_rate_hz as f32 / 1000.)
    };
    let buffer = match requested_samples(source, None) {
        // A saved duration has a real value, but cannot be expressed as
        // samples until this particular device provides its clock.
        None => crate::msg::get(english, crate::msg::inputs::SAVED_BUFFER_PENDING_CLOCK).to_owned(),
        Some(0) => crate::msg::get(english, crate::msg::inputs::DRIVER_BUFFER_AUTO).to_owned(),
        Some(n) => format!("{n} samples"),
    };
    let mode = crate::msg::get(english, if source.continuous {
        crate::msg::inputs::CONTINUOUS
    } else {
        crate::msg::inputs::DEMAND
    });
    let value = match source.backend {
        Backend::DirectShow => format!("DirectShow · {rate} · {buffer}"),
        #[cfg(windows)]
        Backend::Microphone => format!("WASAPI · {buffer}"),
        #[cfg(windows)]
        Backend::AppOutput => format!("{} · {rate} · {buffer}", source.backend.label(english)),
        #[cfg(windows)]
        Backend::SystemOutput => format!("{} · WASAPI · {buffer}", source.backend.label(english)),
        #[cfg(target_os = "macos")]
        Backend::SystemOutput | Backend::AppOutput => format!("{} · Core Audio", source.backend.label(english)),
        #[cfg(target_os = "macos")]
        Backend::CoreAudio => format!("CoreAudio · {rate} · {buffer}"),
        Backend::Asio => {
            let first = source.channel_pair * 2 + 1;
            format!("ASIO {first}/{} · {rate} · {buffer}", first + 1)
        }
        Backend::Jack => crate::msg::get(english, crate::msg::inputs::JACK_SERVER_CLOCK)
        .to_owned(),
    };
    if source.auto_gain {
        let gain = crate::msg::get(english, crate::msg::inputs::AUTO_GAIN);
        format!("{value} · {mode} · {gain}")
    } else {
        format!("{value} · {mode}")
    }
}

impl VoidCastStudioView {
    fn can_edit_audio(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring && self.midi_routing() == MidiRouting::Perform
    }

    pub(in crate::gpui_app) fn audio_edit_allowed(&mut self) -> bool {
        let allowed = self.can_edit_audio();
        if self.midi_routing() == MidiRouting::LearnOnly {
            self.flash(self.tr(crate::msg::inputs::PRESS_M_LEAVE_LEARN_BEFORE_SETTING));
        } else if !allowed {
            self.flash(self.tr(crate::msg::inputs::SET_UP_AUDIO_UNLOCKED_STUDIO));
        }
        allowed
    }

    fn audio_in_use(&self, source: &Profile) -> bool {
        self.network_panel
            .audio
            .source()
            .is_some_and(|s| s.same_endpoint(source))
            || self
                .workspace
                .active_audio_input()
                .is_some_and(|(_, _, s)| s.same_endpoint(source))
    }

    fn commit_audio_source(&mut self, source: Profile, remove: bool) {
        if !self.audio_edit_allowed() {
            return;
        }
        if self.prefs_warning.is_some() {
            self.flash(self.tr(crate::msg::inputs::SETTINGS_ARE_READ_ONLY_SOURCES_UNCHANGED));
            return;
        }
        let existing = self
            .prefs
            .audio_inputs
            .iter()
            .find(|s| s.same_endpoint(&source));
        if self.audio_in_use(&source)
            && (remove
                || existing.is_some_and(|old| old != &source)
                || self
                    .network_panel
                    .audio
                    .source()
                    .is_some_and(|active| active.same_endpoint(&source) && *active != source))
        {
            self.flash(self.tr(crate::msg::inputs::STOP_INPUT_BEFORE_EDITING_REMOVING));
            return;
        }
        if remove {
            if existing != Some(&source) {
                return;
            }
            let confirm = &mut self.network_panel.audio.confirm_remove;
            if !confirm
                .as_ref()
                .is_some_and(|(s, t)| s == &source && t.elapsed() < Duration::from_secs(4))
            {
                *confirm = Some((source, Instant::now()));
                self.flash(self.tr(crate::msg::inputs::CLICK_AGAIN_WITHIN_4_S_REMOVE));
                return;
            }
        }
        self.network_panel.audio.confirm_remove = None;
        let path = studio_dir().join("studio.json");
        let result = if remove {
            self.prefs.remove_audio_source(&path, &source)
        } else {
            self.prefs.save_audio_source(&path, source.clone())
        };
        if let Err(e) = result {
            self.flash(format!(
                "{} · {e}",
                self.tr(crate::msg::inputs::SOURCES_UNCHANGED_SAVE_FAILED)
            ));
            return;
        }
        if remove {
            self.workspace.unbind_audio_source(&source);
            self.flash(self.tr(crate::msg::inputs::INPUT_REMOVED_REBIND_ITS_AUDIO_PADS));
        } else {
            self.workspace.update_audio_source(&source);
            self.reveal_browser(ArenaBrowserTab::Sources);
            self.flash(self.tr(crate::msg::inputs::SAVED_SOURCES_ENABLE_ASSIGN_AUDIO_PAD));
        }
    }

    fn bind_audio_pad(&mut self, source: &Profile) {
        if !self.audio_edit_allowed() || !self.prefs.audio_inputs.contains(source) {
            return;
        }
        let Some((layer, col)) = audio_destination(&self.workspace) else {
            self.flash(
                if STAGE_LAYERS
                    .into_iter()
                    .any(|l| self.workspace.track_role(l) == Some(TrackRole::Audio))
                {
                    self.tr(crate::msg::inputs::SELECT_UNPINNED_PLACEHOLDER_DECK_EMPTY_AUDIO)
                } else {
                    self.tr(crate::msg::inputs::SET_ONE_TRACK_AUDIO_USING_MENU)
                },
            );
            return;
        };
        if self
            .workspace
            .assign_slot_audio(layer, col, source.clone())
            .is_err()
        {
            self.flash(self.tr(crate::msg::inputs::PAD_BUSY_WAIT_TRANSITION_PICK_FREE));
            return;
        }
        self.gpu.clear_slot_media(layer, col);
        self.flash(format!(
            "L{} · {:02}  {}",
            track_index_for_layer(usize::from(layer)).unwrap_or_default() + 1,
            col - self.workspace.deck_start() + 1,
            if cfg!(target_os = "macos")
                && matches!(source.backend, Backend::SystemOutput | Backend::AppOutput)
                && !self.network_panel.audio.source().is_some_and(|s| s.same_endpoint(source))
            {
                self.tr(crate::msg::inputs::ENABLE_INPUT_SOURCES_INSPECTOR_BEFORE_TAPPING)
            } else {
                self.tr(crate::msg::inputs::BOUND_TAP_PAD_ENABLE)
            }
        ));
    }

    pub(in crate::gpui_app) fn release_audio_pad(&mut self) {
        if let Some((layer, _, _)) = self.workspace.active_audio_input() {
            self.workspace.eject_arena_layer(layer);
        }
        self.network_panel.audio.acknowledge_eject();
    }

    pub(in crate::gpui_app) fn stop_audio_input(&mut self) {
        self.release_audio_pad();
        self.network_panel.audio.stop();
        self.gpu.set_audio_features(None);
    }

    pub(in crate::gpui_app) fn audio_pad_warning(&self, source: &Profile) -> Option<&'static str> {
        self.network_panel.audio.blocked(source, true).map(|issue| self.t(issue.0, issue.1))
    }

    fn enable_audio_source(&mut self, source: &Profile, from_shelf: bool) {
        if !self.audio_edit_allowed() {
            return;
        }
        if let Some(issue) = self.network_panel.audio.blocked(source, false) {
            self.flash(self.t(issue.0, issue.1));
            return;
        }
        if from_shelf && !self.prefs.audio_inputs.contains(source) {
            return;
        }
        // An explicit shelf/F8 action takes over from a routed pad, never
        // leaves a second lit cell controlling the same single analysis bus.
        self.gpu.set_practice_pulse(None);
        self.release_audio_pad();
        self.sync_beat_settings();
        self.network_panel.audio.enable(source, from_shelf);
        self.gpu.arm_audio_input();
        self.gpu
            .set_audio_features(self.network_panel.audio.modulation());
    }

    pub(in crate::gpui_app) fn close_audio_monitor(&mut self) {
        if self.network_panel.audio.close_monitor() {
            self.gpu.set_audio_features(None);
        }
    }

    fn audio_fault(&mut self, issue: Issue) {
        self.release_audio_pad();
        self.flash(self.t(issue.0, issue.1));
    }

    fn sync_audio_request(&mut self) {
        self.sync_beat_settings();
        if self.emergency_cut_latched || self.capture_path.is_some() {
            // Emergency cut may already have stopped the worker and cleared
            // the cell separately. Acknowledge that eject even on an empty
            // matrix, so the first deliberate hit after reset is not lost.
            self.stop_audio_input();
            return;
        }
        let pad = self.workspace.active_audio_input();
        if pad.is_some() {
            self.gpu.set_practice_pulse(None);
            self.gpu.arm_audio_input();
        }
        let bypassed = pad.is_some_and(|(layer, _, _)| {
            self.workspace.arena.layer_strips[usize::from(layer)].bypassed
        });
        if let Err(issue) = self.network_panel.audio.sync_pad(pad, bypassed) {
            self.audio_fault(issue);
        }
    }

    /// Process a deliberate tap immediately, without launching a device until
    /// the timer poll. Rapid retriggers must not leave the old source visible.
    pub(in crate::gpui_app) fn sync_audio_pad_event(&mut self) {
        self.sync_audio_request();
        self.gpu
            .set_audio_features(self.network_panel.audio.modulation());
    }

    pub(in crate::gpui_app) fn poll_audio_input(&mut self, visible: bool) {
        self.sync_audio_request();
        let initial_scan = self.network_panel.audio.scanning()
            && self.network_panel.audio.draft.device.is_empty();
        if let Some(issue) = self.network_panel.audio.poll(visible) {
            self.audio_fault(issue);
        }
        if initial_scan && self.network_panel.audio.profile().is_some() {
            self.network_panel.audio.restore_gain(&self.prefs.audio_inputs);
        }
        self.gpu
            .set_audio_features(self.network_panel.audio.modulation());
    }

    /// Raw input and the active route are distinct: a warm device can show
    /// levels in F8 without moving any assigned parameter.
    pub(in crate::gpui_app) fn meter_inputs(&self) -> Option<(AudioFeatures, Option<AudioFeatures>)> {
        let host = &self.network_panel.audio;
        Some((host.features()?, host.modulation()))
    }

    pub(in crate::gpui_app) fn audio_badge(&self) -> &'static str {
        let host = &self.network_panel.audio;
        if host.releasing() {
            if host.source().is_none() {
                self.tr(crate::msg::inputs::RELEASING)
            } else {
                self.tr(crate::msg::shared::SWITCHING)
            }
        } else if host.waiting_on_driver() {
            self.tr(crate::msg::inputs::DRIVER_BUSY)
        } else if host.source().is_none() {
            self.tr(crate::msg::inputs::OFF)
        } else if host.features().is_none() {
            self.tr(crate::msg::shared::WAITING_SIGNAL)
        } else if host.warm() {
            self.tr(crate::msg::shared::WARM)
        } else {
            self.tr(crate::msg::inputs::LISTENING)
        }
    }
}

#[cfg(test)]
mod tests;
