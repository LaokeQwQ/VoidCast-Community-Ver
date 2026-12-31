//! Convert the latest audio snapshot to a single animation event. A 60 Hz
//! UI can miss several audio blocks or receive one block many times.
use super::motion::{Accent, Feed};

#[derive(Clone, Copy)]
pub(super) struct Hit {
    pub frame: u64,
    pub age: f32,
    pub power: f32,
}

#[derive(Default)]
pub(super) struct Listener {
    rate: u32,
    through: u64,
    seen: u64,
    accepted: Option<u64>,
}

impl Listener {
    pub fn listen(&mut self, rate: u32, through: u64, level: f32, hit: Option<Hit>) -> Feed {
        let accent = if self.rate != rate || self.through > through {
            // A route change or a restarted device can open halfway through a
            // ringing note. Never play the previous route's held accent.
            self.rate = rate;
            self.seen = through;
            self.accepted = None;
            None
        } else if rate == 0 || through == self.through {
            None
        } else {
            hit.and_then(|hit| self.accept(through, hit))
        };
        self.through = through;
        Feed::Music { level, accent }
    }

    fn accept(&mut self, through: u64, hit: Hit) -> Option<Accent> {
        if hit.frame <= self.seen || hit.frame > through {
            return None;
        }
        self.seen = hit.frame;
        let rate = self.rate as f32;
        let age = hit.age.max((through - hit.frame) as f32 / rate);
        if !(0.0..=0.14).contains(&hit.age)
            || age > 0.14
            || !hit.power.is_finite()
            || hit.power <= 0.
        {
            return None;
        }
        // A snare and a kick can ring together. A single landing is clearer
        // than two partial jumps, but keep eighth notes even at 200 BPM.
        let interval = self.accepted.map(|last| (hit.frame - last) as f32 / rate);
        if interval.is_some_and(|gap| gap < 0.135) {
            return None;
        }
        self.accepted = Some(hit.frame);
        Some(Accent {
            power: hit.power.min(1.),
            age,
            interval,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::motion::{Motion, Style};
    use super::*;

    const JUMP: Style = Style {
        bounce: true,
        still: false,
        gain: 1.,
    };

    fn event(frame: u64) -> Option<Hit> {
        Some(Hit {
            frame,
            power: 0.11,
            age: 0.,
        })
    }

    fn struck(feed: Feed) -> bool {
        matches!(
            feed,
            Feed::Music {
                accent: Some(_),
                ..
            }
        )
    }

    #[test]
    fn the_same_edge_is_never_replayed_on_a_later_block_or_restart() {
        let mut ear = Listener::default();
        let mut tick = |rate, through, frame| struck(ear.listen(rate, through, 0.23, event(frame)));
        assert!(!tick(48000, 4800, 4610)); // first frame primes
        assert!(!tick(48000, 4850, 4610));
        assert!(tick(48000, 10800, 9920));
        assert!(!tick(48000, 10800, 9920)); // fast UI
        assert!(!tick(48000, 15000, 9920)); // detector still holds event
        assert!(!tick(48000, 16001, 15999)); // same drum rattling
        assert!(tick(48000, 17400, 17120)); // 200 BPM eighth
        assert!(!tick(48000, 37000, 25000)); // too old; no catch-up
        assert!(!tick(48000, 360, 120)); // reset frame counter
        assert!(tick(48000, 7600, 7520));
        assert!(!tick(96000, 8400, 8200)); // reconfigure
        assert!(tick(96000, 8800, 8720));
    }

    #[test]
    fn very_weak_accents_do_not_depend_on_rms_or_paint_cadence() {
        // Simulate overwrites (512-sample callbacks) as well as renders
        // faster than capture. Use a constant loud bed and weak kicks so
        // the old per-UI-frame RMS test alone could not pass.
        for rate in [44_100, 48_000, 96_000] {
            for bpm in [85., 128., 165., 200.] {
                for fps in [24, 30, 60, 144] {
                    let mut ear = Listener::default();
                    let mut motion = Motion::default();
                    let period = 60. * rate as f64 / bpm;
                    let mut tick = 0;
                    let mut now = 0.;
                    let mut last_paint = -1.;
                    let mut peaks = 0;
                    let mut landings = 0;
                    let mut accepted = 0;
                    let mut airborne = false;
                    while now < 17. * period / rate as f64 + 0.5 {
                        tick += 1;
                        let dt = if tick % 41 == 0 {
                            0.078
                        } else {
                            1. / fps as f64
                        };
                        now += dt;
                        let through = (now * rate as f64) as u64 / 512 * 512;
                        let n = ((through as f64 / period) as u64).min(16);
                        let frame = (n as f64 * period) as u64;
                        let input = ear.listen(rate, through, 0.82, event(frame));
                        accepted += usize::from(struck(input));
                        let lifted = motion.face.lift > 0.;
                        motion.advance(dt as f32, input, JUMP);
                        let touchdown = lifted && motion.face.lift == 0.;
                        if now - last_paint < 0.031 && !touchdown && !struck(input) {
                            continue;
                        }
                        last_paint = now;
                        if !airborne && motion.face.lift > 0.27 {
                            airborne = true;
                            peaks += 1;
                        } else if airborne && motion.face.lift == 0. && motion.face.squash > 0.25 {
                            airborne = false;
                            landings += 1;
                        }
                    }
                    assert_eq!(
                        (accepted, peaks, landings),
                        (16, 16, 16),
                        "{rate} Hz, {bpm} BPM, {fps} fps"
                    );
                }
            }
        }
    }

    #[test]
    fn meter_or_gain_alone_cannot_trigger_a_jump_and_fluid_does_not_lift() {
        let mut ear = Listener::default();
        let mut motion = Motion::default();
        for i in 0..60 {
            let frame = i * 800;
            let level = if i % 3 == 0 { 0.9 } else { 0.02 };
            let feed = ear.listen(48_000, frame, level, None);
            motion.advance(1. / 60., feed, Style { gain: 2., ..JUMP });
            assert_eq!(motion.face.lift, 0.);
            assert!(motion.face.pulse < 0.36);
        }
        let fluid = Style {
            bounce: false,
            ..JUMP
        };
        let feed = ear.listen(48_000, 48_000, 0.03, event(47_950));
        motion.advance(1. / 60., feed, fluid);
        assert!(motion.face.pulse > 0.60);
        for i in 1..=20 {
            let feed = ear.listen(48_000, 48_000 + 800 * i, 0.03, event(47_950));
            motion.advance(1. / 60., feed, fluid);
            assert_eq!(motion.face.lift, 0.);
        }
        assert!(motion.face.pulse < 0.07);
    }
}
