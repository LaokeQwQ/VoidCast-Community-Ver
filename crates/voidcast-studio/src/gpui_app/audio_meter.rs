//! UI-only snapshots. Read the same selected band and envelope as the render
//! pipeline. A dormant knob must not acquire a synthetic BPM animation.
use super::{ModSource, VoidCastStudioView};

mod smoothing;
pub(super) use smoothing::Meters;

impl VoidCastStudioView {
    pub(super) fn refresh_audio_meters(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        let reading = self.meter_inputs().map(|(raw, routed)| smoothing::Reading {
            bands: [raw.low, raw.mid, raw.high],
            bpm: raw.bpm,
            response: routed.map(|f| f.selected_level),
            pulse: routed.map_or(0., crate::gpu_preview::reaction_strength),
            controls: [
                self.gpu.control_meter(ModSource::Fft),
                self.gpu.control_meter(ModSource::Env),
            ],
        });
        #[cfg(not(any(windows, target_os = "macos")))]
        let reading = None;
        self.audio_meter.update(self.last_ui_paint, reading);
    }

    // Negative is a display-only sentinel. It suppresses the moving amber line
    // while keeping the existing mapping label available for editing.
    pub(super) fn audio_mod_level(&self, source: ModSource) -> f32 {
        match source {
            ModSource::Fft => self.audio_meter.control(false),
            ModSource::Env => self.audio_meter.control(true),
            ModSource::Bpm => {
                Some(0.5 + 0.5 * (self.workspace.arena.beat_phase * std::f32::consts::TAU).sin())
            }
            ModSource::Lfo => Some(0.5 + 0.5 * (self.elapsed_sec * 1.4).sin()),
            ModSource::None => None,
        }
        .filter(|level| level.is_finite())
        .unwrap_or(-1.)
    }
}
