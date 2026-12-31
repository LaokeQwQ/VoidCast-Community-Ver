//! Local, data-only Look exchange for Studio. Importing never starts playback.

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) mod discovery;

use crate::smart_assist::{AssetKind, TrackRole};
use crate::workspace::{StudioMode, StudioWorkspace, DECK_COLUMNS};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

/// Bottom to top, including the fourth visible row, skipping the auxiliary row.
pub const LOOK_LAYERS: [u16; 4] = crate::workspace::STAGE_LAYERS;
pub const MAX_LOOK_BYTES: usize = 16 * 1024;
const MAX_LOCAL_LOOKS: usize = 256;
const MAX_CATALOG_BYTES: usize = 1024 * 1024;
const CATALOG_FILE: &str = "community-v1.json";
const LOCK_FILE: &str = "community-v1.lock";

/// The only wire fields. There are deliberately no media, code or URL fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Look {
    pub version: u8,
    pub name: String,
    pub author: String,
    pub tags: Vec<String>,
    pub bpm: f32,
    pub layers: [Option<u8>; 4],
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.chars().count() <= limit
        && text.trim() == text
        && !text.chars().any(char::is_control)
}

impl Look {
    /// Check before every external boundary, including programmatically created Looks.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("Unsupported Look version".into());
        }
        if !valid_text(&self.name, 64) || !valid_text(&self.author, 48) {
            return Err("Expected a name (1–64 characters) and author (1–48)".into());
        }
        if self.tags.len() > 8 || !self.tags.iter().all(|tag| valid_text(tag, 24)) {
            return Err("Use up to 8 tags, 1–24 characters each".into());
        }
        if !(40.0..=240.0).contains(&self.bpm) {
            return Err("Expected 40–240 BPM".into());
        }
        if self.layers.iter().all(Option::is_none) {
            return Err("Choose a column with a generator".into());
        }
        if self.layers.iter().flatten().any(|&id| id >= 12) {
            return Err("Unknown generator ID".into());
        }
        Ok(())
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_LOOK_BYTES {
            return Err("Look exceeds 16 KiB".into());
        }
        // Serde accepts positional arrays for named structs too. The exchange
        // format permits only a JSON object, matching the Hub's strict decoder.
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err("Expected a Look JSON object".into());
        }
        let look: Self = serde_json::from_slice(bytes)
            .map_err(|e| format!("Invalid Look JSON at {}:{}", e.line(), e.column()))?;
        look.validate()?;
        Ok(look)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        serde_json::to_vec_pretty(self).map_err(|err| err.to_string())
    }

    /// Capture only playable generators. Never export a file, local device,
    /// lyric, parked clip, or the thumbnail shader used by an effect pad.
    pub fn from_column(
        ws: &StudioWorkspace,
        col: u16,
        name: &str,
        author: &str,
        tags: Vec<String>,
    ) -> Result<Self, String> {
        if col >= ws.stage_columns() {
            return Err("Unknown column".into());
        }
        let mut layers = [None; 4];
        for (id, layer) in layers.iter_mut().zip(LOOK_LAYERS) {
            let slot = ws.clip_matrix.slot(layer, col).ok_or("Unknown column")?;
            if ws.can_trigger_remote_clip(layer, col)
                && slot.media_path.is_none()
                && slot.effect_clip.is_none()
            {
                // The local legacy orb is not part of the v1 wire format.
                *id = slot.shader_kind.filter(|id| *id < 12);
            }
        }
        let look = Self {
            version: 1,
            name: name.trim().to_owned(),
            author: author.trim().to_owned(),
            tags,
            bpm: ws.arena.bpm,
            layers,
        };
        look.validate()?;
        Ok(look)
    }

    /// Load into the matrix and select for Preview. The caller should release
    /// cached GPU media for these four slots only after this operation succeeds.
    /// BPM is a recommendation, never an automatic change to the live clock.
    pub fn stage(&self, ws: &mut StudioWorkspace, col: u16, replace: bool) -> Result<(), String> {
        self.validate()?;
        check_destination(ws, col, replace)?;
        self.prepare_tracks(ws)?;
        // Every target is now writable. Do not clear any old content until
        // every row, including the last one, has accepted its new role.
        for (id, layer) in self.layers.into_iter().zip(LOOK_LAYERS) {
            // Only explicit replacement retires preconfigured Clip FX. Staging
            // into an empty column preserves its presets, even on blank rows.
            if replace {
                ws.clear_slot(layer, col).map_err(|err| err.to_string())?;
            }
            if let Some(id) = id {
                ws.assign_slot_shader(layer, col, id, &self.name)
                    .map_err(|err| err.to_string())?;
            }
        }
        if !ws.arena.custom_column_names[usize::from(col)] {
            ws.arena.column_names[usize::from(col)] = Some(self.name.clone());
        }
        ws.select_deck(usize::from(col / DECK_COLUMNS));
        // Use the bottom-most populated slot as the initial Preview.
        if let Some(i) = self.layers.iter().position(Option::is_some) {
            ws.select_clip_for_preview(LOOK_LAYERS[i], col)
                .map_err(|err| err.to_string())?;
        }
        Ok(())
    }

    /// Older Looks can put pictures on the starter FX track. Preserve that
    /// behavior when idle, but never silently reconfigure a manual track or
    /// interrupt another column. Only role metadata can change in this pass.
    fn prepare_tracks(&self, ws: &mut StudioWorkspace) -> Result<(), String> {
        let before = ws.arena.track_metadata.clone();
        let solo = LOOK_LAYERS.map(|layer| ws.arena.layer_strips[usize::from(layer)].solo);
        let edit = ws.arena.edit_pad;
        for (row, (id, layer)) in self.layers.iter().zip(LOOK_LAYERS).enumerate() {
            if id.is_none() {
                continue;
            }
            let change = match ws.track_role(layer) {
                Some(role) if AssetKind::Generator.fits(role) => continue,
                Some(TrackRole::Effect) => {
                    ws.set_track_role(usize::from(layer), TrackRole::Material)
                }
                _ => Err(format!(
                    "L{}：请先切换至素材层或叠加层 · Choose Material or Overlay first",
                    row + 1
                )),
            };
            if let Err(reason) = change {
                ws.arena.track_metadata = before;
                ws.arena.edit_pad = edit;
                for (layer, was_solo) in LOOK_LAYERS.into_iter().zip(solo) {
                    ws.arena.layer_strips[usize::from(layer)].solo = was_solo;
                }
                return Err(reason);
            }
        }
        Ok(())
    }

    fn search_entry(&self, favorite: bool) -> SearchEntry {
        let fields = std::iter::once(&self.name)
            .chain(std::iter::once(&self.author))
            .chain(&self.tags);
        let searchable = fields
            .map(|text| text.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        SearchEntry {
            searchable,
            #[cfg(any(feature = "gpui-ui", test))]
            card: discovery::Card::new(self),
            favorite,
        }
    }
}

