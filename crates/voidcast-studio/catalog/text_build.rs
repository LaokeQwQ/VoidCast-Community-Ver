// Static bilingual UI entries. Parsing and joins happen in cargo's host
// process only. No disk reads, fallback language or map lookup while playing.
use serde::{de, Deserialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write};
use std::fs;
use std::path::Path;

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/catalog/video_label.rs"));


#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u8,
    #[serde(deserialize_with = "unique")]
    text: BTreeMap<String, String>,
    #[serde(deserialize_with = "unique")]
    format: BTreeMap<String, String>,
}

fn valid_key(key: &str) -> bool {
    let Some((area, name)) = key.split_once('.') else {
        return false;
    };
    area.starts_with(|c: char| c.is_ascii_lowercase())
        && area
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c == b'_' || c.is_ascii_digit())
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c == b'_' || c.is_ascii_digit())
        && key.len() <= 112
}

fn unique<'de, D: de::Deserializer<'de>>(input: D) -> Result<BTreeMap<String, String>, D::Error> {
    struct Rows;
    impl<'de> de::Visitor<'de> for Rows {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a map of unique area.LABEL translations")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut labels = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, String>()? {
                if !valid_key(&key) {
                    return Err(de::Error::custom(format!("invalid key {key:?}")));
                }
                if value.trim().is_empty()
                    || value
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
                {
                    return Err(de::Error::custom(format!("invalid text at {key}")));
                }
                if labels.insert(key.clone(), value).is_some() {
                    return Err(de::Error::custom(format!("duplicate label {key}")));
                }
            }
            Ok(labels)
        }
    }
    input.deserialize_map(Rows)
}

// Named and explicit positional fields may move or repeat in translation.
// Implicit fields may not change order or format specifier. Rust also checks
// the generated format! invocations against the actual call-site arguments.
fn fields(input: &str) -> Option<(Vec<&str>, BTreeSet<&str>)> {
    let mut implicit = Vec::new();
    let mut explicit = BTreeSet::new();
    let mut rest = input;
    while let Some(start) = rest.find(['{', '}']) {
        rest = &rest[start..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            rest = &rest[2..];
            continue;
        }
        let (key, tail) = rest.strip_prefix('{')?.split_once('}')?;
        if key.contains('{') {
            return None;
        }
        if key.is_empty() || key.starts_with(':') {
            implicit.push(key);
        } else {
            explicit.insert(key);
        }
        rest = tail;
    }
    Some((implicit, explicit))
}

#[derive(Default)]
struct Output {
    names: BTreeSet<String>,
    areas: BTreeMap<String, String>,
}
impl Output {
    fn merge(&mut self, zh: &Catalog, en: &Catalog) -> Result<(), String> {
        if zh.schema != 1 || en.schema != 1 || zh.text.is_empty() {
            return Err("unsupported or empty language catalog".into());
        }
        for (is_format, a, b) in [(false, &zh.text, &en.text), (true, &zh.format, &en.format)] {
            if let Some(extra) = b.keys().find(|k| !a.contains_key(*k)) {
                return Err(format!("missing zh-CN entry {extra}"));
            }
            for (key, left) in a {
                let Some(right) = b.get(key) else {
                    return Err(format!("missing en-US entry {key}"));
                };
                if !self.names.insert(key.clone()) {
                    return Err(format!("repeated label {key}"));
                }
                let (area, name) = key.split_once('.').unwrap();
                let out = self.areas.entry(area.to_owned()).or_default();
                if is_format {
                    let Some(placeholders) = fields(left) else {
                        return Err(format!("invalid zh-CN format {key}"));
                    };
                    if fields(right).as_ref() != Some(&placeholders) {
                        return Err(format!("placeholders differ for {key}"));
                    }
                    // Arguments are passed explicitly at the invocation site.
                    // Only the selected locale evaluates the expressions.
                    writeln!(out,"macro_rules! {name} {{ ($en:expr, $($args:tt)*) => {{{{ if $en {{ format!({right:?},$($args)*) }} else {{ format!({left:?},$($args)*) }} }}}}; }}").unwrap();
                    writeln!(out, "pub(crate) use {name};").unwrap();
                } else {
                    if left.contains(['{', '}']) || right.contains(['{', '}']) {
                        return Err(format!("put format fields in the format section: {key}"));
                    }
                    if left.matches("@share").count() != right.matches("@share").count()
                        || left.matches("@share2").count() != right.matches("@share2").count()
                    {
                        return Err(format!("platform markers differ for {key}"));
                    }
                    let (left, right) = (video_label(left), video_label(right));
                    writeln!(out, "pub const {name}: super::Text = ({left},{right});").unwrap();
                }
            }
        }
        Ok(())
    }
    fn finish(self) -> String {
        let mut code = String::new();
        for (area, body) in self.areas {
            writeln!(
                code,
                "#[allow(unused_macros,unused_imports)] pub mod {area} {{\n{body}}}"
            )
            .unwrap();
        }
        code
    }
}
pub fn generate(root: &Path, out: &Path) {
    let mut output = Output::default();
    let parts = [
        "studio",
    ];
    for part in parts {
        let read = |locale: &str| -> Catalog {
            let path = root
                .join("catalog")
                .join(locale)
                .join(format!("{part}.json"));
            println!("cargo:rerun-if-changed={}", path.display());
            let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        };
        output
            .merge(&read("zh-CN"), &read("en-US"))
            .unwrap_or_else(|e| panic!("{part}.json: {e}"));
    }
    fs::write(out.join("messages.rs"), output.finish()).expect("write static UI strings");
}

