//! Operator-only feedback. A complete tap can land between two paints.
//! Keep its velocity in a short, dim meter trail, never in a voice or key gate.
use super::{pad_tint, Color, Duration, Instant, StudioPalette, DRUM_PADS};
use crate::real_midi::DrumState;

const TRACE: Duration = Duration::from_millis(120);

#[derive(Clone, Copy)]
struct Peak {
    time: Instant,
    project: u64,
    effect: Option<u8>,
    level: f32,
}

#[derive(Default)]
pub(super) struct PadPulse([Option<Peak>; DRUM_PADS.len()]);

#[derive(Clone, Copy, Default)]
pub(super) struct Face {
    pub down: bool,
    pub level: f32,
    pub trace: f32,
}

impl PadPulse {
    pub(super) fn hit(&mut self, drum: &DrumState, index: usize, project: u64, now: Instant) {
        if let Some(peak) = self.0.get_mut(index) {
            *peak = Some(Peak {
                time: now,
                project,
                effect: drum.effect(index),
                level: drum.level(index),
            });
        }
    }

    pub(super) fn read(&self, drum: &DrumState, index: usize, project: u64, now: Instant) -> Face {
        let level = drum.level(index);
        let down = drum.local_held(index);
        let trace = self.0[index]
            .filter(|hit| {
                !down
                    && hit.level > level
                    && hit.project == project
                    && now.saturating_duration_since(hit.time) < TRACE
                    && hit.effect == drum.effect(index)
            })
            .map_or(0., |hit| hit.level);
        Face { down, level, trace }
    }
}

impl Face {
    /// Reserve the solid keycap for actual local holds. Use only the real
    /// envelope for the face and rim. The velocity rail remains linear even
    /// when the operator prefers a quiet desk with a stationary surface.
    pub(super) fn colors(
        self,
        p: StudioPalette,
        fill: Color,
        ink: Color,
        armed: bool,
        quiet: bool,
    ) -> (Color, Color) {
        let base = p.arena_control();
        let energy = if armed {
            1.
        } else if quiet {
            0.
        } else {
            self.level.sqrt()
        };
        let held = self.down || armed;
        let tint = if held {
            0.11 + energy * 0.14
        } else {
            0.025 + energy * 0.13
        };
        let edge = if held {
            ink
        } else {
            pad_tint(base, ink, 0.18 + energy * 0.63)
        };
        (pad_tint(base, fill, tint), edge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Accent, StudioTheme, ThemeMode};

    #[test]
    fn zero_tail_tap_between_paints_leaves_only_the_peak_meter() {
        let now = Instant::now();
        let mut pulse = PadPulse::default();
        let mut drum = DrumState::default();
        let mut patch = drum.config(0);
        patch.tail = 0;
        drum.set_config(0, patch);
        drum.keyboard(0, 46);
        pulse.hit(&drum, 0, 9, now);
        let held = pulse.read(&drum, 0, 9, now);
        assert!(held.down);
        assert_eq!(held.trace, 0.);
        drum.keyboard(0, 0);
        let tap = pulse.read(&drum, 0, 9, now + Duration::from_millis(50));
        assert!(!tap.down);
        assert_eq!(tap.level, 0.);
        assert_eq!(tap.trace, held.level);
        assert!(!drum.pad_busy(0));
        assert_eq!(pulse.read(&drum, 0, 9, now + TRACE).trace, 0.);
        assert_eq!(pulse.read(&drum, 0, 10, now).trace, 0.);
        assert!(drum.set_effect(0, Some(7)));
        assert_eq!(pulse.read(&drum, 0, 9, now).trace, 0.);
    }

    #[test]
    fn overlapping_holds_and_midi_tails_follow_the_real_gate() {
        let now = Instant::now();
        let mut pulse = PadPulse::default();
        let mut drum = DrumState::default();
        drum.keyboard(3, 112);
        drum.mouse_hold(3, 46);
        pulse.hit(&drum, 3, 0, now);
        drum.keyboard(3, 0);
        assert!(pulse.read(&drum, 3, 0, now).down);
        drum.mouse_hold(3, 0);
        drum.midi(2, 127);
        pulse.hit(&drum, 2, 0, now);
        drum.advance(0.06);
        for i in [2, 3] {
            let face = pulse.read(&drum, i, 0, now + Duration::from_millis(60));
            assert!(!face.down);
            assert_eq!(face.level, drum.level(i));
            assert!(0. < face.level && face.level < face.trace && face.trace <= 1.);
        }
        assert_eq!(pulse.read(&drum, 4, 0, now).trace, 0.);
    }

    #[test]
    fn held_and_releasing_pads_keep_legible_labels_in_each_theme() {
        for mode in [ThemeMode::DarkStudio, ThemeMode::WarmLight] {
            for accent in Accent::ALL {
                let mut p = StudioTheme::new(mode).palette;
                p.accent = accent;
                for (fill, ink) in [
                    (p.arena_teal(), p.arena_teal_bright()),
                    (p.arena_amber(), p.arena_amber_text()),
                ] {
                    for down in [false, true] {
                        let face = Face {
                            down,
                            level: 1.,
                            trace: 0.,
                        };
                        let (surface, _) = face.colors(p, fill, ink, false, false);
                        assert!(p.arena_text().contrast_ratio(surface) >= 4.5);
                        let key = if down { fill } else { p.arena_well() };
                        let label = if down {
                            p.arena_active_clip_text()
                        } else {
                            ink
                        };
                        assert!(label.contrast_ratio(key) >= 4.5);
                        let quiet = face.colors(p, fill, ink, false, true);
                        assert_eq!(
                            quiet,
                            Face { level: 0., ..face }.colors(p, fill, ink, false, true)
                        );
                    }
                }
            }
        }
    }
}
