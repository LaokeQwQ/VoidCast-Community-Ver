//! The picture transport is authoritative. Never run a second free-running
//! transport or play late PCM from a previous seek.
use std::time::Duration;

pub(super) const RATE: usize = 48_000;
pub(super) const SECONDS: usize = 12;
pub(super) const BLOCK: usize = RATE * SECONDS;
const PER_LAYER: f32 = 0.18; // 4 full-scale sources + accented click < 1

#[derive(Clone, Copy)]
pub(super) struct Transport {
    pub generation: u64,
    pub head: f64,
    pub start: f64,
    pub end: f64,
    pub speed: f64,
    pub looping: bool,
    pub level: f32,
}

impl Transport {
    pub fn valid(self) -> bool {
        self.head.is_finite()
            && self.start.is_finite()
            && self.end.is_finite()
            && self.start >= 0.
            && self.end <= 86_400. * RATE as f64
            && self.end - self.start >= 1.
            && (0.1..=4.).contains(&self.speed)
            && self.level.is_finite()
            && self.level > 0.
    }

    fn bounded(self, pos: f64) -> f64 {
        if pos < self.end {
            pos.max(self.start)
        } else if self.looping {
            self.start + (pos - self.start).rem_euclid(self.end - self.start)
        } else {
            self.end
        }
    }

    pub fn position(self, age: Duration) -> f64 {
        self.bounded(self.head + age.as_secs_f64() * self.speed * RATE as f64)
    }

    pub fn pages(self, age: Duration) -> (usize, Option<usize>) {
        let pos = self.position(age);
        let page = pos as usize / BLOCK;
        let edge = (((page + 1) * BLOCK) as f64).min(self.end);
        let next = if edge - pos > self.speed * RATE as f64 * 2. {
            None
        } else if edge < self.end {
            Some(page + 1)
        } else if self.looping {
            Some(self.start as usize / BLOCK).filter(|n| *n != page)
        } else {
            None
        };
        (page, next)
    }
}

pub(super) fn stereo(bytes: &[u8], frame: usize) -> Option<[f32; 2]> {
    let i = (frame % BLOCK) * 4;
    let s = bytes.get(i..i + 4)?;
    let norm = |l, h| f32::from(i16::from_le_bytes([l, h])) / 32768.;
    Some([norm(s[0], s[1]), norm(s[2], s[3])])
}

#[derive(Default)]
pub(super) struct Cursor {
    position: f64,
    generation: Option<u64>,
    gain: f32,
}