/// GPUI requests search results repeatedly. Fold labels just once at import,
/// and cache favorite state so each filter pass is linear in the library size.
#[derive(Debug, Clone)]
struct SearchEntry {
    searchable: String,
    #[cfg(any(feature = "gpui-ui", test))]
    card: discovery::Card,
    favorite: bool,
}

fn check_destination(ws: &StudioWorkspace, col: u16, replace: bool) -> Result<(), &'static str> {
    if ws.mode == StudioMode::OnAir {
        return Err("Exit On-Air before editing the matrix");
    }
    if ws.arena.take_active || ws.arena.take_target.is_some() {
        return Err("Wait for the transition to finish");
    }
    if col >= ws.stage_columns() {
        return Err("Unknown column");
    }
    for layer in LOOK_LAYERS {
        let slot = ws.clip_matrix.slot(layer, col).ok_or("Unknown column")?;
        if slot.active
            || ws.clip_matrix.active_slot_per_layer.get(usize::from(layer)) == Some(&Some(slot.id))
        {
            return Err("Choose a column with no playing clips");
        }
        if slot.persistent {
            return Err("Column contains a protected clip");
        }
        if !replace && (slot.has_media || slot.offline_path.is_some() || slot.manual_only()) {
            return Err("Column already contains clips");
        }
    }
    Ok(())
}

pub fn first_empty_column_in(ws: &StudioWorkspace, columns: Range<u16>) -> Option<u16> {
    let end = columns
        .end
        .min(ws.clip_matrix.columns)
        .min(ws.stage_columns());
    (columns.start..end).find(|&col| check_destination(ws, col, false).is_ok())
}

pub fn first_empty_column(ws: &StudioWorkspace, visible_columns: u16) -> Option<u16> {
    first_empty_column_in(ws, 0..visible_columns)
}

