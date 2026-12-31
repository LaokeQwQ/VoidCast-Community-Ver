use super::*;
use serde_json::{Value, json};
use std::io::{Cursor, Write};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

// Digest of two bytes: {}. Also exercises the resource caps filled in by the
// Go SDK's Manifest.Validate, and an uppercase hex string as accepted by Go.
fn sdk_manifest() -> Value {
    json!({
        "schema_version":"1", "id":"org.voidcast.演出", "name":"开场",
        "kind":"show-template", "version":"1.2.3", "author":"现场", "license":"CC0",
        "entry_point":"payload.json",
        "sha256":"44136FA355B3678A1146AD16F7E8649E94FB4FC21FE77E8310C060F61CAAFF8A",
        "permissions":{"allow_network":false, "allow_filesystem":false,
                        "max_wasm_fuel":1000000, "max_memory_bytes":16777216}
    })
}

fn package(manifest: &Value, payload: &[u8]) -> Vec<u8> {
    archive::write(&serde_json::to_vec(manifest).unwrap(), payload).unwrap()
}

fn deflated(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for &(name, body) in entries {
        writer.start_file(name, options).unwrap();
        writer.write_all(body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn export_is_stable_data_only_and_preserves_exact_utf8_payload() {
    let payload = " \n{\"音乐\":\"夜色\"}\r\n".as_bytes();
    let mut ids = Vec::new();
    for kind in [Kind::ShowTemplate, Kind::ControllerMap] {
        let bytes = encode(kind, "  混音台  ", payload).unwrap();
        assert_eq!(bytes, encode(kind, "混音台", payload).unwrap());
        let mut zip = archive::open(&bytes).unwrap();
        assert_eq!(zip.len(), 2);
        let metadata = archive::read(&mut zip, MANIFEST, MAX_MANIFEST_BYTES).unwrap();
        let manifest: Value = serde_json::from_slice(&metadata).unwrap();
        assert_eq!(manifest["schema_version"], "1");
        assert_eq!(
            manifest["permissions"],
            json!({"allow_network":false,"allow_filesystem":false})
        );
        assert_eq!(manifest["kind"], kind.tag());
        assert_eq!(manifest["entry_point"], PAYLOAD);
        let parsed = decode(&bytes).unwrap();
        assert_eq!(parsed.name, "混音台");
        assert_eq!(parsed.kind, kind);
        assert_eq!(parsed.payload, payload);
        assert_eq!(
            parsed.id,
            decode(&encode(kind, "新名字", payload).unwrap())
                .unwrap()
                .id
        );
        assert_ne!(
            parsed.id,
            decode(&encode(kind, "混音台", b"[]").unwrap()).unwrap().id
        );
        ids.push(parsed.id);
    }
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn sdk_manifest_supported_but_neither_programs_nor_new_permissions_are_accepted() {
    let imported = decode(&package(&sdk_manifest(), b"{}")).unwrap();
    assert_eq!(
        (imported.author.as_str(), imported.license.as_str()),
        ("现场", "CC0")
    );
    assert_eq!(imported.sha256, format!("{:x}", Sha256::digest(b"{}")));
    for kind in ["wgsl-effect", "wasm-node", "other"] {
        let mut manifest = sdk_manifest();
        manifest["kind"] = json!(kind);
        assert_eq!(decode(&package(&manifest, b"{}")), Err(Error::Kind));
    }
    for policy in [
        json!({"allow_network":true}),
        json!({"allow_filesystem":true}),
        json!({"allowed_paths":["music"]}),
        json!({"max_wasm_fuel":1_000_001}),
        json!({"max_memory_bytes":16_777_217}),
        json!({"allow_exec":true}),
        json!({"ALLOW_NETWORK":true}),
        json!([false, false]),
        Value::Null,
    ] {
        let mut manifest = sdk_manifest();
        manifest["permissions"] = policy;
        assert!(decode(&package(&manifest, b"{}")).is_err());
    }
    let mut minimal = sdk_manifest();
    minimal.as_object_mut().unwrap().remove("permissions");
    assert!(decode(&package(&minimal, b"{}")).is_ok());
}

#[test]
fn malformed_metadata_duplicate_keys_and_wrong_digest_are_rejected() {
    for (field, value) in [
        ("entry_point", "./payload.json"),
        ("entry_point", "PAYLOAD.JSON"),
        ("id", ".."),
        ("id", "a/b"),
        ("id", "C:\\file"),
        ("id", "a\0b"),
        ("schema_version", "2"),
        ("engine_api_min", "9"),
        ("name", "  "),
        ("version", "1\n2"),
        ("license", "\u{202e}txt"),
        ("sha256", "00"),
        ("filename", "alias"),
    ] {
        let mut m = sdk_manifest();
        m[field] = json!(value);
        assert!(decode(&package(&m, b"{}")).is_err(), "{field}");
    }
    let mut m = sdk_manifest().to_string();
    m.insert_str(1, r#""\u0069d":"alias","#);
    assert_eq!(
        decode(&archive::write(m.as_bytes(), b"{}").unwrap()),
        Err(Error::Manifest)
    );
    assert_eq!(
        decode(&package(&sdk_manifest(), b"{ }")),
        Err(Error::Checksum)
    );
    for data in [&b"null"[..], b"{}[]", b"[", b"()", b"{\"\xff\":1}"] {
        assert_eq!(
            encode(Kind::ControllerMap, "Device", data),
            Err(Error::Payload)
        );
        let mut m = sdk_manifest();
        m["sha256"] = json!(format!("{:x}", Sha256::digest(data)));
        assert_eq!(decode(&package(&m, data)), Err(Error::Payload));
    }
}

#[test]
fn only_two_exact_regular_entries_with_matching_headers() {
    let m = serde_json::to_vec(&sdk_manifest()).unwrap();
    for alias in [
        "../payload.json",
        "./payload.json",
        "PAYLOAD.JSON",
        "a/payload.json",
        "payload.json/",
    ] {
        assert!(decode(&deflated(&[(MANIFEST, &m), (alias, b"{}")])).is_err());
    }
    assert!(
        decode(&deflated(&[
            (MANIFEST, &m),
            (PAYLOAD, b"{}"),
            ("third", b"x")
        ]))
        .is_err()
    );
    let zip = package(&sdk_manifest(), b"{}");
    let directory = archive::open(&zip).unwrap().central_directory_start() as usize;
    for i in 0..zip.len() {
        assert!(decode(&zip[..i]).is_err());
    }
    let mut extra = zip.clone();
    extra.push(0);
    assert!(decode(&extra).is_err());
    for index in [30, 6, directory + 8, directory + 42, directory - 1] {
        let mut damaged = zip.clone();
        damaged[index] ^= 1;
        assert!(decode(&damaged).is_err());
    }
    for mode in [0o120644u32, 0o040644, 0o100755] {
        let mut linked = zip.clone();
        linked[directory + 38..directory + 42].copy_from_slice(&(mode << 16).to_le_bytes());
        assert!(decode(&linked).is_err());
    }
    // A name-indexed ZIP reader can hide a third duplicate entry.
    let mut duplicate = deflated(&[(MANIFEST, &m), (PAYLOAD, b"{}"), ("payloae.json", b"[]")]);
    for pos in (0..duplicate.len())
        .filter(|&i| duplicate[i..].starts_with(b"payloae.json"))
        .collect::<Vec<_>>()
    {
        duplicate[pos + 6] = b'd';
    }
    assert!(decode(&duplicate).is_err());
}

#[test]
fn go_style_streaming_descriptor_and_reversed_member_order() {
    let manifest = serde_json::to_vec(&sdk_manifest()).unwrap();
    let mut zip = deflated(&[(PAYLOAD, b"{}"), (MANIFEST, &manifest)]);
    let mut index = archive::open(&zip).unwrap();
    let dir = index.central_directory_start() as usize;
    let (local, central) = {
        let f = index.by_name(MANIFEST).unwrap();
        (f.header_start() as usize, f.central_header_start() as usize)
    };
    drop(index);
    // archive/zip.Writer uses flag 3, zero sizes in the local header, and
    // appends a signed data descriptor. Reproduce that layout for member 2.
    zip[local + 6] |= 8;
    zip[central + 8] |= 8;
    zip[local + 14..local + 26].fill(0);
    let mut descriptor = b"PK\x07\x08".to_vec();
    descriptor.extend_from_slice(&zip[central + 16..central + 28]);
    zip.splice(dir..dir, descriptor);
    let tail = zip.len() - 22;
    zip[tail + 16..tail + 20].copy_from_slice(&((dir + 16) as u32).to_le_bytes());
    assert_eq!(decode(&zip).unwrap().name, "开场");
    zip[dir + 4] ^= 1;
    assert!(decode(&zip).is_err());
}

#[test]
fn bounds_include_actual_expansion_not_only_archive_and_declared_lengths() {
    assert_eq!(decode(&vec![0; MAX_PACKAGE_BYTES + 1]), Err(Error::Limit));
    let m = serde_json::to_vec(&sdk_manifest()).unwrap();
    assert_eq!(
        decode(&archive::write(&vec![0; MAX_MANIFEST_BYTES + 1], b"{}").unwrap()),
        Err(Error::Limit)
    );
    let mut data = vec![b' '; MAX_PAYLOAD_BYTES];
    data[..2].copy_from_slice(b"{}");
    let ok = encode(Kind::ControllerMap, "Desk", &data).unwrap();
    assert_eq!(decode(&ok).unwrap().payload, data);
    data.push(b' ');
    assert_eq!(
        encode(Kind::ControllerMap, "Desk", &data),
        Err(Error::Limit)
    );
    let mut zip = deflated(&[(PAYLOAD, &data), (MANIFEST, &m)]);
    assert_eq!(decode(&zip), Err(Error::Limit));
    let dir = archive::open(&zip).unwrap().central_directory_start() as usize;
    zip[22..26].copy_from_slice(&2u32.to_le_bytes());
    zip[dir + 24..dir + 28].copy_from_slice(&2u32.to_le_bytes());
    assert!(decode(&zip).is_err());
}
