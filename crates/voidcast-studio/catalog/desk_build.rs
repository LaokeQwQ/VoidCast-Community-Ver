// Two static, typed Strings values. The UI never opens these files or looks
// up translations in a map. The compiler checks the emitted struct literals
// against the public Strings API, including lengths set by workspace constants.
use serde::{de, Deserialize};
use std::collections::BTreeMap;
use std::fmt::{self, Write};
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Desk {
    schema: u8,
    #[serde(deserialize_with = "unique_strings")]
    strings: BTreeMap<String, Row>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Row {
    Text(String),
    List(Vec<String>),
    Pairs(Vec<(String, String)>),
    Sources(Vec<(String, String, u8, String)>),
}

// A normal map deserializer would silently accept the last of two copies.
fn unique_strings<'de, D: de::Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, Row>, D::Error> {
    struct Unique;
    impl<'de> de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, Row>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object of unique desk strings")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut rows = BTreeMap::new();
            while let Some((key, row)) = map.next_entry::<String, Row>()? {
                if !key.starts_with(|c: char| c.is_ascii_lowercase())
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                {
                    return Err(de::Error::custom(format!("invalid desk key {key:?}")));
                }
                if rows.insert(key.clone(), row).is_some() {
                    return Err(de::Error::custom(format!("duplicate desk key {key}")));
                }
            }
            Ok(rows)
        }
    }
    input.deserialize_map(Unique)
}

// Preserve multiplicity and allow named arguments to move. These are plain
// labels, not format programs. Literal braces use {{ and }}.
fn fields(text: &str) -> Option<Vec<&str>> {
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    let mut rest = text;
    let mut args = Vec::new();
    while let Some(start) = rest.find(['{', '}']) {
        rest = &rest[start..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            rest = &rest[2..];
            continue;
        }
        let (arg, tail) = rest.strip_prefix('{')?.split_once('}')?;
        if !arg.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return None;
        }
        args.push(arg);
        rest = tail;
    }
    args.sort_unstable();
    Some(args)
}

const DRUM_KEYS: &str = "{drum_keys}";

fn compare(key: &str, a: &Row, b: &Row) -> Result<(), String> {
    let labels = |i: usize, zh: &str, en: &str| {
        let left = fields(zh)
            .ok_or_else(|| format!("zh-CN: invalid text or placeholder in {key}[{i}]"))?;
        let right = fields(en)
            .ok_or_else(|| format!("en-US: invalid text or placeholder in {key}[{i}]"))?;
        if left != right {
            return Err(format!(
                "placeholder mismatch in {key}[{i}]: {left:?} vs {right:?}"
            ));
        }
        Ok(())
    };
    match (a, b) {
        (Row::Text(a), Row::Text(b)) => labels(0, a, b)?,
        (Row::List(a), Row::List(b)) if !a.is_empty() && a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                labels(i, a, b)?;
            }
        }
        (Row::Pairs(a), Row::Pairs(b)) if !a.is_empty() && a.len() == b.len() => {
            if key == "shortcuts_list"
                && [a, b].iter().any(|rows| {
                    rows.iter().filter(|(binding, _)| binding == DRUM_KEYS).count() != 1
                })
            {
                return Err("shortcuts_list needs exactly one {drum_keys} binding".into());
            }
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                labels(i, &a.0, &b.0)?;
                labels(i, &a.1, &b.1)?;
            }
        }
        (Row::Sources(a), Row::Sources(b)) if !a.is_empty() && a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                if a.2 > 3 || a.2 != b.2 {
                    return Err(format!("invalid or inconsistent accent in {key}[{i}]"));
                }
                labels(i, &a.0, &b.0)?;
                labels(i, &a.1, &b.1)?;
                labels(i, &a.3, &b.3)?;
            }
        }
        _ => return Err(format!("empty or inconsistent shape/length for {key}")),
    }
    Ok(())
}

