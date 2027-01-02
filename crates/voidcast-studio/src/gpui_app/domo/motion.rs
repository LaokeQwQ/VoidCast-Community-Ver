//! Domo lives exclusively in Studio's operator view. Its inputs are scalar
//! snapshots, not handles to the workspace, audio devices or output pipeline.
use std::{f32::consts::TAU, time::Instant};
#[path = "motion/director.rs"]
mod director;
#[path = "motion/idle.rs"]
mod idle;
pub(super) use director::{Expression, Reaction};

/// A single accepted audio event. The gap and age come from the capture
/// clock, not the portrait refresh rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Accent {
    pub power: f32,
    pub age: f32,
    pub interval: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Feed {
    Clock(f32),
    // Level-only adapters and old project fixtures.
    Live { level: f32, hit: f32 },
    Music { level: f32, accent: Option<Accent> },
    Waiting,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Face {
    pub reaction: Reaction,
    pub time: f32,
    pub pulse: f32,
    pub energy: f32,
    pub lift: f32,
    pub squash: f32,
    pub look: [f32; 2],
    pub blink: [f32; 2],
    pub smile: f32,
    pub focus: f32,
    pub surprise: f32,
    pub tilt: f32,
    pub resting: f32,
    pub hand: f32,
    pub wave: f32,
    pub nod: f32,
    pub launch: f32,
}

#[derive(Default)]
pub(super) struct Motion {
    pub face: Face,
    director: director::Director,
    time: f32,
    phase: Option<f32>,
    prime_live: bool,
    last_level: f32,
    last_hit: f32,
    level_floor: f32,
    attack_peak: Option<f32>,
    impulse: f32,
    rms: f32,
    // Deliberately separate musical accents, sustained energy and attention.
    // Expressions last a phrase; a kick must not toggle between two emoji.
    quiet: f32,
    idle: idle::Idle,
    refractory: f32,
    pleased: f32,
    touch: f32,
    hand_raise: f32,
    rhythm: f32,
    flight: Flight,
    since_beat: Option<f32>,
    thanks: f32,
    phrase: f32,
}

#[derive(Default)]
struct Flight {
    elapsed: f32,
    duration: f32,
    strength: f32,
    landing: Landing,
}

// An accent can arrive before the last jump has finished. Close the
// remaining arc from the current pose; never teleport to the floor or
// stack a queue of old beats behind the music.
#[derive(Default)]
struct Landing {
    height: f32,
    stretch: f32,
    force: f32,
}

impl Flight {
    const PRELOAD: f32 = 0.037;

    fn begin(&mut self, interval: f32, strength: f32, live: bool, face: &Face) {
        self.landing = if self.duration > 0. && self.elapsed < self.duration + 0.095 {
            Landing {
                height: face.lift,
                stretch: face.launch,
                force: self.strength,
            }
        } else {
            Landing::default()
        };
        self.strength = 0.5 + 0.5 * strength;
        // A clock can sustain a long arc. Live accents need room for
        // syncopation, even when the previous note was held for a full beat.
        let limit = if live { 0.27 } else { 0.50 };
        self.duration = (interval - 0.151).clamp(0.15, limit);
        self.elapsed = 0.;
    }

    fn sample(&mut self, dt: f32) -> (f32, f32, f32) {
        if self.duration == 0. {
            return (0., 0., 0.);
        }
        let contact = self.duration + Self::PRELOAD;
        let before_contact = self.elapsed < contact;
        self.elapsed += dt;
        let old = &mut self.landing;
        if old.height > 0. {
            let progress = unit(self.elapsed / (0.018 + 0.033 * old.height));
            let remaining = 1. - progress * progress;
            let pose = (
                old.height * remaining,
                old.force * ease(2. * progress - 1.),
                old.stretch * remaining,
            );
            if progress >= 1. {
                old.height = 0.;
                self.elapsed = 0.;
            }
            return pose;
        }
        // A delayed update may step over the entire compression. Give the
        // landing one pose instead of appearing to hover above the floor.
        if before_contact {
            self.elapsed = self.elapsed.min(contact + 0.041);
        }
        let t = unit((self.elapsed - Self::PRELOAD) / self.duration);
        let lift = 4. * t * (1. - t);
        let launched = (1. - lift) * ease(t * 8.) * ease((1. - t) * 9.);
        let landing = self.elapsed - contact;
        let compression = if landing < -0.014 {
            0.42 * ease(1. - (self.elapsed - 0.023).abs() / 0.031)
        } else {
            // Keep the contact visible at the portrait's 30 Hz paint rate.
            ease((landing + 0.014) / 0.034) * ease((0.13 - landing) / 0.08)
        };
        if landing > 0.13 {
            self.duration = 0.;
        }
        // Blend a close accent into the prior landing rather than
        // popping back to a round shape before take-off.
        let replant = self.landing.force * ease((0.055 - self.elapsed) / 0.034);
        (
            lift * self.strength,
            (compression * self.strength).max(replant),
            launched,
        )
    }
}

fn smooth(value: &mut f32, target: f32, dt: f32, tau: f32) {
    *value += (target - *value) * (1. - (-dt / tau).exp());
}

fn unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0., 1.)
    } else {
        0.
    }
}

