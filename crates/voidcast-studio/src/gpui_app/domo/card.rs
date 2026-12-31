//! Operator-only feedback. Work on a copy: a tap never restarts a beat,
//! changes a costume in the director or steals the chat editor's focus.
use super::motion::{Expression, Face, Reaction};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Touch {
    started: Option<Instant>,
    index: u8,
}

impl Touch {
    const LENGTH: f32 = 0.97;

    pub fn tap(&mut self, now: Instant) -> bool {
        if self
            .started
            .is_some_and(|start| now.saturating_duration_since(start) < Duration::from_millis(1300))
        {
            return false;
        }
        self.started = Some(now);
        self.index = (self.index + 1) % 5;
        true
    }

    pub fn pose(&self, now: Instant, mut face: Face, still: bool) -> Option<Face> {
        let age = now.saturating_duration_since(self.started?).as_secs_f32();
        if age >= Self::LENGTH {
            return None;
        }
        if still {
            // A static acknowledgement, not a motion override.
            face.smile = 0.85;
            face.blink[0] = 1.;
            return Some(face);
        }
        let t = age / Self::LENGTH;
        let blend = smooth(t / 0.13) * smooth((1. - t) / 0.22);
        let pop = smooth((0.31 - age) / 0.25);
        face.pulse += (1. - face.pulse) * 0.69 * pop;
        face.smile = face.smile.max(0.88 * blend);
        if face.reaction.blend > 0.02 || face.hand > 0.02 {
            // Keep a costume or a greeting that is already playing.
            face.tilt += 0.13 * blend * (t * std::f32::consts::TAU).sin();
        } else if matches!(self.index, 1 | 3) {
            face.hand = blend;
            if self.index == 1 {
                face.wave = 0.5 + 0.5 * (t * 16.).sin();
            } else {
                face.wave = -1.;
                face.nod = smooth(1. - (t - 0.4).abs() / 0.25);
            }
        } else {
            face.reaction = Reaction {
                kind: match self.index {
                    2 => Expression::Wink,
                    4 => Expression::Hearts,
                    _ => Expression::Blush,
                },
                age,
                progress: t,
                blend,
                beat: t,
            };
        }
        Some(face)
    }
}

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poke_is_local_short_throttled_and_has_a_static_alternative() {
        let mut card = Touch::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let base = Face {
            lift: 0.67,
            launch: 0.31,
            ..Default::default()
        };
        assert!(card.tap(start));
        assert!(!card.tap(at(175)));
        let pop = card.pose(at(100), base, false).unwrap();
        assert!(pop.pulse > 0.50 && pop.hand > 0.8);
        assert_eq!((pop.lift, pop.launch), (base.lift, base.launch));
        let mut playing = base;
        playing.reaction.kind = Expression::Cowboy;
        playing.reaction.blend = 0.5;
        let active = card.pose(at(310), playing, false).unwrap();
        assert_eq!(active.reaction.kind, Expression::Cowboy);
        assert_eq!(active.hand, 0.);
        assert!(card.pose(at(1000), base, false).is_none());
        assert!(!card.tap(at(1100)));
        assert!(card.tap(at(1350)));
        assert_eq!(
            card.pose(at(1530), base, false).unwrap().reaction.kind,
            Expression::Wink
        );
        let still = card.pose(at(1530), base, true).unwrap();
        assert_eq!((still.pulse, still.hand), (0., 0.));
    }
}
