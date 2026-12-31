//! Three local, explicitly recalled MIDI maps. Never restore device selection,
//! Learn state, pickup latches, held pads or any other performance state.
use super::{default_user_midi_router, UserMidiRouter};
use crate::real_midi::{MidiBinding, MidiMsgKind};
use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io::{ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

// Even a fully mapped two-deck desk fits well below this bound.
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Slot {
    A,
    B,
    C,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MemoryError {
    Missing,
    Occupied,
    Changed,
    Invalid,
    Io,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SaveStep {
    Saved,
    Review(PhraseSave),
}

/// A plain overwrite confirmation is never valid for a map containing
/// phrase buttons. Pin both sides of the edit until the user chooses.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PhraseSave {
    slot: Slot,
    incoming: String,
    original: Option<String>,
    pub(super) legacy: bool,
    pub(super) spare: Option<Slot>,
}

impl PhraseSave {
    fn prepare(home: &Path, slot: Slot, incoming: String) -> Result<Self, MemoryError> {
        let (original, legacy) = match slot.read_in(home) {
            Ok(raw) => {
                let (_, with_phrases) = checked_json(&raw)?;
                (Some(raw), !with_phrases)
            }
            Err(MemoryError::Missing) => (None, false),
            Err(err) => return Err(err),
        };
        let spare = if legacy {
            let folder = home.join("midi");
            [Slot::A, Slot::B, Slot::C]
                .into_iter()
                .find(|s| *s != slot && matches!(metadata(&s.path(&folder)), Ok(None)))
        } else {
            None
        };
        Ok(Self {
            slot,
            incoming,
            original,
            legacy,
            spare,
        })
    }

    pub(super) fn occupied(&self) -> bool {
        self.original.is_some()
    }

    pub(super) fn matches(&self, slot: Slot, router: &UserMidiRouter) -> bool {
        self.slot == slot && self.incoming == router.export_json()
    }

    pub(super) fn confirm(self, dest: Slot) -> Result<(), MemoryError> {
        self.confirm_in(&crate::preferences::studio_dir(), dest)
    }

    fn confirm_in(self, home: &Path, dest: Slot) -> Result<(), MemoryError> {
        let expected = if self.slot == dest {
            self.original.as_deref()
        } else if self.spare == Some(dest) {
            None
        } else {
            return Err(MemoryError::Changed);
        };
        dest.publish(home, &self.incoming, expected.is_some(), expected)
            .map_err(|err| match err {
                MemoryError::Occupied => MemoryError::Changed,
                other => other,
            })
    }
}

impl Slot {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
        }
    }

    /// Only called after reviewing the contained targets. A package can create
    /// a new local memory, but can never replace or activate an existing map.
    pub(super) fn store_package(self, json: &str) -> Result<(), MemoryError> {
        self.store_package_in(&crate::preferences::studio_dir(), json)
    }

    fn store_package_in(self, home: &Path, json: &str) -> Result<(), MemoryError> {
        let (data, _) = checked_json(json)?;
        self.publish(home, &data, false, None)
    }

    pub(super) fn save(self, json: &str, overwrite: bool) -> Result<SaveStep, MemoryError> {
        self.save_in(&crate::preferences::studio_dir(), json, overwrite)
    }

    pub(super) fn load(self) -> Result<String, MemoryError> {
        self.load_in(&crate::preferences::studio_dir())
    }

    fn path(self, directory: &Path) -> PathBuf {
        directory.join(format!("{}.json", self.label()))
    }

    fn save_in(self, home: &Path, json: &str, overwrite: bool) -> Result<SaveStep, MemoryError> {
        let (data, with_phrases) = checked_json(json)?;
        if with_phrases {
            return PhraseSave::prepare(home, self, data).map(SaveStep::Review);
        }
        self.publish(home, &data, overwrite, None)?;
        Ok(SaveStep::Saved)
    }

    fn publish(
        self,
        home: &Path,
        data: &str,
        overwrite: bool,
        expected: Option<&str>,
    ) -> Result<(), MemoryError> {
        let directory = home.join("midi");
        fs::create_dir_all(&directory).map_err(|_| MemoryError::Io)?;
        check_directory(&directory)?;
        let path = self.path(&directory);
        if let Some(meta) = metadata(&path)? {
            if !meta.is_file() {
                return Err(MemoryError::Invalid);
            }
            if !overwrite {
                return Err(MemoryError::Occupied);
            }
        }
        let mut temp = NamedTempFile::new_in(&directory).map_err(|_| MemoryError::Io)?;
        temp.write_all(data.as_bytes())
            .map_err(|_| MemoryError::Io)?;
        temp.flush().map_err(|_| MemoryError::Io)?;
        temp.as_file().sync_all().map_err(|_| MemoryError::Io)?;

        // Verify the exact file before publishing. No failed validation or
        // partial write can replace the user's last good map.
        temp.as_file_mut().rewind().map_err(|_| MemoryError::Io)?;
        let written = read_bounded(temp.as_file_mut())?;
        if written != data || checked_json(&written)?.0 != data {
            return Err(MemoryError::Io);
        }
        if overwrite {
            // An atomic rename alone doesn't serialize two already-confirmed
            // writers. Keep the lock outside the three user-visible slots.
            let _guard = overwrite_lock(home)?;
            if let Some(original) = expected {
                if self.read_in(home).as_deref() != Ok(original) {
                    return Err(MemoryError::Changed);
                }
            }
            temp.persist(path).map_err(|_| MemoryError::Io)?;
        } else {
            // The early metadata check alone cannot protect against two
            // Studio windows saving a previously empty slot at the same time.
            temp.persist_noclobber(path)
                .map_err(|err| match err.error.kind() {
                    ErrorKind::AlreadyExists => MemoryError::Occupied,
                    _ => MemoryError::Io,
                })?;
        }
        Ok(())
    }

    fn load_in(self, home: &Path) -> Result<String, MemoryError> {
        let (canonical, _) = checked_json(&self.read_in(home)?)?;
        Ok(canonical)
    }

    fn read_in(self, home: &Path) -> Result<String, MemoryError> {
        let directory = home.join("midi");
        check_directory(&directory)?;
        let path = self.path(&directory);
        let meta = metadata(&path)?.ok_or(MemoryError::Missing)?;
        if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
            return Err(MemoryError::Invalid);
        }
        let mut file = File::open(path).map_err(|err| match err.kind() {
            ErrorKind::NotFound => MemoryError::Missing,
            _ => MemoryError::Io,
        })?;
        read_bounded(&mut file)
    }
}