fn collection() -> Vec<Look> {
    let look = |name: &str, bpm, tags: [&str; 3], layers| Look {
        version: 1,
        name: name.to_owned(),
        author: "VoidCast".into(),
        tags: tags.map(str::to_owned).into(),
        bpm,
        layers,
    };
    vec![
        look(
            "Deep Current",
            98.0,
            ["ambient", "glass", "氛围"],
            [Some(7), Some(10), None, None],
        ),
        look(
            "Light Rail",
            128.0,
            ["techno", "tunnel", "隧道"],
            [Some(8), None, Some(1), Some(9)],
        ),
        look(
            "Velvet Pulse",
            116.0,
            ["house", "ribbon", "律动"],
            [Some(6), Some(11), Some(0), None],
        ),
        look(
            "Signal Loss",
            174.0,
            ["dnb", "glitch", "故障"],
            [Some(3), Some(2), None, Some(0)],
        ),
        look(
            "Glass Atrium",
            84.0,
            ["ambient", "architecture", "建筑"],
            [Some(5), Some(10), Some(1), None],
        ),
        look(
            "Phase Shift",
            142.0,
            ["trance", "prism", "棱镜"],
            [Some(10), Some(8), Some(1), Some(11)],
        ),
    ]
}

/// Favorites use the actual Look, not a mutable list index. Deleting a Look
/// or changing the order of the bundled collection cannot move its star.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    local: Vec<Look>,
    favorites: Vec<Look>,
}

#[derive(Debug, Clone)]
pub struct CommunityLibrary {
    dir: PathBuf,
    entries: Vec<Look>,
    bundled: usize,
    index: Vec<SearchEntry>,
    saved: Option<Vec<u8>>,
    /// An invalid catalog is kept intact. Bundled Looks remain available.
    pub warning: Option<String>,
}

impl CommunityLibrary {
    pub fn open(dir: impl AsRef<Path>) -> Self {
        let entries = collection();
        let mut library = Self {
            dir: dir.as_ref().to_owned(),
            bundled: entries.len(),
            index: entries
                .iter()
                .map(|look| look.search_entry(false))
                .collect(),
            entries,
            saved: None,
            warning: None,
        };
        if let Err(err) = library.load() {
            library.warning = Some(format!("Library is read-only: {err}"));
        }
        library
    }

    fn read_catalog(&self) -> Result<Option<Vec<u8>>, String> {
        match read_limited(&self.dir.join(CATALOG_FILE), MAX_CATALOG_BYTES) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    fn load(&mut self) -> Result<(), String> {
        let Some(bytes) = self.read_catalog()? else {
            return Ok(());
        };
        let catalog: Catalog = serde_json::from_slice(&bytes)
            .map_err(|err| format!("Invalid {CATALOG_FILE} at {}:{}", err.line(), err.column()))?;
        if catalog.version != 1
            || catalog.local.len() > MAX_LOCAL_LOOKS
            || catalog.favorites.len() > catalog.local.len() + self.bundled
        {
            return Err("Unknown catalog version or too many Looks".into());
        }
        for (i, look) in catalog.local.iter().enumerate() {
            look.validate()?;
            if self.entries.contains(look) || catalog.local[..i].contains(look) {
                return Err("Duplicate catalog entry".into());
            }
        }
        for (i, look) in catalog.favorites.iter().enumerate() {
            look.validate()?;
            if catalog.favorites[..i].contains(look) {
                return Err("Duplicate favorite".into());
            }
        }
        self.entries.extend(catalog.local);
        self.index = self
            .entries
            .iter()
            .map(|look| look.search_entry(catalog.favorites.contains(look)))
            .collect();
        self.saved = Some(bytes);
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        if let Some(warning) = &self.warning {
            return Err(warning.clone());
        }
        let catalog = Catalog {
            version: 1,
            local: self.entries[self.bundled..].to_vec(),
            favorites: self
                .entries
                .iter()
                .zip(&self.index)
                .filter(|(_, info)| info.favorite)
                .map(|(look, _)| look.clone())
                .collect(),
        };
        let bytes = serde_json::to_vec(&catalog).map_err(|err| err.to_string())?;
        if bytes.len() > MAX_CATALOG_BYTES {
            return Err("Library is full".into());
        }
        fs::create_dir_all(&self.dir).map_err(|err| err.to_string())?;
        // A separate lock survives atomic file replacement. Reject stale
        // writes from a second instance rather than losing someone's Looks.
        let lock = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.dir.join(LOCK_FILE))
            .map_err(|err| err.to_string())?;
        lock.try_lock()
            .map_err(|_| "Library in use. Please retry")?;
        if self.read_catalog()? != self.saved {
            return Err("Library changed on disk. Reopen it before saving".into());
        }
        write_atomic(&self.dir.join(CATALOG_FILE), &bytes, true).map_err(|err| err.to_string())?;
        self.saved = Some(bytes);
        Ok(())
    }

