//! Small, declarative Studio profiles. Do not evaluate, extract, or open anything
//! referenced by a package. Only a *copy* of one validated payload can leave here.
use super::super::{Look, UserMidiRouter, midi_memory, user_files};
use crate::{
    fx::{Rack, library::Entry},
    real_midi::DrumPhrase,
    voidpkg::{self, Kind},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "profile",
    content = "content",
    rename_all = "kebab-case",
    deny_unknown_fields
)]
pub(super) enum Template {
    LookV1(Look),
    RackV1(Entry),
    GestureV1(DrumPhrase),
}

#[derive(Debug)]
pub(super) struct Mapping {
    pub json: String,
    pub count: usize,
    pub phrases: bool,
    pub targets: Vec<(String, String)>,
}

#[derive(Debug)]
pub(super) enum Item {
    Scene(Look),
    Filter(Entry, Rack),
    Gesture(DrumPhrase),
    Map(Mapping),
}

pub(super) struct Inspection {
    pub name: String,
    pub item: Item,
    pub source: Option<Origin>,
}

pub(super) enum Origin {
    Package(PackageOrigin),
    PresetFile,
}

pub(super) struct PackageOrigin {
    pub author: String,
    pub license: String,
    pub id: String,
    pub version: String,
    pub hash: String,
}

type Outcome<T> = Result<T, &'static str>;
fn text(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}

fn invalid(en: bool) -> &'static str {
    text(
        en,
        crate::msg::exchange::UNKNOWN_TEMPLATE_UNSUPPORTED_CONTROLS.0, crate::msg::exchange::UNKNOWN_TEMPLATE_UNSUPPORTED_CONTROLS.1,
    )
}

impl Item {
    pub fn filter(entry: Entry, en: bool) -> Outcome<Self> {
        let rack = entry.rack().map_err(|_| invalid(en))?;
        Ok(Self::Filter(entry, rack))
    }

    pub fn mapping(data: &str, en: bool) -> Outcome<Self> {
        let err = text(
            en,
            crate::msg::exchange::INCOMPLETE_CONFLICTING_UNSUPPORTED_MIDI_MAPPING.0, crate::msg::exchange::INCOMPLETE_CONFLICTING_UNSUPPORTED_MIDI_MAPPING.1,
        );
        let (json, phrases) = midi_memory::checked_json(data).map_err(|_| err)?;
        let mut router = UserMidiRouter::new();
        router.import_json(&json).map_err(|_| err)?;
        let count = router.bindings().len();
        if count == 0 {
            return Err(text(en, crate::msg::exchange::MAP_EMPTY.0, crate::msg::exchange::MAP_EMPTY.1));
        }
        let targets = router
            .bindings()
            .iter()
            .map(|b| {
                (
                    format!(
                        "{} · {}",
                        b.target.label_ui(false),
                        router
                            .describe_binding_ui(&b.target, false)
                            .unwrap_or_default()
                    ),
                    format!(
                        "{} · {}",
                        b.target.label_ui(true),
                        router
                            .describe_binding_ui(&b.target, true)
                            .unwrap_or_default()
                    ),
                )
            })
            .collect();
        Ok(Self::Map(Mapping {
            json,
            count,
            phrases,
            targets,
        }))
    }

    fn read(kind: Kind, data: &[u8], en: bool) -> Outcome<Self> {
        if kind == Kind::ControllerMap {
            return Self::mapping(std::str::from_utf8(data).map_err(|_| invalid(en))?, en);
        }
        if data.len() > 128 * 1024 {
            return Err(invalid(en));
        }
        match serde_json::from_slice(data).map_err(|_| invalid(en))? {
            Template::LookV1(look) => {
                look.validate().map_err(|_| invalid(en))?;
                Ok(Self::Scene(look))
            }
            Template::RackV1(entry) => Self::filter(entry, en),
            Template::GestureV1(phrase) => Ok(Self::Gesture(phrase)),
        }
    }

    /// Adjust the dry/wet amount of each effect, keeping relative balance
    /// and all timing/automation data intact. Never touch a live rack.
    pub fn scaled(&self, mix: u8) -> Option<Entry> {
        let Self::Filter(entry, rack) = self else {
            return None;
        };
        match mix {
            100 => Some(entry.clone()),
            1..=99 => {
                let mut edited = rack.clone();
                for fx in &mut edited {
                    fx.opacity *= f32::from(mix) / 100.;
                }
                let base: String = entry.name.chars().take(42).collect();
                Entry::create(&format!("{} · {mix}%", base.trim_end()), &edited).ok()
            }
            _ => None,
        }
    }