impl Cursor {
    /// Steer gently across small differences between the UI clock and DAC
    /// packets. Explicit seeks and discontinuities always relock immediately.
    pub fn add(
        &mut self,
        pcm: &mut [f32],
        rate: u32,
        t: Transport,
        age: Duration,
        mut sample: impl FnMut(usize) -> Option<[f32; 2]>,
    ) -> bool {
        if !t.valid() || !(8000..=192000).contains(&rate) {
            *self = Self::default();
            return false;
        }
        let target = t.position(age);
        let diff = target - self.position;
        let reset = self.generation != Some(t.generation)
            || diff.abs() > RATE as f64 * 0.06 * t.speed
            || self.position < t.start;
        if reset {
            self.position = target;
            self.generation = Some(t.generation);
            self.gain = 0.;
        }
        let drift = if reset || diff.abs() < RATE as f64 * 0.012 * t.speed {
            0.
        } else {
            (diff / RATE as f64).clamp(-0.005, 0.005)
        };
        let step = (t.speed + drift) * RATE as f64 / f64::from(rate);
        let level = t.level.min(1.) * PER_LAYER;
        let ramp = PER_LAYER * 160. / rate as f32;
        let mut present = false;
        for pair in pcm.chunks_exact_mut(2) {
            if self.position >= t.end {
                break;
            }
            let at = self.position as usize;
            let fraction = self.position.fract() as f32;
            if let Some(left) = sample(at) {
                let next = if (at + 1) as f64 >= t.end {
                    left
                } else {
                    sample(at + 1).unwrap_or(left)
                };
                self.gain += (level - self.gain).clamp(-ramp, ramp);
                // Taper both trim edges; a short loop must never reveal the
                // neighbouring section of the recording on its way around.
                let distance = (self.position - t.start).min(t.end - self.position);
                let smooth = (distance / (RATE as f64 * 0.002 * t.speed)).min(1.) as f32;
                for ch in 0..2 {
                    pair[ch] += (left[ch] + fraction * (next[ch] - left[ch])) * self.gain * smooth;
                }
                present = true;
            } else {
                self.gain = 0.;
            }
            self.position = t.bounded(self.position + step);
        }
        present
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line() -> Transport {
        Transport {
            generation: 1,
            head: 4800.,
            start: 0.,
            end: BLOCK as f64,
            speed: 1.,
            looping: true,
            level: 1.,
        }
    }

    #[test]
    fn four_stereo_layers_leave_space_for_the_click_and_level_really_scales_both_channels() {
        let mut out = [0.; 2048];
        for _ in 0..4 {
            Cursor::default().add(&mut out, 48_000, line(), Duration::ZERO, |_| {
                Some([1., -1.])
            });
        }
        assert!(out[0] < 0.01 && out[2046] > 0.70 && out[2046] + 0.20 < 1.);
        assert_eq!(out[2046], -out[2047]);
        let mut half = [0.; 2048];
        Cursor::default().add(
            &mut half,
            48_000,
            Transport {
                level: 0.5,
                ..line()
            },
            Duration::ZERO,
            |_| Some([1., -1.]),
        );
        assert!((half[2046] * 8. - out[2046]).abs() < 0.0001);
    }

    #[test]
    fn pending_missing_invalid_or_muted_frames_never_schedule_late_sound() {
        let mut out = [0.; 512];
        let mut c = Cursor::default();
        for level in [0., f32::NAN, -1.] {
            assert!(!c.add(
                &mut out,
                48_000,
                Transport { level, ..line() },
                Duration::ZERO,
                |_| unreachable!()
            ));
        }
        assert!(!c.add(&mut out, 48_000, line(), Duration::ZERO, |_| None));
        assert_eq!(out, [0.; 512]);
        assert_eq!(c.position, 5056.);
        c.add(
            &mut out,
            48_000,
            Transport {
                generation: 2,
                head: 4900.,
                ..line()
            },
            Duration::ZERO,
            |i| {
                assert!((4900..=5156).contains(&i));
                Some([0.25, 0.5])
            },
        );
        assert_eq!(c.position, 5156.);
    }

    #[test]
    fn one_shot_and_loop_respect_the_trim_even_on_resampled_output() {
        for looping in [false, true] {
            let t = Transport {
                start: 25.,
                end: 65.,
                head: 60.,
                speed: 2.,
                looping,
                ..line()
            };
            let mut out = [0.; 256];
            Cursor::default().add(&mut out, 44_100, t, Duration::ZERO, |i| {
                assert!((25..65).contains(&i));
                Some([1., 0.5])
            });
            assert_eq!(out[220..].iter().any(|x| *x > 0.), looping);
        }
    }

    #[test]
    fn seek_windows_and_signed_stereo_are_frame_aligned() {
        assert_eq!(stereo(&[0, 128, 0, 64], BLOCK), Some([-1., 0.5]));
        assert_eq!(stereo(&[0, 128, 0], 0), None);
        let mut t = Transport {
            head: BLOCK as f64 - 100.,
            end: BLOCK as f64 * 2.,
            ..line()
        };
        assert_eq!(t.pages(Duration::ZERO), (0, Some(1)));
        assert_eq!(t.pages(Duration::from_secs(1)), (1, None));
        t.head = t.end - 50.;
        assert_eq!(t.pages(Duration::ZERO), (1, Some(0)));
        t.looping = false;
        assert_eq!(t.pages(Duration::ZERO), (1, None));
    }
}