fn ease(v: f32) -> f32 {
    let t = unit(v);
    t * t * (3. - 2. * t)
}

fn blink(time: f32) -> f32 {
    ease((0.096 - time.abs()) * 14.)
}

#[derive(Default, Clone, Copy)]
pub(super) struct Style {
    pub bounce: bool,
    pub still: bool,
    pub gain: f32,
}

impl Motion {
    pub fn vary(&mut self, session_index: u32) {
        self.director.vary(session_index);
    }

    pub fn activity(&mut self) {
        self.idle.activity();
    }

    pub fn observe_pads(&mut self, strikes: u8, playing: bool) {
        if strikes > 0 || playing {
            self.activity();
        }
        if strikes > 0 {
            self.quiet = 0.;
        }
        self.director.observe_pads(strikes, playing);
    }

    pub fn tempo_found(&mut self) {
        self.quiet = 0.;
        self.director.tempo_found();
    }

    // Operator preference only. Changing it must never change the detector,
    // sensitivity, clock, or the motion on a live beat.
    pub fn set_interaction_rate(&mut self, rate: u8) {
        self.director.set_rate(rate);
    }

    pub fn set_restrained(&mut self, value: bool) {
        self.director.restrained = value;
    }

    pub fn finale(&mut self) {
        self.cheer();
        self.director.finale();
    }

    pub fn cheer(&mut self) {
        self.pleased = 1.42;
        // Coalesce rapid taps: don't snap the thumb out or restart a nod.
        if self.thanks <= 0. || self.touch > 0. {
            self.thanks = 1.14;
        } else {
            self.thanks = self.thanks.max(0.55);
        }
        self.touch = 0.;
    }

    pub fn hello(&mut self) {
        if self.touch > 0. && self.thanks > 0. {
            return;
        }
        self.pleased = 1.42;
        self.thanks = 1.14;
        self.touch = 1.21;
    }

    pub fn reset_drive(&mut self) {
        self.director.reset_clock();
        self.phase = None;
        self.prime_live = true;
        self.impulse = 0.;
        self.refractory = 0.;
        self.flight = Flight::default();
        self.since_beat = None;
        self.rms = 0.;
        self.phrase = 0.;
        self.rhythm = 0.;
    }

    pub fn advance(&mut self, dt: f32, feed: Feed, style: Style) {
        self.advance_at(dt, feed, style, Instant::now());
    }

