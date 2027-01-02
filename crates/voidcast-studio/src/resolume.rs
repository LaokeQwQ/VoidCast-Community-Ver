//! Read-only interchange for Resolume Composition XML. Never execute generators,
//! load referenced plugins, expand DTDs, or turn a path into a network request.
use crate::workspace::{BlendMode, StudioMode, StudioWorkspace, DECK_COLUMNS, STAGE_LAYERS};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

mod effects;
mod relink;
pub(crate) use relink::Claims;
mod migration;
#[cfg(test)]
mod migration_tests;
pub use effects::FxChain;
pub use migration::{BatchPlan, MigrationReport, Tile, TileIndex};

const MAX_XML: u64 = 32 * 1024 * 1024;
const MAX_NODES: u32 = 600_000;
const MAX_CLIPS: usize = 8192;
const MAX_DECKS: usize = 128;
const MAX_LAYERS: u16 = 256;
const MAX_COLUMNS: u16 = 4096;
const MAX_DIRECTORY_ENTRIES: usize = 32_768;
const MAX_PATH_BYTES: usize = 4096;

#[derive(Debug)]
pub struct Composition {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub size: Option<(u32, u32)>,
    pub bpm: Option<f32>,
    pub default_deck: usize,
    pub decks: Vec<Deck>,
    pub layers: BTreeMap<u16, Layer>,
    pub fx: FxChain,
    pub effect_count: usize,
    pub animation_count: usize,
    pub groups: usize,
    pub audio_tracks: usize,
}

#[derive(Debug)]
pub struct Layer {
    pub fx: FxChain,
    pub name: String,
    pub blend: Option<BlendMode>,
    pub opacity: Option<f32>,
}

#[derive(Debug)]
pub struct Deck {
    pub index: u16,
    pub name: String,
    pub columns: u16,
    pub layers: u16,
    pub labels: BTreeMap<u16, String>,
    /// Zero-based source (column, layer). Holes have no entry.
    pub clips: BTreeMap<(u16, u16), Clip>,
}

#[derive(Debug, Clone)]
pub struct Proxy {
    pub path: PathBuf,
    pub size: (u32, u32),
}

#[derive(Debug)]
pub struct Clip {
    pub fx: FxChain,
    /// A verified proxy is only a proposed replacement until explicit import.
    pub proxy: Option<Result<Proxy, String>>,
    pub name: String,
    pub size: Option<(u32, u32)>,
    pub original: String,
    pub source: Source,
    /// Optional first-frame check, per source. Errors leave holes.
    pub check: Option<Result<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Linked(PathBuf),
    Relinked(PathBuf),
    /// A proposed match shared by distinct originals. It is NOT a usable
    /// file until approved for this individual clip.
    Shared(PathBuf),
    Missing,
    Ambiguous,
    Blocked,
    Unsupported,
}

impl Clip {
    pub fn proxy(&self) -> Option<&Proxy> {
        self.proxy.as_ref()?.as_ref().ok()
    }

    pub fn usable_path(&self) -> Option<&Path> {
        if let Some(proxy) = self.proxy() {
            Some(proxy.path.as_path())
        } else if matches!(self.check, Some(Err(_))) {
            None
        } else {
            self.source.path()
        }
    }
}

impl Source {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Linked(p) | Self::Relinked(p) => Some(p),
            _ => None,
        }
    }
}

fn tag<'a, 'input>(n: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    n.children().find(|v| v.has_tag_name(tag))
}

// Only read the object's own Parameters. Effects, dashboard mappings and
// nested sources can have identical parameter names.
fn param<'a, 'input>(n: Node<'a, 'input>, key: &str) -> Option<&'a str> {
    n.children()
        .filter(|v| v.has_tag_name("Params") && v.attribute("name").unwrap_or("Params") == "Params")
        .flat_map(|v| v.children())
        .find(|p| p.attribute("name") == Some(key))?
        .attribute("value")
}

fn label(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect()
}

fn title(n: Node<'_, '_>) -> Option<String> {
    param(n, "Name")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            n.attribute("name")
                .filter(|s| !s.trim().is_empty() && *s != n.tag_name().name())
        })
        .map(label)
        .filter(|name| !name.is_empty())
}

fn dimensions(n: Node<'_, '_>) -> Option<(u32, u32)> {
    let w = n.attribute("width")?.parse().ok()?;
    let h = n.attribute("height")?.parse().ok()?;
    (w > 0 && h > 0 && w <= 65536 && h <= 65536).then_some((w, h))
}

fn index(n: Node<'_, '_>, key: &str, limit: u16) -> Result<u16, String> {
    n.attribute(key)
        .and_then(|a| a.parse().ok())
        .filter(|i| *i < limit)
        .ok_or_else(|| format!("{} · invalid {key}", n.tag_name().name()))
}

fn extent(n: Node<'_, '_>, key: &str, fallback: u16, limit: u16) -> Result<u16, String> {
    match n.attribute(key) {
        None => Ok(fallback),
        Some(v) => v
            .parse::<u16>()
            .ok()
            .filter(|x| *x <= limit)
            .ok_or_else(|| format!("{} · invalid {key}", n.tag_name().name())),
    }
}

fn parse_layer(n: Node<'_, '_>, row: u16) -> Layer {
    let track = tag(n, "VideoTrack");
    let mixer = track.and_then(|t| {
        t.children()
            .find(|m| m.has_tag_name("ChoosableMixer") && m.attribute("name") == Some("Blend"))
    });
    let mode = mixer
        .and_then(|m| tag(m, "RenderPass"))
        .and_then(|r| r.attribute("name").or_else(|| r.attribute("type")));
    let blend = match mode {
        Some("Alpha") => Some(BlendMode::Alpha),
        Some("Add") => Some(BlendMode::Add),
        Some("50 Add") => Some(BlendMode::FiftyAdd),
        Some("Screen") => Some(BlendMode::Screen),
        Some("Multiply") => Some(BlendMode::Multiply),
        Some("Luma Key" | "LumaKey") => Some(BlendMode::LumaKey),
        _ => None,
    };
    let opacity = track
        .and_then(|t| param(t, "Opacity"))
        .or_else(|| param(n, "Opacity"))
        .and_then(|v| v.parse().ok())
        .filter(|o| (0.0..=1.0).contains(o));
    Layer {
        fx: FxChain::read(n),
        name: title(n).unwrap_or_else(|| format!("Layer {}", row + 1)),
        blend,
        opacity,
    }
}