fn overwrite_lock(home: &Path) -> Result<File, MemoryError> {
    let path = home.join("midi-maps.lock");
    if metadata(&path)?.is_some_and(|meta| !meta.is_file()) {
        return Err(MemoryError::Invalid);
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| MemoryError::Io)?;
    lock.try_lock().map_err(|_| MemoryError::Changed)?;
    Ok(lock)
}

fn check_directory(path: &Path) -> Result<(), MemoryError> {
    match metadata(path)? {
        Some(meta) if meta.is_dir() => Ok(()),
        Some(_) => Err(MemoryError::Invalid),
        None => Err(MemoryError::Missing),
    }
}

// Do not silently follow a slot symlink, or a Windows junction in place of
// the local MIDI folder. The configured Studio home itself is user-selected.
fn metadata(path: &Path) -> Result<Option<Metadata>, MemoryError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(MemoryError::Io),
    };
    if meta.file_type().is_symlink() {
        return Err(MemoryError::Invalid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Err(MemoryError::Invalid);
        }
    }
    Ok(Some(meta))
}

fn read_bounded(file: &mut File) -> Result<String, MemoryError> {
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| MemoryError::Io)?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(MemoryError::Invalid);
    }
    String::from_utf8(bytes).map_err(|_| MemoryError::Invalid)
}

