//! Local timing and calibration shared by the desk, Domo and automatic FX.
//! Only explicit F8 monitoring or a confirmed editor check can open headphones.
//! Neither the selected hardware nor a running monitor is restored on launch.

use super::*;
use crate::real_net_sync::TransportBeat;
use std::sync::mpsc::{self, Receiver, TryRecvError};

mod clock;
mod compare;
mod estimate;
mod follow;
pub(super) mod starter;
#[cfg(any(windows, target_os = "macos"))]
mod media;
#[cfg(any(windows, target_os = "macos"))]
pub(super) use media::check;
mod monitor;
mod panel;
mod preview;

/// A sampled edge on the calibrated monitor clock, never the start of a UI frame.
/// Compare the reservation time with the edge, not the (later) polling time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeskBeat {
    Waiting,
    Crossed(Instant),
    Discontinuity,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct StageChoice {
    player: u8,
    epoch: u64,
}

impl From<TransportBeat> for StageChoice {
    fn from(beat: TransportBeat) -> Self {
        Self {
            player: beat.player,
            epoch: beat.source_epoch,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Notice {
    Ready,
    NoDevices,
    ScanFailed,
    Disconnected,
}

type Scan = Receiver<Result<Vec<monitor::Device>, ()>>;

pub(super) struct Metronome {
    clock: clock::Clock,
    sampled_at: Instant,
    denon: Option<StageChoice>,
    routed: bool,
    expanded: bool,
    preview: Option<preview::Preview>,
    #[cfg(any(windows, target_os = "macos"))]
    media: Option<media::Session>,
    #[cfg(any(windows, target_os = "macos"))]
    confirm_media: Option<(monitor::Device, monitor::Channel, u64, Instant)>,
    follow: follow::Follow,
    sound: preview::Sound,
    hold_monitor: bool,
    calibrating: bool,
    compare: compare::Compare,
    scanning: Option<Scan>,
    devices: Vec<monitor::Device>,
    selection: Option<monitor::Device>,
    notice: Notice,
}

impl Default for Metronome {
    fn default() -> Self {
        Self {
            clock: clock::Clock::default(),
            sampled_at: Instant::now(),
            denon: None,
            routed: false,
            expanded: false,
            preview: None,
            #[cfg(any(windows, target_os = "macos"))]
            media: None,
            #[cfg(any(windows, target_os = "macos"))]
            confirm_media: None,
            follow: Default::default(),
            sound: Default::default(),
            hold_monitor: false,
            calibrating: false,
            compare: Default::default(),
            scanning: None,
            devices: Vec::new(),
            selection: None,
            notice: Notice::Ready,
        }
    }
}

impl Metronome {
    fn monitoring(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if self.media.is_some() {
            return true;
        }
        self.preview.is_some()
    }

    fn stop_media(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.media = None;
            self.confirm_media = None;
        }
    }

    fn scan(&mut self) {
        if self.scanning.is_some() {
            return;
        }
        self.preview = None;
        self.hold_monitor = false;
        self.stop_media();
        self.selection = None;
        self.devices.clear();
        self.notice = Notice::Ready;
        let (tx, rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("metronome-devices".into())
            .spawn(move || {
                let _ = tx.send(monitor::devices());
            })
            .is_ok()
        {
            self.scanning = Some(rx);
        } else {
            self.notice = Notice::ScanFailed;
        }
    }

    fn poll_scan(&mut self) -> bool {
        let Some(scan) = self.scanning.as_ref() else {
            return false;
        };
        match scan.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(Ok(devices)) if !devices.is_empty() => self.devices = devices,
            Ok(Ok(_)) => self.notice = Notice::NoDevices,
            _ => self.notice = Notice::ScanFailed,
        }
        self.scanning = None;
        true
    }

    fn select(&mut self, device: monitor::Device) {
        self.stop_media();
        self.preview = None;
        self.hold_monitor = false;
        self.selection = self.devices.contains(&device).then_some(device);
        self.notice = Notice::Ready;
    }

    fn toggle(&mut self, allowed: bool) {
        if self.preview.take().is_some() || !allowed || self.sound.volume == 0 {
            return;
        }
        let Some(device) = self.selection.clone() else {
            return;
        };
        match preview::Preview::start(device, self.clock.line, self.sound) {
            Ok(preview) => {
                self.preview = Some(preview);
                self.notice = Notice::Ready;
            }
            Err(()) => self.notice = Notice::Disconnected,
        }
    }

    fn poll_preview(&mut self, allowed: bool, now: Instant, beat: DeskBeat) -> bool {
        if !allowed || self.sound.volume == 0 {
            return self.preview.take().is_some();
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let was_connected = preview.connected;
        if preview
            .renew(self.clock.line, self.sound, now, beat)
            .is_err()
        {
            self.preview = None;
            self.selection = None;
            self.hold_monitor = false;
            self.notice = Notice::Disconnected;
            return true;
        }
        was_connected != preview.connected
    }
}


/// A second deliberate tap is required to override an external clock.
/// Ignore switch bounce and give one mistimed tap little weight.
fn add_tap(times: &mut Vec<Instant>, now: Instant) -> bool {
    if let Some(prev) = times.last() {
        let elapsed = now.saturating_duration_since(*prev);
        if elapsed < Duration::from_millis(210) {
            return false;
        }
        if elapsed > Duration::from_millis(1650) {
            times.clear();
        }
    }
    times.push(now);
    if times.len() > 5 {
        times.remove(0);
    }
    true
}

fn tap_bpm(times: &[Instant]) -> Option<f32> {
    let mut intervals = [0_f32; 4];
    let n = times.len().checked_sub(1)?;
    if !(1..=4).contains(&n) {
        return None;
    }
    for (dest, pair) in intervals.iter_mut().zip(times.windows(2)) {
        *dest = pair[1].saturating_duration_since(pair[0]).as_secs_f32();
    }
    intervals[..n].sort_unstable_by(f32::total_cmp);
    let seconds = (intervals[(n - 1) / 2] + intervals[n / 2]) * 0.5;
    (0.25..=1.5).contains(&seconds).then(|| 60. / seconds)
}

impl VoidCastStudioView {
    #[cfg(not(any(windows, target_os = "macos")))]
    pub(super) fn media_monitor_status(&self, _: usize) -> &'static str {
        self.tr(crate::msg::audio::CLIP_MONITORING_UNAVAILABLE_SYSTEM)
    }

    pub(super) fn stop_click_preview(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.metronome.confirm_media = None;
        }
        self.metronome.compare = Default::default();
        if !self.metronome.hold_monitor {
            self.metronome.preview = None;
        }
    }

    pub(super) fn stop_click_monitor(&mut self) {
        self.metronome.stop_media();
        self.metronome.preview = None;
        self.metronome.hold_monitor = false;
    }

    pub(super) fn clear_dj_reference(&mut self) {
        // A rebound hub may reuse the same player number and epoch. Keep
        // local time advancing but require a fresh explicit StageLinQ choice.
        self.metronome.denon = None;
        self.metronome.clock.source = None;
        self.metronome.routed = false;
    }

    pub(super) fn reset_audio_follow(&mut self) {
        self.metronome.follow = Default::default();
        self.clear_dj_reference();
    }

    fn tap_has_sync(&self) -> bool {
        self.metronome.follow.enabled
            || self.metronome.denon.is_some()
            || self.workspace.arena.pro_link.lock_to_master_bpm
    }

    fn tap_has_queue(&self) -> bool {
        self.launch.pending() || self.workspace.arena.audition.next_beat
    }

    pub(super) fn tap_metronome(&mut self) {
        let now = Instant::now();
        if self.midi_routing() != MidiRouting::Perform || !add_tap(&mut self.tap_times, now) {
            return;
        }
        let tempo = tap_bpm(&self.tap_times);
        let took_over = tempo.is_some() && self.tap_has_sync();
        if let Some(bpm) = tempo {
            self.metronome.follow.manual();
            self.metronome.denon = None;
            if self.workspace.arena.pro_link.lock_to_master_bpm {
                self.disconnect_dj_link();
            }
            self.workspace.arena.bpm = bpm;
            if self.tap_times.len() == 3 {
                self.domo.tempo_found();
            }
        } else if self.tap_times.len() != 1
            || self.metronome.follow.enabled
            || self.workspace.arena.pro_link.lock_to_master_bpm
        {
            return;
        }
        // The first local tap can cancel a take before a tempo is measured.
        // Repeated timing taps should not keep covering other desk notices.
        let cancelled = self.tap_has_queue();
        self.launch.clear();
        self.workspace.arena.audition.next_beat = false;
        self.workspace.arena.beat_phase = 0.;
        self.metronome
            .clock
            .tap(now, self.workspace.arena.bpm, self.tap_times.len() == 1);
        self.metronome.sampled_at = now;
        match (took_over, cancelled) {
            (true, true) => self.flash(self.tr(crate::msg::audio::MANUAL_BPM_QUEUED_BEAT_ACTIONS_CANCELLED)),
            (true, false) => self.flash(self.tr(crate::msg::audio::MANUAL_BPM_EXTERNAL_SYNC_OFF)),
            (false, true) => self.flash(self.tr(crate::msg::audio::TAP_CANCELLED_QUEUED_BEAT_ACTIONS)),
            (false, false) => {}
        }
    }


    pub(super) fn holding_tempo(&self) -> bool {
        self.metronome.follow.holding()
    }


    pub(super) fn metronome_phase(&self) -> f32 {
        self.metronome.clock.line.phase(self.metronome.sampled_at)
    }

    pub(super) fn metronome_beat(&self) -> u8 {
        self.metronome.clock.line.beat(self.metronome.sampled_at)
    }

    pub(super) fn reset_metronome_phase(&mut self) {
        let now = Instant::now();
        self.launch.clear();
        self.workspace.arena.audition.next_beat = false;
        self.metronome.clock.restart(now, self.workspace.arena.bpm);
        self.metronome.sampled_at = now;
    }

    fn stage_candidate(&self) -> Option<(StageChoice, TransportBeat, f32)> {
        if !self.workspace.arena.pro_link.lock_to_master_bpm || self.net_sync.is_none() {
            return None;
        }
        let beat = self.net_snapshot.stage_beat?;
        let deck = self
            .net_snapshot
            .decks
            .get(usize::from(beat.player).checked_sub(1)?)?;
        let bpm = deck.effective_bpm;
        Some((StageChoice::from(beat), beat, bpm))
    }

    fn monitoring_conflict(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(source) = self.network_panel.audio.source() {
            if source.backend == crate::preferences::AudioInputBackend::SystemOutput {
                return source.device.trim().is_empty()
                    || self
                        .metronome
                        .selection
                        .as_ref()
                        .is_some_and(|d| d.matches_id(&source.device));
            }
        }
        false
    }

    fn monitor_blocked(&self) -> Option<&'static str> {
        #[cfg(any(windows, target_os = "macos"))]
        if self.song_check_route().is_some() || check::device_busy() {
            return Some(self.tr(crate::msg::desk::AUTO_CHECK_BUSY));
        }
        self.monitor_base_blocked()
    }