fn compile(zh: &Desk, en: &Desk) -> Result<String, String> {
    if zh.schema != 1 || en.schema != 1 || zh.strings.is_empty() {
        return Err("unsupported or empty desk catalog".into());
    }
    for (key, row) in &zh.strings {
        let peer = en
            .strings
            .get(key)
            .ok_or_else(|| format!("en-US: missing {key}"))?;
        compare(key, row, peer)?;
    }
    if let Some(extra) = en.strings.keys().find(|k| !zh.strings.contains_key(*k)) {
        return Err(format!("zh-CN: missing {extra}"));
    }

    let mut code = String::new();
    for (name, fx, desk) in [("ZH_CN", "BROWSER_ZH", zh), ("EN_US", "BROWSER_EN", en)] {
        // Keep the edition-dependent title and old per-effect aliases in
        // lockstep with the same constants used by the rest of the app.
        writeln!(
            code,
            r#"pub const {name}: Strings = {{
    use crate::fx::{{ids, {fx} as EFFECTS}};
    Strings {{
        splash_title: APP_NAME,
        browser_effects: EFFECTS,
        fx_chroma_grade: EFFECTS[ids::CHROMA_GRADE as usize].0,
        fx_rgb_shift: EFFECTS[ids::RGB_SHIFT as usize].0,
        fx_vignette: EFFECTS[ids::VIGNETTE as usize].0,
        fx_stage_bloom: EFFECTS[ids::STAGE_BLOOM as usize].0,"#
        )
        .unwrap();
        for (key, row) in &desk.strings {
            let value = match row {
                Row::Text(t) => format!("{t:?}"),
                Row::List(t) => format!("{t:?}"),
                Row::Pairs(t) if key == "shortcuts_list" => {
                    let mut pairs = String::from("[");
                    for (binding, text) in t {
                        if binding == DRUM_KEYS {
                            write!(pairs, "(crate::fx::pads::LEGEND, {text:?}),").unwrap();
                        } else {
                            write!(pairs, "({binding:?}, {text:?}),").unwrap();
                        }
                    }
                    pairs.push(']');
                    pairs
                }
                Row::Pairs(t) => format!("{t:?}"),
                Row::Sources(t) => format!("{t:?}"),
            };
            writeln!(code, "        {key}: {value},").unwrap();
        }
        writeln!(code, "    }}\n}};").unwrap();
    }
    Ok(code)
}

pub fn generate(manifest: &Path, out: &Path) {
    println!("cargo:rerun-if-changed=catalog/desk_build.rs");
    let read = |locale: &str| {
        let file = format!("catalog/{locale}/desk.json");
        println!("cargo:rerun-if-changed={file}");
        let bytes = fs::read(manifest.join(&file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        serde_json::from_slice::<Desk>(&bytes).unwrap_or_else(|e| panic!("{file}: {e}"))
    };
    let code = compile(&read("zh-CN"), &read("en-US")).unwrap_or_else(|e| panic!("desk.json: {e}"));
    let path = out.join("desk_catalog.rs");
    if fs::read_to_string(&path).ok().as_deref() != Some(&code) {
        let tmp = out.join("desk_catalog.rs.tmp");
        fs::write(&tmp, code).expect("Cannot write desk catalog");
        fs::rename(tmp, path).expect("Cannot publish desk catalog");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk(body: &str) -> Result<Desk, serde_json::Error> {
        serde_json::from_str(&format!(r#"{{"schema":1,"strings":{{{body}}}}}"#))
    }

    #[test]
    fn rejects_duplicate_missing_and_unsafe_keys() {
        assert!(desk(r#""foo":"a","foo":"b""#).is_err());
        assert!(desk(r#""foo;":"a""#).is_err());
        let a = desk(r#""foo":"a""#).unwrap();
        let b = desk(r#""foo":"b","bar":"c""#).unwrap();
        assert!(compile(&a, &b).is_err());
        assert!(compile(&b, &a).is_err());
    }

    #[test]
    fn lists_and_source_metadata_must_match() {
        for (a, b) in [
            (r#"["A","B"]"#, r#"["A"]"#),
            (r#"["A"]"#, r#""A""#),
            (r#"["A"]"#, r#"["  "]"#),
            (r#"[["A","B"]]"#, r#"[["A","{b}"]]"#),
            (r#"[["A","B",0,"C"]]"#, r#"[["A","B",2,"C"]]"#),
        ] {
            let row = |s| serde_json::from_str::<Row>(s).unwrap();
            assert!(compare("items", &row(a), &row(b)).is_err());
        }
    }

    #[test]
    fn placeholder_checks_are_per_label() {
        let title = |s: &str| Row::Text(s.into());
        let a = title("{count} / {total} {{unit}}");
        assert!(compare("title", &a, &title("{total}: {count}")).is_ok());
        for text in [
            "{count}",
            "{count} {count} {total}",
            "{n} {total}",
            "{count",
            "}",
            "",
        ] {
            assert!(compare("title", &a, &title(text)).is_err(), "{text}");
        }
    }

    #[test]
    fn shortcut_legend_is_bound_once_at_the_same_position() {
        let row = |a: &str, b: &str| {
            Row::Pairs(vec![(a.into(), "first".into()), (b.into(), "second".into())])
        };
        let mapped = row(DRUM_KEYS, "F1");
        assert!(compare("shortcuts_list", &mapped, &mapped).is_ok());
        for bad in [row("F2", "F1"), row(DRUM_KEYS, DRUM_KEYS), row("F1", DRUM_KEYS)] {
            assert!(compare("shortcuts_list", &mapped, &bad).is_err());
        }
    }

    #[test]
    fn real_translations_compile_with_shared_effects() {
        let zh = serde_json::from_str(include_str!("zh-CN/desk.json")).unwrap();
        let en = serde_json::from_str(include_str!("en-US/desk.json")).unwrap();
        let code = compile(&zh, &en).unwrap();
        assert!(code.contains("pub const ZH_CN: Strings"));
        assert!(code.contains("pub const EN_US: Strings"));
        assert!(code.contains("browser_effects: EFFECTS"));
        assert_eq!(code.matches("crate::fx::pads::LEGEND").count(), 2);
        assert!(!code.contains(DRUM_KEYS));
    }
}
