//! Device-local appearance. This is intentionally not in a show, the synced
//! recommendation store, or the backwards-compatible layout preferences.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Movement {
    #[default]
    Fluid,
    Jump,
    Still,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    #[default]
    #[serde(rename = "f8")]
    Follow,
    Auto,
    Kick,
    #[serde(alias = "mid")]
    Vocal,
    Bass,
    Snare,
    #[serde(alias = "high")]
    Hats,
    Bpm,
    Drum,
    Inst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    pub movement: Movement,
    pub source: Source,
    pub gain: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            movement: Movement::Fluid,
            source: Source::Follow,
            gain: 100,
        }
    }
}

impl Settings {
    pub fn load(file: &Path) -> Self {
        let mut bytes = Vec::new();
        if std::fs::File::open(file)
            .and_then(|f| f.take(1025).read_to_end(&mut bytes))
            .is_err()
            || bytes.len() > 1024
        {
            return Self::default();
        }
        serde_json::from_slice::<Self>(&bytes)
            .ok()
            .filter(|s| (25..=200).contains(&s.gain))
            .unwrap_or_default()
    }

    fn store(self, file: &Path) -> io::Result<()> {
        let dir = file.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut pending = tempfile::NamedTempFile::new_in(dir)?;
        pending.write_all(&serde_json::to_vec(&self)?)?;
        pending.flush()?;
        pending.persist(file).map_err(|e| e.error)?;
        Ok(())
    }
}

impl VoidCastStudioView {
    pub(super) fn change_domo(&mut self, choice: Settings, cx: &mut Context<Self>) {
        if self.domo.settings == choice {
            return;
        }
        // A new source must never inherit the previous lane's pending accent.
        // Changing visual amplitude must not reset or retrigger the detector.
        if self.domo.settings.source != choice.source {
            self.domo.reset_feed();
        }
        self.domo.settings = choice;
        if choice.movement == Movement::Still {
            self.domo.motion.face = Default::default();
        }
        self.domo.last_paint = None;
        self.domo.save_error = false;
        self.domo.defer_save = true;
        self.save_domo(cx);
        cx.notify();
    }

    pub(super) fn save_domo(&mut self, cx: &mut Context<Self>) {
        if !self.domo.defer_save
            || self.domo.saving
            || self.capture_path.is_some()
            || self.workspace.mode == StudioMode::OnAir
            || self.has_outputs()
        {
            return;
        }
        // Serialize updates and collapse repeated clicks while a write runs.
        self.domo.saving = true;
        self.domo.defer_save = false;
        let settings = self.domo.settings;
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { settings.store(&studio_dir().join("domo.json")).is_ok() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.domo.saving = false;
                view.domo.save_error = !saved;
                view.save_domo(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_bands_keep_their_meaning_and_fresh_profiles_follow_f8() {
        assert_eq!(Settings::default().source, Source::Follow);
        for (old, source) in [
            ("drum", Source::Drum),
            ("inst", Source::Inst),
            ("kick", Source::Kick),
            ("snare", Source::Snare),
            ("hats", Source::Hats),
            ("mid", Source::Vocal),
            ("high", Source::Hats),
            ("bass", Source::Bass),
            ("bpm", Source::Bpm),
            ("auto", Source::Auto),
        ] {
            let json = format!(r#"{{"movement":"jump","source":"{old}","gain":125}}"#);
            let settings: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(
                settings,
                Settings {
                    movement: Movement::Jump,
                    source,
                    gain: 125
                }
            );
        }
        for source in [
            Source::Follow,
            Source::Drum,
            Source::Inst,
            Source::Kick,
            Source::Snare,
            Source::Vocal,
            Source::Hats,
        ] {
            let json = serde_json::to_string(&source).unwrap();
            assert_eq!(serde_json::from_str::<Source>(&json).unwrap(), source);
        }
    }
    #[test]
    fn settings_are_bounded_and_never_contain_show_or_device_data() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("domo.json");
        let m = Settings {
            movement: Movement::Jump,
            source: Source::Bass,
            gain: 125,
        };
        m.store(&file).unwrap();
        assert_eq!(Settings::load(&file), m);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, r#"{"movement":"jump","source":"bass","gain":125}"#);
        for bad in [
            text.replace("125", "0"),
            text.replace("125", "201"),
            text.replace("bass", "url"),
            text.replace('}', ",\"message\":0}"),
            format!("{text}{}", " ".repeat(1025)),
        ] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(Settings::load(&file), Settings::default());
        }
    }
}