fn parse_clip(n: Node<'_, '_>, resolver: &mut Resolver) -> Result<Clip, String> {
    let track = tag(n, "VideoTrack");
    let video = track
        .map(|t| tag(t, "PrimarySource").unwrap_or(t))
        .and_then(|s| tag(s, "VideoSource"));
    let kind = video.and_then(|n| n.attribute("type"));
    let filename = video
        .and_then(|v| tag(v, "VideoFormatReaderSource"))
        .and_then(|r| r.attribute("fileName"))
        .filter(|v| !v.is_empty())
        .or_else(|| {
            tag(n, "PreloadData")
                .and_then(|p| tag(p, "VideoFile"))
                .and_then(|v| v.attribute("value"))
        });
    let filename = filename.filter(|_| matches!(kind, None | Some("VideoFormatReaderSource")));
    let unsupported = kind.unwrap_or(if track.is_some() {
        "FX / Source"
    } else {
        "Audio"
    });
    let mut clip = media_clip(
        title(n),
        video.and_then(dimensions),
        filename,
        unsupported,
        resolver,
    )?;
    clip.fx = FxChain::read(n);
    Ok(clip)
}

fn media_clip(
    title: Option<String>,
    size: Option<(u32, u32)>,
    filename: Option<&str>,
    unsupported: &str,
    resolver: &mut Resolver,
) -> Result<Clip, String> {
    let (original, source) = match filename {
        Some(file) if !file.is_empty() => {
            if file.len() > MAX_PATH_BYTES {
                return Err("Media path > 4096 bytes".into());
            }
            (file.to_owned(), resolver.resolve(file))
        }
        _ => (label(unsupported), Source::Unsupported),
    };
    let name =
        title.unwrap_or_else(|| label(original.rsplit(['/', '\\']).next().unwrap_or("Clip")));
    Ok(Clip {
        fx: FxChain::default(),
        proxy: None,
        name: if name.is_empty() { "Clip".into() } else { name },
        size,
        original,
        source,
        check: None,
    })
}

// Resolume 3 keeps the label in this object's settings. A recursive search
// also picks up unrelated effect controls called "nameGiven" (e.g. Link 1).
fn legacy_title(node: Node<'_, '_>) -> Option<String> {
    let settings = tag(node, "settings");
    ["nameGiven", "name"]
        .into_iter()
        .filter_map(|key| tag(settings?, key)?.attribute("value"))
        .chain(node.attribute("name"))
        .map(label)
        .find(|s| !s.is_empty())
}

fn legacy_layer(node: Node<'_, '_>, row: u16) -> Layer {
    let opacity = tag(node, "videoLayer")
        .and_then(|v| tag(v, "settings"))
        .and_then(|s| tag(s, "parameters"))
        .and_then(|params| {
            params.children().find(|p| {
                p.has_tag_name("parameter")
                    && tag(*p, "name").and_then(|v| v.attribute("value")) == Some("Opacity")
            })
        })
        .and_then(|p| tag(p, "values"))
        .and_then(|v| v.attribute("curValue")?.parse().ok())
        .filter(|o| (0.0..=1.0).contains(o));
    Layer {
        fx: FxChain::default(),
        name: legacy_title(node).unwrap_or_else(|| format!("Layer {}", row + 1)),
        blend: None,
        opacity,
    }
}

fn legacy_clip(node: Node<'_, '_>, resolver: &mut Resolver) -> Result<Clip, String> {
    // Only consider the visual source. Audio companions can also use MOV.
    let video = tag(node, "videoClip");
    let source = tag(video.unwrap_or(node), "source");
    let filename = source
        .filter(|v| {
            v.attribute("type") == Some("file") && v.attribute("couldContainVideo") != Some("0")
        })
        .and_then(|v| v.attribute("name").or_else(|| v.attribute("fileName")));
    let unsupported = if video.is_none() && tag(node, "audioClip").is_some() {
        "Audio"
    } else {
        "FX / Source"
    };
    media_clip(
        legacy_title(node),
        source.and_then(dimensions),
        filename,
        unsupported,
        resolver,
    )
}

