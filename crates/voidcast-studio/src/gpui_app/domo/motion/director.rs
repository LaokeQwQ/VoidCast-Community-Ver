//! Expression timing is driven by the operator's local meter and clock.
//! No timers, random numbers, files or audio are created here. A long frame
//! can advance a gesture, but cannot replay a backlog of gestures.
use super::{ease, smooth, unit, Feed};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Expression {
    #[default]
    Plain,
    Yawn,
    Sleep,
    Wake,
    Curious,
    Wink,
    Sway,
    Whistle,
    Kitten,
    Stars,
    Hearts,
    Shades,
    Meter,
    Orbit,
    Headphones,
    Cowboy,
    Sticks,
    Fireworks,
    Laugh,
    Grit,
    Drums,
    Scratch,
    Cocoa,
    Umbrella,
    Planet,
    Wizard,
    Pixel,
    Bubbles,
    Lightning,
    Blush,
    Guitar,
    Keys,
    Conduct,
    Sprout,
    Butterfly,
    Boat,
    Rocket,
    Balloon,
    Saucer,
    Spectacles,
    Flower,
    Vinyl,
    Kiss,
    Panda,
    Rainbow,
    Peek,
    Moustache,
    Teary,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Reaction {
    pub kind: Expression,
    pub age: f32,
    pub progress: f32,
    pub blend: f32,
    pub beat: f32,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Rate {
    Minimal,
    #[default]
    Relaxed,
    Lively,
}

#[derive(Default)]
pub(super) struct Director {
    rate: Rate,
    energy: f32,
    dancing: bool,
    // One bit per expression. Both playlists share this cycle so changes
    // of pace can't keep re-playing the same few accessories.
    seen: u64,
    ad_lib: bool,
    current: Reaction,
    shown: Reaction,
    variation: usize,
    length: f32,
    rest: f32,
    interval: f32,
    phrase_beats: u8,
    previous: Expression,
    gentle: usize,
    dance: usize,
    subtle: usize,
    pending_finale: bool,
    pads: PadActivity,
    pub restrained: bool,
}

// Consume a count of physical strikes, never per-pad identities or velocity.
// A held key and the tail of a loop are not repeated performances.
#[derive(Default)]
struct PadActivity {
    playing: bool,
    count: u8,
    gap: f32,
    cooldown: f32,
    loop_cooldown: f32,
    fresh: Option<Expression>,
}

impl PadActivity {
    fn observe(&mut self, attacks: u8, playing: bool) {
        let launched = playing && !self.playing;
        self.playing = playing;
        if launched {
            self.count = 0;
            if self.loop_cooldown == 0. {
                self.fresh = Some(Expression::Scratch);
            }
        } else if attacks > 0 && !playing && self.cooldown == 0. {
            self.count = self.count.saturating_add(attacks);
            self.gap = 0.98;
            if self.count >= 3 {
                self.fresh = Some(Expression::Drums);
                self.count = 0;
            }
        }
    }

    fn take(&mut self, dt: f32) -> Option<Expression> {
        self.gap = (self.gap - dt).max(0.);
        self.cooldown = (self.cooldown - dt).max(0.);
        self.loop_cooldown = (self.loop_cooldown - dt).max(0.);
        if self.gap == 0. {
            self.count = 0;
        }
        self.fresh.take()
    }
}

pub(super) struct Signals {
    pub input: Feed,
    pub idle: Option<Expression>,
    pub quiet: f32,
    pub intensity: f32,
    pub greeting: bool,
    pub since: Option<f32>,
}

impl Director {
    pub fn reset(&mut self) {
        self.cancel();
        self.interval = 0.;
        self.shown = Reaction::default();
        self.pads = PadActivity {
            playing: self.pads.playing,
            ..PadActivity::default()
        };
        self.pending_finale = false;
        self.energy = 0.;
        self.dancing = false;
    }

    pub fn set_rate(&mut self, rate: u8) {
        let next = match rate {
            0 => Rate::Minimal,
            2 => Rate::Lively,
            _ => Rate::Relaxed,
        };
        if self.rate != next {
            self.rate = next;
            // Drop any partially entered pattern. Re-enabling interaction is
            // neither a strike nor a new loop launch.
            self.pads.count = 0;
            self.pads.fresh = None;
        }
    }

    pub fn mood(&self) -> f32 {
        let strength = ease((self.energy - 0.26) * 3.4);
        if self.rate == Rate::Minimal || self.restrained {
            strength * 0.42
        } else {
            strength
        }
    }

    fn listen(&mut self, dt: f32, s: &Signals) {
        // A strong sustained passage and a fast beat are both music. A
        // momentary peak isn't enough to switch between the two playlists.
        let extra = match s.input {
            Feed::Live { level, .. } => 0.24 * unit(level),
            Feed::Clock(_) if self.interval > 0. && self.interval < 0.48 => 0.16,
            _ => 0.,
        };
        let target = if matches!(s.input, Feed::Waiting) {
            0.
        } else {
            unit(s.intensity + extra)
        };
        let tau = if target > self.energy { 1.6 } else { 3.8 };
        smooth(&mut self.energy, target, dt, tau);
        self.dancing = self.energy > if self.dancing { 0.38 } else { 0.49 };
    }

    pub fn reset_clock(&mut self) {
        // A new meter baseline must not re-launch the current loop, wake
        // a sleeper on a silent input or discard a gesture in progress.
        self.interval = 0.;
        self.phrase_beats = 0;
    }

    /// Rotate the animation playlist without repeating a costume in the same cycle.
    pub fn vary(&mut self, session_index: u32) {
        self.variation = (session_index % 4093) as usize;
    }

    pub fn tempo_found(&mut self) {
        if self.pads.cooldown == 0. && self.pads.fresh.is_none() {
            self.pads.fresh = Some(Expression::Conduct);
        }
    }

    pub fn observe_pads(&mut self, hits: u8, playing: bool) {
        self.pads.observe(hits, playing);
    }

    fn cancel(&mut self) {
        self.current = Reaction::default();
        self.phrase_beats = 0;
        self.rest = 0.;
    }

    pub fn finale(&mut self) {
        self.pending_finale = true;
    }

    pub fn accent(&mut self, interval: f32) {
        self.ad_lib = false;
        self.interval = interval.clamp(0.24, 1.55);
        self.phrase_beats = self.phrase_beats.saturating_add(1);
    }

    fn start(&mut self, kind: Expression, length: f32) {
        self.ad_lib = false;
        self.current = Reaction {
            kind,
            ..Reaction::default()
        };
        self.previous = kind;
        self.length = length;
        self.rest = 0.;
        self.phrase_beats = 0;
    }

    fn rest_time(&self) -> f32 {
        // Vary spaces, not moods, between two gestures. No wall clock,
        // allocations or look-ups on the audio or render thread.
        let offset = ((self.previous as usize * 7 + self.variation) % 11) as f32 * 0.1;
        let first = self.previous == Expression::Plain
            || (self.seen == 0 && self.previous == Expression::Wake);
        match (self.restrained, self.rate, first) {
            (true, _, true) => 17.,
            (true, _, false) => 34. + 11. * offset,
            (false, Rate::Lively, true) => 3.2,
            (false, Rate::Lively, false) => 7.5 + 2.5 * offset,
            (false, _, true) => 4.25,
            (false, _, false) => 15. + 4. * offset,
        }
    }

    fn phrase(&mut self) {
        use Expression::*;
        // Rotate within a musical mood. A change in energy can switch lists,
        // but never replay the pose the operator just saw.
        let (list, cursor): (&[Expression], &mut usize) = if self.restrained {
            (&[Wink, Sway, Curious, Grit, Laugh], &mut self.subtle)
        } else if self.dancing {
            (
                &[
                    Sticks, Stars, Headphones, Cowboy, Meter, Guitar, Wizard, Shades, Laugh,
                    Lightning, Rocket, Vinyl, Hearts, Sway, Orbit, Grit, Keys, Peek, Planet,
                    Kitten, Whistle, Fireworks, Saucer, Pixel, Rainbow, Bubbles, Blush, Conduct,
                    Kiss, Panda, Boat, Teary, Butterfly, Moustache, Sprout, Flower, Cocoa,
                    Spectacles, Wink, Balloon, Umbrella, Curious,
                ],
                &mut self.dance,
            )
        } else {
            (
                &[
                    Cowboy, Wink, Headphones, Whistle, Sway, Cocoa, Kitten, Butterfly, Planet,
                    Orbit, Hearts, Boat, Curious, Sticks, Blush, Umbrella, Keys, Laugh, Balloon,
                    Guitar, Sprout, Pixel, Spectacles, Moustache, Meter, Teary, Saucer, Bubbles,
                    Rainbow, Conduct, Flower, Lightning, Vinyl, Shades, Kiss, Panda, Rocket, Peek,
                    Wizard, Grit, Stars, Fireworks,
                ],
                &mut self.gentle,
            )
        };
        // Keep each mood's signature introduction, then vary the starting
        // point between sessions. No history file or shuffle on the hot path.
        let pick = |n: usize| match n {
            0 => list[0],
            _ => list[1 + (n - 1 + self.variation) % (list.len() - 1)],
        };
        let mut take = || {
            let kind = pick(*cursor);
            *cursor = (*cursor + 1) % list.len();
            kind
        };
        let previous = self.previous;
        let kind = if self.restrained {
            // Live output has a small separate palette, never a prop.
            let first = take();
            if first == previous {
                take()
            } else {
                first
            }
        } else {
            let seen = self.seen;
            // Scan only on a phrase boundary, never per frame. A manual
            // reaction may also be the last unseen pose; don't repeat it.
            let fresh = (0..list.len())
                .map(|_| take())
                .find(|&kind| kind != previous && seen & (1u64 << kind as u32) == 0);
            let selected = fresh.unwrap_or_else(|| {
                self.seen = 0;
                let first = take();
                if first == previous {
                    take()
                } else {
                    first
                }
            });
            self.seen |= 1u64 << selected as u32;
            selected
        };
        let duration = match kind {
            Grit | Wink | Curious => 1.65,
            Sway | Laugh | Kitten | Hearts | Stars => 2.6,
            Cowboy | Planet | Wizard | Cocoa | Umbrella | Sprout | Butterfly | Boat | Balloon
            | Saucer | Rocket => 4.3,
            Drums | Scratch | Guitar | Keys | Conduct => 3.,
            Sticks | Meter | Headphones => (self.interval * 6.).clamp(2.5, 3.8),
            Fireworks => 2.5,
            _ => 3.2,
        };
        self.start(kind, duration);
    }

    pub fn step(&mut self, dt: f32, s: Signals) -> Reaction {
        self.listen(dt, &s);
        let instant = self.restrained || s.greeting || s.idle == Some(Expression::Wake);
        let mut next = self.next(dt, s);
        // Replacing a full costume on a single frame is distracting. Give
        // the old one a short exit, then draw the new one. Never mix two
        // props, defer an operator acknowledgement or delay a safety gate.
        let shown = &mut self.shown;
        if !instant && shown.kind != next.kind && shown.blend > 0. {
            shown.blend = (shown.blend - dt / 0.115).max(0.);
            if shown.blend > 0. {
                shown.age += dt;
                return *shown;
            }
        }
        next.blend = next.blend.min(shown.blend + dt / 0.14);
        *shown = next;
        next
    }

    fn next(&mut self, dt: f32, s: Signals) -> Reaction {
        use Expression::*;
        let impact = s.since == Some(0.);
        let finale = std::mem::take(&mut self.pending_finale) && !self.restrained;
        if self.restrained
            && !matches!(
                self.current.kind,
                Plain | Wink | Sway | Curious | Grit | Laugh
            )
        {
            self.cancel();
        }
        let pad = self.pads.take(dt);
        if self.restrained {
            self.pads.count = 0;
        }
        if self.rate == Rate::Minimal {
            self.cancel();
            self.pads.count = 0;
            return self.current;
        }
        let music = matches!(self.current.kind, Drums | Scratch | Conduct);
        // Let a gesture survive a rest between isolated kicks. Waiting
        // means the input itself went away, not a rest inside the music.
        let silence = if matches!(s.input, Feed::Live { .. }) {
            1.95
        } else {
            0.65
        };
        let now_quiet = s.quiet >= silence;
        if finale {
            self.start(Fireworks, 2.5);
        } else if s.greeting {
            if self.current.kind != Fireworks {
                self.cancel();
            }
        } else if self.current.kind != Fireworks {
            let cameo = pad.filter(|&kind| {
                !self.restrained && (!music || (kind == Scratch && self.current.kind == Drums))
            });
            if let Some(kind) = cameo {
                self.start(kind, 3.);
                let pause = if self.rate == Rate::Lively { 9. } else { 17. };
                self.pads.cooldown = pause;
                if kind == Scratch {
                    self.pads.loop_cooldown = pause;
                }
            } else if music {
                // Finish an accepted fill even without an audio device.
            } else if self.restrained && now_quiet {
                self.cancel();
            } else if let Some(idle) = s.idle {
                if idle != self.current.kind {
                    match idle {
                        Yawn => self.start(Yawn, 2.15),
                        Sleep => self.start(Sleep, 0.),
                        Wake if matches!(self.current.kind, Yawn | Sleep) => self.start(Wake, 1.29),
                        _ => {}
                    }
                }
            } else if now_quiet {
                if !matches!(self.current.kind, Plain | Wake) {
                    self.cancel();
                }
            } else if self.current.kind == Plain {
                self.rest = (self.rest + dt).min(90.);
                let due = self.rest_time();
                let rhythmic = impact && self.phrase_beats >= 4;
                // Compressed, quiet or sustained music may have no distinct
                // onsets. Use the same full repertoire then, without faking a
                // beat, a flash or a jump. Never start on a silent gap.
                let sustained = matches!(s.input, Feed::Live { .. })
                    && s.quiet == 0.
                    && self.energy >= 0.018
                    && self.rest >= due + 2.
                    && s.since.is_none_or(|age| age > 1.5);
                if self.rest >= due && (rhythmic || sustained) {
                    self.phrase();
                    self.ad_lib = sustained;
                }
            }
        }
        let active = &mut self.current;
        if active.kind == Plain {
            return *active;
        }
        active.age += dt;
        if active.kind == Sleep {
            // Wrap only after many minutes to preserve small floating-point steps.
            if active.age > 360. {
                active.age -= 300.;
            }
            active.progress = 0.5;
            active.blend = ease(active.age / 0.42);
        } else {
            active.progress = unit(active.age / self.length);
            active.blend = ease(active.age / 0.22) * ease((self.length - active.age) / 0.30);
            if active.age >= self.length {
                self.cancel();
                return self.current;
            }
        }
        active.beat = match s.input {
            Feed::Clock(phase) => unit(phase),
            // Keep the hands moving through quiet strings and long notes.
            // Only the prop uses this free gesture; no beat enters the clock,
            // body motion or FX. The first real attack takes over immediately.
            Feed::Live { .. }
                if self.ad_lib && matches!(active.kind, Guitar | Keys | Conduct | Sticks) =>
            {
                (active.age * 0.62 + 0.08 * (active.age * 2.4).sin()).fract()
            }
            _ if matches!(active.kind, Drums | Scratch | Conduct)
                && s.since.is_none_or(|v| v > 1.5) =>
            {
                (active.age * 2.).fract()
            }
            _ => unit(s.since.unwrap_or(1.) / self.interval.max(0.24)),
        };
        *active
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Motion, Style};
    use super::*;
    use Expression::*;

    fn sequence(period: f32, restrained: bool) -> Vec<Expression> {
        let mut m = Motion::default();
        m.set_restrained(restrained);
        let mut result = Vec::new();
        for i in 0..(60 * 1080) {
            let phase = (i as f32 / 60. / period).fract();
            m.advance(
                1. / 60.,
                Feed::Clock(phase),
                Style {
                    gain: 1.,
                    ..Style::default()
                },
            );
            let pose = m.face.reaction;
            assert!(pose.blend.is_finite() && (0.0..=1.0).contains(&pose.blend));
            if pose.kind != Plain && pose.age < 0.020 {
                assert_ne!(result.last(), Some(&pose.kind));
                result.push(pose.kind);
            }
        }
        result
    }

    #[test]
    fn quiet_sleep_real_attack_and_greeting_have_clear_priorities() {
        let mut m = Motion::default();
        let style = Style {
            gain: 1.,
            ..Style::default()
        };
        let now = std::time::Instant::now();
        for _ in 0..215 {
            m.advance(1. / 60., Feed::Waiting, style);
        }
        assert_eq!(m.face.reaction.kind, Plain);
        m.advance_at(
            1. / 60.,
            Feed::Waiting,
            style,
            now + std::time::Duration::from_secs(181),
        );
        assert_eq!(m.face.reaction.kind, Yawn);
        for _ in 0..60 {
            m.advance_at(
                1. / 60.,
                Feed::Waiting,
                style,
                now + std::time::Duration::from_secs(184),
            );
        }
        assert_eq!(m.face.reaction.kind, Sleep);
        assert_eq!(m.face.reaction.blend, 1.);
        m.reset_drive();
        for _ in 0..8 {
            m.advance(
                1. / 60.,
                Feed::Live {
                    level: 0.72,
                    hit: 0.,
                },
                style,
            );
        }
        assert_eq!(m.face.reaction.kind, Wake);
        m.hello();
        m.advance(0.08, Feed::Clock(0.), style);
        assert_eq!(m.face.reaction.kind, Plain);
        assert!(m.face.hand > 0.);
        m.finale();
        m.advance(0.08, Feed::Clock(0.2), style);
        assert_eq!(m.face.reaction.kind, Fireworks);
        m.set_restrained(true);
        m.advance(0.08, Feed::Clock(0.4), style);
        assert_eq!(m.face.reaction.kind, Plain);
        m.set_restrained(false);
        m.finale();
        m.advance(
            0.08,
            Feed::Clock(0.5),
            Style {
                still: true,
                ..style
            },
        );
        m.advance(0.08, Feed::Clock(0.6), style);
        assert_eq!(m.face.reaction.kind, Plain);
    }

    #[test]
    fn pad_hits_and_loop_start_are_one_shots_not_a_new_input_route() {
        let mut m = Motion::default();
        let style = Style {
            gain: 1.,
            ..Style::default()
        };
        let tick = |m: &mut Motion, strikes, playing| {
            m.observe_pads(strikes, playing);
            m.advance(0.05, Feed::Waiting, style);
            m.face.reaction.kind
        };
        assert_eq!(tick(&mut m, 1, false), Plain);
        for _ in 0..28 {
            assert_eq!(tick(&mut m, 0, false), Plain);
        }
        // Two taps in one render tick, the third during the first pad's tail.
        assert_eq!(tick(&mut m, 2, false), Plain);
        assert_eq!(tick(&mut m, 1, false), Drums);
        for _ in 0..8 {
            tick(&mut m, 0, false);
        }
        assert_eq!(tick(&mut m, 0, true), Drums);
        assert!(m.face.reaction.blend < 1.);
        for _ in 0..4 {
            tick(&mut m, 0, true);
        }
        assert_eq!(m.face.reaction.kind, Scratch);
        for _ in 0..80 {
            tick(&mut m, 1, true);
        }
        assert_ne!(m.face.reaction.kind, Scratch);
        m.reset_drive();
        assert_ne!(tick(&mut m, 0, true), Scratch);
        m.advance(
            0.05,
            Feed::Waiting,
            Style {
                still: true,
                ..style
            },
        );
        assert_eq!(tick(&mut m, 0, true), Plain);
        m.set_restrained(true);
        tick(&mut m, 0, false);
        assert_eq!(tick(&mut m, 3, true), Plain);
        m.set_restrained(false);
        assert_ne!(tick(&mut m, 3, true), Scratch);
    }

    #[test]
    fn tapped_tempo_never_overrides_a_show_or_leaks_out_of_still_mode() {
        let mut m = Motion::default();
        let style = Style::default();
        m.tempo_found();
        m.advance(0.08, Feed::Waiting, style);
        assert_eq!(m.face.reaction.kind, Conduct);
        m.set_restrained(true);
        m.advance(0.08, Feed::Waiting, style);
        assert_eq!(m.face.reaction.kind, Plain);
        m.tempo_found();
        m.advance(
            0.08,
            Feed::Waiting,
            Style {
                still: true,
                ..style
            },
        );
        m.set_restrained(false);
        m.advance(0.08, Feed::Waiting, style);
        assert_eq!(m.face.reaction.kind, Plain);
    }

    #[test]
    fn each_session_keeps_the_intro_and_visits_every_mood_before_repeating() {
        let mut next = Vec::new();
        for session_index in [0, 21, 232, u32::MAX] {
            let mut d = Director::default();
            d.vary(session_index);
            d.dancing = true;
            let mut moods = Vec::new();
            for _ in 0..42 {
                d.phrase();
                assert!(!moods.contains(&d.current.kind));
                moods.push(d.current.kind);
            }
            assert_eq!(moods[0], Sticks);
            assert!(moods.contains(&Fireworks));
            d.phrase();
            assert_eq!(d.current.kind, Sticks);
            next.push(moods[1]);
        }
        assert_ne!(next[0], next[1]);
    }

    #[test]
    fn a_costume_fades_on_silence_but_never_survives_the_output_gate() {
        let mut d = Director::default();
        let quiet = || Signals {
            idle: None,
            input: Feed::Waiting,
            quiet: 0.7,
            intensity: 0.,
            greeting: false,
            since: None,
        };
        d.start(Cowboy, 3.);
        for _ in 0..6 {
            d.step(
                0.05,
                Signals {
                    quiet: 0.,
                    ..quiet()
                },
            );
        }
        assert_eq!(d.shown.blend, 1.);
        let fading = d.step(0.03, quiet());
        assert_eq!(fading.kind, Cowboy);
        assert!(fading.blend > 0. && fading.blend < 1.);
        d.restrained = true;
        assert_eq!(d.step(0.01, quiet()).kind, Plain);
        d.finale();
        d.observe_pads(4, true);
        assert_eq!(d.step(0.1, quiet()).kind, Plain);
        d.restrained = false;
        assert_eq!(d.step(0.1, quiet()).kind, Plain);
    }

    #[test]
    fn an_ordinary_feed_change_keeps_sleep_and_never_creates_an_onset() {
        let mut m = Motion::default();
        let style = Style {
            bounce: true,
            gain: 1.,
            still: false,
        };
        let now = std::time::Instant::now();
        for age in [0, 180, 183] {
            m.advance_at(
                0.05,
                Feed::Waiting,
                style,
                now + std::time::Duration::from_secs(age),
            );
        }
        assert_eq!(m.face.reaction.kind, Sleep);
        m.reset_drive();
        m.advance_at(
            0.05,
            Feed::Live { level: 0., hit: 0. },
            style,
            now + std::time::Duration::from_secs(184),
        );
        assert_eq!(m.face.reaction.kind, Sleep);
        assert_eq!(m.face.lift, 0.);
        m.reset_drive();
        for _ in 0..8 {
            m.advance(
                0.05,
                Feed::Live {
                    level: 0.78,
                    hit: 0.4,
                },
                style,
            );
        }
        assert_eq!(m.face.reaction.kind, Wake);
        assert_eq!(m.face.lift, 0.);
    }

    #[test]
    fn a_sustained_input_gets_a_full_cycle_without_fabricated_beats() {
        let mut motion = Motion::default();
        motion.reset_drive();
        let steady = Feed::Live {
            level: 0.35,
            hit: 0.,
        };
        let mut kinds = Vec::new();
        let mut previous = Plain;
        for _ in 0..24_000 {
            motion.advance(
                0.05,
                steady,
                Style {
                    gain: 1.,
                    bounce: true,
                    still: false,
                },
            );
            let pose = motion.face.reaction;
            assert_eq!(motion.face.lift, 0.);
            assert_eq!(motion.since_beat, None);
            if pose.kind != Plain && pose.kind != previous {
                kinds.push(pose.kind);
            }
            previous = pose.kind;
        }
        assert_eq!(kinds[0], Cowboy);
        assert!((42..=64).contains(&kinds.len()), "{}", kinds.len());
        for (i, kind) in kinds[..42].iter().enumerate() {
            assert!(!kinds[..i].contains(kind), "{kinds:?}");
        }
    }

    #[test]
    fn switching_tempo_or_volume_does_not_recycle_the_same_costumes() {
        let mut d = Director::default();
        d.vary(412);
        let mut seen = Vec::new();
        for i in 0..42 {
            d.dancing = i % 2 == 0;
            d.phrase();
            assert!(!seen.contains(&d.current.kind));
            seen.push(d.current.kind);
        }
        assert_eq!(seen[0], Sticks);
        assert_eq!(seen[1], Cowboy);
        for (i, high) in [(1, true), (100, true), (1, false), (220, false)] {
            for _ in 0..i {
                d.listen(
                    0.05,
                    &Signals {
                        idle: None,
                        input: Feed::Live {
                            level: if high { 1. } else { 0.2 },
                            hit: 0.,
                        },
                        quiet: 0.,
                        intensity: if high { 0.6 } else { 0.1 },
                        since: None,
                        greeting: false,
                    },
                );
            }
            assert_eq!(d.dancing, if i == 1 { !high } else { high });
        }
    }

    #[test]
    fn sparse_kicks_keep_a_gesture_visible_and_hiss_does_not_wake_a_sleeper() {
        let mut m = Motion::default();
        let style = Style {
            gain: 1.,
            ..Style::default()
        };
        let mut poses = Vec::new();
        for i in 0..(60 * 80) {
            let level = if i % 72 < 4 { 0.72 } else { 0. };
            m.advance(1. / 60., Feed::Live { level, hit: 0. }, style);
            let r = m.face.reaction;
            if r.kind != Plain {
                assert!(!matches!(r.kind, Sleep | Wake | Yawn));
                if r.age < 0.02 {
                    poses.push((i, r.kind));
                }
                if i < 370 && poses.len() == 1 {
                    assert_eq!(r.kind, Cowboy);
                }
            }
        }
        assert!((3..=5).contains(&poses.len()), "{poses:?}");
        assert!(poses.windows(2).all(|p| p[1].0 - p[0].0 >= 60 * 16));
        let now = std::time::Instant::now();
        for age in [0, 181, 185] {
            m.advance_at(
                0.05,
                Feed::Live { level: 0., hit: 0. },
                style,
                now + std::time::Duration::from_secs(age),
            );
        }
        assert_eq!(m.face.reaction.kind, Sleep);
        for i in 0..80 {
            let level = if i % 2 == 0 { 0.007 } else { 0.018 };
            m.advance_at(
                0.05,
                Feed::Live { level, hit: 0. },
                style,
                now + std::time::Duration::from_millis(185000 + i * 50),
            );
            assert_eq!(m.face.reaction.kind, Sleep);
        }
        for _ in 0..6 {
            m.advance(
                0.05,
                Feed::Live {
                    level: 0.05,
                    hit: 0.,
                },
                style,
            );
        }
        assert_eq!(m.face.reaction.kind, Wake);
    }

    #[test]
    fn rate_changes_only_the_gestures_not_the_downbeat_or_takeoff() {
        let mut counts = vec![];
        let mut baseline = None;
        for rate in [0, 1, 2, 255] {
            let mut m = Motion::default();
            let mut launches = 0;
            let mut scenes = 0;
            let mut previous = Plain;
            for i in 0..(30 * 180) {
                m.set_interaction_rate(rate);
                m.advance(
                    1. / 30.,
                    Feed::Clock((i as f32 / 15.).fract()),
                    Style {
                        gain: 1.,
                        bounce: true,
                        still: false,
                    },
                );
                launches += usize::from(m.since_beat == Some(0.));
                let kind = m.face.reaction.kind;
                if kind != Plain && previous != kind {
                    scenes += 1;
                }
                previous = kind;
            }
            assert!(launches >= 358);
            assert_eq!(*baseline.get_or_insert(launches), launches);
            counts.push(scenes);
        }
        assert_eq!(counts[0], 0);
        assert!((8..=11).contains(&counts[1]), "{counts:?}");
        assert!((13..=19).contains(&counts[2]), "{counts:?}");
        assert_eq!(counts[3], counts[1]);
    }

    #[test]
    fn disabling_interaction_does_not_queue_a_touch_or_pad_event_for_later() {
        let mut m = Motion::default();
        m.set_interaction_rate(0);
        let style = Style::default();
        for _ in 0..8 {
            m.observe_pads(3, true);
            m.advance(0.05, Feed::Waiting, style);
            assert_eq!(m.face.reaction.kind, Plain);
        }
        m.set_interaction_rate(1);
        m.observe_pads(0, true);
        m.advance(0.05, Feed::Waiting, style);
        assert_eq!(m.face.reaction.kind, Plain);
        m.observe_pads(0, false);
        m.advance(0.05, Feed::Waiting, style);
        m.observe_pads(0, true);
        m.advance(0.05, Feed::Waiting, style);
        assert_eq!(m.face.reaction.kind, Scratch);
        for _ in 0..70 {
            m.observe_pads(0, false);
            m.advance(0.05, Feed::Waiting, style);
        }
        m.observe_pads(0, true);
        m.advance(0.05, Feed::Waiting, style);
        assert_ne!(m.face.reaction.kind, Scratch);
    }

    #[test]
    fn a_short_silence_cannot_cut_off_the_last_half_of_a_gesture() {
        let mut d = Director::default();
        d.start(Cowboy, 4.);
        let mut active = 0;
        for t in 0..90 {
            let quiet = (t % 30) as f32 * 0.05;
            let pose = d.step(
                0.05,
                Signals {
                    idle: None,
                    input: Feed::Live {
                        level: if quiet == 0. { 0.8 } else { 0. },
                        hit: 0.,
                    },
                    quiet,
                    intensity: 0.33,
                    greeting: false,
                    since: Some(quiet),
                },
            );
            if pose.kind == Cowboy {
                active += 1;
            }
        }
        assert!((79..=81).contains(&active));
    }

    #[test]
    fn a_held_chord_moves_the_hands_but_not_the_body_clock() {
        let mut d = Director::default();
        d.start(Keys, 3.);
        d.ad_lib = true;
        let sustain = || Signals {
            idle: None,
            input: Feed::Live {
                level: 0.25,
                hit: 0.,
            },
            quiet: 0.,
            intensity: 0.18,
            greeting: false,
            since: None,
        };
        let early = d.step(0.05, sustain());
        let later = d.step(0.05, sustain());
        assert!(later.beat > early.beat);
        assert_eq!(d.phrase_beats, 0);
        d.accent(0.4);
        let real = d.step(
            0.05,
            Signals {
                since: Some(0.),
                ..sustain()
            },
        );
        assert_eq!(real.beat, 0.);
        assert!(!d.ad_lib);
    }

    #[test]
    fn the_noise_floor_cannot_start_a_costume_or_preserve_live_pad_hits() {
        let mut m = Motion::default();
        m.reset_drive();
        let style = Style {
            gain: 1.,
            ..Style::default()
        };
        let hiss = Feed::Live {
            level: 0.015,
            hit: 0.,
        };
        for _ in 0..1200 {
            m.advance(0.05, hiss, style);
            assert_eq!(m.face.reaction.kind, Plain);
        }
        m.set_restrained(true);
        m.observe_pads(2, false);
        m.advance(0.05, hiss, style);
        m.set_restrained(false);
        m.observe_pads(1, false);
        m.advance(0.05, hiss, style);
        assert_eq!(m.face.reaction.kind, Plain);
    }

    #[test]
    fn genuine_phrases_vary_but_live_output_stays_quiet() {
        let desk = sequence(0.39, false);
        let soft = sequence(0.85, false);
        for required in [
            Cowboy, Sticks, Headphones, Fireworks, Shades, Hearts, Stars, Meter, Orbit, Whistle,
            Kitten, Planet, Wizard, Lightning, Pixel, Bubbles, Blush, Guitar, Keys, Conduct,
            Sprout, Butterfly, Boat, Rocket, Balloon, Saucer, Spectacles, Flower, Vinyl, Kiss,
            Panda, Rainbow, Peek, Moustache, Teary,
        ] {
            assert!(desk.contains(&required), "{required:?}");
        }
        assert!(soft.contains(&Cowboy) && soft.contains(&Cocoa) && soft.contains(&Umbrella));
        assert_ne!(desk[0], soft[0]);
        let live = sequence(0.4, true);
        assert!(!live.is_empty() && live.len() < desk.len());
        assert!(live
            .into_iter()
            .all(|p| matches!(p, Wink | Sway | Curious | Grit | Laugh)));
    }
}