// Ask the actual Learn path to reproduce the binding, without connecting to
// a port or dispatching to Program. This follows the desk's current safety
// rules, including note releases on a master fader and wheel recentering.
fn reproducible(binding: &MidiBinding) -> bool {
    let channel = binding.channel - 1; // validated by import_json
    let packet = match binding.kind {
        MidiMsgKind::NoteOn => [0x90 | channel, binding.number, 127],
        MidiMsgKind::ControlChange => [0xb0 | channel, binding.number, 127],
        MidiMsgKind::PitchBend => [0xe0 | channel, 0, 96],
    };
    let mut scratch = UserMidiRouter::new();
    scratch.arm_learn(binding.target);
    scratch.ingest_bytes(packet).is_empty()
        && scratch.armed_target().is_none()
        && scratch.bindings() == std::slice::from_ref(binding)
}

pub(super) fn checked_json(json: &str) -> Result<(String, bool), MemoryError> {
    if json.is_empty() || json.len() > MAX_BYTES {
        return Err(MemoryError::Invalid);
    }
    let mut candidate = UserMidiRouter::new();
    candidate
        .import_json(json)
        .map_err(|_| MemoryError::Invalid)?;

    // The general importer permits deliberately shared controls and legacy
    // curves. A desk memory only admits exact factory entries or Learn output.
    let factory = default_user_midi_router();
    let mut occupied = HashSet::new();
    for b in candidate.bindings() {
        let number = if b.kind == MidiMsgKind::PitchBend {
            0
        } else {
            b.number
        };
        if !occupied.insert((b.channel, b.kind, number))
            || !(factory.bindings().contains(b) || reproducible(b))
        {
            return Err(MemoryError::Invalid);
        }
    }

    // A truncated object must not silently inherit defaults (e.g. note 0).
    // Ignore whitespace and field order, but require all exported fields.
    // A deliberately empty bindings list is a valid, silent controller map.
    let canonical = candidate.export_json();
    let parse =
        |s: &str| serde_json::from_str::<serde_json::Value>(s).map_err(|_| MemoryError::Invalid);
    if canonical.len() > MAX_BYTES || parse(json)? != parse(&canonical)? {
        return Err(MemoryError::Invalid);
    }
    let mut restored = UserMidiRouter::new();
    restored
        .import_json(&canonical)
        .map_err(|_| MemoryError::Invalid)?;
    if restored.bindings() != candidate.bindings() {
        return Err(MemoryError::Invalid);
    }
    let with_phrases = candidate.bindings().iter().any(|b| b.target.is_phrase());
    Ok((canonical, with_phrases))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::{MidiBindMode, MidiTarget};

    #[test]
    fn package_install_never_overwrites_or_touches_the_active_map() {
        let dir = tempfile::tempdir().unwrap();
        let map = learned();
        let data = map.export_json();
        let slot = Slot::C;
        assert!(slot.store_package_in(dir.path(), "{}").is_err());
        assert!(!dir.path().join("midi").exists());
        slot.store_package_in(dir.path(), &data).unwrap();
        assert_eq!(
            slot.store_package_in(dir.path(), &UserMidiRouter::new().export_json()),
            Err(MemoryError::Occupied)
        );
        assert_eq!(slot.load_in(dir.path()).unwrap(), data);
        assert_eq!(map.export_json(), data);
    }

    fn learned() -> UserMidiRouter {
        let mut router = UserMidiRouter::new();
        for (target, raw) in [
            (MidiTarget::Crossfader, [0xe0, 100, 65]),
            (MidiTarget::MasterOpacity, [0xbf, 75, 99]),
            (MidiTarget::ClipTrigger(3, 10), [0x9f, 75, 1]),
            (MidiTarget::LayerBypass(4), [0xb1, 75, 64]),
            (MidiTarget::DrumPad(2), [0x91, 75, 110]),
            (MidiTarget::Blackout, [0x90, 82, 100]),
        ] {
            router.arm_learn(target);
            assert!(router.ingest_bytes(raw).is_empty());
            assert!(router.armed_target().is_none());
        }
        router
    }

    #[test]
    fn factory_learned_and_explicit_empty_maps_round_trip_independently() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        assert_eq!(Slot::A.load_in(root), Err(MemoryError::Missing));
        assert!(!root.join("midi").exists());
        let factory = default_user_midi_router().export_json();
        let custom = learned().export_json();
        let empty = UserMidiRouter::new().export_json();
        Slot::A.save_in(root, &factory, false).unwrap();
        Slot::B.save_in(root, &custom, false).unwrap();
        Slot::C.save_in(root, r#"{"bindings":[]}"#, false).unwrap();
        assert_eq!(Slot::A.load_in(root).unwrap(), factory);
        assert_eq!(Slot::B.load_in(root).unwrap(), custom);
        assert_eq!(Slot::C.load_in(root).unwrap(), empty);
        assert_eq!(
            Slot::A.save_in(root, &empty, false),
            Err(MemoryError::Occupied)
        );
        assert_eq!(Slot::A.load_in(root).unwrap(), factory);
        Slot::A.save_in(root, &empty, true).unwrap();
        assert_eq!(Slot::A.load_in(root).unwrap(), empty);
        assert_eq!(Slot::B.load_in(root).unwrap(), custom);
        assert_eq!(fs::read_dir(root.join("midi")).unwrap().count(), 3);
    }

    fn learn_phrase(target: MidiTarget) -> UserMidiRouter {
        let mut router = learned();
        router.arm_learn(target);
        assert!(router.ingest_bytes([0x93, 65, 111]).is_empty());
        assert_eq!(router.armed_target(), None);
        assert!(router.bindings().iter().any(|b| b.target == target));
        router
    }

    fn review(home: &Path, slot: Slot, router: &UserMidiRouter) -> PhraseSave {
        let SaveStep::Review(prompt) = slot.save_in(home, &router.export_json(), false).unwrap()
        else {
            panic!("a phrase mapping must never save without consent");
        };
        prompt
    }

    #[test]
    fn each_phrase_target_requires_consent_even_on_an_empty_slot() {
        for target in [
            MidiTarget::PhrasePlay(0),
            MidiTarget::PhraseFill(3),
            MidiTarget::PhraseStop,
        ] {
            let home = tempfile::tempdir().unwrap();
            let root = home.path();
            let mut router = learn_phrase(target);
            let prompt = review(root, Slot::A, &router);
            assert!(!prompt.occupied());
            assert!(!prompt.legacy);
            assert_eq!(prompt.spare, None);
            assert!(!root.join("midi").exists());
            assert!(prompt.matches(Slot::A, &router));
            assert!(!prompt.matches(Slot::B, &router));
            prompt.confirm_in(root, Slot::A).unwrap();
            assert_eq!(Slot::A.load_in(root).unwrap(), router.export_json());

            let prompt = review(root, Slot::A, &router);
            assert!(prompt.occupied() && !prompt.legacy);
            router.remove_binding(&target);
            assert!(!prompt.matches(Slot::A, &router));
            // Learning, unbinding or abandoning the prompt never writes a map.
            assert_ne!(Slot::A.load_in(root).unwrap(), router.export_json());
            assert_eq!(
                Slot::A.save_in(root, &router.export_json(), false),
                Err(MemoryError::Occupied)
            );
            assert_eq!(
                Slot::A.save_in(root, &router.export_json(), true),
                Ok(SaveStep::Saved)
            );
            assert_eq!(Slot::A.load_in(root).unwrap(), learned().export_json());
        }
    }

    #[test]
    fn legacy_bank_offers_an_empty_alternative_without_overwriting_either_slot() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let original = learned().export_json();
        let router = learn_phrase(MidiTarget::PhrasePlay(2));
        Slot::A.save_in(root, &original, false).unwrap();
        let prompt = review(root, Slot::A, &router);
        assert!(prompt.legacy);
        assert_eq!(prompt.spare, Some(Slot::B));
        assert_eq!(prompt.confirm_in(root, Slot::C), Err(MemoryError::Changed));
        let stale = review(root, Slot::A, &router);
        review(root, Slot::A, &router)
            .confirm_in(root, Slot::B)
            .unwrap();
        assert_eq!(stale.confirm_in(root, Slot::B), Err(MemoryError::Changed));
        assert_eq!(Slot::A.load_in(root).unwrap(), original);
        assert_eq!(Slot::B.load_in(root).unwrap(), router.export_json());
        assert_eq!(Slot::C.load_in(root), Err(MemoryError::Missing));
    }

    #[test]
    fn full_banks_can_be_replaced_after_review_but_never_with_a_stale_approval() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let original = learned().export_json();
        for slot in [Slot::A, Slot::B, Slot::C] {
            slot.save_in(root, &original, false).unwrap();
        }
        let a = learn_phrase(MidiTarget::PhrasePlay(0));
        let b = learn_phrase(MidiTarget::PhraseFill(1));
        let stale = review(root, Slot::C, &a);
        // A normal overwrite click doesn't authorize a compatibility change.
        let SaveStep::Review(prompt) = Slot::C.save_in(root, &b.export_json(), true).unwrap()
        else {
            panic!("expected compatibility warning");
        };
        assert!(prompt.legacy && prompt.occupied());
        assert_eq!(prompt.spare, None);
        assert_eq!(Slot::C.load_in(root).unwrap(), original);
        prompt.confirm_in(root, Slot::C).unwrap();
        assert_eq!(stale.confirm_in(root, Slot::C), Err(MemoryError::Changed));
        assert_eq!(Slot::C.load_in(root).unwrap(), b.export_json());
        review(root, Slot::C, &a).confirm_in(root, Slot::C).unwrap();
        assert_eq!(Slot::C.load_in(root).unwrap(), a.export_json());
        assert_eq!(Slot::A.load_in(root).unwrap(), original);
        assert_eq!(Slot::B.load_in(root).unwrap(), original);
    }

    #[test]
    fn a_missing_or_damaged_original_does_not_reuse_a_previous_confirmation() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let router = learn_phrase(MidiTarget::PhraseStop);
        let original = learned().export_json();
        Slot::B.save_in(root, &original, false).unwrap();
        let pending = review(root, Slot::B, &router);
        let file = root.join("midi/B.json");
        fs::remove_file(&file).unwrap();
        assert_eq!(pending.confirm_in(root, Slot::B), Err(MemoryError::Changed));
        assert!(!file.exists());
        fs::write(&file, "newer or incomplete").unwrap();
        assert_eq!(
            Slot::B.save_in(root, &router.export_json(), false),
            Err(MemoryError::Invalid)
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "newer or incomplete");
    }

    #[test]
    fn two_windows_cannot_both_claim_a_new_memory() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let first = learned().export_json();
        let second = default_user_midi_router().export_json();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| Slot::B.save_in(root, &first, false));
            let other = Slot::B.save_in(root, &second, false);
            let result = writer.join().unwrap();
            let stored = Slot::B.load_in(root).unwrap();
            match (result, other) {
                (Ok(SaveStep::Saved), Err(MemoryError::Occupied)) => assert_eq!(stored, first),
                (Err(MemoryError::Occupied), Ok(SaveStep::Saved)) => assert_eq!(stored, second),
                unexpected => panic!("expected just one successful save: {unexpected:?}"),
            }
        });
    }

    #[test]
    fn unsafe_legacy_bindings_are_rejected_without_changing_the_general_importer() {
        let home = tempfile::tempdir().unwrap();
        let original = learned().export_json();
        Slot::C.save_in(home.path(), &original, false).unwrap();
        let base = learned().bindings()[1].clone();
        let mut unsafe_maps = Vec::new();
        for b in [
            MidiBinding {
                kind: MidiMsgKind::NoteOn,
                ..base.clone()
            },
            MidiBinding {
                pickup: false,
                ..base.clone()
            },
            MidiBinding {
                invert: true,
                ..base.clone()
            },
            MidiBinding {
                max: 0.,
                ..base.clone()
            },
            MidiBinding {
                mode: MidiBindMode::Relative,
                ..base.clone()
            },
            MidiBinding {
                target: MidiTarget::Blackout,
                kind: MidiMsgKind::PitchBend,
                number: 0,
                mode: MidiBindMode::Toggle,
                pickup: false,
                ..base.clone()
            },
        ] {
            let mut router = UserMidiRouter::new();
            router.upsert_binding(b);
            unsafe_maps.push(router.export_json());
        }
        for (raw, first, second) in [
            ([0x90, 82, 127], MidiTarget::Blackout, MidiTarget::Freeze),
            (
                [0xb0, 8, 64],
                MidiTarget::Crossfader,
                MidiTarget::MasterOpacity,
            ),
            (
                [0xe0, 0, 80],
                MidiTarget::Crossfader,
                MidiTarget::MasterOpacity,
            ),
        ] {
            let mut router = UserMidiRouter::new();
            let mut other = UserMidiRouter::new();
            router.arm_learn(first);
            router.ingest_bytes(raw);
            other.arm_learn(second);
            other.ingest_bytes(raw);
            router.upsert_binding(other.bindings()[0].clone());
            unsafe_maps.push(router.export_json());
        }
        for map in unsafe_maps {
            UserMidiRouter::new().import_json(&map).unwrap();
            assert_eq!(
                Slot::C.save_in(home.path(), &map, true),
                Err(MemoryError::Invalid)
            );
            assert_eq!(Slot::C.load_in(home.path()).unwrap(), original);
            fs::write(home.path().join("midi/B.json"), &map).unwrap();
            assert_eq!(Slot::B.load_in(home.path()), Err(MemoryError::Invalid));
        }
    }

    #[test]
    fn malformed_or_oversized_data_never_replaces_a_good_map() {
        let home = tempfile::tempdir().unwrap();
        let good = learned().export_json();
        let root = home.path();
        Slot::A.save_in(root, &good, false).unwrap();
        for bad in [
            String::new(),
            " ".repeat(MAX_BYTES + 1),
            r#"{"bindings":[],"device":"not a mapping"}"#.to_owned(),
            good.replace("\"number\":75,", ""),
            good.replace("\"channel\":16", "\"channel\":17"),
            good[..good.len() / 2].to_owned(),
        ] {
            assert_eq!(Slot::A.save_in(root, &bad, true), Err(MemoryError::Invalid));
            assert_eq!(Slot::A.load_in(root).unwrap(), good);
            fs::write(root.join("midi/B.json"), bad).unwrap();
            assert_eq!(Slot::B.load_in(root), Err(MemoryError::Invalid));
        }
        fs::write(root.join("midi/B.json"), [0xff, 0xfe]).unwrap();
        assert_eq!(Slot::B.load_in(root), Err(MemoryError::Invalid));
        fs::create_dir(root.join("midi/C.json")).unwrap();
        assert_eq!(Slot::C.load_in(root), Err(MemoryError::Invalid));
        assert_eq!(
            Slot::C.save_in(root, &good, true),
            Err(MemoryError::Invalid)
        );
        assert!(root.join("midi/C.json").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn linked_slots_and_directories_are_never_followed() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let good = learned().export_json();
        Slot::A.save_in(other.path(), &good, false).unwrap();
        symlink(other.path().join("midi"), home.path().join("midi")).unwrap();
        assert_eq!(Slot::A.load_in(home.path()), Err(MemoryError::Invalid));
        assert_eq!(
            Slot::A.save_in(home.path(), &good, true),
            Err(MemoryError::Invalid)
        );
        symlink(
            other.path().join("midi/A.json"),
            other.path().join("midi/B.json"),
        )
        .unwrap();
        assert_eq!(Slot::B.load_in(other.path()), Err(MemoryError::Invalid));
        assert_eq!(
            Slot::B.save_in(other.path(), &good, true),
            Err(MemoryError::Invalid)
        );
    }
}