impl Composition {
    pub fn open(path: &Path, root: Option<&Path>) -> Result<Self, String> {
        if !matches!(ext(path).as_str(), "avc" | "avc6" | "avc7") {
            return Err("Expected .avc / .avc6 / .avc7".into());
        }
        if !local_reference(&path.to_string_lossy().replace('\\', "/")) || !plain_path(path) {
            return Err("Only local composition files are supported".into());
        }
        let meta = fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > MAX_XML {
            return Err("Expected XML file ≤ 32 MiB".into());
        }
        let mut xml = String::new();
        fs::File::open(path)
            .map_err(|e| e.to_string())?
            .take(MAX_XML + 1)
            .read_to_string(&mut xml)
            .map_err(|e| format!("UTF-8 XML · {e}"))?;
        if xml.len() as u64 > MAX_XML || xml.contains("<!DOCTYPE") {
            return Err("Expected XML ≤ 32 MiB, no DTD".into());
        }
        let doc = Document::parse_with_options(
            &xml,
            ParsingOptions {
                nodes_limit: MAX_NODES,
                ..Default::default()
            },
        )
        .map_err(|e| format!("Invalid XML ({})", e.pos()))?;
        let comp = doc.root_element();
        let legacy = comp.has_tag_name("composition");
        if !legacy && !comp.has_tag_name("Composition") {
            return Err("Expected Resolume Composition".into());
        }
        let mut resolver = Resolver::new(path, root)?;
        let info = tag(
            comp,
            if legacy {
                "generalInfo"
            } else {
                "CompositionInfo"
            },
        );
        let name = info
            .and_then(title)
            .or_else(|| title(comp))
            .unwrap_or_else(|| label(&path.file_stem().unwrap_or_default().to_string_lossy()));
        let version = tag(comp, "versionInfo")
            .map(|n| {
                format!(
                    "{} {}.{}",
                    label(n.attribute("name").unwrap_or("Resolume")),
                    label(n.attribute("majorVersion").unwrap_or("?")),
                    label(n.attribute("minorVersion").unwrap_or("?"))
                )
            })
            .unwrap_or_default();
        let bpm = if legacy {
            tag(comp, "playbackInfo")
                .and_then(|v| tag(v, "bpm"))
                .and_then(|v| v.attribute("curValue").or_else(|| v.attribute("value")))
        } else {
            tag(comp, "TempoController")
                .and_then(|t| param(t, "Tempo"))
                .or_else(|| param(comp, "BPM"))
        }
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v > 0.);
        let (mut n_layers, mut n_columns) = if legacy {
            let layout = tag(comp, "layerInfo").unwrap_or(comp);
            (
                extent(layout, "layerCount", 0, MAX_LAYERS)?,
                extent(layout, "trackCount", 0, MAX_COLUMNS)?,
            )
        } else {
            (
                extent(comp, "numLayers", 0, MAX_LAYERS)?,
                extent(comp, "numColumns", 0, MAX_COLUMNS)?,
            )
        };
        let mut layers = BTreeMap::new();
        let layer_tag = if legacy { "layer" } else { "Layer" };
        for n in comp.children().filter(|n| n.has_tag_name(layer_tag)) {
            let row = index(n, "layerIndex", MAX_LAYERS)?;
            n_layers = n_layers.max(row + 1);
            let layer = if legacy {
                legacy_layer(n, row)
            } else {
                parse_layer(n, row)
            };
            if layers.insert(row, layer).is_some() {
                return Err("Duplicate layer".into());
            }
        }
        let mut labels = BTreeMap::new();
        let column_tag = if legacy { "track" } else { "Column" };
        for (i, n) in comp
            .children()
            .filter(|n| n.has_tag_name(column_tag))
            .enumerate()
        {
            let (col, name) = if legacy {
                if i >= MAX_COLUMNS as usize {
                    return Err("Too many columns (>4096)".into());
                }
                (i as u16, legacy_title(n))
            } else {
                (index(n, "columnIndex", MAX_COLUMNS)?, title(n))
            };
            n_columns = n_columns.max(col + 1);
            if let Some(t) = name {
                labels.insert(col, t);
            }
        }
        let deck_info: Vec<_> = info
            .into_iter()
            .flat_map(|v| v.children())
            .filter(|v| v.has_tag_name("DeckInfo"))
            .take(MAX_DECKS)
            .collect();
        let mut decks = Vec::new();
        let mut clips = 0;
        let (container, deck_tag, deck_key, clip_tag, col_key) = if legacy {
            let decks = tag(comp, "decks").ok_or("No Resolume decks")?;
            (decks, "deck", "orderId", "clip", "trackIndex")
        } else {
            (comp, "Deck", "deckIndex", "Clip", "columnIndex")
        };
        for n in container.children().filter(|n| n.has_tag_name(deck_tag)) {
            if decks.len() >= MAX_DECKS {
                return Err("Too many decks (>128)".into());
            }
            let idx = if n.has_attribute(deck_key) {
                index(n, deck_key, MAX_DECKS as u16)?
            } else {
                decks.len() as u16
            };
            let deck_title = (if legacy { legacy_title(n) } else { title(n) })
                .or_else(|| deck_info.get(idx as usize).copied().and_then(title))
                .unwrap_or_else(|| format!("Deck {}", idx + 1));
            let mut deck = Deck {
                index: idx,
                name: deck_title,
                layers: extent(n, "numLayers", n_layers, MAX_LAYERS)?,
                columns: extent(n, "numColumns", n_columns, MAX_COLUMNS)?,
                labels: labels.clone(),
                clips: BTreeMap::new(),
            };
            for attr in n.children().filter(|v| v.has_tag_name("ColumnAttributes")) {
                if let Some(t) = title(attr) {
                    deck.labels.insert(index(attr, "index", MAX_COLUMNS)?, t);
                }
            }
            for clip in n.children().filter(|v| v.has_tag_name(clip_tag)) {
                clips += 1;
                if clips > MAX_CLIPS {
                    return Err("Too many clips (>8192)".into());
                }
                let row = index(clip, "layerIndex", MAX_LAYERS)?;
                let col = index(clip, col_key, MAX_COLUMNS)?;
                let clip = if legacy {
                    legacy_clip(clip, &mut resolver)?
                } else {
                    parse_clip(clip, &mut resolver)?
                };
                deck.columns = deck.columns.max(col + 1);
                deck.layers = deck.layers.max(row + 1);
                if deck.clips.insert((col, row), clip).is_some() {
                    return Err(format!(
                        "Duplicate clip D{} L{} C{}",
                        idx + 1,
                        row + 1,
                        col + 1
                    ));
                }
            }
            decks.push(deck);
        }
        if decks.is_empty() {
            return Err("No Resolume decks".into());
        }
        decks.sort_by_key(|d| d.index);
        if decks.windows(2).any(|d| d[0].index == d[1].index) {
            return Err("Duplicate Deck index".into());
        }
        let default_deck = comp
            .attribute("currentDeckIndex")
            .and_then(|v| v.parse::<u16>().ok())
            .and_then(|idx| decks.iter().position(|d| d.index == idx))
            .unwrap_or(0);
        let effect_count = comp
            .descendants()
            .filter(|v| {
                if legacy {
                    return v.has_tag_name("effect");
                }
                v.has_tag_name("RenderPass")
                    && v.attribute("baseType") == Some("Effect")
                    && v.attribute("type") != Some("TransformEffect")
            })
            .count();
        let groups = comp
            .descendants()
            .filter(|v| v.has_tag_name("LayerGroup"))
            .count();
        let audio_tracks = comp
            .descendants()
            .filter(|v| {
                if legacy {
                    return v.has_tag_name("audioClip")
                        && tag(*v, "source").is_some_and(|s| s.attribute("type") == Some("file"));
                }
                v.has_tag_name("AudioFile")
            })
            .count();
        if root.is_some() {
            let mut claims = Claims::default();
            for clip in decks.iter().flat_map(|deck| deck.clips.values()) {
                claims.observe(&clip.original, &clip.source);
            }
            for clip in decks.iter_mut().flat_map(|deck| deck.clips.values_mut()) {
                claims.defer(&mut clip.source);
            }
        }
        Ok(Self {
            path: path.to_owned(),
            name,
            version,
            bpm,
            size: info.and_then(dimensions),
            layers,
            decks,
            default_deck,
            effect_count,
            fx: FxChain::read(comp),
            animation_count: effects::animation_count(comp),
            groups,
            audio_tracks,
        })
    }
}

fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(crate) fn allowed_file(path: &Path) -> bool {
    matches!(
        ext(path).as_str(),
        "mov"
            | "mp4"
            | "m4v"
            | "mkv"
            | "webm"
            | "avi"
            | "hap"
            | "dxv"
            | "mpg"
            | "mpeg"
            | "mxf"
            | "wmv"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "tga"
            | "exr"
    )
}

// Do not let paths in a project open a URL, UNC share, ADS or DOS device.
// An absolute path from a different OS can still be matched in the chosen root.
pub(crate) fn local_reference(value: &str) -> bool {
    if value.starts_with("//") || value.contains("://") || value.chars().any(char::is_control) {
        return false;
    }
    let drive = value.len() >= 3
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value[1..].starts_with(":/");
    let rest = if drive { &value[3..] } else { value };
    if rest.contains(':') {
        return false;
    }
    !rest.split('/').any(|part| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        matches!(
            stem.as_str(),
            "COM" | "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
        ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem[3..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
    })
}

// Input is a validated, slash-normalized local reference. A Windows
// drive on Unix (or a POSIX root on Windows) is only an offline identifier.
// Never pass it to absolute(), join() or filesystem probes on this host.
pub(crate) fn foreign_absolute_reference(reference: &str) -> bool {
    if cfg!(windows) {
        reference.starts_with('/')
    } else {
        reference.contains(':')
    }
}

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

// On macOS the system's own temporary directories are normally below
// /var/folders and /tmp. Accept only these two fixed root-level redirects,
// never aliases created by a project, a media folder, or a user.
#[cfg(target_os = "macos")]
pub(crate) fn system_temp_root(path: &Path) -> Option<PathBuf> {
    let name @ ("var" | "tmp") = path.to_str()?.strip_prefix('/')? else {
        return None;
    };
    let private = Path::new("/private");
    let target = private.join(name);
    let link = fs::read_link(path).ok()?;
    (fs::symlink_metadata(private).ok()?.is_dir()
        && (link == target || link == Path::new("private").join(name)))
    .then_some(target)
}

pub(crate) fn ancestor_metadata(path: &Path) -> std::io::Result<fs::Metadata> {
    #[cfg(target_os = "macos")]
    if let Some(target) = system_temp_root(path) {
        return fs::symlink_metadata(target);
    }
    fs::symlink_metadata(path)
}

// Inspect ancestors from the filesystem root, before accessing any child.
pub(crate) fn plain_path(path: &Path) -> bool {
    if !local_reference(&path.to_string_lossy().replace('\\', "/")) {
        return false;
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part.as_os_str());
        if matches!(part, std::path::Component::Normal(_))
            && ancestor_metadata(&current).is_ok_and(|m| is_link(&m))
        {
            return false;
        }
    }
    true
}