    fn update<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> Result<T, String> {
        let mut next = self.clone();
        let result = change(&mut next);
        next.save()?;
        *self = next;
        Ok(result)
    }

    pub fn entries(&self) -> &[Look] {
        &self.entries
    }

    fn entry(&self, index: usize) -> Result<&Look, String> {
        self.entries.get(index).ok_or_else(|| "Unknown Look".into())
    }

    pub fn is_builtin(&self, index: usize) -> bool {
        index < self.bundled
    }

    pub fn is_favorite(&self, index: usize) -> bool {
        self.index.get(index).is_some_and(|info| info.favorite)
    }

    /// Returns indices into the full library in display order.
    pub fn search(&self, query: &str, favorites_only: bool) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.index
            .iter()
            .enumerate()
            .filter_map(|(index, info)| {
                ((!favorites_only || info.favorite)
                    && words.iter().all(|&word| info.searchable.contains(word)))
                .then_some(index)
            })
            .collect()
    }

    pub fn toggle_favorite(&mut self, index: usize) -> Result<bool, String> {
        self.entry(index)?;
        self.update(|lib| {
            lib.index[index].favorite = !lib.index[index].favorite;
            lib.index[index].favorite
        })
    }

    pub fn add(&mut self, look: Look) -> Result<usize, String> {
        look.validate()?;
        if self.entries.contains(&look) {
            return Err("Look already in library".into());
        }
        if self.entries.len() - self.bundled >= MAX_LOCAL_LOOKS {
            return Err("Library is full (256 local Looks)".into());
        }
        self.update(|lib| {
            lib.index.push(look.search_entry(false));
            lib.entries.push(look);
            lib.entries.len() - 1
        })
    }

    pub fn remove(&mut self, index: usize) -> Result<(), String> {
        if self.is_builtin(index) {
            return Err("Bundled Looks cannot be removed".into());
        }
        self.entry(index)?;
        self.update(|lib| {
            lib.entries.remove(index);
            lib.index.remove(index);
        })
    }

    pub fn import_bytes(&mut self, bytes: &[u8]) -> Result<usize, String> {
        self.add(Look::from_json(bytes)?)
    }

    /// Commit a picked group once, or leave the catalog as it was. Duplicate
    /// files (including already bundled Looks) simply select the existing item.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn import_group(&mut self, group: Vec<Look>) -> Result<(usize, usize), String> {
        let mut added = Vec::new();
        let mut existing = None;
        for item in group {
            item.validate()?;
            if let Some(i) = self.entries.iter().position(|look| look == &item) {
                existing.get_or_insert(i);
            } else if !added.contains(&item) {
                added.push(item);
            }
        }
        if added.is_empty() {
            return existing
                .map(|i| (i, 0))
                .ok_or_else(|| "No Looks selected".into());
        }
        if self.entries.len() - self.bundled + added.len() > MAX_LOCAL_LOOKS {
            return Err("Library is full (256 local Looks)".into());
        }
        self.update(|lib| {
            let result = (lib.entries.len(), added.len());
            for item in added {
                lib.index.push(item.search_entry(false));
                lib.entries.push(item);
            }
            result
        })
    }

    pub(crate) fn read_look(path: &Path) -> Result<Look, String> {
        let bytes = read_limited(path, MAX_LOOK_BYTES).map_err(|err| err.to_string())?;
        Look::from_json(&bytes)
    }

    pub fn import_file(&mut self, path: impl AsRef<Path>) -> Result<usize, String> {
        self.add(Self::read_look(path.as_ref())?)
    }

    /// A shared Look cannot choose its own filename or overwrite an existing file.
    pub fn export_file(&self, index: usize, path: impl AsRef<Path>) -> Result<(), String> {
        let bytes = self.entry(index)?.to_json()?;
        write_atomic(path.as_ref(), &bytes, false).map_err(|err| err.to_string())
    }
}

fn read_limited(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    // Check before opening to reject devices and named pipes.
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular JSON file",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("File exceeds {} KiB", limit / 1024),
        ));
    }
    Ok(bytes)
}

