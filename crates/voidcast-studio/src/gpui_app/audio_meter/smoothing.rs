//! Presentation smoothing for the desk only. The renderer, trigger detector,
//! MIDI and tempo clock must always receive the original signal.
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Reading {
    pub bands: [f32; 3],
    pub bpm: Option<f32>,
    pub response: Option<f32>,
    pub pulse: f32,
    pub controls: [Option<f32>; 2],
}

#[derive(Debug, Default)]
pub(crate) struct Meters {
    last: Option<Instant>,
    bpm_time: f32,
    missing_tempo: f32,
    pub tempo: Option<u16>,
    pub levels: [f32; 3],
    pub response: f32,
    pub pulse: f32,
    controls: [Option<f32>; 2],
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 1.)
    } else {
        0.
    }
}

fn follow(previous: f32, target: f32, dt: f32) -> f32 {
    let level = unit(target);
    // Near-instant attacks, gentle decay. Use elapsed seconds rather than
    // assuming one paint per audio block or a particular display refresh rate.
    let tau = if level >= previous { 0.017 } else { 0.115 };
    level + (previous - level) * (-dt / tau).exp()
}

impl Meters {
    pub fn update(&mut self, now: Instant, reading: Option<Reading>) {
        let Some(data) = reading else {
            *self = Self::default();
            return;
        };
        let elapsed = self
            .last
            .map(|then| now.saturating_duration_since(then).as_secs_f32());
        if elapsed.is_none_or(|delta| delta > 0.4) {
            *self = Self::default();
        }
        let dt = if self.last.is_some() {
            elapsed.unwrap_or_default()
        } else {
            0.1
        };
        self.last = Some(now);

        for (shown, value) in self.levels.iter_mut().zip(data.bands) {
            *shown = follow(*shown, value, dt);
        }
        if let Some(response) = data.response {
            self.response = follow(self.response, response, dt);
            self.pulse = follow(self.pulse, data.pulse, dt);
        } else {
            // A warm input still has raw levels but cannot drive an effect.
            self.response = 0.;
            self.pulse = 0.;
        }
        for (shown, input) in self.controls.iter_mut().zip(data.controls) {
            *shown = input
                .filter(|v| data.response.is_some() && v.is_finite())
                .map(|v| follow(shown.unwrap_or(unit(v)), v, dt));
        }
        self.bpm_time += dt;
        let bpm = data
            .bpm
            .filter(|v| v.is_finite() && (1.0..=999.).contains(v));
        if let Some(value) = bpm {
            self.missing_tempo = 0.;
            // Don't flip between 127 and 128 every time 127.5 is crossed.
            if self
                .tempo
                .is_none_or(|old| self.bpm_time >= 0.65 && (value - f32::from(old)).abs() > 0.72)
            {
                self.tempo = Some(value.round() as u16);
                self.bpm_time = 0.;
            }
        } else {
            self.missing_tempo += dt;
            if self.missing_tempo >= 0.45 {
                self.tempo = None;
            }
        }
    }

    pub fn control(&self, envelope: bool) -> Option<f32> {
        self.controls[usize::from(envelope)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn signal() -> Reading {
        Reading {
            bands: [0.95, 0.36, 0.05],
            bpm: Some(127.44),
            response: Some(0.90),
            pulse: 0.8,
            controls: [Some(0.78), Some(0.47)],
        }
    }

    #[test]
    fn bypass_keeps_only_input_levels_and_disconnect_clears_them() {
        let start = Instant::now();
        let mut meters = Meters::default();
        let mut input = signal();
        meters.update(start, Some(input));
        assert_eq!(meters.control(false), Some(0.78));
        assert_eq!(meters.control(true), Some(0.47));
        input.response = None;
        meters.update(start + Duration::from_millis(17), Some(input));
        assert_eq!(meters.control(false), None);
        assert_eq!(meters.control(true), None);
        assert!(meters.levels[0] > 0.90);
        assert_eq!((meters.pulse, meters.response), (0., 0.));
        meters.update(start + Duration::from_millis(19), None);
        assert_eq!(meters.levels, [0.; 3]);
        assert!(meters.tempo.is_none());
    }

    #[test]
    fn repeated_paints_cannot_advance_or_accelerate_decay() {
        fn sample(frames: u32) -> f32 {
            let mut meter = Meters::default();
            let start = Instant::now();
            meter.update(start, Some(signal()));
            for n in 1..=frames {
                let now = start + Duration::from_millis(120 * u64::from(n) / u64::from(frames));
                let frame = Reading {
                    bands: [0.2; 3],
                    ..signal()
                };
                meter.update(now, Some(frame));
                let v = meter.levels[0];
                meter.update(now, Some(frame));
                assert!((v - meter.levels[0]).abs() < 1e-5);
            }
            meter.levels[0]
        }
        let slow = sample(3);
        let fast = sample(15);
        assert!((slow - fast).abs() < 1e-5 && (0.4..0.6).contains(&slow));
    }

    #[test]
    fn estimates_are_stable_but_tempo_changes_and_loss_still_register() {
        let start = Instant::now();
        let mut meter = Meters::default();
        let mut tick = |i: u64, bpm| {
            meter.update(
                start + Duration::from_millis(100 * i),
                Some(Reading { bpm, ..signal() }),
            );
            meter.tempo
        };
        for i in 0..=16 {
            assert_eq!(
                tick(i, Some(if i % 2 == 0 { 127.44 } else { 127.56 })),
                Some(127)
            );
        }
        assert_eq!(tick(17, Some(144.)), Some(144));
        assert_eq!(tick(18, None), Some(144));
        assert_eq!(tick(19, Some(138.)), Some(144));
        for i in 20..25 {
            tick(i, None);
        }
        assert_eq!(tick(25, None), None);
        assert_eq!(tick(26, Some(115.)), Some(115));
    }

    #[test]
    fn invalid_values_cannot_poison_a_new_source() {
        let mut meter = Meters::default();
        let start = Instant::now();
        meter.update(
            start,
            Some(Reading {
                bands: [f32::NAN, f32::INFINITY, -3.],
                controls: [Some(f32::NAN), None],
                bpm: Some(f32::INFINITY),
                ..signal()
            }),
        );
        assert_eq!(meter.levels, [0.; 3]);
        assert!(meter.control(false).is_none() && meter.tempo.is_none());
        meter.update(start + Duration::from_secs(2), Some(signal()));
        assert_eq!(meter.tempo, Some(127));
        assert_eq!(meter.control(false), Some(0.78));
    }
}