    fn wire(&self, mix: u8, en: bool) -> Outcome<(Kind, Vec<u8>)> {
        let payload = match self {
            Self::Map(map) => return Ok((Kind::ControllerMap, map.json.as_bytes().to_vec())),
            Self::Gesture(phrase) => Template::GestureV1(phrase.clone()),
            Self::Scene(look) => Template::LookV1(look.clone()),
            Self::Filter(..) => Template::RackV1(self.scaled(mix).ok_or_else(|| invalid(en))?),
        };
        Ok((
            Kind::ShowTemplate,
            serde_json::to_vec(&payload).map_err(|_| invalid(en))?,
        ))
    }
}

impl Inspection {
    pub fn create(name: String, item: Item) -> Self {
        Self {
            name,
            item,
            source: None,
        }
    }
    pub fn encode(&self, mix: u8, en: bool) -> Outcome<Vec<u8>> {
        let (kind, payload) = self.item.wire(mix, en)?;
        let title = self.item.scaled(mix).map(|e| e.name);
        let name = title.as_deref().unwrap_or(&self.name);
        let bytes = voidpkg::encode(kind, name, &payload).map_err(|e| e.message(en))?;
        // Never export something this client itself would reject.
        Self::decode(&bytes, en)?;
        Ok(bytes)
    }

    fn decode(bytes: &[u8], en: bool) -> Outcome<Self> {
        let pack = voidpkg::decode(bytes).map_err(|e| e.message(en))?;
        Self::from_package(pack, en)
    }

    pub(super) fn from_package(pack: voidpkg::Package, en: bool) -> Outcome<Self> {
        let item = Item::read(pack.kind, &pack.payload, en)?;
        Ok(Self {
            name: pack.name,
            item,
            source: Some(Origin::Package(PackageOrigin {
                author: pack.author,
                license: pack.license,
                id: pack.id,
                version: pack.version,
                hash: pack.sha256,
            })),
        })
    }
}

fn extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("voidpkg"))
}

pub(super) fn inspect(path: &Path, en: bool) -> Outcome<Inspection> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("voidfx"))
    {
        // Use the same regular-file, 24 KiB, schema and effect checks as
        // Presets & save. Plain FX data has no package identity or checksum.
        let entry = Entry::open(path).map_err(|_| {
            text(
                en,
                crate::msg::exchange::CANNOT_READ_VOIDFX_PRESET_CHECK_FILE.0, crate::msg::exchange::CANNOT_READ_VOIDFX_PRESET_CHECK_FILE.1,
            )
        })?;
        return Ok(Inspection {
            name: entry.name.clone(),
            item: Item::filter(entry, en)?,
            source: Some(Origin::PresetFile),
        });
    }
    if !extension(path) {
        return Err(text(
            en,
            crate::msg::exchange::SELECT_VOIDPKG_VOIDFX_FILE.0, crate::msg::exchange::SELECT_VOIDPKG_VOIDFX_FILE.1,
        ));
    }
    let err = text(
        en,
        crate::msg::exchange::CANNOT_READ_PACKAGE_TOO_LARGE.0, crate::msg::exchange::CANNOT_READ_PACKAGE_TOO_LARGE.1,
    );
    const LIMIT: u64 = voidpkg::MAX_PACKAGE_BYTES as u64;
    let meta = fs::symlink_metadata(path).map_err(|_| err)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(err);
    }
    let file = fs::File::open(path).map_err(|_| err)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| err)?;
    Inspection::decode(&bytes, en)
}

pub(super) fn publish(path: &Path, data: &[u8], en: bool) -> Outcome<()> {
    let path = if path.extension().is_none() {
        path.with_extension("voidpkg")
    } else {
        path.to_owned()
    };
    let err = text(
        en,
        crate::msg::exchange::CHOOSE_NEW_NAME_WRITABLE_FOLDER.0, crate::msg::exchange::CHOOSE_NEW_NAME_WRITABLE_FOLDER.1,
    );
    if !extension(&path) || user_files::protected(&path) {
        return Err(text(
            en,
            crate::msg::exchange::SAVE_VOIDPKG_FILE_OUTSIDE_APPLICATION_FOLDER.0, crate::msg::exchange::SAVE_VOIDPKG_FILE_OUTSIDE_APPLICATION_FOLDER.1,
        ));
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(err)?).map_err(|_| err)?;
    file.write_all(data)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| err)?;
    file.persist_noclobber(path).map_err(|_| err)?;
    Ok(())
}