fn write_atomic(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::STAGE_COLUMNS;

    // The Go hub consumes the same file.
    const NIGHT: &[u8] = include_bytes!("../../../assets/community/night-signal.json");

    fn night() -> Look {
        Look::from_json(NIGHT).unwrap()
    }

    #[test]
    fn hub_fixture_and_bundled_looks_round_trip() {
        let shared = night();
        assert_eq!(shared.name, "Night Signal");
        assert_eq!(shared.author, "VoidCast");
        assert_eq!(shared.tags, ["techno", "霓虹"]);
        assert_eq!(shared.bpm, 128.5);
        assert_eq!(shared.layers, [Some(6), Some(11), None, Some(9)]);
        for look in collection().into_iter().chain([shared]) {
            assert_eq!(Look::from_json(&look.to_json().unwrap()).unwrap(), look);
        }
    }

    #[test]
    fn reject_nonportable_or_malformed_looks() {
        let base = r#"{"version":1,"name":"Look","author":"Ada","tags":[],"bpm":128,"layers":[0,11,null,null]}"#;
        for (from, to) in [
            ("version", "Version"),
            ("1,", "2,"),
            (r#""name":"#, r#""path":"stage.mp4","name":"#),
            (r#""name":"#, r#""script":"wgsl","name":"#),
            (r#""name":"#, r#""na\u006de":"duplicate","name":"#),
            ("Look", " Look"),
            ("Look", r#"a\u0000b"#),
            ("Look", r#"\ud800"#),
            ("Ada", ""),
            (r#""tags":[],"#, ""),
            ("[]", "null"),
            ("[]", r#"["a","b","c","d","e","f","g","h","i"]"#),
            ("128", "39.9"),
            ("128", "240.1"),
            ("128", "1e100"),
            ("[0,11,null,null]", "[0,11,null]"),
            ("[0,11,null,null]", "[null,null,null,null]"),
            ("[0,11,null,null]", "[0,1,2,3,4]"),
            ("11", "12"),
            ("11", "2.0"),
            ("11", "-1"),
            ("}", "}{}"),
        ] {
            let input = base.replacen(from, to, 1);
            assert!(Look::from_json(input.as_bytes()).is_err(), "{input}");
        }
        assert!(Look::from_json(br#"[1,"Look","Ada",[],128,[0,11,null,null]]"#).is_err());
        let mut max = night();
        max.name = "🎥".repeat(64);
        max.author = "李".repeat(48);
        max.tags = vec!["白".repeat(24); 8];
        max.validate().unwrap();
        max.name.push('a');
        assert!(max.validate().is_err());
        let mut bytes = NIGHT.to_vec();
        bytes.resize(MAX_LOOK_BYTES, b' ');
        assert_eq!(Look::from_json(&bytes).unwrap(), night());
        bytes.push(b' ');
        assert!(Look::from_json(&bytes).is_err());
    }

    #[test]
    fn stage_and_export_use_the_current_deck_count_not_the_legacy_width() {
        let mut ws = StudioWorkspace::new();
        let mut look = night();
        look.layers = [Some(2), None, None, None];
        assert!(look.stage(&mut ws, 59, false).is_err());
        for _ in 2..6 {
            ws.add_deck().unwrap();
        }
        ws.trigger_arena_column(0).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        assert_eq!(first_empty_column_in(&ws, 59..u16::MAX), Some(59));
        look.stage(&mut ws, 59, false).unwrap();
        assert_eq!(ws.arena.active_deck, 5);
        assert_eq!(ws.arena.selected_clip, Some((0, 59)));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        assert_eq!(first_empty_column_in(&ws, 59..u16::MAX), None);
        let saved = Look::from_column(&ws, 59, "Final", "Ada", vec![]).unwrap();
        assert_eq!(saved.layers, look.layers);
        assert!(look.stage(&mut ws, 60, true).is_err());
        assert_eq!(ws.arena.active_deck, 5);
    }

    #[test]
    fn stage_across_decks_keeps_program_and_clock_until_trigger() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let bpm = ws.arena.bpm;
        let first = first_empty_column(&ws, DECK_COLUMNS).unwrap();
        assert_eq!(first, 6);
        let second = first_empty_column_in(&ws, DECK_COLUMNS..STAGE_COLUMNS).unwrap();
        assert_eq!(second, 10);
        let before = ws.clip_matrix.slots.clone();
        // A Look with a blank L4 can be staged over an actively playing FX
        // without changing that track. The FX is ejected only on scene GO.
        let mut look = night();
        look.layers[3] = None;
        look.stage(&mut ws, second, false).unwrap();
        assert_eq!(ws.arena.active_deck, 1);
        assert_eq!(ws.arena.column_names[10], Some(look.name));
        assert_eq!(ws.arena.preview_shader, Some(6));
        assert_eq!(ws.arena.selected_clip, Some((0, 10)));
        assert_eq!(ws.arena.bpm, bpm);
        assert_eq!(ws.arena.active_column, Some(0));
        assert_eq!(live, ws.clip_matrix.active_slot_per_layer);
        for (old, new) in before.iter().zip(&ws.clip_matrix.slots) {
            if new.column != second || !LOOK_LAYERS.contains(&new.layer) {
                assert_eq!(old, new);
            }
        }
        ws.enter_on_air().unwrap();
        ws.trigger_arena_column(second).unwrap();
        for (layer, id) in LOOK_LAYERS.into_iter().zip(look.layers) {
            let slot = ws.clip_matrix.slot(layer, second).unwrap();
            assert_eq!(slot.shader_kind, id);
            assert_eq!(slot.active, id.is_some());
            assert_eq!(
                ws.clip_matrix.active_slot_per_layer[usize::from(layer)],
                id.map(|_| slot.id)
            );
        }
        assert_eq!(ws.arena.bpm, bpm);
    }

    #[test]
    fn replacing_a_column_is_explicit_and_atomic_even_when_last_row_is_protected() {
        let mut ws = StudioWorkspace::new();
        let look = night();
        ws.trigger_clip_live(4, 1).unwrap();
        ws.toggle_slot_persistent(4, 2).unwrap();
        let before = ws.clip_matrix.slots.clone();
        let selected = ws.arena.selected_clip;
        for (col, replace) in [
            (0, false),
            (1, true),
            (2, true),
            (STAGE_COLUMNS, true),
            (u16::MAX, true),
        ] {
            assert!(look.stage(&mut ws, col, replace).is_err());
        }
        ws.enter_on_air().unwrap();
        assert!(look.stage(&mut ws, 7, true).is_err());
        assert!(first_empty_column(&ws, STAGE_COLUMNS).is_none());
        ws.exit_on_air();
        assert_eq!(ws.clip_matrix.slots, before);
        assert_eq!(ws.arena.selected_clip, selected);
        // Replacing a column must not retype a track playing an FX in a
        // different column. An explicitly blank row can still be cleared.
        assert!(look.stage(&mut ws, 0, true).is_err());
        assert_eq!(ws.clip_matrix.slots, before);
        assert_eq!(ws.arena.selected_clip, selected);
        assert_eq!(ws.track_role(4), Some(TrackRole::Effect));
        let mut compatible = look.clone();
        compatible.layers[3] = None;
        compatible.stage(&mut ws, 0, true).unwrap();
        assert!(!ws.clip_matrix.slot(3, 0).unwrap().has_media);
        assert_eq!(ws.clip_matrix.slot(4, 0).unwrap().effect_clip, None);
        assert_eq!(ws.clip_matrix.slot(2, 0).unwrap().shader_kind, Some(0));
        assert_eq!(
            ws.clip_matrix.active_slot_per_layer[4],
            Some(ws.clip_matrix.slot(4, 1).unwrap().id)
        );
    }

    #[test]
    fn staging_respects_offline_media_transition_and_empty_slot_presets() {
        let mut ws = StudioWorkspace::new();
        let col = DECK_COLUMNS;
        let look = night();
        let fx = crate::fx::new_slot(12).unwrap();
        ws.arena.layer_effects[0] = vec![fx.clone()];
        for row in [0, 3] {
            ws.clip_matrix.slot_mut(row, col).unwrap().clip_effects = vec![fx.clone()];
        }
        ws.clip_matrix.slot_mut(4, col).unwrap().offline_path = Some("missing.mov".into());
        let before = ws.clip_matrix.slots.clone();
        assert_eq!(
            first_empty_column_in(&ws, col..STAGE_COLUMNS),
            Some(col + 1)
        );
        assert!(look.stage(&mut ws, col, false).is_err());
        ws.arena.take_active = true;
        assert!(look.stage(&mut ws, col, true).is_err());
        assert_eq!(ws.clip_matrix.slots, before);
        ws.arena.take_active = false;
        ws.clip_matrix.slot_mut(4, col).unwrap().offline_path = None;
        look.stage(&mut ws, col, false).unwrap();
        for row in [0, 3] {
            assert_eq!(
                ws.clip_matrix
                    .slot(row, col)
                    .unwrap()
                    .clip_effects
                    .as_slice(),
                std::slice::from_ref(&fx)
            );
        }
        ws.clip_matrix.slot_mut(1, col + 1).unwrap().clip_effects = vec![fx.clone()];
        for target in [col, col + 1] {
            look.stage(&mut ws, target, true).unwrap();
            for row in LOOK_LAYERS {
                assert!(ws
                    .clip_matrix
                    .slot(row, target)
                    .unwrap()
                    .clip_effects
                    .is_empty());
            }
        }
        assert_eq!(ws.arena.layer_effects[0], [fx]);
    }

    #[test]
    fn manual_tracks_never_retyped_or_exported_as_look_generators() {
        use crate::lyrics::{parse_lrc, LyricVisual};
        use crate::preferences::{AudioInputBackend, AudioInputSource};

        let mut ws = StudioWorkspace::new();
        ws.set_track_role(0, TrackRole::Effect).unwrap();
        ws.set_track_role(1, TrackRole::Lyrics).unwrap();
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        let col = DECK_COLUMNS;
        let lyric = LyricVisual::new(parse_lrc("[00:00]private line").unwrap());
        ws.assign_slot_lyrics(1, col, lyric, "private title")
            .unwrap();
        let source = AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            host: String::new(),
            device: "private input".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            channel_pair: 0,
            auto_gain: false,
            buffer_frames: 0,
            continuous: true,
        };
        ws.assign_slot_audio(4, col, source).unwrap();
        assert!(Look::from_column(&ws, col, "Mixed", "Ada", vec![]).is_err());

        ws.arena.layer_strips[0].solo = true;
        ws.arena.edit_pad = Some((0, col));
        // A late conflict rolls back earlier role changes as well as pads,
        // deck and selection. Explicit replacement grants no role override.
        let before = ws.clip_matrix.slots.clone();
        let metadata = ws.arena.track_metadata.clone();
        let selected = ws.arena.selected_clip;
        let first_deck = ws.arena.active_deck;
        for (dest, replace) in [(col, true), (col + 1, false)] {
            assert!(night().stage(&mut ws, dest, replace).is_err());
            assert_eq!(ws.clip_matrix.slots, before);
            assert_eq!(ws.arena.track_metadata, metadata);
            assert_eq!(ws.arena.selected_clip, selected);
            assert_eq!(ws.arena.active_deck, first_deck);
            assert!(ws.arena.layer_strips[0].solo);
            assert_eq!(ws.arena.edit_pad, Some((0, col)));
        }

        // Even stale thumbnail state on a manual slot is never a generator.
        ws.clip_matrix.slot_mut(1, col).unwrap().shader_kind = Some(2);
        ws.clip_matrix.slot_mut(4, col).unwrap().shader_kind = Some(4);
        ws.assign_slot_shader(3, col, 3, "Visual").unwrap();
        let mixed = Look::from_column(&ws, col, "Mixed", "Ada", vec![]).unwrap();
        assert_eq!(mixed.layers, [None, None, Some(3), None]);
        assert!(!String::from_utf8(mixed.to_json().unwrap())
            .unwrap()
            .contains("private"));
        let parked = Look::from_column(&ws, 0, "Only L3", "Ada", vec![]).unwrap();
        assert_eq!(parked.layers, [None, None, Some(1), None]);
    }

    #[test]
    fn capture_excludes_private_media_and_fx_thumb_ids() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(
            1,
            0,
            "private/session.mov".into(),
            "private".into(),
            "HAP".into(),
            (1, 1),
        )
        .unwrap();
        let look = Look::from_column(&ws, 0, " My scene ", "Ada", vec![]).unwrap();
        assert_eq!(look.name, "My scene");
        assert_eq!(look.layers, [Some(6), None, Some(1), None]);
        assert!(!String::from_utf8(look.to_json().unwrap())
            .unwrap()
            .contains("private"));
        assert!(Look::from_column(&ws, 8, "Empty", "Ada", vec![]).is_err());
        assert!(Look::from_column(&ws, STAGE_COLUMNS, "Offstage", "Ada", vec![]).is_err());
    }

    #[test]
    fn search_favorites_import_export_and_delete_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut lib = CommunityLibrary::open(dir);
        assert!(lib.warning.is_none());
        let builtins = lib.entries().len();
        assert!(builtins > 0);
        let i = lib.import_bytes(NIGHT).unwrap();
        assert!(lib.import_bytes(NIGHT).is_err());
        assert!(
            discovery::Query::parse("night 霓虹").matches(lib.card(i).unwrap(), &lib.entries()[i])
        );
        assert!(lib.card(usize::MAX).is_none());
        assert_eq!(lib.search("  NIGHT  霓虹 voidcast ", false), vec![i]);
        assert_eq!(lib.search("霓虹", true), Vec::<usize>::new());
        assert!(lib.is_builtin(0) && !lib.is_builtin(i));
        assert!(lib.remove(0).is_err());
        assert!(lib.remove(usize::MAX).is_err());
        assert!(lib.toggle_favorite(0).unwrap());
        assert!(lib.toggle_favorite(i).unwrap());
        let file = dir.join("share.json");
        lib.export_file(i, &file).unwrap();
        assert!(lib.export_file(0, &file).is_err());
        assert_eq!(Look::from_json(&fs::read(&file).unwrap()).unwrap(), night());
        let mut reopened = CommunityLibrary::open(dir);
        assert!(reopened.warning.is_none());
        assert_eq!(reopened.search("", true), vec![0, i]);
        assert!(!reopened.toggle_favorite(0).unwrap());
        reopened.remove(i).unwrap();
        assert!(reopened.card(i).is_none());
        let mut reload = CommunityLibrary::open(dir);
        assert_eq!(reload.entries().len(), builtins);
        assert!(reload.search("", true).is_empty());
        let idx = reload.import_file(file).unwrap();
        assert_eq!(reload.entries()[idx], night());
        assert!(!reload.is_favorite(idx));
    }

    #[test]
    fn batch_import_skips_duplicates_and_does_not_partially_save_invalid_groups() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = CommunityLibrary::open(tmp.path());
        let initial = lib.entries().len();
        let mut bad = night();
        bad.version = 2;
        assert!(lib.import_group(vec![night(), bad]).is_err());
        assert_eq!(lib.entries().len(), initial);
        assert!(!tmp.path().join(CATALOG_FILE).exists());
        let bundled = lib.entries()[0].clone();
        assert_eq!(
            lib.import_group(vec![bundled, night(), night()]).unwrap(),
            (initial, 1)
        );
        assert_eq!(lib.import_group(vec![night()]).unwrap(), (initial, 0));
        let reopened = CommunityLibrary::open(tmp.path());
        assert_eq!(reopened.entries()[initial], night());
    }

    #[test]
    fn invalid_files_never_replace_the_catalog_or_change_the_in_memory_view() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join(CATALOG_FILE);
        let invalid = b"corrupt";
        fs::write(&path, invalid).unwrap();
        let mut lib = CommunityLibrary::open(dir);
        assert!(lib.warning.is_some());
        assert_eq!(lib.entries(), collection());
        assert!(lib.add(night()).is_err());
        assert!(lib.toggle_favorite(0).is_err());
        assert!(!lib.is_favorite(0));
        assert_eq!(lib.entries(), collection());
        assert_eq!(fs::read(&path).unwrap(), invalid);
        let huge = dir.join("huge.json");
        fs::write(&huge, vec![b' '; MAX_LOOK_BYTES + 1]).unwrap();
        let mut other = CommunityLibrary::open(dir.join("other"));
        assert!(other.import_file(huge).is_err());
        assert!(other.import_file(dir).is_err());
        let mut invalid_look = night();
        invalid_look.bpm = f32::NAN;
        assert!(other.add(invalid_look).is_err());
        assert_eq!(other.entries(), collection());
    }

    #[test]
    fn full_library_keeps_correct_favorites_after_removing_an_earlier_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog {
            version: 1,
            local: (0..MAX_LOCAL_LOOKS)
                .map(|i| Look {
                    name: format!("Jellyfish {i:03}"),
                    ..night()
                })
                .collect(),
            favorites: vec![],
        };
        fs::write(
            tmp.path().join(CATALOG_FILE),
            serde_json::to_vec(&catalog).unwrap(),
        )
        .unwrap();
        let mut lib = CommunityLibrary::open(tmp.path());
        let last = lib.entries().len() - 1;
        assert_eq!(lib.search("Jellyfish", false).len(), MAX_LOCAL_LOOKS);
        assert!(lib.add(night()).is_err());
        assert!(lib.toggle_favorite(last).unwrap());
        assert_eq!(lib.search("Jellyfish", true), [last]);
        lib.remove(last - 1).unwrap();
        assert_eq!(lib.search("jellyfish 255 霓虹", true), [last - 1]);
        assert_eq!(lib.add(night()).unwrap(), last);
        let reopened = CommunityLibrary::open(tmp.path());
        assert!(reopened.warning.is_none());
        assert_eq!(reopened.search("jellyfish 255", true), [last - 1]);
        assert_eq!(reopened.search("night", false), [last]);
        assert!(reopened.search("night", true).is_empty());
    }

    #[test]
    fn stale_concurrent_writer_never_discards_newer_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let mut first = CommunityLibrary::open(tmp.path());
        let mut second = CommunityLibrary::open(tmp.path());
        first.add(night()).unwrap();
        assert!(second.toggle_favorite(0).is_err());
        assert!(!second.is_favorite(0));
        let on_disk = CommunityLibrary::open(tmp.path());
        assert_eq!(on_disk.entries(), first.entries());
        assert!(!on_disk.is_favorite(0));
    }
}