    fn advance_at(&mut self, dt: f32, feed: Feed, style: Style, now: Instant) {
        // Limit animation integration after a late frame, but don't stretch
        // the onset lockout to compensate for time the UI actually lost.
        let elapsed = unit(dt);
        let dt = elapsed.min(0.1);
        // All breathing and gaze frequencies are multiples of 0.01 rad/s.
        // Wrap on a common period so long sets never restart the silhouette.
        self.time = (self.time + dt) % (TAU * 100.);
        self.touch = (self.touch - dt).max(0.);
        self.pleased = (self.pleased - dt).max(0.);
        self.thanks = (self.thanks - dt).max(0.);
        if let Some(age) = &mut self.since_beat {
            *age = (*age + elapsed).min(3.);
        }
        self.refractory = (self.refractory - elapsed).max(0.);
        let music = matches!(feed, Feed::Music { .. });
        let mut audio_accent = None;
        let (strength, loudness, fired) = match feed {
            Feed::Clock(phase) => {
                self.prime_live = true;
                let phase = unit(phase);
                let crossing = self.phase.is_some_and(|last| last > phase + 0.36);
                self.phase = Some(phase);
                // Do not imply real audio was detected when only the clock runs.
                (unit(0.67 * style.gain), 0.27, crossing)
            }
            Feed::Music { level, accent } => {
                self.phase = None;
                self.prime_live = true;
                audio_accent = accent;
                // F8 has already measured and gated the strike. Do not put
                // another RMS threshold on a quiet but distinct kick, or
                // turn a gain / meter change into a kick on a held note.
                let strength = accent.map_or(0., |beat| {
                    unit((0.52 + 0.48 * unit(beat.power).sqrt()) * style.gain)
                });
                (strength, unit(level), accent.is_some())
            }
            Feed::Live { level, hit } => {
                self.phase = None;
                let gain = if style.gain.is_finite() {
                    style.gain.clamp(0.2, 2.)
                } else {
                    1.
                };
                let level = unit(level);
                let hit = unit(hit);
                // A resumed stream or newly selected band may start halfway
                // through a sustained note. The first meter is not an onset.
                if self.prime_live {
                    self.last_level = level;
                    self.last_hit = hit;
                    self.level_floor = level;
                    self.attack_peak = None;
                    self.prime_live = false;
                }
                // Keep detector history in input units. Moving sensitivity
                // scales the change in sound, never the change in the knob.
                // Accumulate a short rise across meter snapshots. Comparing
                // adjacent frames misses the same kick at high refresh rates,
                // especially near the meter's soft knee. Follow dips immediately.
                let attack = (level - self.level_floor) * gain;
                let threshold = 0.075 - 0.034 * self.level_floor * self.level_floor;
                // One continuous swell is one gesture. Rearm after a dip or
                // a settled plateau, without gating a separate onset signal.
                if let Some(peak) = self.attack_peak {
                    let settled = self.refractory == 0.
                        && level <= self.last_level
                        && level - self.level_floor < 0.009;
                    self.attack_peak = (level > peak - 0.02 && !settled).then_some(peak.max(level));
                }
                let kick = (hit - self.last_hit) * gain > 0.07 && hit * gain > 0.16
                    || (self.attack_peak.is_none()
                        && level > self.last_level
                        && attack > threshold);
                if kick {
                    self.attack_peak = Some(level);
                }
                self.last_level = level;
                self.last_hit = hit;
                if level < self.level_floor || kick {
                    self.level_floor = level;
                } else {
                    smooth(&mut self.level_floor, level, dt, 0.068);
                }
                let level = unit(level * gain);
                let hit = unit(hit * gain);
                (
                    (0.70 * level + 0.67 * hit + 0.72 * attack).clamp(0., 1.),
                    level,
                    kick,
                )
            }
            Feed::Waiting => {
                self.phase = None;
                self.prime_live = true;
                (0., 0., false)
            }
        };

        // Real accents are already spaced in audio frames. A delayed UI
        // tick must not eat the following beat by arming a second lockout.
        let impact = fired && (music || self.refractory == 0.);
        // A meter hovering just above the noise floor mustn't wake a sleeping
        // face over and over. A genuine onset, including a separate transient
        // on a quiet selected band, always counts as activity.
        let floor = if self.quiet >= 1.6 || self.idle.napping() {
            0.024
        } else {
            0.012
        };
        if loudness < floor && !impact {
            self.quiet = (self.quiet + dt).min(12.);
        } else {
            self.quiet = 0.;
        }
        if impact {
            self.refractory = 0.165;
            self.impulse = strength;
            self.rhythm += (1. - self.rhythm) * 0.32;
            // Silence before the first attack (or across a long gap) is
            // not a tempo estimate. Start short enough for the fastest BPM.
            let limit = if matches!(feed, Feed::Clock(_)) {
                1.55
            } else {
                0.91
            };
            let prior = self
                .since_beat
                .replace(audio_accent.map_or(0., |beat| beat.age));
            let interval = match audio_accent {
                Some(beat) => beat.interval,
                None => prior,
            }
            .filter(|&s| s < limit)
            .unwrap_or(0.30);
            self.director.accent(interval);
            if style.bounce && !style.still {
                self.flight.begin(
                    interval,
                    strength,
                    !matches!(feed, Feed::Clock(_)),
                    &self.face,
                );
            }
        }
        // On a slow frame, most of dt preceded the hit. Advance a fresh
        // gesture only by its own age, keeping the first pose visible.
        let attack_age = audio_accent.map_or(dt, |beat| beat.age.min(0.06));
        let tail = if music { 0.095 } else { 0.153 };
        self.impulse *= (-attack_age / tail).exp();
        self.rhythm *= (-dt / 1.35).exp();
        smooth(&mut self.rms, loudness, dt, 0.32);
        if !style.bounce || style.still || matches!(feed, Feed::Waiting) {
            self.flight = Flight::default();
        }
        if style.still {
            self.idle = idle::Idle::default();
            self.director.reset();
            self.face = Face::default();
            self.touch = 0.;
            self.thanks = 0.;
            self.pleased = 0.;
            self.hand_raise = 0.;
            return;
        }
        let pulse = if music {
            // Keep headroom above a loud sustained bed. Motion size is a
            // visual preference, never another input sensitivity.
            unit(unit(0.18 * loudness * style.gain) + self.impulse)
        } else if matches!(feed, Feed::Live { .. }) {
            (0.56 * loudness + self.impulse * 0.95).min(1.)
        } else {
            self.impulse
        };
        smooth(
            &mut self.phrase,
            0.66 * self.rhythm + 0.34 * self.rms,
            dt,
            0.54,
        );
        // The eyes follow a whole passage, not each crest in the meter.
        // The body still expands and lands on the unsmoothed accents.
        let mood = self.director.mood();
        let t = self.time;
        let nearest = t % 12.5;
        let closing = blink(nearest - 3.1)
            .max(blink(nearest - 8.72))
            .max(0.84 * blink(nearest - 9.01));
        let idle = self.idle.sample(
            now,
            self.director.restrained || self.quiet == 0. || self.thanks > 0. || self.touch > 0.,
        );
        // A short break or a quiet frequency lane is not a sleepy face.
        let resting = if idle == Some(Expression::Sleep) {
            1.
        } else {
            0.
        };
        let touched = ease(self.touch * 3.);
        let curious = ease((self.touch - 0.91) * 7.);
        // Lower a waving hand before showing the thumb. A tap while waving
        // must not swap a fully visible silhouette in a single frame.
        let was_waving = self.face.wave >= 0.;
        let changing = self.hand_raise > 0. && was_waving != (self.touch > 0.);
        let waving = if changing {
            was_waving
        } else {
            self.touch > 0.
        };
        let speed = if changing {
            -10.
        } else if self.thanks > 0.23 {
            5.8
        } else {
            -4.6
        };
        self.hand_raise = unit(self.hand_raise + dt * speed);
        let hand = ease(self.hand_raise);
        let nod = if waving {
            0.
        } else {
            ease((0.189 - (self.thanks - 0.75).abs()) / 0.175)
        };
        let tilt = (0.053 * (t * 1.15).sin() + 0.03 * (t * 2.4).sin()) * (1. - resting)
            - 0.116 * hand
            + 0.05 * nod;
        let gaze = (t * 1.12).sin() * 0.045 + (t * 0.54).sin() * 0.038;
        let playful = ease((0.05 - (t * 0.49).cos()) * 1.1) * mood * (1. - resting);
        let smile = playful.max(ease(self.pleased * 2.6)) * (1. - curious);
        let focus = (1. - smile) * ease(self.rms * 2.25) * (1. - resting);
        let surprise = curious
            .max(ease((self.impulse - 0.62) * 4.) * (1. - smile) * ease(1. - self.phrase * 5.));

        let face = &mut self.face;
        face.reaction = self.director.step(
            dt,
            director::Signals {
                // The director still sees a passage, not a new gesture for
                // each drum. Interaction rate is independent of body motion.
                input: match feed {
                    Feed::Music { level, .. } => Feed::Live { level, hit: 0. },
                    other => other,
                },
                idle,
                quiet: self.quiet,
                intensity: self.phrase,
                greeting: self.thanks > 0. || self.touch > 0. || hand > 0.,
                since: if impact { Some(0.) } else { self.since_beat },
            },
        );
        face.time = t;
        let flight_step = if audio_accent.is_some() {
            // Show the push-off immediately; compensate capture age rather
            // than waiting for a second 30 Hz portrait paint to start.
            0.026 + attack_age
        } else {
            dt
        };
        (face.lift, face.squash, face.launch) = self.flight.sample(flight_step);
        face.hand = hand;
        face.wave = if changing {
            face.wave
        } else if waving {
            0.5 + 0.5 * (self.touch * 16.).sin()
        } else {
            -1.
        };
        face.nod = nod;
        face.blink = [closing, closing];
        if audio_accent.is_some() {
            face.pulse = face.pulse.max(pulse);
        } else {
            let tau = match (music, pulse > face.pulse) {
                (true, true) => 0.014,
                (true, false) => 0.047,
                (false, true) => 0.028,
                (false, false) => 0.095,
            };
            smooth(&mut face.pulse, pulse, dt, tau);
        }
        smooth(&mut face.energy, self.rms, dt, 0.18);
        smooth(&mut face.smile, smile, dt, 0.151);
        smooth(&mut face.focus, focus, dt, 0.43);
        smooth(&mut face.surprise, surprise, dt, 0.09);
        smooth(&mut face.resting, resting, dt, 0.36);
        smooth(&mut face.tilt, tilt, dt, 0.14);
        smooth(&mut face.look[0], gaze + 0.075 * touched, dt, 0.14);
        smooth(
            &mut face.look[1],
            (t * 0.85).cos() * 0.042 + resting * 0.095 - 0.068 * touched + 0.22 * nod,
            dt,
            0.068,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: Style = Style {
        bounce: false,
        still: false,
        gain: 1.,
    };
    const JUMP: Style = Style {
        bounce: true,
        ..NORMAL
    };
    const SILENCE: Feed = Feed::Live { level: 0., hit: 0. };

    #[test]
    fn quick_acknowledgements_lower_the_wave_and_do_not_flicker_or_repeat_a_nod() {
        let mut m = Motion::default();
        m.hello();
        for _ in 0..18 {
            m.advance(1. / 60., Feed::Waiting, NORMAL);
        }
        assert!(m.face.wave >= 0. && m.face.hand > 0.97);
        m.cheer();
        let mut peaks = 0;
        for i in 0..84 {
            if [20, 24, 30, 35, 44].contains(&i) {
                m.cheer();
            }
            let old = m.face;
            m.advance(1. / 60., Feed::Waiting, NORMAL);
            if old.wave >= 0. && m.face.wave < 0. {
                assert!(old.hand < 0.05);
            }
            if m.face.nod > 0.8 && old.nod <= 0.8 {
                peaks += 1;
            }
            if (18..57).contains(&i) {
                assert!(m.face.hand > 0.96 && m.face.wave < 0.);
            }
        }
        assert_eq!(peaks, 1);
        assert_eq!(m.face.hand, 0.);
    }

    #[test]
    fn changing_sensitivity_on_a_held_note_is_not_an_attack() {
        let mut m = Motion::default();
        let held = Feed::Live {
            level: 0.4,
            hit: 0.3,
        };
        for _ in 0..40 {
            m.advance(0.05, held, NORMAL);
        }
        for gain in [1.25, 0.25, 2.] {
            m.advance(0.05, held, Style { gain, ..JUMP });
            assert_eq!(m.refractory, 0.);
            assert_eq!(m.flight.duration, 0.);
        }
        // A real, quiet change is detectable at high sensitivity.
        m.advance(
            0.05,
            Feed::Live {
                level: 0.45,
                hit: 0.3,
            },
            Style { gain: 2., ..JUMP },
        );
        assert!(m.face.lift > 0.);
    }

    #[test]
    fn resumed_stream_and_switched_band_establish_a_baseline_before_jumping() {
        let mut m = Motion::default();
        m.advance(
            0.05,
            Feed::Live {
                level: 0.9,
                hit: 0.8,
            },
            JUMP,
        );
        assert!(m.face.lift > 0.);
        m.reset_drive();
        m.advance(0.05, Feed::Waiting, JUMP);
        for held in [
            Feed::Live {
                level: 0.6,
                hit: 0.9,
            },
            Feed::Live {
                level: 0.85,
                hit: 0.,
            },
        ] {
            m.reset_drive();
            for _ in 0..8 {
                m.advance(0.05, held, JUMP);
            }
            assert_eq!(m.impulse, 0.);
            assert_eq!(m.face.lift, 0.);
            assert_eq!(m.since_beat, None);
            // A softer accent after a dip must still lift off.
            for _ in 0..4 {
                m.advance(0.05, SILENCE, JUMP);
            }
            m.advance(
                0.05,
                Feed::Live {
                    level: 0.2,
                    hit: 0.,
                },
                JUMP,
            );
            assert!(m.face.lift > 0.);
        }
    }

    #[test]
    fn silence_is_not_the_first_interval_or_a_reason_to_miss_beat_two() {
        let mut m = Motion::default();
        let hit = Feed::Live {
            level: 0.8,
            hit: 0.,
        };
        for pause in [15, 24] {
            for _ in 0..pause {
                m.advance(0.05, SILENCE, JUMP);
            }
            m.advance(0.05, hit, JUMP);
            assert!(m.face.lift > 0. && m.flight.duration < 0.2);
            for _ in 0..9 {
                m.advance(0.05, SILENCE, JUMP);
            }
            m.advance(0.05, hit, JUMP);
            assert!(m.face.lift > 0.);
            assert!((0.24..=0.28).contains(&m.flight.duration));
        }
    }

    #[test]
    fn fastest_clock_keeps_every_wrap_at_thirty_hz_across_style_changes() {
        let mut m = Motion::default();
        let dt = 1. / 30.;
        let mut beats = 0;
        for tick in 0..=30 {
            let phase = (0.01_f32 + tick as f32 * dt * 4.).fract();
            let style = if tick < 8 {
                NORMAL
            } else {
                Style { gain: 1.25, ..JUMP }
            };
            m.advance(dt, Feed::Clock(phase), style);
            if m.flight.duration > 0. && m.flight.elapsed == dt {
                beats += 1;
            }
        }
        assert_eq!(beats, 4);
    }

    #[test]
    fn off_grid_kicks_make_distinct_hops_with_a_visible_landing() {
        // Irregular meter bursts with abrupt accelerations. Count visible
        // poses at the portrait paint cadence, not just detector events.
        let pattern = [800, 1330, 2070, 2490, 3050, 3740, 4220, 4820, 5210, 5880];
        for fps in [24, 30, 60, 90, 120] {
            for jitter in [false, true] {
                let mut m = Motion::default();
                let mut n = 0;
                let mut now = 0_f32;
                let mut last_paint = -1.;
                let mut armed = true;
                let mut last_lift = 0.;
                let mut landings = 0;
                let mut hops = 0;
                let mut tick = 0;
                let mut last_impact = None;
                while now < 7. {
                    tick += 1;
                    let dt = if jitter && tick % 21 == 11 {
                        0.078
                    } else {
                        1. / fps as f32
                    };
                    now += dt;
                    if n < pattern.len() && now * 1000. >= pattern[n] as f32 {
                        last_impact = Some(now);
                        n += 1;
                    }
                    let age = last_impact.map_or(f32::INFINITY, |t| now - t);
                    let level = if age < 0.15 {
                        0.88
                    } else {
                        0.88 * (-(age - 0.15) * 1.35).exp()
                    };
                    m.advance(dt, Feed::Live { level, hit: 0. }, JUMP);
                    let touchdown = last_lift > 0. && m.face.lift == 0.;
                    last_lift = m.face.lift;
                    if now - last_paint < 0.031 && !touchdown {
                        continue;
                    }
                    last_paint = now;
                    if armed && m.face.lift > 0.24 {
                        hops += 1;
                        armed = false;
                    } else if !armed && m.face.lift == 0. && m.face.squash > 0.31 {
                        landings += 1;
                        armed = true;
                    }
                }
                assert_eq!((hops, landings), (10, 10), "{fps} Hz, jitter={jitter}");
            }
        }
    }

    #[test]
    fn rapid_accents_plant_before_relaunch_and_disconnection_drops_the_catch() {
        let peak = Feed::Live {
            level: 0.94,
            hit: 0.,
        };
        for fps in [30, 60, 120] {
            let dt = 1. / fps as f32;
            for finish in 0..5 {
                let mut m = Motion::default();
                for i in 0..fps {
                    let hit = [0, fps * 3 / 4].contains(&i);
                    m.advance(dt, if hit { peak } else { SILENCE }, JUMP);
                }
                assert!(m.face.lift > 0.);
                m.advance(dt, peak, JUMP);
                let mut previous_lift = m.face.lift;
                let mut contact = m.face.lift == 0. && m.face.squash > 0.3;
                if finish == 4 {
                    m.advance(dt, Feed::Waiting, JUMP);
                } else if finish == 1 {
                    m.reset_drive();
                } else if finish == 2 {
                    m.advance(dt, SILENCE, NORMAL);
                } else if finish == 3 {
                    m.advance(
                        dt,
                        SILENCE,
                        Style {
                            still: true,
                            ..JUMP
                        },
                    );
                }
                let mut retriggered = false;
                for _ in 0..fps {
                    m.advance(dt, SILENCE, JUMP);
                    if m.face.lift > previous_lift + 0.01 {
                        assert!(contact, "double jump at {fps} Hz");
                        retriggered = true;
                    }
                    contact |= m.face.lift == 0. && m.face.squash > 0.3;
                    previous_lift = m.face.lift;
                }
                assert_eq!(retriggered, finish == 0, "{fps} Hz, action={finish}");
            }
        }
    }

    #[test]
    fn a_fast_rise_over_multiple_meter_updates_counts_once_not_per_frame() {
        for fps in [30, 60, 120] {
            let mut m = Motion::default();
            m.reset_drive();
            let mut beats = 0;
            let dt = 1. / fps as f32;
            for i in 0..fps * 3 {
                let phase = (i as f32 * dt) % 0.5;
                // Compressor knee: adjacent snapshots differ by less than
                // 0.075, especially on a high-refresh-rate monitor.
                let level = 0.73 + 0.113 * unit((phase - 0.1) / 0.067) * unit((0.5 - phase) / 0.23);
                let ready = m.refractory == 0.;
                m.advance(dt, Feed::Live { level, hit: 0. }, NORMAL);
                beats += usize::from(ready && m.refractory > 0.);
            }
            assert_eq!(beats, 6, "{fps} Hz");
            m.reset_drive();
            for i in 0..fps * 5 {
                let level = 0.08 + 0.11 * i as f32 * dt + 0.009 * (i as f32).sin();
                m.advance(
                    dt,
                    Feed::Live { level, hit: 0. },
                    Style { gain: 2., ..JUMP },
                );
                assert_eq!(m.refractory, 0., "slow drift at {fps} Hz");
            }
        }
    }

    #[test]
    fn one_swell_is_not_a_drum_roll_and_a_new_onset_still_wins() {
        for fps in [24, 30, 60, 90, 120] {
            for (seconds, gain) in [(1, 1.), (2, 2.)] {
                let mut m = Motion::default();
                m.reset_drive();
                let style = Style { gain, ..JUMP };
                let dt = 1. / fps as f32;
                let mut accents = 0;
                for i in 0..=fps * seconds {
                    let level = i as f32 / (fps * seconds) as f32;
                    m.advance(dt, Feed::Live { level, hit: 0. }, style);
                    accents += usize::from(m.since_beat == Some(0.));
                }
                assert!(accents <= 1, "{fps} Hz, {gain}×: {accents} accents");
                m.advance(
                    dt,
                    Feed::Live {
                        level: 1.,
                        hit: 0.8,
                    },
                    style,
                );
                assert_eq!(m.since_beat, Some(0.));
                for _ in 0..fps {
                    m.advance(
                        dt,
                        Feed::Live {
                            level: 0.89,
                            hit: 0.,
                        },
                        style,
                    );
                }
                m.advance(dt, Feed::Live { level: 1., hit: 0. }, style);
                assert_eq!(m.since_beat, Some(0.));
            }
        }
    }

    #[test]
    fn held_steps_rearm_even_when_the_meter_never_goes_quiet() {
        let mut m = Motion::default();
        for level in [0.2, 0.5, 0.8, 0.95] {
            for tick in 0..60 {
                m.advance(1. / 60., Feed::Live { level, hit: 0. }, JUMP);
                assert_eq!(m.since_beat == Some(0.), tick == 0);
            }
        }
        m.reset_drive();
        m.advance(
            1. / 60.,
            Feed::Live {
                level: 0.4,
                hit: 0.,
            },
            JUMP,
        );
        m.advance(
            1. / 60.,
            Feed::Live {
                level: 0.6,
                hit: 0.,
            },
            JUMP,
        );
        assert_eq!(m.since_beat, Some(0.));
    }

    #[test]
    fn held_blocks_do_not_retrigger_and_silence_settles() {
        let mut m = Motion::default();
        let input = Feed::Live {
            level: 0.25,
            hit: 0.85,
        };
        m.advance(0.033, input, NORMAL);
        assert!(m.face.pulse > 0.4);
        for _ in 0..120 {
            m.advance(0.016, input, NORMAL);
        }
        assert!(m.face.pulse < 0.16);
        for _ in 0..360 {
            m.advance(0.016, Feed::Waiting, NORMAL);
        }
        assert!(m.face.pulse < 0.0001 && m.face.resting == 0.);
        assert_eq!(m.face.lift, 0.);
    }

    #[test]
    fn clock_follows_wrap_not_paint_and_only_bounce_leaves_the_ground() {
        for bounce in [false, true] {
            let mut m = Motion::default();
            let style = Style { bounce, ..NORMAL };
            m.advance(0.05, Feed::Clock(0.98), style);
            assert_eq!(m.face.pulse, 0.);
            m.advance(0.05, Feed::Clock(0.02), style);
            assert!(m.face.pulse > 0.32);
            assert_eq!(m.face.lift > 0., bounce);
            for _ in 0..100 {
                m.advance(0.05, Feed::Clock(0.02), style);
            }
            assert!(m.face.pulse < 0.0001 && m.face.lift == 0.);
        }
    }

    #[test]
    fn nonfinite_samples_cannot_poison_animation_or_jump_in_still_mode() {
        let mut m = Motion::default();
        m.hello();
        m.advance(
            f32::NAN,
            Feed::Live {
                level: f32::NAN,
                hit: f32::INFINITY,
            },
            NORMAL,
        );
        assert!(m.face.pulse.is_finite() && m.face.look[0].is_finite());
        m.advance(
            0.06,
            Feed::Live { level: 1., hit: 1. },
            Style {
                still: true,
                ..NORMAL
            },
        );
        assert_eq!(m.face.time + m.face.energy + m.face.pulse, 0.);
    }
}