// Build an index only for an explicitly selected directory. Do not follow
// junctions/symlinks, or silently use incomplete searches for name matches.
pub(crate) struct Resolver {
    base: PathBuf,
    by_name: HashMap<String, Vec<PathBuf>>,
    cache: HashMap<String, Source>,
}

impl Resolver {
    pub(crate) fn new(path: &Path, root: Option<&Path>) -> Result<Self, String> {
        let mut result = Self {
            base: path.parent().unwrap_or(Path::new(".")).to_owned(),
            by_name: HashMap::new(),
            cache: HashMap::new(),
        };
        if let Some(dir) = root {
            if !plain_path(dir) {
                return Err("Select a local directory without links".into());
            }
            let mut pending = vec![dir.to_owned()];
            let mut count = 0usize;
            while let Some(next) = pending.pop() {
                let entries =
                    fs::read_dir(&next).map_err(|e| format!("{} · {e}", next.display()))?;
                for entry in entries {
                    let entry = entry.map_err(|e| e.to_string())?;
                    let p = entry.path();
                    count += 1;
                    if count > MAX_DIRECTORY_ENTRIES || p.as_os_str().len() > MAX_PATH_BYTES {
                        return Err(
                            "Select a narrower media folder (≤32768 entries, paths ≤4096 bytes)"
                                .into(),
                        );
                    }
                    let m = entry.metadata().map_err(|e| e.to_string())?;
                    if is_link(&m) {
                        continue;
                    }
                    if m.is_dir() {
                        pending.push(p);
                    } else if m.is_file() && allowed_file(&p) && p.to_str().is_some() {
                        let key = p
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_lowercase();
                        result.by_name.entry(key).or_default().push(p);
                    }
                }
            }
        }
        Ok(result)
    }

    pub(crate) fn resolve(&mut self, raw: &str) -> Source {
        let normal = raw.replace('\\', "/");
        if !local_reference(&normal) {
            return Source::Blocked;
        }
        if !allowed_file(Path::new(&normal)) {
            return Source::Unsupported;
        }
        if let Some(v) = self.cache.get(&normal) {
            return v.clone();
        }
        let resolved = self.lookup(&normal);
        self.cache.insert(normal, resolved.clone());
        resolved
    }

    fn lookup(&self, reference: &str) -> Source {
        let source = Path::new(reference);
        if !foreign_absolute_reference(reference) {
            let p = self.base.join(source);
            if p.to_str().is_some()
                && plain_path(&p)
                && fs::symlink_metadata(&p).is_ok_and(|m| m.is_file() && !is_link(&m))
            {
                return Source::Linked(p);
            }
        }
        let key = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let Some(files) = self.by_name.get(&key) else {
            return Source::Missing;
        };
        if let [path] = files.as_slice() {
            return Source::Relinked(path.clone());
        }
        // Repeated file names are common in touring backups. Only select a
        // unique longest suffix. A tie or huge bucket requires a narrower root.
        if files.len() > 64 {
            return Source::Ambiguous;
        }
        let suffix = reference.to_lowercase();
        let mut best = Source::Ambiguous;
        let mut highest = 0;
        for path in files {
            let score = path
                .components()
                .rev()
                .zip(suffix.rsplit('/'))
                .take_while(|(a, b)| a.as_os_str().to_string_lossy().to_lowercase() == *b)
                .count();
            if score > highest {
                best = Source::Relinked(path.clone());
                highest = score;
            } else if score == highest {
                best = Source::Ambiguous;
            }
        }
        best
    }
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct Selection {
    pub deck: usize,
    pub layer_page: u16,
    pub column_page: u16,
    pub target: usize,
    pub apply_bpm: bool,
    pub apply_layers: bool,
    pub apply_fx: bool,
    /// Zero denotes the legacy four-lane single-page layout. A batch
    /// explicitly records the mask of picture-capable target tracks.
    pub picture_mask: u8,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Issue {
    NoSpace,
    TrackRole,
    Selection,
    OnAir,
    Take,
    Protected,
    Live,
    Empty,
    Confirm,
}

pub const ROWS: u16 = STAGE_LAYERS.len() as u16;

pub struct Page<'a> {
    pub deck: &'a Deck,
    pub row: u16,
    pub rows: u16,
    pub col: u16,
    pub target_column: u16,
    pub selection: Selection,
    project: &'a Composition,
}

impl Composition {
    pub fn page(&self, selection: Selection) -> Result<Page<'_>, Issue> {
        let deck = self.decks.get(selection.deck).ok_or(Issue::Selection)?;
        if selection.picture_mask >= 1 << ROWS {
            return Err(Issue::Selection);
        }
        let rows = selection.rows();
        let row = selection
            .layer_page
            .checked_mul(rows)
            .ok_or(Issue::Selection)?;
        let col = selection
            .column_page
            .checked_mul(DECK_COLUMNS)
            .ok_or(Issue::Selection)?;
        if row >= deck.layers.max(1)
            || col >= deck.columns.max(1)
            || selection.target >= crate::workspace::MAX_DECKS
        {
            return Err(Issue::Selection);
        }
        Ok(Page {
            deck,
            row,
            rows,
            col,
            target_column: selection.target as u16 * DECK_COLUMNS,
            selection,
            project: self,
        })
    }
}

impl Selection {
    pub fn rows(self) -> u16 {
        if self.picture_mask == 0 {
            ROWS
        } else {
            self.picture_mask.count_ones() as u16
        }
    }
    fn targets(self) -> impl Iterator<Item = usize> {
        (0..STAGE_LAYERS.len())
            .filter(move |idx| self.picture_mask == 0 || self.picture_mask & (1 << idx) != 0)
    }
}

impl<'a> Page<'a> {
    fn target_index(&self, row: u16) -> Result<usize, Issue> {
        self.selection
            .targets()
            .nth((row - self.row) as usize)
            .ok_or(Issue::Selection)
    }

