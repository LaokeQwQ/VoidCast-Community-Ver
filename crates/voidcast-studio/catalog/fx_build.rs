// Build-time only. JSON files are the source of truth; no file lookup in a show.
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u8,
    groups: Vec<String>,
    order: Vec<String>,
    effects: Vec<Effect>,
    presets: Vec<Preset>,
    drums: Drums,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Drums {
    quick_effects: Vec<String>,
    velocity: Velocity,
    tail_ms: Tails,
    pads: Vec<Pad>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Velocity {
    normal: u8,
    soft: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tails {
    short: u16,
    medium: u16,
    long: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pad {
    id: usize,
    key: String,
    letter: char,
    strength: u16,
    tail: u16,
    rgb: u16,
    zoom: u16,
    voice: Option<Voice>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Voice {
    effect: String,
    full: f32,
    ceiling: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Effect {
    id: u8,
    key: String,
    renderer: String,
    group: String,
    accent: u8,
    opacity: f32,
    control: Control,
    sample_value: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    min: f32,
    max: f32,
    reset: f32,
    unit: String,
    scale: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    id: usize,
    key: String,
    slots: Vec<Slot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    effect: String,
    amount: f32,
    opacity: f32,
    modulation: String,
    trigger: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Locale {
    schema: u8,
    sample: SampleText,
    beat_suffix: String,
    folds_suffix: String,
    groups: Vec<GroupText>,
    effects: Vec<EffectText>,
    presets: Vec<PresetText>,
    drums: Vec<DrumText>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SampleText {
    original: String,
    after: String,
    manual_only: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DrumText {
    key: String,
    name: String,
    inline: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupText {
    key: String,
    name: String,
    hint: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectText {
    key: String,
    name: String,
    category: String,
    description: String,
    parameter: String,
    aliases: Vec<String>,
    pad: String,
    inline: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetText {
    key: String,
    name: String,
}

fn read<T: serde::de::DeserializeOwned>(root: &Path, file: &str) -> T {
    let path = root.join(file);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn valid_key(key: &str) -> bool {
    key.split('_').all(|part| {
        part.starts_with(|c: char| c.is_ascii_lowercase())
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

fn variant(key: &str) -> String {
    assert!(valid_key(key), "FX: invalid key {key:?}");
    key.split('_')
        .map(|word| {
            let mut word = word.to_owned();
            word[..1].make_ascii_uppercase();
            word
        })
        .collect()
}

fn label(context: &str, value: &str) {
    assert!(
        !value.trim().is_empty() && !value.chars().any(char::is_control),
        "FX: blank or multiline text in {context}"
    );
}

impl Control {
    fn valid(&self, value: f32) -> bool {
        (self.min..=self.max).contains(&value)
            && match self.unit.as_str() {
                "beat" => value.fract() == 0.,
                "folds" => (value * 2.).fract() == 0.,
                _ => true,
            }
    }

    fn unit_code(&self, key: &str) -> String {
        assert!(
            self.min >= 0.
                && self.max <= 4.
                && self.min < self.max
                && self.valid(self.min)
                && self.valid(self.max)
                && self.valid(self.reset),
            "FX {key}: invalid control range, step or reset"
        );
        match (self.unit.as_str(), self.scale) {
            ("pixel" | "percent", Some(scale)) if scale > 0. && (self.max * scale).is_finite() => {
                format!("Unit::{}({scale:?})", variant(&self.unit))
            }
            ("scalar" | "beat" | "folds" | "degrees", None) => {
                format!("Unit::{}", variant(&self.unit))
            }
            _ => panic!("FX {key}: invalid unit or scale"),
        }
    }
}

// Store localized records as lists rather than JSON maps: a duplicate key
// must never silently replace a translation. Locale row order is immaterial.
fn translations<'a, T>(
    lang: &str,
    rows: &'a [T],
    key: impl Fn(&T) -> &str,
    expected: impl Iterator<Item = &'a str>,
) -> BTreeMap<&'a str, &'a T> {
    let mut map = BTreeMap::new();
    for row in rows {
        let name = key(row);
        assert!(
            map.insert(name, row).is_none(),
            "{lang}: duplicate FX translation {name}"
        );
    }
    let names = expected.collect::<BTreeSet<_>>();
    for name in &names {
        assert!(
            map.contains_key(name),
            "{lang}: missing FX translation {name}"
        );
    }
    for name in map.keys() {
        assert!(
            names.contains(name),
            "{lang}: unknown FX translation {name}"
        );
    }
    map
}

// An eight-note bank is part of the project, MIDI and phrase formats.
// Names and display order in a locale must never select the rendered voice.
fn drum_catalog(cat: &Catalog, zh: &Locale, en: &Locale, code: &mut String) {
    let bank = &cat.drums;
    let v = &bank.velocity;
    let t = &bank.tail_ms;
    assert_eq!(bank.pads.len(), 8, "FX pads: the MIDI bank has eight slots");
    assert!(
        0 < v.soft && v.soft < v.normal && v.normal <= 127,
        "FX pads: invalid velocities"
    );
    assert!(
        0 < t.short && t.short < t.medium && t.medium < t.long,
        "FX pads: tails must be positive and increasing"
    );
    let keys = || bank.pads.iter().map(|p| p.key.as_str());
    let left = translations("zh-CN pads", &zh.drums, |t| &t.key, keys());
    let right = translations("en-US pads", &en.drums, |t| &t.key, keys());
    let mut names = BTreeSet::new();
    let mut letters = BTreeSet::new();
    let mut native = Vec::new();
    let mut inline = Vec::new();
    let mut voices = BTreeSet::new();
    let mut rows = String::new();
    let mut captions = [String::new(), String::new()];
    writeln!(code, "#[allow(dead_code)] pub(crate) mod pads {{").unwrap();
    // The full picker shows the manual-only warning. The quick menu must
    // never offer one-click binding to a strobe.
    let mut quick = Vec::new();
    assert!(
        (1..=8).contains(&bank.quick_effects.len()),
        "FX pads: quick_effects needs 1 to 8 keys"
    );
    for key in &bank.quick_effects {
        let effect = cat
            .effects
            .iter()
            .find(|e| &e.key == key)
            .unwrap_or_else(|| panic!("FX pads: unknown quick effect {key}"));
        assert!(
            effect.renderer != "Strobe" && !quick.contains(&effect.id),
            "FX pads: duplicate or manual-only quick effect {key}"
        );
        quick.push(effect.id);
    }
    writeln!(
        code,
        "pub const QUICK_EFFECTS: [u8; {}] = {quick:?};",
        quick.len()
    )
    .unwrap();
    // Drum mappings, UI keycaps, guide text and help legend use this order.
    for (i, p) in bank.pads.iter().enumerate() {
        assert_eq!(i, p.id, "FX pad {}: duplicate/missing ID", p.key);
        assert!(
            valid_key(&p.key) && names.insert(p.key.as_str()),
            "FX pad: invalid or duplicate key {}",
            p.key
        );
        assert!(
            p.letter.is_ascii_uppercase() && letters.insert(p.letter),
            "FX pad {}: invalid or duplicate letter",
            p.key
        );
        assert!(
            p.strength <= 200 && p.tail <= 200 && p.rgb <= 100 && p.zoom <= 100,
            "FX pad {}: out of range",
            p.key
        );
        // Plain desk shortcuts dispatch after pad strikes. Do not mask
        // blackout, freeze, the phrase desk or MIDI learn with a pad.
        assert!(
            !matches!(p.letter, 'B' | 'F' | 'J' | 'M'),
            "FX pad {}: {} is reserved for a desk shortcut",
            p.key, p.letter
        );
        captions[i / 4].push(p.letter);
        let zh = left[p.key.as_str()];
        let en = right[p.key.as_str()];
        let a = &zh.name;
        let b = &en.name;
        label(&p.key, a);
        label(&p.key, b);
        assert!(
            a.chars().count() <= 3 && b.chars().count() <= 6,
            "FX pad {}: caption too long",
            p.key
        );
        let short_zh = zh.inline.as_deref().unwrap_or(a);
        let short_en = en.inline.as_deref().unwrap_or(b);
        label(&p.key, short_zh);
        label(&p.key, short_en);
        assert!(
            short_zh.chars().count() <= 2 && short_en.chars().count() <= 4,
            "FX pad {}: provide a shorter inline caption",
            p.key
        );
        inline.push((short_zh, short_en));
        let (full, ceiling) = match &p.voice {
            None if p.key == "impact" && i == 0 => {
                // A custom zoom + RGB pair, not a rack channel.
                native.push("u8::MAX".to_owned());
                (0., 0.)
            }
            Some(voice) if p.key != "impact" && i != 0 => {
                let max = match voice.effect.as_str() {
                    "pixelate" => 64.,
                    "glitch_tear" | "color_edges" | "orbit_twist" | "prism_tiles" | "luma_flow"
                    | "ink_tide" => 1.,
                    _ => panic!(
                        "FX pad {}: unsupported strip channel {}",
                        p.key, voice.effect
                    ),
                };
                assert!(
                    cat.effects.iter().any(|e| e.key == voice.effect)
                        && voices.insert(voice.effect.as_str())
                        && voice.full > 0.
                        && voice.full <= voice.ceiling
                        && voice.ceiling <= max,
                    "FX pad {}: missing, repeated or out-of-range voice",
                    p.key
                );
                native.push(format!("super::ids::{}", voice.effect.to_ascii_uppercase()));
                (voice.full, voice.ceiling)
            }
            _ => panic!(
                "FX pad {}: only Impact on pad zero has no rack equivalent",
                p.key
            ),
        };
        writeln!(
            code,
            "pub const {}: usize = {i};",
            p.key.to_ascii_uppercase()
        )
        .unwrap();
        writeln!(rows, "super::DrumDefault {{ letter:{:?}, zh:{a:?}, en:{b:?}, strength:{}, tail:{}, rgb:{}, zoom:{}, full:{full:?}, ceiling:{ceiling:?} }},",
            p.letter.to_string(),p.strength,p.tail,p.rgb,p.zoom).unwrap();
    }
    let spaced = captions.each_ref().map(|s| {
        s.chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    });
    let tails = [t.short, t.medium, t.long].map(|ms| f32::from(ms) / 1000.);
    writeln!(code, "pub const COUNT:usize = {};", bank.pads.len()).unwrap();
    writeln!(code, "pub const INLINE:[(&str,&str);COUNT]={inline:?};").unwrap();
    writeln!(code, "pub const GROUPS:[&str;2]={captions:?};").unwrap();
    writeln!(code, "pub const LEGEND:&str={:?};", spaced.join(" / ")).unwrap();
    writeln!(code, "pub const VELOCITY:[u8;2]=[{},{}];", v.normal, v.soft).unwrap();
    writeln!(code, "pub const TAIL_SECONDS:[f32;3]={tails:?};").unwrap();
    writeln!(code, "pub const NATIVE:[u8;COUNT]=[{}];", native.join(",")).unwrap();
    writeln!(
        code,
        "pub(crate) const DEFAULTS:[super::DrumDefault;COUNT]=[{rows}];"
    )
    .unwrap();
    writeln!(code, "}}").unwrap();
}

fn compile(mut cat: Catalog, zh: Locale, en: Locale) -> String {
    assert!(
        cat.schema == 1 && zh.schema == 1 && en.schema == 1,
        "Unsupported FX schema"
    );
    // Code 0..4 is already occupied by the original five performance macros.
    assert!(
        (1..=251).contains(&cat.effects.len()),
        "Invalid FX count for pad codes"
    );
    cat.effects.sort_by_key(|e| e.id);
    cat.presets.sort_by_key(|p| p.id);
    cat.drums.pads.sort_by_key(|p| p.id);

    let mut groups = BTreeSet::new();
    assert_eq!(
        cat.groups.first().map(String::as_str),
        Some("all"),
        "FX: missing all group"
    );
    for key in &cat.groups {
        assert!(
            key != "self" && groups.insert(variant(key)),
            "FX: invalid or duplicate group {key}"
        );
        assert!(
            key == "all" || cat.effects.iter().any(|e| &e.group == key),
            "Empty FX group {key}"
        );
    }
    let mut ids = BTreeMap::new();
    let mut renderers = BTreeSet::new();
    for (i, e) in cat.effects.iter().enumerate() {
        assert_eq!(
            i,
            usize::from(e.id),
            "FX {}: IDs must be unique and contiguous from zero",
            e.key
        );
        assert!(
            valid_key(&e.key) && ids.insert(e.key.as_str(), i).is_none(),
            "FX: bad or duplicate key {}",
            e.key
        );
        assert!(
            e.renderer.starts_with(|c: char| c.is_ascii_uppercase())
                && e.renderer.bytes().all(|c| c.is_ascii_alphanumeric())
                && renderers.insert(&e.renderer),
            "FX {}: bad or duplicate renderer",
            e.key
        );
        assert!(
            e.group != "all" && cat.groups.contains(&e.group),
            "FX {}: unknown group",
            e.key
        );
        assert!(
            e.accent < 4 && (0.0..=1.0).contains(&e.opacity),
            "FX {}: bad accent or opacity",
            e.key
        );
    }
    let order: Vec<_> = cat
        .order
        .iter()
        .map(|k| {
            *ids.get(k.as_str())
                .unwrap_or_else(|| panic!("Unknown FX in order: {k}"))
        })
        .collect();
    assert!(
        order.len() == ids.len() && order.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "FX order must contain each key exactly once"
    );

    let locales = [("zh-CN", "ZH", &zh), ("en-US", "EN", &en)];
    let mut code = String::new();
    writeln!(code, "pub const COUNT: usize = {};", ids.len()).unwrap();
    writeln!(code, "#[allow(dead_code)] pub(crate) mod ids {{").unwrap();
    for e in &cat.effects {
        writeln!(
            code,
            "pub const {}: u8 = {};",
            e.key.to_ascii_uppercase(),
            e.id
        )
        .unwrap();
    }
    writeln!(code, "}}").unwrap();
    // The renderer enum is the existing physical ABI. Editing the label or
    // display order must never make the same saved number run a different FX.
    writeln!(code, "#[cfg(feature=\"gpui-ui\")] const _: () = {{ use voidcast_native::renderer::{{FxKind, RACK_CAPACITY}}; assert!(COUNT == RACK_CAPACITY);").unwrap();
    for e in &cat.effects {
        writeln!(
            code,
            "assert!(ids::{} == FxKind::{} as u8);",
            e.key.to_ascii_uppercase(),
            e.renderer
        )
        .unwrap();
    }
    writeln!(code, "}};").unwrap();

    let mut search: Vec<_> = cat
        .effects
        .iter()
        .map(|e| format!("{} {}", e.key, e.key.replace('_', " ")))
        .collect();
    let mut labels = vec![vec![]; ids.len()];
    let mut preset_names = vec![vec![]; cat.presets.len()];
    for (lang, suffix, loc) in locales {
        label(lang, &loc.beat_suffix);
        label(lang, &loc.folds_suffix);
        let sample = &loc.sample;
        for caption in [&sample.original, &sample.after, &sample.manual_only] {
            label(lang, caption);
            assert!(
                caption.chars().count() <= if lang == "zh-CN" { 7 } else { 12 },
                "{lang}: FX sample caption too long: {caption}"
            );
        }
        writeln!(
            code,
            "#[cfg(any(feature=\"gpui-ui\", test))] const SAMPLE_{suffix}: SampleLabels = SampleLabels {{ original:{:?}, after:{:?}, manual_only:{:?} }};",
            sample.original, sample.after, sample.manual_only
        )
        .unwrap();
        writeln!(
            code,
            "const BEAT_{suffix}: &str = {:?}; const FOLDS_{suffix}: &str = {:?};",
            loc.beat_suffix, loc.folds_suffix
        )
        .unwrap();
        let names = translations(
            lang,
            &loc.effects,
            |r| &r.key,
            cat.effects.iter().map(|e| e.key.as_str()),
        );
        let sections = translations(
            lang,
            &loc.groups,
            |r| &r.key,
            cat.groups.iter().map(String::as_str),
        );
        let presets = translations(
            lang,
            &loc.presets,
            |r| &r.key,
            cat.presets.iter().map(|p| p.key.as_str()),
        );
        let mut text = vec![];
        for key in &cat.groups {
            let g = sections[key.as_str()];
            label(lang, &g.name);
            if key != "all" {
                label(lang, &g.hint);
            }
            text.push((&g.name, &g.hint));
        }
        writeln!(
            code,
            "#[cfg(feature=\"gpui-ui\")] const GROUPS_{suffix}: [(&str,&str); {}] = {text:?};",
            text.len()
        )
        .unwrap();
        let mut browser = vec![];
        let mut pads = vec![];
        for (i, e) in cat.effects.iter().enumerate() {
            let t = names[e.key.as_str()];
            let inline = t.inline.as_deref().unwrap_or(&t.pad);
            let (regular_max, inline_max) = if lang == "zh-CN" { (3, 2) } else { (6, 5) };
            assert!(
                t.pad.chars().count() <= regular_max && inline.chars().count() <= inline_max,
                "{lang}: FX {} pad caption too long",
                e.key
            );
            let fields = [
                t.name.as_str(),
                &t.category,
                &t.description,
                &t.parameter,
                &t.pad,
                inline,
                &sections[e.group.as_str()].name,
            ];
            for field in fields
                .into_iter()
                .chain(t.aliases.iter().map(String::as_str))
            {
                label(&format!("{lang}/{}", e.key), field);
                search[i].push(' ');
                search[i].push_str(field);
            }
            labels[i].push(&t.parameter);
            browser.push((&t.name, &t.category, e.accent, &t.description));
            pads.push((&t.pad, inline));
        }
        writeln!(
            code,
            "pub(crate) const BROWSER_{suffix}: [(&str,&str,u8,&str); COUNT] = {browser:?};"
        )
        .unwrap();
        writeln!(code,"#[cfg(any(feature=\"gpui-ui\", test))] pub(crate) const PADS_{suffix}: [(&str,&str); COUNT] = {pads:?};").unwrap();
        for (i, p) in cat.presets.iter().enumerate() {
            let t = presets[p.key.as_str()];
            label(lang, &t.name);
            preset_names[i].push(&t.name);
        }
    }

    let keys: Vec<_> = cat.effects.iter().map(|e| &e.key).collect();
    let opacity: Vec<_> = cat.effects.iter().map(|e| e.opacity).collect();
    // A thumbnail override changes only the sample, never the authored
    // control reset, a MIDI binding or a performance voice.
    let samples: Vec<_> = cat
        .effects
        .iter()
        .map(|e| {
            if e.renderer == "Strobe" {
                assert!(
                    e.sample_value.is_none(),
                    "FX {}: a manual-only strobe cannot have a sample",
                    e.key
                );
                return None;
            }
            let value = e.sample_value.unwrap_or(e.control.reset);
            assert!(
                e.control.valid(value),
                "FX {}: invalid sample_value or step",
                e.key
            );
            Some(value)
        })
        .collect();
    writeln!(
        code,
        "#[cfg(any(feature=\"gpui-ui\", test))] const SAMPLE_VALUES: [Option<f32>; COUNT] = {samples:?};"
    )
    .unwrap();
    let terms: Vec<_> = search.iter().map(|s| s.to_lowercase()).collect();
    writeln!(code, "pub const KEYS: [&str; COUNT] = {keys:?};").unwrap();
    writeln!(code, "const OPACITY: [f32; COUNT] = {opacity:?};").unwrap();
    writeln!(code, "const SEARCH: [&str; COUNT] = {terms:?};").unwrap();
    writeln!(
        code,
        "#[cfg(feature=\"gpui-ui\")] pub(crate) const ORDER: [u8; COUNT] = {order:?};"
    )
    .unwrap();
    let variants = cat.groups.iter().map(|k| variant(k)).collect::<Vec<_>>();
    let group_list = variants
        .iter()
        .map(|s| format!("Self::{s}"))
        .collect::<Vec<_>>()
        .join(",");
    let lookup = cat
        .effects
        .iter()
        .map(|e| format!("Group::{}", variant(&e.group)))
        .collect::<Vec<_>>()
        .join(",");
    let names = variants.join(",");
    let count = variants.len();
    // Grouped pickers share the browser's order without allocating or
    // sorting on each paint. "all" is a filter, not an actual section.
    let sections = cat
        .groups
        .iter()
        .zip(&variants)
        .skip(1)
        .map(|(key, group)| {
            let members: Vec<_> = order
                .iter()
                .copied()
                .filter(|&id| &cat.effects[id].group == key)
                .collect();
            format!("(Self::{group}, &{members:?}),")
        })
        .collect::<String>();
    writeln!(
        code,
        r#"
        #[cfg(feature="gpui-ui")]
        #[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
        pub(crate) enum Group {{ #[default] {names} }}
        #[cfg(feature="gpui-ui")]
        impl Group {{
            pub(crate) const ALL: [Self; {count}] = [{group_list}];
            pub(crate) const SECTIONS: &[(Self, &[u8])] = &[{sections}];
            pub(crate) fn name(self, english: bool) -> &'static str {{
                if english {{ GROUPS_EN[self as usize].0 }} else {{ GROUPS_ZH[self as usize].0 }}
            }}
            pub(crate) fn hint(self, english: bool) -> &'static str {{
                if english {{ GROUPS_EN[self as usize].1 }} else {{ GROUPS_ZH[self as usize].1 }}
            }}
            pub(crate) fn of(id: u8) -> Self {{
                const TABLE: [Group; COUNT] = [{lookup}];
                TABLE.get(usize::from(id)).copied().unwrap_or_default()
            }}
        }}
    "#
    )
    .unwrap();

    writeln!(code, "pub const CONTROLS: [Control; COUNT] = [").unwrap();
    for (e, words) in cat.effects.iter().zip(labels) {
        let c = &e.control;
        writeln!(
            code,
            "Control {{ zh:{:?}, en:{:?}, min:{:?}, max:{:?}, reset:{:?}, unit:{} }},",
            words[0],
            words[1],
            c.min,
            c.max,
            c.reset,
            c.unit_code(&e.key)
        )
        .unwrap();
    }
    writeln!(code, "];").unwrap();

    assert!(!cat.presets.is_empty(), "FX: empty factory preset list");
    let mut preset_keys = BTreeSet::new();
    writeln!(
        code,
        "pub const PRESETS: [Preset; {}] = [",
        cat.presets.len()
    )
    .unwrap();
    for (i, p) in cat.presets.iter().enumerate() {
        assert_eq!(i, p.id, "FX preset {}: gap or duplicate ID", p.key);
        assert!(
            valid_key(&p.key) && preset_keys.insert(&p.key) && !p.slots.is_empty(),
            "FX preset {}: invalid key, duplicate or empty rack",
            p.key
        );
        writeln!(
            code,
            "Preset {{ zh: {:?}, en: {:?}, slots: &[",
            preset_names[i][0], preset_names[i][1]
        )
        .unwrap();
        let mut used = BTreeSet::new();
        for slot in &p.slots {
            let i = *ids
                .get(slot.effect.as_str())
                .unwrap_or_else(|| panic!("FX preset {}: unknown effect {}", p.key, slot.effect));
            let e = &cat.effects[i];
            assert!(
                e.renderer != "Strobe"
                    && used.insert(i)
                    && e.control.valid(slot.amount)
                    && (0.0..=1.0).contains(&slot.opacity),
                "FX preset {}: duplicate, strobe or invalid value for {}",
                p.key,
                e.key
            );
            let source = match slot.modulation.as_str() {
                "fixed" => "None".into(),
                "fft" | "bpm" | "lfo" | "env" => variant(&slot.modulation),
                v => panic!("FX preset {}: invalid modulation {v}", p.key),
            };
            let trigger = variant(&slot.trigger);
            // Trigger variants are checked again by the Rust compiler.
            assert!(
                matches!(
                    slot.trigger.as_str(),
                    "off"
                        | "band"
                        | "bass"
                        | "mids"
                        | "treble"
                        | "hit"
                        | "kick"
                        | "vocal"
                        | "bass_line"
                        | "snare"
                        | "hats"
                        | "drum"
                        | "inst"
                ),
                "FX preset {}: invalid trigger",
                p.key
            );
            writeln!(
                code,
                "(ids::{}, {:?}, {:?}, ModSource::{source}, Trigger::{trigger}),",
                e.key.to_ascii_uppercase(),
                slot.amount,
                slot.opacity
            )
            .unwrap();
        }
        writeln!(code, "] }},").unwrap();
    }
    writeln!(code, "];").unwrap();
    drum_catalog(&cat, &zh, &en, &mut code);
    code
}

pub fn generate(manifest: &Path, out: &Path) {
    for input in [
        "catalog/fx_build.rs",
        "catalog/fx.json",
        "catalog/zh-CN/fx.json",
        "catalog/en-US/fx.json",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }
    let code = compile(
        read(manifest, "catalog/fx.json"),
        read(manifest, "catalog/zh-CN/fx.json"),
        read(manifest, "catalog/en-US/fx.json"),
    );
    let path = out.join("fx_catalog.rs");
    if fs::read_to_string(&path).ok().as_deref() != Some(&code) {
        let tmp = out.join("fx_catalog.rs.tmp");
        fs::write(&tmp, code).expect("Cannot write FX catalog");
        fs::rename(tmp, path).expect("Cannot publish FX catalog");
    }
}
