//! Script-free .voidfx and a local bank. No media paths, device names or active buses.
use super::{validate, Effect, Rack};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

const VERSION: u8 = 1;
const MAX_ITEMS: usize = 32;
// Include sequence arrays, UTF-8 names and the additional indentation
// of pretty-printed entries inside a bank, not just standalone .voidfx files.
const MAX_ITEM_BYTES: u64 = 24 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    version: u8,
    pub name: String,
    effects: Vec<Effect>,
}

impl Entry {
    pub fn create(name: &str, effects: &Rack) -> io::Result<Self> {
        let entry = Self {
            version: VERSION,
            name: name.trim().into(),
            effects: effects.iter().map(Effect::from).collect(),
        };
        entry.rack()?;
        Ok(entry)
    }

    pub fn rack(&self) -> io::Result<Rack> {
        if self.version != VERSION
            || self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.chars().count() > 48
            || self.name.chars().any(char::is_control)
            || self.effects.is_empty()
            || self.effects.len() > super::COUNT
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.effects
            .iter()
            .map(Effect::decode)
            .collect::<Option<Rack>>()
            .filter(|fx| validate(fx))
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let entry: Self = load(path, MAX_ITEM_BYTES)?;
        entry.rack()?;
        Ok(entry)
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        self.rack()?;
        persist(path, self, false)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bank {
    version: u8,
    entries: Vec<Entry>,
}

/// A bounded, script-free local library for one Studio user.
pub struct Library {
    path: std::path::PathBuf,
    bank: Bank,
    load_error: Option<String>,
}

impl Library {
    pub fn open(path: std::path::PathBuf) -> Self {
        match Bank::load(&path) {
            Ok(bank) => Self { path, bank, load_error: None },
            Err(error) => Self { path, bank: Bank::default(), load_error: Some(error.to_string()) },
        }
    }

    pub fn entries(&self) -> &[Entry] { self.bank.entries() }
    pub fn load_error(&self) -> Option<&str> { self.load_error.as_deref() }

    pub fn reload(&mut self) -> io::Result<()> {
        self.bank = Bank::load(&self.path)?;
        self.load_error = None;
        Ok(())
    }

    pub fn save_new(&mut self, entry: Entry) -> io::Result<()> {
        if let Some(error) = &self.load_error {
            return Err(io::Error::new(io::ErrorKind::InvalidData, error.clone()));
        }
        self.bank.save_new(&self.path, entry)
    }

    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        self.bank.remove(&self.path, index)
    }
}
impl Default for Bank {
    fn default() -> Self {
        Self {
            version: VERSION,
            entries: vec![],
        }
    }
}

impl Bank {
    pub fn load(path: &Path) -> io::Result<Self> {
        let bank: Self = match load(path, MAX_ITEM_BYTES * MAX_ITEMS as u64) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let mut names = std::collections::HashSet::new();
        if bank.version != VERSION
            || bank.entries.len() > MAX_ITEMS
            || bank
                .entries
                .iter()
                .any(|it| it.rack().is_err() || !names.insert(it.name.to_lowercase()))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bank)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn save_new(&mut self, path: &Path, entry: Entry) -> io::Result<()> {
        entry.rack()?;
        if self
            .entries
            .iter()
            .any(|e| e.name.to_lowercase() == entry.name.to_lowercase())
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if self.entries.len() >= MAX_ITEMS {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let mut next = self.clone();
        next.entries.insert(0, entry);
        self.save(path, next)
    }

    pub fn remove(&mut self, path: &Path, index: usize) -> io::Result<()> {
        if index >= self.entries.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut next = self.clone();
        next.entries.remove(index);
        self.save(path, next)
    }

    fn save(&mut self, path: &Path, next: Self) -> io::Result<()> {
        // Lock a sidecar, not the bank itself: persist atomically replaces the file.
        // Keep the stale check and replacement in the same critical section.
        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(folder)?;
        }
        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".lock");
        let lock = fs::File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock()?;
        if Self::load(path)? != *self {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        persist(path, &next, true)?;
        *self = next;
        Ok(())
    }
}

fn load<T: DeserializeOwned>(path: &Path, limit: u64) -> io::Result<T> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > limit || data.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&data).map_err(|_| io::ErrorKind::InvalidData.into())
}
fn persist<T: Serialize>(path: &Path, value: &T, replace: bool) -> io::Result<()> {
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = NamedTempFile::new_in(folder)?;
    serde_json::to_writer_pretty(tmp.as_file_mut(), value)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)
    } else {
        tmp.persist_noclobber(path)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::PRESETS;
    #[test]
    fn local_bank_and_portable_preset_do_not_overwrite_other_edits() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("预设.voidfx");
        let bankfile = dir.path().join("sub/chain.json");
        let entry = Entry::create("夏夜", &PRESETS[0].rack()).unwrap();
        entry.export(&file).unwrap();
        assert_eq!(
            entry.export(&file).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let loaded = Entry::open(&file).unwrap();
        assert_eq!(loaded.rack().unwrap(), PRESETS[0].rack());
        let mut bank = Bank::load(&bankfile).unwrap();
        let mut stale = bank.clone();
        bank.save_new(&bankfile, loaded).unwrap();
        assert!(bank.save_new(&bankfile, entry.clone()).is_err());
        assert!(stale.save_new(&bankfile, entry).is_err());
        assert_eq!(bank, Bank::load(&bankfile).unwrap());
        bank.remove(&bankfile, 0).unwrap();
        assert!(Bank::load(&bankfile).unwrap().entries().is_empty());
        fs::write(&bankfile, b"??").unwrap();
        assert!(Bank::load(&bankfile).is_err());
        assert!(bank
            .save_new(&bankfile, Entry::open(&file).unwrap())
            .is_err());
        assert_eq!(fs::read(bankfile).unwrap(), b"??");
    }
    #[test]
    fn active_bank_writer_blocks_a_second_update_without_mutating_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.json");
        let guard = fs::File::create(dir.path().join("bank.json.lock")).unwrap();
        guard.try_lock().unwrap();
        let mut bank = Bank::default();
        let entry = Entry::create("Night", &PRESETS[0].rack()).unwrap();
        assert_eq!(
            bank.save_new(&path, entry.clone()).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(bank.entries().is_empty());
        assert!(!path.exists());
        drop(guard);
        bank.save_new(&path, entry).unwrap();
        assert_eq!(Bank::load(&path).unwrap(), bank);
    }

    #[test]
    fn expanded_rack_and_instrument_accents_travel_in_one_voidfx() {
        use crate::fx::{new_slot, Trigger, COUNT};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rack.voidfx");
        let triggers = [
            Trigger::Kick, Trigger::Vocal, Trigger::BassLine, Trigger::Snare, Trigger::Hats,
            Trigger::Drum, Trigger::Inst,
        ];
        let mut rack: Rack = (0..COUNT as u8).map(|i| new_slot(i).unwrap()).collect();
        for (slot, gate) in rack.iter_mut().rev().zip(triggers) {
            slot.trigger = gate;
        }
        Entry::create("全架", &rack).unwrap().export(&file).unwrap();
        assert_eq!(Entry::open(&file).unwrap().rack().unwrap(), rack);

        let mut bad = Entry::open(&file).unwrap();
        bad.effects.last_mut().unwrap().kind_id = COUNT as u8;
        assert!(bad.rack().is_err());
    }

    #[test]
    fn complete_automated_racks_roundtrip_alone_and_in_a_full_bank() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("print.voidfx");
        let bank_file = dir.path().join("library.json");
        let rack: Rack = (0..crate::fx::COUNT as u8)
            .map(|id| {
                let mut slot = crate::fx::new_slot(id).unwrap();
                slot.sequence.enabled = true;
                slot.trigger = crate::fx::Trigger::BassLine;
                slot.opacity = 0.82345676;
                slot.param_value = 1.9876543;
                slot
            })
            .collect();
        let mut bank = Bank::default();
        for i in 0..MAX_ITEMS {
            let name = format!("{i:02}{}", "映".repeat(46));
            bank.entries.push(Entry::create(&name, &rack).unwrap());
        }
        bank.entries[0].export(&file).unwrap();
        assert_eq!(Entry::open(&file).unwrap().rack().unwrap(), rack);
        persist(&bank_file, &bank, false).unwrap();
        assert_eq!(Bank::load(&bank_file).unwrap(), bank);
    }

    #[test]
    fn rejects_invalid_presets_instead_of_partially_applying() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bad.voidfx");
        let entry = Entry::create("星云", &PRESETS[2].rack()).unwrap();
        let mut bad = entry.clone();
        bad.effects.push(entry.effects[0].clone());
        assert!(bad.rack().is_err());
        bad = entry.clone();
        bad.effects[0].mod_source = 255;
        assert!(bad.rack().is_err());
        bad = entry;
        bad.effects[0].opacity = f32::NAN;
        assert!(bad.rack().is_err());
        assert!(Entry::create("", &PRESETS[3].rack()).is_err());
        fs::write(&file, vec![b' '; MAX_ITEM_BYTES as usize + 1]).unwrap();
        assert!(Entry::open(&file).is_err());
    }
}