    pub fn clips(&self) -> impl Iterator<Item = ((u16, u16), &'a Clip)> + '_ {
        let start = self.row;
        self.deck
            .clips
            .range((self.col, 0)..(self.col + DECK_COLUMNS, 0))
            .filter(move |((_, r), _)| (start..start + self.rows).contains(r))
            .map(|(&k, v)| (k, v))
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let mut files = 0;
        let mut missing = 0;
        let mut skipped = 0;
        for (_, clip) in self.clips() {
            match &clip.source {
                Source::Linked(_) | Source::Relinked(_) if clip.usable_path().is_some() => {
                    files += 1
                }
                Source::Missing | Source::Ambiguous | Source::Shared(_) => missing += 1,
                _ => skipped += 1,
            }
        }
        (files, missing, skipped)
    }

    fn slots(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        (self.target_column..self.target_column + DECK_COLUMNS)
            .flat_map(|c| STAGE_LAYERS.map(|l| (l, c)))
    }

    pub fn replacements(&self, ws: &StudioWorkspace) -> Result<usize, Issue> {
        if ws.mode != StudioMode::Authoring || ws.tally.structural_locked || ws.tally.on_air {
            return Err(Issue::OnAir);
        }
        if ws.arena.take_active || ws.arena.take_returning || ws.arena.take_target.is_some() {
            return Err(Issue::Take);
        }
        // The source is independent of the current show. Recheck the exact
        // target at commit; a stale page must not wrap or create a new deck.
        if self.selection.target >= ws.deck_count()
            || self.target_column != self.selection.target as u16 * DECK_COLUMNS
            || self.target_column >= ws.stage_columns()
        {
            return Err(Issue::Selection);
        }
        let (linked, missing, _) = self.counts();
        if linked + missing == 0 {
            return Err(Issue::Empty);
        }
        let mut replace = 0;
        for (l, c) in self.slots() {
            let s = ws.clip_matrix.slot(l, c).ok_or(Issue::Selection)?;
            if s.active
                || s.persistent
                || ws.clip_matrix.active_slot_per_layer[l as usize] == Some(s.id)
            {
                return Err(Issue::Protected);
            }
            // A deck replacement also discards presets on otherwise empty pads.
            if s.has_media || s.offline_path.is_some() || !s.clip_effects.is_empty() {
                replace += 1;
            }
        }
        // A default L4 is often an FX track. Single-page mode keeps the
        // original arrangement and advertises the conflict before commit.
        for ((_, row), clip) in self.clips() {
            if clip.usable_path().is_some() {
                let layer = STAGE_LAYERS[self.target_index(row)?];
                if !ws
                    .track_role(layer)
                    .is_some_and(|role| crate::smart_assist::AssetKind::Video.fits(role))
                {
                    return Err(Issue::TrackRole);
                }
            }
        }
        // Layer controls and tempo affect every deck, unlike imported clips.
        if (self.selection.apply_layers || self.selection.apply_bpm)
            && STAGE_LAYERS
                .iter()
                .any(|l| ws.clip_matrix.active_slot_per_layer[*l as usize].is_some())
        {
            return Err(Issue::Live);
        }
        Ok(replace)
    }

    /// Construct a replacement deck on a snapshot. Never trigger a clip,
    /// overwrite a playing/pinned pad, or touch the off-stage scratch row.
    pub fn apply(&self, ws: &mut StudioWorkspace, confirm: bool) -> Result<usize, Issue> {
        let replace = self.replacements(ws)?;
        if replace > 0 && !confirm {
            return Err(Issue::Confirm);
        }
        let dest = self.selection.target;
        let mut draft = ws.clone();
        draft.select_deck(dest);
        if draft.arena.active_deck != dest {
            return Err(Issue::Selection);
        }
        draft.arena.imported_names[dest] = Some(self.deck.name.clone());
        draft.arena.imported_layers[dest] = Default::default();
        for (idx, model) in self
            .selection
            .targets()
            .map(|i| STAGE_LAYERS[i])
            .enumerate()
        {
            draft.arena.imported_layers[dest][model as usize] = self
                .project
                .layers
                .get(&(self.row + idx as u16))
                .map(|l| l.name.clone());
        }
        draft.arena.preview_shader = None;
        for (l, c) in self.slots() {
            draft.clear_slot(l, c).map_err(|_| Issue::Selection)?;
        }
        let mut total = 0;
        for ((c, r), clip) in self.clips() {
            let layer = STAGE_LAYERS[self.target_index(r)?];
            let col = self.target_column + c - self.col;
            let Some(path) = clip.usable_path() else {
                if clip.source.pending() {
                    let raw = clip.original.replace('\\', "/");
                    let path = if raw.contains(':') || raw.starts_with('/') {
                        raw
                    } else {
                        self.project
                            .path
                            .parent()
                            .unwrap_or(Path::new("."))
                            .join(raw)
                            .to_string_lossy()
                            .into_owned()
                    };
                    let slot = draft
                        .clip_matrix
                        .slot_mut(layer, col)
                        .ok_or(Issue::Selection)?;
                    slot.label = clip.name.clone();
                    if path.len() > MAX_PATH_BYTES {
                        return Err(Issue::Selection);
                    }
                    slot.offline_path = Some(path);
                    slot.clip_effects = self
                        .mapped_fx(r, clip)
                        .into_iter()
                        .map(|(_, fx)| fx.clone())
                        .collect();
                }
                continue;
            };
            if path.as_os_str().len() > MAX_PATH_BYTES {
                return Err(Issue::Selection);
            }
            let (size, codec) = if let Some(proxy) = clip.proxy() {
                (Some(proxy.size), "h264".to_owned())
            } else {
                (
                    clip.size,
                    clip.check
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .cloned()
                        .unwrap_or_else(|| ext(path).to_ascii_uppercase()),
                )
            };
            draft
                .place_slot_media(
                    layer,
                    col,
                    path.to_string_lossy().into_owned(),
                    clip.name.to_owned(),
                    codec,
                    size.unwrap_or_default(),
                )
                .map_err(|_| Issue::TrackRole)?;
            // Never invent missing dimensions or write global FX.
            let slot = draft
                .clip_matrix
                .slot_mut(layer, col)
                .ok_or(Issue::Selection)?;
            slot.media_dims = size;
            slot.clip_effects = self
                .mapped_fx(r, clip)
                .into_iter()
                .map(|(_, fx)| fx.clone())
                .collect();
            total += 1;
        }
        for offset in 0..DECK_COLUMNS {
            let name = self
                .deck
                .labels
                .get(&(self.col + offset))
                .cloned()
                .or_else(|| {
                    self.deck
                        .clips
                        .range(
                            (self.col + offset, self.row)
                                ..(self.col + offset, self.row + self.rows),
                        )
                        .any(|(_, clip)| clip.usable_path().is_some())
                        .then(|| format!("{} · {}", self.deck.name, self.col + offset + 1))
                });
            let column = (self.target_column + offset) as usize;
            if !draft.arena.custom_column_names[column] {
                draft.arena.column_names[column] = name;
            }
        }
        if self.selection.apply_bpm {
            if let Some(tempo) = self.project.bpm.filter(|v| (40.0..=240.).contains(v)) {
                draft.arena.bpm = tempo;
            }
        }
        if self.selection.apply_layers {
            for (offset, target) in self
                .selection
                .targets()
                .map(|i| STAGE_LAYERS[i])
                .enumerate()
            {
                if let Some(layer) = self.project.layers.get(&(self.row + offset as u16)) {
                    if let Some(blend) = layer.blend {
                        draft.arena.layer_strips[target as usize].blend = blend;
                    }
                    if let Some(opacity) = layer.opacity {
                        draft
                            .clip_matrix
                            .set_layer_opacity(target, opacity)
                            .map_err(|_| Issue::Selection)?;
                    }
                }
            }
        }
        *ws = draft;
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    fn sample() -> (tempfile::TempDir, Composition) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("demo.AVC");
        fs::create_dir(dir.path().join("媒体")).unwrap();
        fs::write(dir.path().join("媒体/和 & 光.mov"), b"").unwrap();
        fs::write(&path,r#"<Composition currentDeckIndex="3">
        <CompositionInfo name="Live" width="1920" height="1080"/>
        <TempoController><Params><ParamRange name="Tempo" value="96.25"/></Params></TempoController>
        <Layer layerIndex="6"><Params><Param name="Name" value="Bass"/></Params>
          <VideoTrack><Params><ParamRange name="Opacity" value="0.75"/></Params>
            <ChoosableMixer name="Blend"><RenderPass name="Multiply"/></ChoosableMixer>
          </VideoTrack>
        </Layer>
        <Deck deckIndex="3"><Params><Param name="Name" value="夜场"/></Params>
         <ColumnAttributes index="14" name="Drop"/>
         <Clip layerIndex="6" columnIndex="14">
          <Params><Param name="Name" value="Sunset"/></Params>
          <PreloadData><VideoFile value="old.mov"/></PreloadData>
          <VideoTrack><PrimarySource><VideoSource type="VideoFormatReaderSource" width="854" height="480">
           <VideoFormatReaderSource fileName="媒体\和 &amp; 光.mov"/>
          </VideoSource></PrimarySource></VideoTrack>
         </Clip>
         <Clip layerIndex="7" columnIndex="12"><PreloadData><VideoFile value="missing.mov"/></PreloadData></Clip>
         <Clip layerIndex="7" columnIndex="13"><VideoTrack><PrimarySource><VideoSource type="GeneratorVideoSource"/></PrimarySource></VideoTrack></Clip>
        </Deck>
        <Deck deckIndex="1"/>
        </Composition>"#).unwrap();
        let p = Composition::open(&path, None).unwrap();
        (dir, p)
    }

    fn selection() -> Selection {
        Selection {
            deck: 1,
            layer_page: 1,
            column_page: 1,
            target: 1,
            ..Default::default()
        }
    }

    #[test]
    fn preserves_sparse_slots_names_and_program_without_autoplay() {
        let (_dir, p) = sample();
        assert_eq!(p.default_deck, 1);
        assert_eq!(p.size, Some((1920, 1080)));
        assert_eq!(p.layers[&6].name, "Bass");
        let page = p.page(selection()).unwrap();
        assert_eq!(page.counts(), (1, 1, 1));
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        assert_eq!(page.apply(&mut ws, false), Ok(1));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.active_column, Some(0));
        assert_eq!(ws.arena.selected_clip, None);
        assert_eq!(ws.arena.imported_names[1].as_deref(), Some("夜场"));
        assert_eq!(ws.arena.imported_layers[1][3].as_deref(), Some("Bass"));
        assert_eq!(ws.arena.column_names[14].as_deref(), Some("Drop"));
        let slot = ws.clip_matrix.slot(3, 14).unwrap();
        assert_eq!(slot.label, "Sunset");
        assert!(slot.media_path.as_ref().unwrap().ends_with("和 & 光.mov"));
        assert_eq!(slot.media_dims, Some((854, 480)));
        assert!(!ws.column_has_content(12));
        assert!(!ws.column_has_content(13));
        assert!(!ws.clip_matrix.slot(2, 14).unwrap().has_media);
        ws.trigger_arena_column(14).unwrap();
        assert!(ws.clip_matrix.slot(3, 14).unwrap().active);
    }

    #[test]
    fn sixth_deck_import_requires_an_existing_destination_and_leaves_other_pages_alone() {
        let (_dir, p) = sample();
        let for_deck = |target| Selection {
            target,
            ..selection()
        };
        let page = p.page(for_deck(5)).unwrap();
        assert!(p.page(for_deck(6)).is_err());
        let mut ws = StudioWorkspace::new();
        assert_eq!(page.apply(&mut ws, true), Err(Issue::Selection));
        assert_eq!(ws.deck_count(), 2);
        for _ in 2..6 {
            ws.add_deck().unwrap();
        }
        ws.arena.imported_names[1] = Some("Middle".into());
        ws.arena.imported_layers[4][3] = Some("Previous".into());
        ws.assign_slot_shader(0, 49, 1, "Keep").unwrap();
        assert!(ws.preview_storyboard());
        ws.trigger_arena_column(0).unwrap();
        let before = ws.clip_matrix.slots.clone();
        assert_eq!(page.apply(&mut ws, false), Ok(1));
        assert_eq!(ws.arena.active_deck, 5);
        assert_eq!(ws.arena.active_column, Some(0));
        assert_eq!(ws.arena.imported_names[1].as_deref(), Some("Middle"));
        assert_eq!(ws.arena.imported_layers[4][3].as_deref(), Some("Previous"));
        assert_eq!(ws.arena.imported_names[5].as_deref(), Some("夜场"));
        assert_eq!(ws.arena.imported_layers[5][3].as_deref(), Some("Bass"));
        assert_eq!(ws.arena.column_names[54].as_deref(), Some("Drop"));
        assert_eq!(ws.clip_matrix.slot(3, 54).unwrap().label, "Sunset");
        for old in before.iter().filter(|s| s.column < 50 || s.layer == 2) {
            assert_eq!(ws.clip_matrix.slot(old.layer, old.column), Some(old));
        }
        assert_eq!(page.apply(&mut ws, false), Err(Issue::Confirm));
    }

    #[test]
    fn stage_and_transition_protection_remain_atomic() {
        let (_dir, p) = sample();
        let page = p
            .page(Selection {
                target: 0,
                apply_bpm: true,
                apply_layers: true,
                ..selection()
            })
            .unwrap();
        let mut ws = StudioWorkspace::new();
        assert_eq!(page.apply(&mut ws, false), Err(Issue::Confirm));
        assert!(ws.clip_matrix.slot(0, 0).unwrap().has_media);
        ws.trigger_arena_column(0).unwrap();
        assert_eq!(page.apply(&mut ws, true), Err(Issue::Protected));
        let second = p
            .page(Selection {
                apply_bpm: true,
                ..selection()
            })
            .unwrap();
        assert_eq!(second.apply(&mut ws, true), Err(Issue::Live));
        ws.eject_all_arena_layers();
        ws.arena.take_active = true;
        assert_eq!(page.apply(&mut ws, true), Err(Issue::Take));
        ws.arena.take_active = false;
        ws.clip_matrix.slot_mut(4, 3).unwrap().persistent = true;
        assert_eq!(page.apply(&mut ws, true), Err(Issue::Protected));
        ws.clip_matrix.slot_mut(4, 3).unwrap().persistent = false;
        ws.enter_on_air().unwrap();
        assert_eq!(page.apply(&mut ws, true), Err(Issue::OnAir));
        ws.exit_on_air();
        assert_eq!(page.apply(&mut ws, true), Ok(1));
        assert_eq!(ws.arena.bpm, 96.25);
        assert_eq!(ws.arena.layer_strips[3].blend, BlendMode::Multiply);
        assert_eq!(ws.clip_matrix.layer_opacity[3], 0.75);
        assert!(ws
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
        assert!(!ws.clip_matrix.slot(0, 0).unwrap().has_media);
        assert!(ws.clip_matrix.slot(2, 0).unwrap().has_media);
        assert_eq!(
            p.page(Selection::default()).unwrap().apply(&mut ws, true),
            Err(Issue::Empty)
        );
        assert!(p
            .page(Selection {
                layer_page: u16::MAX,
                ..selection()
            })
            .is_err());
    }

    #[test]
    fn deck_with_empty_slot_presets_requires_explicit_replacement() {
        let (_dir, project) = sample();
        let page = project.page(selection()).unwrap();
        let mut ws = StudioWorkspace::new();
        let preset = crate::fx::new_slot(12).unwrap();
        ws.arena.layer_effects[2] = vec![preset.clone()];
        for column in [10, 14] {
            ws.clip_matrix.slot_mut(3, column).unwrap().clip_effects = vec![preset.clone()];
        }
        assert_eq!(page.replacements(&ws), Ok(2));
        let before = ws.clip_matrix.slots.clone();
        assert_eq!(page.apply(&mut ws, false), Err(Issue::Confirm));
        assert_eq!(ws.clip_matrix.slots, before);
        assert_eq!(page.apply(&mut ws, true), Ok(1));
        for column in [10, 14] {
            assert!(ws
                .clip_matrix
                .slot(3, column)
                .unwrap()
                .clip_effects
                .is_empty());
        }
        assert_eq!(ws.arena.layer_effects[2], [preset]);
    }

    #[test]
    fn failed_preflight_does_not_replace_a_slot() {
        let (_dir, mut p) = sample();
        p.decks[1].clips.get_mut(&(14, 6)).unwrap().check = Some(Err("decode".into()));
        let mut ws = StudioWorkspace::new();
        let page = p
            .page(Selection {
                target: 0,
                ..selection()
            })
            .unwrap();
        assert_eq!(page.counts(), (0, 1, 2));
        assert_eq!(page.apply(&mut ws, false), Err(Issue::Confirm));
        assert!(ws.clip_matrix.slot(0, 0).unwrap().has_media);
        let page = p.page(selection()).unwrap();
        assert_eq!(page.apply(&mut ws, false), Ok(0));
        assert!(ws.clip_matrix.slot(4, 12).unwrap().offline_path.is_some());
        assert!(!ws.clip_matrix.slot(3, 14).unwrap().has_media);
    }

    #[test]
    fn relinks_unique_or_matching_suffix_only() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a.avc7");
        let root = dir.path().join("media");
        for name in ["one", "two"] {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("show.MOV"), []).unwrap();
        }
        fs::write(root.join("one/intro.gif"), []).unwrap();
        fs::write(&path,r#"<Composition><Deck>
        <Clip layerIndex="0" columnIndex="0"><PreloadData><VideoFile value="C:\backup\one\show.mov"/></PreloadData></Clip>
        <Clip layerIndex="1" columnIndex="1"><PreloadData><VideoFile value="C:/old/show.mov"/></PreloadData></Clip>
        <Clip layerIndex="2" columnIndex="2"><PreloadData><VideoFile value="/unavailable/INTRO.GIF"/></PreloadData></Clip>
        </Deck></Composition>"#).unwrap();
        let p = Composition::open(&path, Some(&root)).unwrap();
        let clips = &p.decks[0].clips;
        assert_eq!(
            clips[&(0, 0)].source,
            Source::Relinked(root.join("one/show.MOV"))
        );
        assert_eq!(clips[&(1, 1)].source, Source::Ambiguous);
        assert_eq!(
            clips[&(2, 2)].source,
            Source::Relinked(root.join("one/intro.gif"))
        );
    }

    #[test]
    fn imports_legacy_resolume_v3_decks_and_video_sources() {
        let dir = tempdir().unwrap();
        let media = dir.path().join("media");
        fs::create_dir(&media).unwrap();
        fs::write(media.join("loop.avi"), []).unwrap();
        let path = dir.path().join("legacy.avc");
        fs::write(
            &path,
            r#"<composition>
              <versionInfo majorVersion="3" minorVersion="2"/>
              <generalInfo name="Legacy" width="640" height="480"/>
              <playbackInfo><bpm curValue="130"/></playbackInfo>
              <layer layerIndex="0"><settings><name value="Layer 1"/></settings></layer>
              <track><settings><name value="Column 1"/></settings></track>
              <decks><deck name="Main" numClips="1">
                <clip layerIndex="0" trackIndex="0">
                  <settings><nameGiven value="Loop"/></settings>
                  <videoClip><source type="file" couldContainVideo="1"
                    name="media/loop.avi" shortName="loop.avi" ext=".avi"/></videoClip>
                </clip>
              </deck></decks>
            </composition>"#,
        )
        .unwrap();
        let project = Composition::open(&path, None).unwrap();
        assert_eq!(project.name, "Legacy");
        assert_eq!(project.version, "Resolume 3.2");
        assert_eq!(project.size, Some((640, 480)));
        assert_eq!(project.bpm, Some(130.));
        assert_eq!(project.decks.len(), 1);
        let clip = &project.decks[0].clips[&(0, 0)];
        assert_eq!(clip.name, "Loop");
        assert_eq!(clip.source, Source::Linked(media.join("loop.avi")));
    }

    #[test]
    fn legacy_relinks_only_visual_sources_and_keeps_sparse_order() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("show.avc");
        let folder = dir.path().join("new");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("live.mov"), []).unwrap();
        fs::write(&file, r#"<composition>
        <layerInfo layerCount="4" trackCount="12"/>
        <layer layerIndex="1">
          <settings><name value="Foreground"/><parameters><nameGiven value="Link 1"/></parameters></settings>
          <videoLayer><settings><parameters><parameter><name value="Opacity"/><values curValue="0.5"/></parameter></parameters></settings></videoLayer>
        </layer>
        <decks><deck orderId="2" name="Last"/><deck orderId="0" name="First">
          <clip layerIndex="1" trackIndex="10">
             <settings><name value="Real clip"/><parameters><nameGiven value="Wrong name"/></parameters></settings>
             <audioClip><source type="file" name="audio.mov"/></audioClip>
             <videoClip><source type="file" name="moved/live.mov"/></videoClip>
          </clip>
          <clip layerIndex="2" trackIndex="10"><audioClip><source type="file" name="moved/live.mov"/></audioClip></clip>
          <clip layerIndex="3" trackIndex="10"><videoClip><source type="generator"/><effect><source type="file" name="moved/live.mov"/></effect></videoClip></clip>
          <clip layerIndex="0" trackIndex="11"><videoClip><source type="file" name="https://host/live.mov"/></videoClip></clip>
        </deck></decks>
        </composition>"#).unwrap();
        let p = Composition::open(&file, Some(&folder)).unwrap();
        assert_eq!(p.audio_tracks, 2);
        assert_eq!(p.effect_count, 1);
        assert_eq!(p.bpm, None);
        assert_eq!(p.layers[&1].name, "Foreground");
        let page = p
            .page(Selection {
                target: 1,
                column_page: 1,
                apply_layers: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.deck.name, "First");
        assert_eq!(
            page.deck.clips[&(10, 1)].source,
            Source::Relinked(folder.join("live.mov"))
        );
        assert_eq!(page.deck.clips[&(11, 0)].source, Source::Blocked);
        assert_eq!(page.counts(), (1, 0, 3));
        let mut ws = StudioWorkspace::new();
        assert_eq!(page.apply(&mut ws, false), Ok(1));
        assert_eq!(ws.clip_matrix.slot(1, 10).unwrap().label, "Real clip");
        assert_eq!(ws.clip_matrix.layer_opacity[1], 0.5);
        assert!(ws
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
    }

    #[test]
    fn rejects_oversized_and_duplicate_legacy_entries() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("invalid.avc");
        for body in [
            "<deck/>".repeat(MAX_DECKS + 1),
            r#"<deck orderId="2"/><deck orderId="2"/>"#.into(),
            r#"<deck><clip trackIndex="4096" layerIndex="0"/></deck>"#.into(),
            format!(
                r#"<deck><clip trackIndex="1" layerIndex="1"><videoClip><source type="file" name="{}.mov"/></videoClip></clip></deck>"#,
                "a".repeat(MAX_PATH_BYTES)
            ),
        ] {
            fs::write(
                &path,
                format!("<composition><decks>{body}</decks></composition>"),
            )
            .unwrap();
            assert!(Composition::open(&path, None).is_err());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_temp_roots_accept_files_but_not_nested_or_user_created_links() {
        use std::os::unix::fs::symlink;

        for base in ["/tmp", "/var/tmp"] {
            let folder = tempfile::tempdir_in(base).unwrap();
            let nested = folder.path().join("media");
            fs::create_dir(&nested).unwrap();
            fs::write(nested.join("clip.mov"), b"local").unwrap();
            assert!(plain_path(&nested.join("clip.mov")));
            let alias = folder.path().join("tmp");
            symlink(&nested, &alias).unwrap();
            assert!(!plain_path(&alias.join("clip.mov")));
            let link = folder.path().join("shortcut.mov");
            symlink(nested.join("clip.mov"), &link).unwrap();
            assert!(!plain_path(&link));
        }
    }

    #[test]
    fn rejects_invalid_or_unsafe_references() {
        for v in [
            "https://host/file.mov",
            "//example/file.jpg",
            "file:///USB/clip.mov",
            "C:/CON.mov",
            "pipe:0",
            "D:video.mov",
            "c:/a:stream.gif",
        ] {
            assert!(!local_reference(v), "{v}");
        }
        assert!(local_reference("../media/桥梁.mov"));
        let dir = tempdir().unwrap();
        let path = dir.path().join("invalid.avc6");
        for xml in [
            r#"<!DOCTYPE Composition><Composition><Deck/></Composition>"#,
            r#"<html/>"#,
            r#"<Composition><Deck><Clip layerIndex="-1" columnIndex="0"/></Deck></Composition>"#,
            r#"<Composition><Deck><Clip layerIndex="2" columnIndex="4096"/></Deck></Composition>"#,
            r#"<Composition><Deck><Clip layerIndex="3" columnIndex="1"/><Clip layerIndex="3" columnIndex="1"/></Deck></Composition>"#,
            r#"<Composition><Deck numColumns="2000000000"/></Composition>"#,
        ] {
            fs::write(&path, xml).unwrap();
            assert!(Composition::open(&path, None).is_err(), "{xml}");
        }
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_XML + 1)
            .unwrap();
        assert!(Composition::open(&path, None).is_err());
    }

    #[test]
    #[ignore = "requires an installed Resolume Avenue 7.4 Example composition and its media"]
    fn installed_example() {
        let path = std::env::var_os("VOIDCAST_RESOLUME_EXAMPLE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from("C:/Program Files/Resolume Arena/default/Example.avc")
            });
        let start = std::time::Instant::now();
        let p = Composition::open(&path, None).unwrap();
        eprintln!(
            "{} · {} · {} decks in {:?}",
            p.version,
            p.name,
            p.decks.len(),
            start.elapsed()
        );
        assert_eq!(p.decks.len(), 4);
        assert_eq!(p.bpm, Some(128.));
        assert_eq!(p.size, Some((1280, 720)));
        assert_eq!(p.audio_tracks, 18);
        let mut ws = StudioWorkspace::new();
        for (deck, counts) in [(15, 0, 0), (18, 0, 0), (0, 0, 12), (0, 0, 2)]
            .into_iter()
            .enumerate()
        {
            let page = p
                .page(Selection {
                    deck,
                    target: deck % 2,
                    ..Default::default()
                })
                .unwrap();
            eprintln!("{} · {:?}", page.deck.name, page.counts());
            assert_eq!(page.counts(), counts);
            if counts.0 > 0 {
                assert_eq!(page.apply(&mut ws, true), Ok(counts.0));
                assert_eq!(ws.arena.active_deck, deck);
                assert!(ws
                    .clip_matrix
                    .active_slot_per_layer
                    .iter()
                    .all(Option::is_none));
            } else {
                assert_eq!(page.apply(&mut ws, true), Err(Issue::Empty));
            }
        }
        assert_eq!(ws.clip_matrix.slot(0, 0).unwrap().label, "FogAndDust");
        assert_eq!(ws.clip_matrix.slot(1, 10).unwrap().label, "Bass 001");
        for col in [0, 10, 4, 15] {
            ws.trigger_arena_column(col).unwrap();
            for l in [0, 1, 3] {
                assert!(ws.clip_matrix.slot(l, col).unwrap().active);
            }
        }
    }
}