    fn monitor_base_blocked(&self) -> Option<&'static str> {
        if !cfg!(any(windows, target_os = "macos")) {
            return Some(self.tr(crate::msg::audio::VISUAL_BEATS_ONLY_SYSTEM));
        }
        if self.emergency_cut_latched || self.beginner_practice || self.show_guard.reviewing() {
            return Some(self.tr(crate::msg::audio::MONITORING_UNAVAILABLE));
        }
        if self.monitoring_conflict() {
            #[cfg(target_os = "macos")]
            return Some(self.tr(crate::msg::audio::SYSTEM_AUDIO_INCLUDES_CLICK_USE_APP));
            #[cfg(not(target_os = "macos"))]
            return Some(self.tr(crate::msg::audio::CHOOSE_HEADPHONES_SEPARATE_FROM_SYSTEM_CAPTURE));
        }
        None
    }

    fn can_start_click(&self) -> bool {
        self.metronome.expanded
            && self.drawer == Some(Drawer::Network)
            && self.network_panel.section.audio()
            && self.workspace.mode != StudioMode::OnAir
            && self.midi_routing() == MidiRouting::Perform
            && !self.on_air_hold.armed()
            && self.monitor_blocked().is_none()
    }

    fn local_audio_target(&self) -> Option<follow::Target> {
        let meter = &self.metronome;
        if !meter.routed
            || !meter.follow.enabled
            || self.midi_routing() != MidiRouting::Perform
            || meter.denon.is_some()
            || meter.clock.source.is_some()
            || (self.workspace.arena.pro_link.lock_to_master_bpm
                && self.net_sync.is_some()
                && crate::real_net_sync::live_master(&self.net_snapshot.decks).is_some())
        {
            return None;
        }
        #[cfg(any(windows, target_os = "macos"))]
        let source = self.network_panel.audio.source();
        #[cfg(not(any(windows, target_os = "macos")))]
        let source = None;
        meter.follow.local_target(source, self.workspace.arena.bpm)
    }

    fn observe_metronome(&mut self, now: Instant) {
        #[cfg(any(windows, target_os = "macos"))]
        let (source, sample) = {
            let input = &self.network_panel.audio;
            (input.source(), input.metronome_with_ttl())
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let (source, sample) = (None, None);
        self.metronome
            .follow
            .observe(now, source, sample, self.workspace.arena.bpm);
    }

    pub(super) fn step_metronome(&mut self, cx: &mut Context<Self>) -> DeskBeat {
        let now = Instant::now();
        let prev = self.metronome_beat();
        let was_locked = self.metronome.follow.locked();
        let was_holding = self.holding_tempo();
        let detected = self.metronome.follow.available_bpm();
        let old_bpm = self.workspace.arena.bpm;
        self.observe_metronome(now);
        let locked = self.workspace.arena.pro_link.lock_to_master_bpm && self.net_sync.is_some();
        // Match the MIDI/OSC control gate, including the first ambiguous batch
        // after a suspended desk. Monitoring must not mutate a locked project.
        let allowed = self.midi_routing() == MidiRouting::Perform;
        let routed = std::mem::replace(&mut self.metronome.routed, allowed) && allowed;
        let mut reference = self.net_snapshot.master_beat.filter(|_| {
            locked
                && routed
                && crate::real_net_sync::live_master(&self.net_snapshot.decks).is_some_and(|bpm| {
                    (40.0..=240.0).contains(&bpm) && bpm == self.workspace.arena.bpm
                })
        });
        // StageLinQ BeatInfo is not an elected master. Follow only a specific
        // user-selected source, never jump to a busier or reconnected deck.
        if let Some(choice) = self.metronome.denon {
            if let Some((_, beat, bpm)) = self.stage_candidate().filter(|(id, _, _)| *id == choice)
            {
                if routed {
                    self.workspace.arena.bpm = bpm;
                    reference = Some(beat);
                }
            } else {
                self.metronome.denon = None;
            }
        }
        let dj = reference.is_some()
            || (locked && crate::real_net_sync::live_master(&self.net_snapshot.decks).is_some());
        // An elected master can provide a tempo even without beat packets.
        // Never overlay that tempo with an audio-derived local grid.
        let anchor = if routed {
            self.metronome
                .follow
                .drive(&mut self.workspace.arena.bpm, dj)
        } else {
            None
        };
        let arena = &self.workspace.arena;
        if let Some(anchor) = anchor {
            self.metronome.clock.audio_beat(now, arena.bpm, anchor);
        } else {
            self.metronome
                .clock
                .update(now, arena.bpm, arena.beat_phase, reference);
        }
        self.metronome.sampled_at = now;
        self.workspace.arena.fx_clock =
            Some(f32::from(self.metronome_beat().saturating_sub(1)) + self.metronome_phase());
        let grid = if reference.is_some() {
            if self.metronome.denon.is_some() {
                clock::Grid::Stage
            } else {
                clock::Grid::Link
            }
        } else if dj {
            clock::Grid::TempoOnly
        } else if routed && self.metronome.follow.drives_clock() {
            // No grid handoff on an instrumental break. The clock keeps
            // running; only a real new pulse can correct its phase.
            clock::Grid::Audio
        } else {
            clock::Grid::Local
        };
        let beat = self.metronome.clock.desk_beat(now, grid);
        let mut changed = self.metronome.poll_scan();
        #[cfg(any(windows, target_os = "macos"))]
        {
            changed |= self.poll_media_monitor();
        }
        if self.metronome.preview.is_some() {
            let allowed = if self.metronome.hold_monitor {
                self.monitor_blocked().is_none()
            } else {
                self.can_start_click()
            };
            changed |= self.metronome.poll_preview(allowed, now, beat);
        }
        if changed
            || prev != self.metronome_beat()
            || was_locked != self.metronome.follow.locked()
            || was_holding != self.holding_tempo()
            || (self.metronome.expanded
                && self.drawer == Some(Drawer::Network)
                && (old_bpm != self.workspace.arena.bpm
                    || detected != self.metronome.follow.available_bpm()))
        {
            cx.notify();
        }
        beat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_by_default_and_never_autoselect_or_play_on_scan() {
        let mut state = Metronome::default();
        assert!(state.preview.is_none() && state.selection.is_none() && state.scanning.is_none());
        state.toggle(false);
        state.toggle(true);
        assert!(state.preview.is_none());
        let (tx, rx) = mpsc::channel();
        state.scanning = Some(rx);
        assert!(!state.poll_scan());
        tx.send(Ok(Vec::new())).unwrap();
        assert!(state.poll_scan());
        assert!(state.notice == Notice::NoDevices);
        assert!(state.preview.is_none() && state.selection.is_none());
    }

    #[test]
    fn tap_rejects_bounce_and_resets_after_pause() {
        let t = Instant::now();
        let mut times = vec![];
        assert!(add_tap(&mut times, t));
        assert!(!add_tap(&mut times, t + Duration::from_millis(70)));
        assert_eq!(tap_bpm(&times), None);
        for ms in [500, 1000, 1500, 2200] {
            assert!(add_tap(&mut times, t + Duration::from_millis(ms)));
            assert_eq!(tap_bpm(&times), Some(120.));
        }
        assert!(add_tap(&mut times, t + Duration::from_secs(4)));
        assert_eq!(tap_bpm(&times), None);
        assert!(add_tap(&mut times, t + Duration::from_millis(4750)));
        assert_eq!(tap_bpm(&times), Some(80.));
    }
}
