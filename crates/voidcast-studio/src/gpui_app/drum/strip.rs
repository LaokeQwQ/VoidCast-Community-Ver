//! Side controls only. Keep the eight performance pads in their existing row.
use super::{DrumLoopMode, LoopAction, VoidCastStudioView, auto::AutoSource};

pub(super) struct SideKeys {
    pub left: f32,
    pub right: f32,
    pub automatic: f32,
    pub height: f32,
}

impl SideKeys {
    pub(super) fn at(width: f32, expanded: bool) -> Self {
        let narrow = width < 1160.;
        Self {
            left: if narrow { 96. } else { 108. },
            right: if narrow { 218. } else { 244. },
            automatic: if narrow { 94. } else { 106. },
            height: if expanded { 34. } else { 29. },
        }
    }
}

// Song chooses pads per hit. All other sources address exactly one pad.
pub(super) fn trigger(source: AutoSource, key: &str, english: bool) -> String {
    let (zh, en) = match source {
        AutoSource::Song => return String::from(crate::msg::get(english, crate::msg::performance::SONG_FX)),
        AutoSource::Audio => crate::msg::performance::AUDIO,
        AutoSource::Bpm => ("BPM", "BPM"),
        AutoSource::Drum => crate::msg::shared::DRUM,
        AutoSource::Inst => crate::msg::shared::INST,
        AutoSource::Vocal => crate::msg::shared::VOCAL,
        AutoSource::Bass => crate::msg::shared::BASS,
        AutoSource::Kick => crate::msg::shared::KICK,
        AutoSource::Snare => crate::msg::shared::SNARE,
        AutoSource::Hats => crate::msg::shared::HATS,
        AutoSource::Mids => crate::msg::shared::MIDS,
        AutoSource::Treble => crate::msg::shared::HIGH,
    };
    format!("{} → {key}", if english { en } else { zh })
}

impl VoidCastStudioView {
    pub(super) fn loop_help(&self, action: LoopAction, mode: DrumLoopMode) -> &'static str {
        use LoopAction::*;
        match action {
            Arm if self.auto_drum.enabled() => self.tr(crate::msg::performance::STOPS_AUTO_FX_FIRST_HIT_STARTS),
            Arm if mode == DrumLoopMode::Stopped => self.tr(crate::msg::performance::FIRST_HIT_REPLACES_LOOP_CANCEL_BEFORE),
            Arm => self.tr(crate::msg::performance::FIRST_HIT_STARTS_RECORDING_FOUR_BEATS),
            Stop if mode == DrumLoopMode::Armed => self.tr(crate::msg::performance::DISARM_WITHOUT_REPLACING_PREVIOUS_LOOP),
            Stop if mode == DrumLoopMode::Recording => self.tr(crate::msg::performance::KEEP_HITS_SO_FAR_REST_BAR),
            Stop => self.tr(crate::msg::performance::STOP_PLAYBACK_KEEP_LOOP),
            Play if self.auto_drum.enabled() => self.tr(crate::msg::performance::STOP_AUTO_FX_PLAY_LOOP_NOW),
            Play => self.tr(crate::msg::performance::PLAY_LOOP_FROM_START),
            Clear => self.tr(crate::msg::performance::CLEAR_LOOP_NOT_SAVED_PHRASES),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_target_is_visible_only_for_fixed_routes() {
        assert_eq!(trigger(AutoSource::Song, "Q", false), "跟歌演奏");
        assert_eq!(trigger(AutoSource::Song, "Q", true), "Song FX");
        assert_eq!(trigger(AutoSource::Audio, "W", false), "跟拍 → W");
        assert_eq!(trigger(AutoSource::Drum, "U", false), "鼓组 → U");
        assert_eq!(trigger(AutoSource::Bpm, "O", true), "BPM → O");
        assert_eq!(trigger(AutoSource::Vocal, "P", true), "Vocal → P");
    }

    #[test]
    fn side_buttons_share_height_and_leave_eight_full_pads() {
        for width in [960., 1024., 1159., 1160., 1280., 1920.] {
            for expanded in [false, true] {
                let keys = SideKeys::at(width, expanded);
                assert_eq!(keys.height * 2. + 4., if expanded { 72. } else { 62. });
                assert!(keys.right - keys.automatic - 4. >= 120.);
                // Outer padding, two gutters and seven pad gaps.
                let free = width - keys.left - keys.right - 16. - 14. - 7. * 4.;
                assert!(free / 8. >= 72.);
            }
        }
    }
}
