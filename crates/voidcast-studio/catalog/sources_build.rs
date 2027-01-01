// Build-time only. JSON supplies stable identities and bilingual copy.
// Platform checks must run in the target crate, not on the build host.
use serde::Deserialize;
use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    schema: u8,
    core_rows: usize,
    rows: Vec<Declaration>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    order: u16,
    id: String,
    direction: Direction,
    group: Group,
    platform: Platform,
    policy: Policy,
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Direction {
    Input,
    Output,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Group {
    File,
    Generator,
    Audio,
    Network,
    Capture,
    Desktop,
    Mobile,
    Document,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Platform {
    All,
    Windows,
    Macos,
    Desktop,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Policy {
    Available,
    Experimental,
    Unavailable,
    GuiAvailable,
    GuiExperimental,
    WindowsInput,
    OptionalAudio,
    Ndi,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Translation {
    schema: u8,
    locale: String,
    status: Status,
    rows: Vec<Labels>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    available: String,
    experimental: String,
    unavailable: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Labels {
    id: String,
    name: String,
    backend: Backend,
    detail: String,
    latency: String,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Backend {
    Shared(String),
    Desktop { windows: String, macos: String },
}

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/catalog/video_label.rs"));

fn text(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.len() <= 4096
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn valid_key(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

impl Declaration {
    // Limit each class to implemented directions, exposure and maturity rules.
    // In particular, changing a locale or the build host cannot promote a
    // placeholder to an output. Network IDs are also used by the F8 shortcut.
    fn valid(&self) -> bool {
        use Direction::{Input, Output};
        use Policy::*;
        let common = self.platform == Platform::All;
        let id = self.id.as_str();
        if id.starts_with("audio-") != (self.group == Group::Audio)
            || (id.starts_with("ndi-") || id.starts_with("spout-")) && self.group != Group::Network
        {
            return false;
        }
        match (self.direction, self.group, self.policy) {
            (Input, Group::File | Group::Generator, Available) => common,
            (Input, Group::Text, GuiAvailable | Unavailable) => common,
            (Input, Group::Audio, GuiExperimental) => matches!(
                (id, self.platform),
                ("audio-coreaudio", Platform::Macos) | ("audio-output-analysis", Platform::Desktop)
            ),
            (Input, Group::Audio, WindowsInput) => matches!(
                (id, self.platform),
                ("audio-wasapi", Platform::Windows) | ("audio-dshow", Platform::All)
            ),
            (Input, Group::Audio, OptionalAudio) => {
                common
                    && !matches!(
                        id,
                        "audio-wasapi"
                            | "audio-dshow"
                            | "audio-coreaudio"
                            | "audio-output-analysis"
                    )
            }
            (Input, Group::Capture, Unavailable) => common,
            (
                Input,
                Group::Capture | Group::Desktop | Group::Mobile | Group::Document,
                WindowsInput,
            ) => common,
            (direction, Group::Network, Experimental) if self.platform == Platform::Desktop => {
                matches!((id, direction), ("spout-receive", Input) | ("spout-output", Output))
            }
            (direction, Group::Network, policy) if common => matches!(
                (self.id.as_str(), direction, policy),
                ("ndi-receive", Input, Ndi)
                    | ("ndi-output", Output, Ndi)
                    | ("ip-stream", Input, Unavailable)
            ),
            _ => false,
        }
    }

    fn maturity(&self) -> String {
        match self.policy {
            Policy::Available => "SourceMaturity::Available",
            Policy::Experimental => "SourceMaturity::Experimental",
            Policy::Unavailable => "SourceMaturity::NotIntegrated",
            Policy::GuiAvailable => "GUI_AVAILABLE",
            Policy::GuiExperimental => "GUI_EXPERIMENTAL",
            Policy::Ndi => "NDI_IO",
            Policy::WindowsInput if self.group != Group::Audio => "LOCAL_INPUT",
            Policy::WindowsInput | Policy::OptionalAudio => {
                return format!(
                    "audio_input({:?}, {})",
                    self.id,
                    self.policy == Policy::WindowsInput
                )
            }
        }
        .to_owned()
    }
}

fn backend(labels: &Labels, source: &Declaration, locale: &str) -> Result<String, String> {
    if labels.id != source.id {
        return Err(format!(
            "{locale}: expected {} at order {}",
            source.id, source.order
        ));
    }
    for (field, s) in [
        ("name", &labels.name),
        ("detail", &labels.detail),
        ("latency", &labels.latency),
    ] {
        if !text(s) {
            return Err(format!("{locale}: invalid {}.{field}", source.id));
        }
    }
    match &labels.backend {
        Backend::Shared(s) if source.platform != Platform::Desktop && text(s) => {
            Ok(format!("{s:?}"))
        }
        Backend::Desktop { windows, macos }
            if source.platform == Platform::Desktop && text(windows) && text(macos) =>
        {
            Ok(format!(
                "if cfg!(windows) {{ {windows:?} }} else {{ {macos:?} }}"
            ))
        }
        _ => Err(format!(
            "{locale}: invalid platform labels for {}",
            source.id
        )),
    }
}

fn compile(sources: &Inventory, zh: &Translation, en: &Translation) -> Result<String, String> {
    if sources.schema != 1 || sources.rows.is_empty() {
        return Err("unsupported or empty inventory".into());
    }
    if sources
        .rows
        .iter()
        .filter(|row| row.policy != Policy::OptionalAudio)
        .count()
        != sources.core_rows
    {
        return Err("core inventory length changed".into());
    }
    for (t, locale) in [(zh, "zh-CN"), (en, "en-US")] {
        if t.schema != 1 || t.locale != locale || t.rows.len() != sources.rows.len() {
            return Err(format!("{locale}: wrong schema, locale or row count"));
        }
        let status = [
            &t.status.available,
            &t.status.experimental,
            &t.status.unavailable,
        ];
        if !status.iter().all(|v| text(v)) || status.into_iter().collect::<BTreeSet<_>>().len() != 3
        {
            return Err(format!("{locale}: missing or ambiguous status labels"));
        }
    }
    let mut code = String::new();
    for (name, a, b) in [
        ("AVAILABLE", &zh.status.available, &en.status.available),
        (
            "EXPERIMENTAL",
            &zh.status.experimental,
            &en.status.experimental,
        ),
        (
            "UNAVAILABLE",
            &zh.status.unavailable,
            &en.status.unavailable,
        ),
    ] {
        writeln!(code, "const STATUS_{name}: [&str; 2] = [{a:?}, {b:?}];").unwrap();
    }
    writeln!(
        code,
        "pub const SOURCE_CAPABILITIES: &[SourceCapability] = &["
    )
    .unwrap();
    let mut ids = BTreeSet::new();
    let mut last = 0;
    for (i, row) in sources.rows.iter().enumerate() {
        if !valid_key(&row.id) || !ids.insert(row.id.as_str()) || row.order <= last {
            return Err(format!(
                "invalid/duplicate ID or out-of-order declaration at row {}",
                i + 1
            ));
        }
        last = row.order;
        if !row.valid() {
            return Err(format!("invalid capability declaration: {}", row.id));
        }
        let mut aliases = BTreeSet::new();
        if row.aliases.len() > 32
            || row.aliases.iter().any(|a| {
                !text(a)
                    || a.len() > 96
                    || a.to_lowercase() != *a
                    || a.contains([' ', '®'])
                    || !aliases.insert(a)
            })
        {
            return Err(format!("invalid search aliases for {}", row.id));
        }
        let target = match row.platform {
            Platform::All => "",
            Platform::Windows => "#[cfg(windows)]",
            Platform::Macos => r#"#[cfg(target_os = "macos")]"#,
            Platform::Desktop => r#"#[cfg(any(windows, target_os = "macos"))]"#,
        };
        if !target.is_empty() {
            writeln!(code, "    {target}").unwrap();
        }
        // All variable strings are quoted as Rust literals. The only enum
        // identifiers emitted here come from the closed types above.
        writeln!(code, "    SourceCapability {{").unwrap();
        writeln!(code, "        id: {:?},", row.id).unwrap();
        writeln!(
            code,
            "        direction: SourceDirection::{:?},",
            row.direction
        )
        .unwrap();
        writeln!(code, "        group: SourceGroup::{:?},", row.group).unwrap();
        writeln!(code, "        maturity: {},", row.maturity()).unwrap();
        for (locale, key) in [(zh, "zh"), (en, "en")] {
            let t = &locale.rows[i];
            let label = backend(t, row, &locale.locale)?;
            writeln!(code, "        name_{key}: {},", video_label(&t.name)).unwrap();
            writeln!(code, "        backend_{key}: {label},").unwrap();
            writeln!(code, "        detail_{key}: {:?},", t.detail).unwrap();
            writeln!(code, "        latency_{key}: {},", video_label(&t.latency)).unwrap();
        }
        writeln!(code, "    }},").unwrap();
    }
    for id in ["ndi-receive", "ndi-output", "spout-receive", "spout-output"] {
        if !ids.contains(id) {
            return Err(format!("missing network binding {id}"));
        }
    }
    writeln!(
        code,
        "];\nfn source_aliases(id: &str) -> &'static [&'static str] {{\n    match id {{"
    )
    .unwrap();
    for row in &sources.rows {
        if !row.aliases.is_empty() {
            writeln!(code, "        {:?} => &{:?},", row.id, row.aliases).unwrap();
        }
    }
    code.push_str("        _ => &[],\n    }\n}\n");
    Ok(code)
}

pub fn generate(manifest: &Path, out: &Path) {
    println!("cargo:rerun-if-changed=catalog/sources_build.rs");
    println!("cargo:rerun-if-changed=catalog/video_label.rs");
    fn read<T: serde::de::DeserializeOwned>(root: &Path, path: &str) -> T {
        println!("cargo:rerun-if-changed={path}");
        let bytes = fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"))
    }
    let code = compile(
        &read(manifest, "catalog/sources.json"),
        &read(manifest, "catalog/zh-CN/sources.json"),
        &read(manifest, "catalog/en-US/sources.json"),
    )
    .unwrap_or_else(|e| panic!("sources.json: {e}"));
    let target = out.join("sources_catalog.rs");
    if fs::read_to_string(&target).ok().as_deref() != Some(&code) {
        let tmp = out.join("sources_catalog.rs.tmp");
        fs::write(&tmp, code).expect("Cannot write source catalog");
        fs::rename(tmp, target).expect("Cannot publish source catalog");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> (Inventory, Translation, Translation) {
        (
            serde_json::from_str(include_str!("sources.json")).unwrap(),
            serde_json::from_str(include_str!("zh-CN/sources.json")).unwrap(),
            serde_json::from_str(include_str!("en-US/sources.json")).unwrap(),
        )
    }

    #[test]
    fn bundled_languages_have_the_same_order_and_target_specific_backends() {
        let (s, zh, en) = sample();
        let code = compile(&s, &zh, &en).unwrap();
        assert_eq!(code.matches("    SourceCapability {").count(), s.rows.len());
        assert!(code.contains("#[cfg(windows)]"));
        assert!(code.contains("#[cfg(target_os = \"macos\")]"));
        assert!(code.contains("backend_en: if cfg!(windows)"));
        assert_eq!(compile(&s, &zh, &en).unwrap(), code);
    }

    #[test]
    fn optional_inputs_can_be_omitted_but_a_core_row_cannot_disappear() {
        let (mut s, mut zh, mut en) = sample();
        s.rows.retain(|row| row.policy != Policy::OptionalAudio);
        for t in [&mut zh, &mut en] {
            t.rows
                .retain(|label| s.rows.iter().any(|row| row.id == label.id));
        }
        assert!(compile(&s, &zh, &en).is_ok());
        s.rows.pop();
        zh.rows.pop();
        en.rows.pop();
        assert!(compile(&s, &zh, &en).is_err());
    }

    #[test]
    fn mismatched_keys_locale_platform_shape_and_empty_copy_are_rejected() {
        let (s, zh, mut en) = sample();
        assert!(compile(&s, &en, &zh).is_err());
        en.rows.swap(0, 1);
        assert!(compile(&s, &zh, &en).is_err());
        en.rows.swap(0, 1);
        let i = s
            .rows
            .iter()
            .position(|row| row.platform == Platform::Desktop)
            .unwrap();
        en.rows[i].backend = Backend::Shared("single platform".into());
        assert!(compile(&s, &zh, &en).is_err());
        let (s, zh, mut en) = sample();
        en.rows[0].latency.clear();
        assert!(compile(&s, &zh, &en).is_err());
        let (s, zh, mut en) = sample();
        en.rows.pop();
        assert!(compile(&s, &zh, &en).is_err());
    }

    #[test]
    fn declaration_contract_rejects_reordering_duplicates_or_fake_outputs() {
        let (mut s, mut zh, mut en) = sample();
        s.rows.swap(0, 1);
        zh.rows.swap(0, 1);
        en.rows.swap(0, 1);
        assert!(compile(&s, &zh, &en).is_err());
        let (mut s, zh, en) = sample();
        s.rows[0].direction = Direction::Output;
        assert!(compile(&s, &zh, &en).is_err());
        let (mut s, mut zh, mut en) = sample();
        let id = s.rows[0].id.clone();
        s.rows[1].id = id.clone();
        zh.rows[1].id = id.clone();
        en.rows[1].id = id;
        assert!(compile(&s, &zh, &en).is_err());
        assert!(!valid_key("bad--id") && !valid_key("id\";") && !valid_key("Unknown"));
    }

    #[test]
    fn unknown_and_duplicate_fields_fail_and_label_quotes_are_data() {
        let input = include_str!("sources.json");
        for bad in [r#""schema":1,"schema""#, r#""unknown":1,"schema""#] {
            assert!(
                serde_json::from_str::<Inventory>(&input.replacen("\"schema\"", bad, 1)).is_err()
            );
        }
        let (s, zh, mut en) = sample();
        en.rows[0].name = r#"Camera "A" \ input"#.into();
        let code = compile(&s, &zh, &en).unwrap();
        assert!(code.contains(r#"name_en: "Camera \"A\" \\ input","#));
    }
}
