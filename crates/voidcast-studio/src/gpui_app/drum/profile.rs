//! Per-pad soundcheck settings. Only a patch is stored, never a performance,
//! a recording, a held key or an automatic player's armed state.
use super::auto::AutoSettings;
use super::{DrumPadConfig, DRUM_PADS};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::Path;

const LIMIT: u64 = 4096;
pub(super) const COUNT: usize = DRUM_PADS.len();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Patch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<u8>,
    pub manual: DrumPadConfig,
    pub auto: AutoSettings,
}

impl Patch {
    pub fn initial(pad: usize) -> Self {
        Self {
            effect: None,
            manual: DrumPadConfig::for_pad(pad),
            auto: AutoSettings {
                pad,
                ..AutoSettings::default()
            },
        }
    }

    pub fn valid(self, pad: usize) -> bool {
        let m = self.manual;
        self.effect
            .is_none_or(|kind| usize::from(kind) < crate::fx::COUNT)
            && self.auto.pad == pad
            && self.auto == self.auto.sanitized()
            && m.strength <= 200
            && m.tail <= 200
            && m.rgb <= 100
            && m.zoom <= 100
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    pub selected: usize,
    pub patches: [Patch; COUNT],
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            selected: 0,
            patches: std::array::from_fn(Patch::initial),
        }
    }
}

impl Profile {
    pub fn update(&mut self, pad: usize, patch: Patch, select: bool) -> bool {
        if pad >= COUNT || !patch.valid(pad) {
            return false;
        }
        self.patches[pad] = patch;
        if select {
            self.selected = pad;
        }
        true
    }

    fn valid(&self) -> bool {
        self.selected < COUNT
            && self
                .patches
                .iter()
                .enumerate()
                .all(|(i, patch)| patch.valid(i))
    }

    pub fn load(file: &Path) -> Self {
        let mut bytes = Vec::new();
        if std::fs::File::open(file)
            .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
            .is_err()
            || bytes.len() > LIMIT as usize
        {
            return Self::default();
        }
        serde_json::from_slice::<Self>(&bytes)
            .ok()
            .filter(Self::valid)
            .unwrap_or_default()
    }

    pub fn store(self, file: &Path) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid pad patch",
            ));
        }
        let parent = file.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let encoded = serde_json::to_vec(&self)?;
        if encoded.len() > LIMIT as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Pad profile too large",
            ));
        }
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&encoded)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(file).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui_app::drum::auto::AutoSource;

    #[test]
    fn each_pad_remembers_its_voice_but_never_restores_playing_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pads.json");
        let mut p = Profile::load(&path);
        assert_eq!(p, Profile::default());
        let mut edit = Patch::initial(7);
        edit.manual.zoom = 72;
        edit.auto.source = AutoSource::Bass;
        edit.effect = Some(24);
        edit.auto.every = 4;
        edit.auto.adaptive = false;
        assert!(p.update(7, edit, true));
        p.store(&path).unwrap();
        assert_eq!(Profile::load(&path), p);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("enabled"));
        let mut q = Patch::initial(0);
        q.manual.rgb = 0;
        assert!(p.update(0, q, false));
        p.store(&path).unwrap();
        let restored = Profile::load(&path);
        assert_eq!(restored.patches[0], q);
        assert_eq!(restored.patches[7], edit);
        assert_eq!(restored.selected, 7);
        assert_eq!(restored.patches[1], Patch::initial(1));
    }

    #[test]
    fn old_banks_stay_unmapped_and_all_effect_ids_roundtrip() {
        let mut bank = Profile::default();
        let old = serde_json::to_string(&bank).unwrap();
        assert!(!old.contains("\"effect\""));
        assert_eq!(serde_json::from_str::<Profile>(&old).unwrap(), bank);
        for id in 0..crate::fx::COUNT {
            let index = id % COUNT;
            let mut patch = bank.patches[index];
            patch.effect = Some(id as u8);
            assert!(bank.update(index, patch, false));
            let bytes = serde_json::to_vec(&bank).unwrap();
            assert!(bytes.len() as u64 <= LIMIT);
            assert_eq!(serde_json::from_slice::<Profile>(&bytes).unwrap(), bank);
        }
        let old = bank;
        let mut bad = bank.patches[3];
        bad.effect = Some(crate::fx::COUNT as u8);
        assert!(!bank.update(3, bad, true));
        assert_eq!(bank, old);
    }

    #[test]
    fn a_rejected_edit_cannot_replace_the_last_valid_bank() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pads.json");
        let mut good = Profile::default();
        for i in 0..COUNT {
            let mut patch = Patch::initial(i);
            patch.auto.source = AutoSource::Treble;
            patch.auto.sensitivity = 200;
            patch.auto.strength = 127;
            patch.manual = DrumPadConfig {
                strength: 200,
                tail: 200,
                rgb: 100,
                zoom: 100,
            };
            assert!(good.update(i, patch, true));
        }
        good.store(&path).unwrap();
        let mut invalid = good;
        invalid.patches[2].manual.zoom = 101;
        assert!(!good.update(2, invalid.patches[2], true));
        assert!(invalid.store(&path).is_err());
        assert_eq!(Profile::load(&path), good);
        assert_eq!(good.selected, COUNT - 1);
    }

    #[test]
    fn malformed_patch_never_retargets_a_different_key() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("pads.json");
        let mut p = Profile::default();
        let mut x = Patch::initial(3);
        assert!(!p.update(4, x, true));
        assert!(!p.update(COUNT, x, true));
        x.manual.strength = 201;
        assert!(!p.update(3, x, true));
        assert_eq!(p, Profile::default());
        p.patches[2].auto.every = 0;
        assert!(p.store(&file).is_err());
        std::fs::write(&file, serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(Profile::load(&file), Profile::default());
        let valid = Profile {
            selected: 6,
            ..Profile::default()
        };
        let mut bytes = serde_json::to_vec(&valid).unwrap();
        bytes.resize(LIMIT as usize + 1, b' ');
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(Profile::load(&file), Profile::default());
    }
}
