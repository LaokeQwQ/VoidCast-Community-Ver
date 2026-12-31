//! Accompanies a live input or follows the calibrated transport. Never starts
//! an input, changes tempo, records MIDI or writes into the four-beat loop.
use super::{song::Phrase, DrumLoopMode, VoidCastStudioView, DRUM_PADS};
use crate::gpui_app::metronome::DeskBeat;
use crate::workspace::{BeatBand, BeatResponse, MusicalHit};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use voidcast_native::audio_analysis::{AudioFeatures, BandSelection};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutoSource {
    #[default]
    Song,
    Bpm,
    Audio,
    Kick,
    Bass,
    Vocal,
    Snare,
    Hats,
    // Original preset names still load and play on their fixed pad.
    Mids,
    Treble,
    Drum,
    Inst,
}

impl AutoSource {
    fn band(self, selected: BeatBand) -> BeatBand {
        match self {
            Self::Song => BeatBand::Auto,
            Self::Kick => BeatBand::Kick,
            Self::Drum => BeatBand::Drum,
            Self::Inst => BeatBand::Inst,
            Self::Bass => BeatBand::Bass,
            Self::Vocal => BeatBand::Vocal,
            Self::Snare => BeatBand::Snare,
            Self::Hats => BeatBand::Hats,
            Self::Mids => BeatBand::Mid,
            Self::Treble => BeatBand::High,
            Self::Audio | Self::Bpm => selected,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AutoSettings {
    pub pad: usize,
    pub source: AutoSource,
    pub every: u8,
    pub strength: u8,
    pub adaptive: bool,
    pub sensitivity: u8,
}

impl Default for AutoSettings {
    fn default() -> Self {
        Self {
            pad: 0,
            source: AutoSource::Song,
            every: 1,
            strength: 100,
            adaptive: true,
            sensitivity: 100,
        }
    }
}

impl AutoSettings {
    pub(crate) fn sanitized(mut self) -> Self {
        if self.pad >= DRUM_PADS.len() {
            self.pad = 0;
        }
        if !matches!(self.every, 1 | 2 | 4) {
            self.every = 1;
        }
        self.strength = self.strength.clamp(1, 127);
        self.sensitivity = self.sensitivity.clamp(50, 200);
        self
    }

    fn response(self, mut response: BeatResponse) -> BeatResponse {
        // F8's mute and threshold are respected. This trim is local to the
        // player; don't apply gain a second time to a modulated meter.
        response.band = self.source.band(response.band);
        response.auto_sensitivity &= self.adaptive;
        response.sensitivity =
            ((u32::from(response.sensitivity) * u32::from(self.sensitivity) + 50) / 100).min(200)
                as u16;
        response
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Rest,
    Clear,
    Strike(usize, u8),
}

// Legacy meter snapshots have no sample-timed instrument detector.
#[derive(Clone, Copy)]
struct Sample {
    frame: u64,
    filter: BandSelection,
    level: f32,
    pulse: f32,
    opening: bool,
}

impl Sample {
    fn from_features(features: AudioFeatures, source: AutoSource) -> Option<Self> {
        let f = features;
        if f.frames_processed == 0 || ![f.low, f.mid, f.high].into_iter().all(f32::is_finite) {
            return None;
        }
        // Never route a global transient into a different band. In F8 auto
        // mode include quieter attacks under sustained notes in other bands.
        // Following only the winning band would hide e.g. a kick under a pad.
        let loudest = f.low.max(f.mid).max(f.high);
        let (level, pulse) = match source {
            // A three-band snapshot cannot distinguish a drum kit or
            // accompaniment. Wait for actual detector frames on these lanes.
            AutoSource::Bpm | AutoSource::Drum | AutoSource::Inst => return None,
            AutoSource::Song => (f.low + f.mid + f.high, f.full_beat_pulse),
            AutoSource::Audio => (
                if f.selection == BandSelection::Auto {
                    f.low + f.mid + f.high
                } else {
                    f.selected_level
                },
                f.beat_pulse,
            ),
            AutoSource::Kick | AutoSource::Bass => (f.low, 0.),
            AutoSource::Vocal | AutoSource::Snare | AutoSource::Mids => (f.mid, 0.),
            AutoSource::Hats | AutoSource::Treble => (f.high, 0.),
        };
        if !level.is_finite() || !pulse.is_finite() {
            return None;
        }
        // Reject crossover leakage without creating an edge when a louder
        // neighbour stops. Apply sensitivity to the threshold, not the signal.
        let bleed = if matches!(source, AutoSource::Audio | AutoSource::Song) {
            0.
        } else {
            0.055 * loudest
        };
        Some(Self {
            frame: f.frames_processed,
            filter: f.selection,
            level: (level - bleed).clamp(0., 3.),
            pulse: pulse.clamp(0., 1.),
            // During decoder start-up the filters can ramp up from zero
            // even when the source was already holding a steady tone.
            opening: f.frames_processed < 2_048 && loudest > 0.0001,
        })
    }
}

struct Listener {
    last: Sample,
    age: f32,
    floor: f32,
    crest: f32,
    attack: f32,
    locked: bool,
    hold: f32,
}

impl Listener {
    // A stream may open halfway through a note. Do not play that note.
    fn new(first: Sample) -> Self {
        Self {
            last: first,
            age: 0.,
            floor: first.level,
            crest: first.level,
            attack: 0.,
            locked: first.level > 0.012 || first.opening,
            hold: if first.opening { 0.060 } else { 0. },
        }
    }

    fn update(&mut self, sample: Sample, settings: AutoSettings) -> Option<f32> {
        let dt = std::mem::take(&mut self.age);
        let previous = std::mem::replace(&mut self.last, sample);
        let level = sample.level;
        let rise = (level - self.floor).max(0.);
        let edge = level > previous.level;
        let pulse = sample.pulse - previous.pulse > 0.18;
        self.hold = (self.hold - dt).max(0.);
        // Follow dips immediately. Accumulate rises across a few shorter
        // meter reads rather than detecting only a one-frame jump.
        self.floor = level - rise * (-dt / 0.072).exp();
        self.attack = (self.attack * (-dt / 1.4).exp()).max(rise);
        let threshold = if settings.adaptive {
            (self.attack * 0.24)
                .clamp(0.014, 0.105)
                .max(self.floor * 0.075)
        } else {
            0.064
        } * (100. / f32::from(settings.sensitivity));

        // Require a dip or settled plateau before another rise can count.
        // The native onset pulse helps quiet F8 inputs; a held pulse never
        // retriggers this player, even across repeated reads of the same PCM.
        if self.locked {
            self.crest = self.crest.max(level);
            if level < self.crest * 0.90 || (self.hold == 0. && !edge && rise < 0.006) {
                self.locked = false;
                self.crest = level;
            }
        }
        if self.hold > 0.
            || !edge
            || level < 0.012
            || !((!self.locked && rise >= threshold)
                || (pulse && rise >= threshold * 0.55 && rise >= 0.007))
        {
            return None;
        }
        self.locked = true;
        self.crest = level;
        self.floor = level;
        self.hold = 0.158;
        Some(rise / self.attack.max(0.001))
    }
}

// A hit can be reported by many consecutive render ticks and even by
// different winning bands. The PCM cursor, not repaint cadence, owns it.
struct Stream {
    rate: u64,
    selection: BandSelection,
    band: BeatBand,
    frame: u64,
    consumed: u64,
    accepted: Option<(u64, BeatBand)>,
    idle: f32,
}

impl Stream {
    fn new(raw: &AudioFeatures, band: BeatBand) -> Self {
        Self {
            rate: raw.music.sample_rate as u64,
            selection: raw.selection,
            band,
            frame: raw.frames_processed,
            // Switching an input or enabling mid-note must not replay that note.
            consumed: raw.frames_processed,
            accepted: None,
            idle: 0.,
        }
    }

    fn continuous(&self, raw: &AudioFeatures, band: BeatBand) -> bool {
        self.selection == raw.selection
            && self.band == band
            && self.rate == raw.music.sample_rate as u64
            && raw.frames_processed >= self.frame
            && raw.frames_processed - self.frame < self.rate * 3 / 4
            && self.idle < 0.75
    }

    fn consume(&mut self, event: &MusicalHit, multi: bool) -> bool {
        if event.frame <= self.consumed || event.frame > self.frame {
            return false;
        }
        self.consumed = event.frame;
        // A soft answer must not eat the next kick. Still merge attacks
        // within one crossover window. Only an explicit kit follows rolls.
        let gap = match self.accepted {
            Some((_, previous))
                if multi && previous != BeatBand::Kick && event.band == BeatBand::Kick =>
            {
                0.125
            }
            _ if multi => 0.215,
            _ if self.band == BeatBand::Drum => 0.096,
            _ => 0.158,
        };
        if !(0.0..=0.14).contains(&event.age)
            || self.frame - event.frame > self.rate * 14 / 100
            || !event.power.is_finite()
            || event.power <= 0.
            || !event.level.is_finite()
            || self
                .accepted
                .is_some_and(|(prev, _)| ((event.frame - prev) as f32) < gap * self.rate as f32)
        {
            return false;
        }
        self.accepted = Some((event.frame, event.band));
        true
    }
}

// Cover a 15 fps presentation frame, but never catch up a long-expired hit.
// A slow preceding frame says nothing about how recent this crossing was.
const MAX_CLOCK_LATENESS: Duration = Duration::from_millis(80);

struct ClockSample {
    edge: DeskBeat,
    beat: u8,
    observed: Instant,
}

// Only the settings are serializable. A new session is always disarmed.
#[derive(Default)]
pub(crate) struct AutoDrum {
    pub settings: AutoSettings,
    enabled: bool,
    route: Option<(AutoSource, usize, u8)>,
    clock_primed: bool,
    last_edge: Option<Instant>,
    listener: Option<Listener>,
    stream: Option<Stream>,
    skip: u8,
    phrase: Phrase,
    last_pad: Option<usize>,
    following: Option<BeatBand>,
    silence: f32,
}

impl AutoDrum {
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            *self = Self {
                settings: self.settings.sanitized(),
                enabled,
                ..Self::default()
            };
        }
    }

    pub(crate) fn listening(&self) -> bool {
        self.enabled && (self.clock_primed || self.listener.is_some() || self.stream.is_some())
    }

    pub(crate) fn active_pad(&self) -> Option<usize> {
        self.last_pad
    }

    pub(crate) fn following(&self) -> Option<BeatBand> {
        self.following
    }

    fn rest_phrase(&mut self) {
        self.skip = 0;
        self.phrase = Phrase::default();
        self.last_pad = None;
        self.following = None;
        self.silence = 0.;
    }

    fn reset(&mut self) -> Action {
        self.clock_primed = false;
        self.listener = None;
        self.stream = None;
        self.rest_phrase();
        Action::Clear
    }

    fn clock(&mut self, sample: ClockSample, manual: bool) -> Action {
        let ClockSample {
            edge,
            beat,
            observed,
        } = sample;
        if !(1..=4).contains(&beat) {
            return self.reset();
        }
        // The calibrated desk clock owns the crossing. A nudge, source change
        // or skipped beat can wrap phase too; never infer a second edge here.
        let primed = std::mem::replace(&mut self.clock_primed, true);
        let idle = if primed { Action::Rest } else { Action::Clear };
        let at = match edge {
            DeskBeat::Waiting => return idle,
            DeskBeat::Discontinuity => {
                self.last_pad = None;
                return Action::Clear;
            }
            DeskBeat::Crossed(at) => at,
        };
        let Some(age) = observed.checked_duration_since(at) else {
            // An early packet cannot consume a future real crossing.
            return idle;
        };
        if self.last_edge.is_some_and(|last| at <= last) {
            return idle;
        }
        // Consume the edge even on arming, reassignment or a manual stroke.
        // Keep the timestamp across route resets so it cannot be replayed.
        self.last_edge = Some(at);
        if age > MAX_CLOCK_LATENESS {
            self.last_pad = None;
            return Action::Clear;
        }
        let settings = self.settings.sanitized();
        if !primed || manual || !(beat - 1).is_multiple_of(settings.every) {
            return idle;
        }
        self.last_pad = Some(settings.pad);
        Action::Strike(settings.pad, settings.strength)
    }

    fn onset(&mut self, hit: MusicalHit, manual: bool) -> Action {
        let settings = self.settings.sanitized();
        self.silence = 0.;
        self.following = Some(hit.band);
        // A hand-played beat advances the divider too. Never catch up on release.
        let play = self.skip == 0 && !manual;
        self.skip = if self.skip == 0 {
            settings.every - 1
        } else {
            self.skip - 1
        };
        let power = hit.power.clamp(0., 1.);
        let note = if settings.source == AutoSource::Song {
            self.phrase.note(
                hit.band,
                power,
                hit.level.clamp(0., 1.),
                settings.strength,
                play,
            )
        } else {
            // In kit mode a light hat and a kick can share a pad. Keep the
            // dynamics of the kit instead of making every hat a near-max hit.
            let weight = if hit.band == BeatBand::Drum {
                0.24 + 0.76 * power
            } else {
                0.7 + 0.3 * power
            };
            let velocity = (f32::from(settings.strength) * weight).round().max(1.) as u8;
            play.then_some((settings.pad, velocity))
        };
        if let Some((pad, velocity)) = note {
            self.last_pad = Some(pad);
            Action::Strike(pad, velocity)
        } else {
            Action::Rest
        }
    }

    fn safe_action(
        &mut self,
        action: Action,
        previous: Option<usize>,
        allowed: impl Fn(usize) -> bool,
    ) -> Action {
        let Action::Strike(pad, velocity) = action else {
            return action;
        };
        if allowed(pad) {
            return action;
        }
        if self.settings.source == AutoSource::Song {
            if let Some(safe) = self.phrase.substitute(previous, allowed) {
                self.last_pad = Some(safe);
                return Action::Strike(safe, velocity);
            }
        }
        // A pinned pad is never silently rerouted to a different effect.
        self.last_pad = None;
        Action::Rest
    }

    fn music(
        &mut self,
        dt: f32,
        raw: &AudioFeatures,
        response: BeatResponse,
        manual: bool,
    ) -> Action {
        let response = self.settings.sanitized().response(response);
        let Some(stream) = self
            .stream
            .as_mut()
            .filter(|s| s.continuous(raw, response.band))
        else {
            self.reset();
            self.stream = Some(Stream::new(raw, response.band));
            return Action::Clear;
        };
        if stream.frame == raw.frames_processed {
            if manual {
                stream.consumed = stream.frame;
            }
            stream.idle += dt;
            return Action::Rest;
        }
        stream.frame = raw.frames_processed;
        stream.idle = 0.;
        // A real stream with no onset is a rest, not a request for the old
        // energy detector or a synthetic BPM tick.
        let hit = response
            .hit(raw)
            .filter(|hit| stream.consume(hit, self.settings.source == AutoSource::Song));
        if manual {
            // Even an edge still waiting for the kick crossover belongs to
            // the player's gesture. It must not surface on the release tick.
            stream.consumed = stream.frame;
        }
        match hit {
            Some(hit) => self.onset(hit, manual),
            None => Action::Rest,
        }
    }

    fn legacy(
        &mut self,
        dt: f32,
        raw: AudioFeatures,
        response: BeatResponse,
        manual: bool,
    ) -> Action {
        let settings = self.settings.sanitized();
        if matches!(
            settings.source.band(response.band),
            BeatBand::Drum | BeatBand::Inst
        ) {
            return self.reset();
        }
        let Some(sample) = Sample::from_features(raw, settings.source) else {
            return self.reset();
        };
        let listener = match &mut self.listener {
            Some(x)
                if sample.filter == x.last.filter
                    && sample.frame >= x.last.frame
                    && x.age + dt <= 0.75 =>
            {
                x
            }
            _ => {
                self.reset();
                self.listener = Some(Listener::new(sample));
                return Action::Clear;
            }
        };
        listener.age += dt;
        if sample.frame == listener.last.frame {
            return Action::Rest;
        }
        let Some(power) = listener.update(sample, settings) else {
            return Action::Rest;
        };
        let band = match settings.source.band(response.band) {
            BeatBand::Auto if raw.low >= raw.mid.max(raw.high) => BeatBand::Low,
            BeatBand::Auto if raw.mid >= raw.high => BeatBand::Mid,
            BeatBand::Auto => BeatBand::High,
            band => band,
        };
        self.onset(
            MusicalHit {
                frame: sample.frame,
                age: 0.,
                power,
                level: sample.level,
                band,
            },
            manual,
        )
    }

    fn tick(
        &mut self,
        dt: f32,
        clock: ClockSample,
        audio: Option<AudioFeatures>,
        response: BeatResponse,
        manual: bool,
    ) -> Action {
        if !self.enabled {
            return Action::Rest;
        }
        let settings = self.settings.sanitized();
        let route = (settings.source, settings.pad, settings.every);
        if self.route.replace(route) != Some(route) {
            self.reset();
        }
        if !dt.is_finite() || dt <= 0. {
            return self.reset();
        }
        if manual {
            self.last_pad = None;
        }
        if settings.source == AutoSource::Bpm {
            return self.clock(clock, manual);
        }
        // Event snapshots have a separate freshness rule. A stalled poll
        // must still re-arm that path without replaying its current note.
        if dt > 0.18 {
            return self.reset();
        }
        let Some(raw) = audio.filter(|f| f.frames_processed > 0 && response.sensitivity > 0) else {
            return self.reset();
        };
        self.silence += dt;
        if self.silence > 1.65 {
            self.rest_phrase();
        }
        // A presentation copy has release envelopes in place of the raw
        // accents. Never use those envelopes to discover another strike.
        if raw.music.routed {
            return self.reset();
        }
        match raw.music.sample_rate {
            0 => self.legacy(dt, raw, response, manual),
            8_000..=192_000 => self.music(dt, &raw, response, manual),
            _ => self.reset(),
        }
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn stop_auto_drum(&mut self) {
        self.auto_drum.set_enabled(false);
        self.workspace.arena.drum.clear_automatic();
    }

    pub(in crate::gpui_app) fn step_auto_drum(&mut self, dt: f32, edge: DeskBeat) {
        if !self.auto_drum.enabled() {
            return;
        }
        if !self.drums_enabled()
            || self.workspace.arena.show_test_card
            || self.capture_path.is_some()
            || !matches!(
                self.workspace.arena.drum.loop_mode(),
                DrumLoopMode::Empty | DrumLoopMode::Stopped
            )
        {
            self.stop_auto_drum();
            return;
        }
        // Meter snapshots are already computed. This never opens a device,
        // wakes a bypassed pad, or substitutes the demo clock on signal loss.
        #[cfg(any(windows, target_os = "macos"))]
        let audio = if self.auto_drum.settings.source == AutoSource::Bpm
            || self.network_panel.audio.warm()
            || self.workspace.arena.beat_response.sensitivity == 0
        {
            None
        } else {
            self.network_panel.audio.features()
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let audio = None;
        let previous = self.auto_drum.active_pad();
        let beat = self.metronome_beat();
        let action = self.auto_drum.tick(
            dt,
            ClockSample {
                edge,
                beat,
                observed: Instant::now(),
            },
            audio,
            self.workspace.arena.beat_response,
            self.workspace.arena.drum.manual_active(),
        );
        let drum = &mut self.workspace.arena.drum;
        let action = self
            .auto_drum
            .safe_action(action, previous, |pad| drum.allows_automation(pad));
        match action {
            Action::Rest => {}
            Action::Clear => drum.clear_automatic(),
            Action::Strike(pad, velocity) => {
                if self.auto_drum.settings.source == AutoSource::Song {
                    // Let the last pad ring out, but cap automatic layering at
                    // two voices even with long releases and dense attacks.
                    for index in 0..DRUM_PADS.len() {
                        if Some(index) != previous && index != pad {
                            drum.automatic(index, 0);
                        }
                    }
                }
                drum.automatic(pad, velocity)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidcast_native::audio_analysis::AudioAnalyzer;

    impl AutoDrum {
        fn advance(&mut self, dt: f32, audio: Option<AudioFeatures>, manual: bool) -> Action {
            self.tick(
                dt,
                ClockSample {
                    edge: DeskBeat::Waiting,
                    beat: 1,
                    observed: Instant::now(),
                },
                audio,
                BeatResponse::default(),
                manual,
            )
        }

        fn desk(&mut self, dt: f32, edge: DeskBeat, beat: u8, manual: bool) -> Action {
            let observed = match edge {
                DeskBeat::Crossed(at) => at,
                _ => Instant::now(),
            };
            self.desk_at(dt, edge, beat, observed, manual)
        }

        fn desk_at(
            &mut self,
            dt: f32,
            edge: DeskBeat,
            beat: u8,
            observed: Instant,
            manual: bool,
        ) -> Action {
            self.tick(
                dt,
                ClockSample {
                    edge,
                    beat,
                    observed,
                },
                None,
                BeatResponse::default(),
                manual,
            )
        }
    }

    fn armed(source: AutoSource) -> AutoDrum {
        let mut auto = AutoDrum::default();
        auto.settings.source = source;
        auto.set_enabled(true);
        auto
    }

    fn sample(frame: u64, level: f32) -> AudioFeatures {
        AudioFeatures {
            low: level,
            selected_level: level,
            frames_processed: frame,
            ..Default::default()
        }
    }

    #[test]
    fn settings_cannot_arm_a_session_and_bad_ranges_stay_bounded() {
        let json =
            r#"{"source":"mids","enabled":true,"pad":42,"strength":255,"sensitivity":0,"every":0}"#;
        let raw: AutoSettings = serde_json::from_str(json).unwrap();
        let mut auto = AutoDrum {
            settings: raw.sanitized(),
            ..Default::default()
        };
        let s = auto.settings;
        assert_eq!((s.source, s.pad, s.every), (AutoSource::Mids, 0, 1));
        assert_eq!((s.strength, s.sensitivity, s.adaptive), (127, 50, true));
        assert!(!auto.enabled());
        assert_eq!(auto.advance(0.02, Some(sample(1, 1.)), false), Action::Rest);
        assert!(!serde_json::to_string(&s).unwrap().contains("enabled"));
    }

    #[test]
    fn follows_desk_edges_and_consumes_manual_beats_without_catching_up() {
        for bpm in [40., 121., 240.] {
            for every in [1, 2, 4] {
                let mut auto = armed(AutoSource::Bpm);
                auto.settings.every = every;
                auto.settings.pad = 7;
                auto.settings.strength = 63;
                let mut phase = 0.;
                let mut wraps = 0;
                let mut at = Instant::now();
                assert_eq!(auto.desk(0.01, DeskBeat::Waiting, 4, false), Action::Clear);
                for n in 1..800 {
                    let dt = [0.008, 0.017, 0.034, 0.025, 0.090][n % 5];
                    at += Duration::from_secs_f32(dt);
                    let next = phase + dt * bpm / 60.;
                    let mut edge = DeskBeat::Waiting;
                    let manual = (60..170).contains(&n);
                    let expected = if next >= 1. {
                        edge = DeskBeat::Crossed(at);
                        let due = wraps % every == 0;
                        wraps += 1;
                        if due && !manual {
                            Action::Strike(7, 63)
                        } else {
                            Action::Rest
                        }
                    } else {
                        Action::Rest
                    };
                    phase = next.fract();
                    assert_eq!(
                        auto.desk(dt, edge, (wraps + 3) % 4 + 1, manual),
                        expected,
                        "phase={phase} n={n} bpm={bpm}"
                    );
                }
                assert!(wraps > 10);
                assert!(auto.listening());
            }
        }
    }

    #[test]
    fn enabling_reassigning_and_stalled_frames_never_emit_a_backlog() {
        let mut auto = armed(AutoSource::Bpm);
        let now = Instant::now();
        let edge = |i| DeskBeat::Crossed(now + Duration::from_millis(i));
        assert_eq!(auto.desk(0.02, edge(0), 1, false), Action::Clear);
        assert_eq!(auto.desk(0.02, edge(0), 1, false), Action::Rest);
        auto.settings.pad = 2;
        assert_eq!(auto.desk(0.02, edge(500), 2, false), Action::Clear);
        assert_eq!(auto.desk(0.02, edge(500), 2, false), Action::Rest);
        assert_eq!(
            auto.desk_at(0.4, edge(1000), 3, now + Duration::from_millis(1400), false),
            Action::Clear
        );
        assert!(auto.listening());
        assert_eq!(auto.desk(0.02, DeskBeat::Waiting, 3, false), Action::Rest);
        assert_eq!(
            auto.desk(0.02, edge(1500), 4, false),
            Action::Strike(2, 100)
        );
        assert_eq!(auto.desk(0.02, edge(1500), 4, false), Action::Rest);
        assert_eq!(auto.desk(0.02, edge(1000), 3, false), Action::Rest);
        assert_eq!(auto.desk(0.02, edge(2000), 1, true), Action::Rest);
        assert_eq!(auto.desk(0.02, edge(2000), 1, false), Action::Rest);
        assert_eq!(auto.desk(0.02, edge(2500), 0, false), Action::Clear);
        assert_eq!(auto.desk(0.02, edge(3000), 5, false), Action::Clear);
        auto.set_enabled(false);
        assert_eq!(auto.desk(0.02, edge(3500), 4, false), Action::Rest);
    }

    #[test]
    fn bpm_uses_deadline_age_not_the_length_of_the_preceding_frame() {
        let mut auto = armed(AutoSource::Bpm);
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let crossed = |ms| DeskBeat::Crossed(at(ms));
        auto.desk_at(0.016, DeskBeat::Waiting, 4, at(300), false);
        // A 205 ms render stall ending just 5 ms after the deadline.
        assert_eq!(
            auto.desk_at(0.205, crossed(500), 1, at(505), false),
            Action::Strike(0, 100)
        );
        assert_eq!(
            auto.desk_at(0.01, crossed(500), 1, at(515), false),
            Action::Rest
        );
        // Conversely, a short dt cannot authorize an old packet.
        assert_eq!(
            auto.desk_at(0.01, crossed(1000), 2, at(1081), false),
            Action::Clear
        );
        assert_eq!(auto.active_pad(), None);
        assert_eq!(
            auto.desk_at(0.01, crossed(1000), 2, at(1100), false),
            Action::Rest
        );
        assert_eq!(
            auto.desk_at(0.01, crossed(1500), 3, at(1499), false),
            Action::Rest
        );
        assert_eq!(
            auto.desk_at(0.081, crossed(1500), 3, at(1580), false),
            Action::Strike(0, 100)
        );
        assert_eq!(
            auto.desk_at(0.4, DeskBeat::Discontinuity, 4, at(2000), false),
            Action::Clear
        );
        assert_eq!(
            auto.desk_at(0.2, crossed(2500), 1, at(2501), true),
            Action::Rest
        );
        assert_eq!(
            auto.desk_at(0.01, crossed(2500), 1, at(2511), false),
            Action::Rest
        );
    }

    #[test]
    fn a_clock_correction_clears_the_voice_but_not_the_next_real_crossing() {
        let mut auto = armed(AutoSource::Bpm);
        let at = Instant::now();
        auto.desk(0.01, DeskBeat::Waiting, 4, false);
        let first = DeskBeat::Crossed(at);
        assert_eq!(auto.desk(0.01, first, 1, false), Action::Strike(0, 100));
        assert_eq!(auto.active_pad(), Some(0));
        // A calibration jump that looks like a wrap is not a strike.
        assert_eq!(
            auto.desk(0.016, DeskBeat::Discontinuity, 2, false),
            Action::Clear
        );
        assert_eq!(auto.active_pad(), None);
        assert_eq!(auto.desk(0.016, first, 2, false), Action::Rest);
        // A valid crossing after a fast positive slew is authoritative,
        // even if a short polling interval would have failed a phase heuristic.
        let next = DeskBeat::Crossed(at + Duration::from_millis(240));
        assert_eq!(auto.desk(0.002, next, 3, false), Action::Strike(0, 100));
    }

    #[test]
    fn audio_never_substitutes_the_clock_or_retriggers_a_held_level() {
        let mut auto = armed(AutoSource::Audio);
        let tick = |a: &mut AutoDrum, audio| a.advance(0.02, audio, false);
        assert_eq!(tick(&mut auto, None), Action::Clear);
        assert!(!auto.listening());
        tick(&mut auto, Some(sample(1, 0.)));
        let loud = AudioFeatures {
            beat_pulse: 1.,
            ..sample(2, 0.8)
        };
        assert_eq!(tick(&mut auto, Some(loud)), Action::Strike(0, 100));
        for frame in 2..69 {
            auto.settings.sensitivity = if frame % 2 == 0 { 200 } else { 50 };
            let same = AudioFeatures {
                frames_processed: frame,
                ..loud
            };
            assert_eq!(tick(&mut auto, Some(same)), Action::Rest);
            assert_eq!(tick(&mut auto, Some(same)), Action::Rest);
        }
        assert_eq!(tick(&mut auto, None), Action::Clear);
        assert_eq!(tick(&mut auto, Some(loud)), Action::Clear);
        let changed = AudioFeatures {
            selection: BandSelection::custom(40, 120),
            ..loud
        };
        assert_eq!(tick(&mut auto, Some(changed)), Action::Clear);
        assert_eq!(tick(&mut auto, Some(sample(1, 1.))), Action::Clear);
        assert_eq!(tick(&mut auto, Some(sample(3, f32::NAN))), Action::Clear);
        assert!(!auto.listening());
    }

    #[test]
    fn sensitivity_bias_can_pick_up_a_gentle_beat_or_ignore_it() {
        let strike = |adaptive, sensitivity| {
            let mut auto = armed(AutoSource::Bass);
            auto.settings.adaptive = adaptive;
            auto.settings.sensitivity = sensitivity;
            auto.advance(0.02, Some(sample(1, 0.)), false);
            auto.advance(0.02, Some(sample(2, 0.04)), false)
        };
        assert_eq!(strike(true, 100), Action::Strike(0, 100));
        assert_eq!(strike(false, 100), Action::Rest);
        assert_eq!(strike(false, 200), Action::Strike(0, 100));
    }

    #[test]
    fn legacy_band_meter_rejects_unrelated_tones_at_each_frequency() {
        let mut analyzer = AudioAnalyzer::new(48000, 1);
        let mut players = [
            AutoSource::Bass,
            AutoSource::Mids,
            AutoSource::Treble,
            AutoSource::Audio,
        ]
        .map(armed);
        for (idx, hz) in [80., 800., 5800.].into_iter().enumerate() {
            let mut hits = [0; 4];
            for tick in 0..150 {
                let mut pcm = [0.; 800];
                if (4..9).contains(&(tick % 30)) {
                    for (i, x) in pcm.iter_mut().enumerate() {
                        let j = ((tick % 30 - 4) * 800 + i) as f32;
                        let envelope = (j.min(3999. - j) / 240.).clamp(0., 1.);
                        *x = 0.66 * envelope * (std::f32::consts::TAU * hz * j / 48000.).sin();
                    }
                }
                let mut source = analyzer.process_mono(&pcm);
                source.music = Default::default();
                for (player, count) in players.iter_mut().zip(&mut hits) {
                    if matches!(
                        player.advance(1. / 60., Some(source), false),
                        Action::Strike(..)
                    ) {
                        *count += 1;
                    }
                }
            }
            let mut wanted = [0, 0, 0, 5];
            wanted[idx] = 5;
            assert_eq!(hits, wanted, "{hz} Hz");
        }
    }

    #[test]
    fn legacy_auto_band_hears_a_soft_kick_beneath_sustained_mids() {
        let mut auto = armed(AutoSource::Audio);
        auto.settings.every = 2;
        let mut a = AudioAnalyzer::new(48_000, 1);
        let mut frames = Vec::new();
        for frame in 0..150 {
            let mut block = [0.; 800];
            for (i, x) in block.iter_mut().enumerate() {
                let time = (frame * 800 + i) as f32 / 48_000.;
                *x = 0.3 * (std::f32::consts::TAU * 300. * time).sin();
                if (10..15).contains(&(frame % 30)) {
                    *x += 0.15 * (std::f32::consts::TAU * 80. * time).sin();
                }
            }
            let mut audio = a.process_mono(&block);
            audio.music = Default::default();
            if matches!(
                auto.advance(1. / 60., Some(audio), false),
                Action::Strike(..)
            ) {
                frames.push(frame);
            }
        }
        assert_eq!(frames.len(), 3, "{frames:?}");
        for (frame, expected) in frames.into_iter().zip([10, 70, 130]) {
            assert!((expected..=expected + 2).contains(&frame));
        }
    }

    #[test]
    fn duplicate_meter_reads_and_filter_changes_do_not_replay_events() {
        let mut auto = armed(AutoSource::Audio);
        auto.advance(0.02, Some(sample(1, 0.)), false);
        let rising = sample(8192, 0.5);
        assert_eq!(auto.advance(0.02, Some(rising), true), Action::Rest);
        for _ in 0..16 {
            assert_eq!(auto.advance(0.02, Some(rising), false), Action::Rest);
        }
        let filter = BandSelection::custom(60, 130);
        let mut meter = AudioFeatures {
            selection: filter,
            beat_pulse: 1.,
            selected_level: 0.9,
            ..sample(8500, 0.01)
        };
        assert_eq!(auto.advance(0.02, Some(meter), false), Action::Clear);
        meter.frames_processed += 100;
        meter.selected_level = 0.;
        meter.beat_pulse = 0.;
        assert_eq!(auto.advance(0.02, Some(meter), false), Action::Rest);
        meter.frames_processed += 100;
        meter.selected_level = 0.7;
        meter.beat_pulse = 1.;
        assert_eq!(
            auto.advance(0.02, Some(meter), false),
            Action::Strike(0, 100)
        );
    }

    fn event(frame: u64, band: BeatBand) -> MusicalHit {
        MusicalHit {
            frame,
            age: 0.01,
            power: 0.88,
            level: 0.68,
            band,
        }
    }

    #[test]
    fn no_clock_or_armed_pad_on_a_silent_song() {
        let mut auto = armed(AutoSource::default());
        assert_eq!(auto.settings.source, AutoSource::Song);
        for n in 0..240 {
            let edge = if n % 20 == 0 {
                DeskBeat::Crossed(Instant::now())
            } else {
                DeskBeat::Waiting
            };
            assert_eq!(auto.desk(0.025, edge, 1, false), Action::Clear);
            assert!(!auto.listening());
            assert_eq!(auto.active_pad(), None);
            assert_eq!(auto.following(), None);
        }
        let bpm: AutoSettings =
            serde_json::from_str(r#"{"pad":3,"source":"bpm","every":4}"#).unwrap();
        assert_eq!((bpm.source, bpm.pad, bpm.every), (AutoSource::Bpm, 3, 4));
    }

    #[test]
    fn song_uses_pcm_time_for_duplicates_old_hits_and_dense_rolls() {
        let mut raw = sample(48_000, 0.45);
        raw.music.sample_rate = 48_000;
        let mut stream = Stream::new(&raw, BeatBand::Auto);
        let kick = |frame| event(frame, BeatBand::Kick);
        assert!(!stream.consume(&kick(48_000), true)); // before arming
        stream.frame = 49_600;
        assert!(stream.consume(&kick(48_930), true));
        assert!(!stream.consume(&kick(48_930), true)); // held pulse
        assert!(!stream.consume(&event(48_925, BeatBand::Vocal), true));
        stream.frame = 53_000;
        assert!(!stream.consume(&event(52_900, BeatBand::Bass), true));
        stream.frame = 61_400;
        assert!(stream.consume(&kick(61_000), true)); // 240 BPM still passes
        stream.frame = 81_600;
        assert!(!stream.consume(&kick(72_000), true)); // missed while stalled
        assert!(!stream.consume(
            &MusicalHit {
                age: 0.4,
                ..kick(81_400)
            },
            true
        ));
        assert!(!stream.consume(&kick(81_400), true));
        assert!(!stream.consume(
            &MusicalHit {
                power: f32::NAN,
                ..kick(81_550)
            },
            true
        ));
        assert!(!stream.continuous(&raw, BeatBand::Auto)); // stream restart
        raw.frames_processed = 81_900;
        assert!(stream.continuous(&raw, BeatBand::Auto));
        assert!(!stream.continuous(&raw, BeatBand::Kick));
        raw.music.sample_rate = 44_100;
        assert!(!stream.continuous(&raw, BeatBand::Auto));
    }

    #[test]
    fn default_player_delegates_bands_to_auto_and_yields_to_the_player() {
        let mut auto = armed(AutoSource::Song);
        auto.settings.every = 2;
        let f8 = BeatResponse {
            band: BeatBand::Vocal,
            ..Default::default()
        };
        assert_eq!(auto.settings.response(f8).band, BeatBand::Auto);
        for (index, manual) in [false, false, true, false, false, false, false]
            .into_iter()
            .enumerate()
        {
            let band = if index < 4 {
                BeatBand::Kick
            } else if index < 6 {
                BeatBand::Vocal
            } else {
                BeatBand::Bass
            };
            let note = auto.onset(event(index as u64, band), manual);
            assert_eq!(auto.following(), Some(band));
            if let Action::Strike(pad, velocity) = note {
                assert!(index % 2 == 0 && !manual);
                assert!((1..=100).contains(&velocity));
                assert_eq!(auto.active_pad(), Some(pad));
                assert_eq!(pad == 0, index == 0);
            } else {
                assert!(index % 2 != 0 || manual);
            }
        }
        auto.set_enabled(false);
        assert_eq!(auto.active_pad(), None);
        assert_eq!(auto.following(), None);
        for source in [AutoSource::Kick, AutoSource::Audio, AutoSource::Bass] {
            let mut fixed = armed(source);
            fixed.settings.pad = 7;
            let band = fixed.settings.response(f8).band;
            assert_eq!(
                band,
                match source {
                    AutoSource::Kick => BeatBand::Kick,
                    AutoSource::Audio => BeatBand::Vocal,
                    _ => BeatBand::Bass,
                }
            );
            assert!(matches!(
                fixed.onset(event(8000, band), false),
                Action::Strike(7, _)
            ));
        }
    }

    #[test]
    fn clock_divisions_start_on_calibrated_beat_one_not_the_next_wrap() {
        let mut auto = armed(AutoSource::Bpm);
        auto.settings.every = 4;
        let at = Instant::now();
        let edge = |i| DeskBeat::Crossed(at + Duration::from_millis(i));
        assert_eq!(auto.desk(0.02, DeskBeat::Waiting, 2, false), Action::Clear);
        assert_eq!(auto.desk(0.02, edge(500), 3, false), Action::Rest);
        assert_eq!(auto.desk(0.02, edge(1000), 4, false), Action::Rest);
        assert_eq!(
            auto.desk(0.02, edge(1500), 1, false),
            Action::Strike(0, 100)
        );
        // Re-labelling the current beat is not a second downbeat.
        assert_eq!(auto.desk(0.02, DeskBeat::Waiting, 1, false), Action::Rest);
        assert_eq!(auto.desk(0.02, edge(1500), 1, false), Action::Rest);
    }

    #[test]
    fn live_song_uses_the_pcm_onsets_not_repaints_or_bpm() {
        for (sample_rate, bpm, block, gain) in [
            (44_100, 74, 441, 0.15f32),
            (48_000, 128, 800, 0.7),
            (48_000, 174, 512, 0.3),
            (96_000, 145, 2048, 0.55),
        ] {
            let mut source = AudioAnalyzer::new(sample_rate, 1);
            let mut automatic = armed(AutoSource::Song);
            let mut seen = Vec::new();
            let mut pcm = vec![0.0; block as usize];
            let period = sample_rate * 60 / bpm;
            let lead_in = sample_rate / 3;
            let dt = block as f32 / sample_rate as f32;
            // A synthesised test transient: short pitch drop with a decaying tail.
            for start in (0..lead_in + 12 * period + sample_rate / 2).step_by(block as usize) {
                for (i, x) in pcm.iter_mut().enumerate() {
                    let at = start + i as u32;
                    *x = 0.;
                    if at >= lead_in && at < lead_in + 12 * period {
                        let t = ((at - lead_in) % period) as f32 / sample_rate as f32;
                        let phase = 53. * t + 1.9 * (1. - (-45. * t).exp());
                        *x = gain * (std::f32::consts::TAU * phase).sin() * (-23. * t).exp();
                    }
                }
                let raw = source.process_mono(&pcm);
                assert!(raw.music.sample_rate > 0);
                if let Action::Strike(pad, velocity) = automatic.advance(dt, Some(raw), false) {
                    assert!((1..=100).contains(&velocity));
                    seen.push((start, pad, automatic.following()));
                }
                assert_eq!(automatic.advance(0.002, Some(raw), false), Action::Rest);
            }
            assert!(
                (10..=12).contains(&seen.len()),
                "{sample_rate} {bpm}: {seen:?}"
            );
            assert!(seen.iter().any(|(_, pad, _)| *pad != 0), "{seen:?}");
            // Match the attack against the block's end (when it becomes visible).
            for (at, _, _) in &seen {
                let elapsed = *at + block - lead_in;
                assert!(
                    elapsed < 12 * period && elapsed % period < sample_rate / 16,
                    "{seen:?}"
                );
            }
            assert!(
                seen.iter()
                    .filter(|(_, _, b)| *b == Some(BeatBand::Kick))
                    .count()
                    >= 10
            );
        }
    }

    #[test]
    fn a_new_vocal_or_bass_event_can_take_over_when_the_kick_stops() {
        use voidcast_native::audio_analysis::MusicFrame;
        let mut auto = armed(AutoSource::Song);
        let mut raw = sample(1_000, 0.);
        raw.music.sample_rate = 48_000;
        assert_eq!(auto.advance(0.02, Some(raw), false), Action::Clear);
        for (lane, band) in [
            (MusicFrame::KICK, BeatBand::Kick),
            (MusicFrame::VOCAL, BeatBand::Vocal),
            (MusicFrame::BASS, BeatBand::Bass),
        ] {
            raw.frames_processed += 24_000;
            let mut strike = |index: usize| {
                raw.music.events[index] = raw.frames_processed - 1_200;
                raw.music.accents[index] = 0.85;
                raw.music.attacks[index] = 0.55;
                raw.music.peaks[index] = 0.6;
            };
            if lane == MusicFrame::KICK {
                strike(MusicFrame::VOCAL);
            }
            strike(lane);
            assert!(matches!(
                auto.advance(0.02, Some(raw), false),
                Action::Strike(..)
            ));
            assert_eq!(auto.following(), Some(band));
            raw.frames_processed += 800;
            assert_eq!(auto.advance(0.02, Some(raw), false), Action::Rest);
        }
        assert_eq!(auto.advance(0.02, None, false), Action::Clear);
        assert_eq!(auto.active_pad(), None);
        assert_eq!(auto.following(), None);
        assert_eq!(auto.advance(0.02, Some(raw), false), Action::Clear);
        raw.frames_processed += 800;
        assert_eq!(auto.advance(0.02, Some(raw), false), Action::Rest);
    }

    #[test]
    fn invalid_or_already_routed_music_cannot_supply_a_second_strike() {
        let mut auto = armed(AutoSource::Song);
        let mut raw = sample(48_000, 0.45);
        raw.music.sample_rate = 48_000;
        assert_eq!(auto.advance(0.01, Some(raw), false), Action::Clear);
        assert!(auto.listening());
        raw.music.routed = true;
        raw.frames_processed += 2_400;
        assert_eq!(auto.advance(0.01, Some(raw), false), Action::Clear);
        assert!(!auto.listening());
        raw.music.routed = false;
        raw.music.sample_rate = 1;
        assert_eq!(auto.advance(0.01, Some(raw), false), Action::Clear);
        assert!(!auto.listening());
    }

    #[test]
    fn grouped_pad_sources_need_a_matching_native_event() {
        use voidcast_native::audio_analysis::MusicFrame as M;
        for (source, band, lane, wrong) in [
            (AutoSource::Drum, BeatBand::Drum, M::DRUM, M::INST),
            (AutoSource::Inst, BeatBand::Inst, M::INST, M::DRUM),
        ] {
            let mut auto = armed(source);
            auto.settings.pad = 7;
            let mut raw = sample(48_000, 1.);
            assert_eq!(auto.advance(0.02, Some(raw), false), Action::Clear);
            raw.music.sample_rate = 48_000;
            assert_eq!(auto.advance(0.02, Some(raw), false), Action::Clear);
            for index in [wrong, lane] {
                raw.frames_processed += 8_000;
                raw.music.events[index] = raw.frames_processed - 800;
                raw.music.accents[index] = 0.8;
                raw.music.peaks[index] = 0.25;
                raw.music.attacks[index] = 0.25;
                let action = auto.advance(0.02, Some(raw), false);
                assert_eq!(matches!(action, Action::Strike(7, _)), index == lane);
                raw.frames_processed += 240;
                assert_eq!(auto.advance(0.005, Some(raw), false), Action::Rest);
            }
            assert_eq!(auto.following(), Some(band));
        }
    }

    #[test]
    fn a_waiting_vocal_cannot_replay_after_releasing_a_manual_key() {
        use voidcast_native::audio_analysis::MusicFrame as M;
        let mut auto = armed(AutoSource::Song);
        let mut raw = sample(48_000, 0.);
        raw.music.sample_rate = 48_000;
        assert_eq!(auto.advance(0.02, Some(raw), false), Action::Clear);
        raw.frames_processed += 1_200;
        raw.music.events[M::VOCAL] = raw.frames_processed - 200;
        raw.music.accents[M::VOCAL] = 0.8;
        raw.music.attacks[M::VOCAL] = 0.4;
        raw.music.peaks[M::VOCAL] = 0.4;
        // A second render can see the same packet and a different key state.
        for manual in [false, true] {
            assert_eq!(auto.advance(0.01, Some(raw), manual), Action::Rest);
        }
        raw.frames_processed += 1_200;
        assert_eq!(auto.advance(0.025, Some(raw), false), Action::Rest);
        raw.frames_processed += 24_000;
        raw.music.events[M::VOCAL] = raw.frames_processed - 1_200;
        assert!(matches!(
            auto.advance(0.025, Some(raw), false),
            Action::Strike(..)
        ));
    }

    #[test]
    fn only_explicit_kit_follows_fast_rolls_and_kick_can_recover_from_a_fill() {
        let mut raw = sample(48_000, 0.);
        raw.music.sample_rate = 48_000;
        let mut kit = Stream::new(&raw, BeatBand::Drum);
        let mut song = Stream::new(&raw, BeatBand::Auto);
        for frame in [54_000, 60_000] {
            kit.frame = frame + 500;
            song.frame = kit.frame;
            let roll = event(frame, BeatBand::Drum);
            assert!(kit.consume(&roll, false));
            assert_eq!(song.consume(&roll, true), frame == 54_000);
        }
        song.frame = 62_000;
        assert!(song.consume(&event(61_500, BeatBand::Kick), true));
        song.frame = 68_000;
        assert!(!song.consume(&event(67_500, BeatBand::Kick), true));

        let mut auto = armed(AutoSource::Drum);
        let mut strike = |power| match auto.onset(
            MusicalHit {
                power,
                ..event(50, BeatBand::Drum)
            },
            false,
        ) {
            Action::Strike(_, velocity) => velocity,
            _ => panic!("expected an explicit kit hit"),
        };
        assert!(strike(0.2) * 2 < strike(0.95));
    }

    #[test]
    fn automation_avoids_manual_only_bindings_without_reassigning_a_pinned_pad() {
        let mut song = armed(AutoSource::Song);
        let hit = song.onset(event(50, BeatBand::Kick), false);
        assert!(matches!(hit, Action::Strike(0, _)));
        let chosen = song.safe_action(hit, Some(6), |pad| pad != 0);
        assert!(matches!(chosen, Action::Strike(3 | 7, _)));
        assert_ne!(song.active_pad(), Some(0));
        assert_eq!(song.safe_action(hit, None, |_| false), Action::Rest);
        assert_eq!(song.active_pad(), None);
        for source in [AutoSource::Bpm, AutoSource::Drum, AutoSource::Audio] {
            let mut fixed = armed(source);
            assert_eq!(fixed.safe_action(hit, None, |pad| pad != 0), Action::Rest);
            assert_eq!(fixed.active_pad(), None);
        }
    }
}