#[cfg(test)]
mod tests {
    #[test]
    fn localized_sharing_follows_the_target_not_build_host() {
        let label = super::video_label("@share / @share2");
        assert!(label.contains("Syphon / Syphon"));
        assert!(label.contains("Spout / Spout 2"));
        assert!(!label.contains("@share"));
        assert_eq!(super::video_label("VC"), r#""VC""#);
    }

    use super::*;
    #[test]
    fn catalog_matches_every_compiled_translation() {
        let scratch = tempfile::tempdir().unwrap();
        generate(Path::new(env!("CARGO_MANIFEST_DIR")), scratch.path());
        let installed = Path::new(env!("OUT_DIR")).join("messages.rs");
        let rebuilt = scratch.path().join("messages.rs");
        assert!(fs::read(installed).unwrap() == fs::read(rebuilt).unwrap());
    }

    #[test]
    fn rejects_duplicates_empty_and_unsafe_names() {
        for value in [
            r#"{"ui.PLAY":"start","ui.PLAY":"stop"}"#,
            r#"{"ui.PLAY":"   "}"#,
            r#"{"ui.INVALID-KEY":"x"}"#,
            r#"{"ui.PLAY":"\u0000"}"#,
        ] {
            let json = format!(r#"{{"schema":1,"text":{value},"format":{{}}}}"#);
            assert!(serde_json::from_str::<Catalog>(&json).is_err());
        }
    }

    #[test]
    fn arguments_must_survive_translation() {
        assert_eq!(
            fields("{count} · {rate:.1}"),
            fields("{rate:.1} ({count}/{count})")
        );
        assert_ne!(fields("Track {} {key}"), fields("Track {}"));
        assert_ne!(fields("FPS {:.1}"), fields("FPS {}"));
        assert_eq!(fields("{{ on }}"), fields("plain"));
        for bad in ["}", "{id}}", "{x", "{{{"] {
            assert!(fields(bad).is_none());
        }
    }

    #[test]
    fn language_keys_and_parts_must_be_disjoint() {
        let a: Catalog =
            serde_json::from_str(r#"{"schema":1,"text":{"ui.STOP":"停止"},"format":{}}"#).unwrap();
        let b: Catalog =
            serde_json::from_str(r#"{"schema":1,"text":{"ui.START":"Go"},"format":{}}"#).unwrap();
        let mut out = Output::default();
        assert!(out.merge(&a, &b).is_err());
        out.merge(&a, &a).unwrap();
        assert!(out.merge(&a, &a).is_err());
    }
}
