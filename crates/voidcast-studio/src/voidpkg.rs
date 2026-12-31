//! Data-only subset of pkg/sdk/manifest.go. The digest identifies the exact
//! payload bytes; it is not a signature or proof of authorship. Callers still
//! validate the payload against the corresponding show or controller schema.
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

mod archive;
#[cfg(test)]
mod tests;

pub const MAX_PACKAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 16 * 1024;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
const MANIFEST: &str = "manifest.json";
const PAYLOAD: &str = "payload.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    ShowTemplate,
    ControllerMap,
}

impl Kind {
    fn tag(self) -> &'static str {
        match self {
            Self::ShowTemplate => "show-template",
            Self::ControllerMap => "controller-map",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Package {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub sha256: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Limit,
    Archive,
    Manifest,
    Version,
    Kind,
    Permissions,
    Checksum,
    Payload,
}

impl Error {
    pub fn message(&self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Limit => crate::msg::exchange::PACKAGE_CONTENTS_EXCEED_SIZE_LIMIT,
            Self::Archive => crate::msg::exchange::INVALID_PACKAGE_TEMPLATES_CONTROLLER_MAPS_REQUIRE,
            Self::Manifest => crate::msg::exchange::INVALID_PACKAGE_MANIFEST_CHECK_NAME_ID,
            Self::Version => crate::msg::exchange::UNSUPPORTED_PACKAGE_FORMAT_VERSION,
            Self::Kind => crate::msg::exchange::ONLY_SHOW_TEMPLATES_CONTROLLER_MAPS_ARE,
            Self::Permissions => crate::msg::exchange::PACKAGE_REQUESTS_UNSUPPORTED_PERMISSIONS_RESOURCES,
            Self::Checksum => crate::msg::exchange::PAYLOAD_SHA_256_DOES_NOT_MATCH,
            Self::Payload => crate::msg::exchange::EXPECTED_UTF_8_JSON_OBJECT_ARRAY,
        };
        if english { en } else { zh }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Permissions {
    allow_network: bool,
    allow_filesystem: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    allowed_paths: Vec<String>,
    #[serde(skip_serializing_if = "zero")]
    max_wasm_fuel: u64,
    #[serde(skip_serializing_if = "zero")]
    max_memory_bytes: u64,
}

fn zero(n: &u64) -> bool {
    *n == 0
}

impl Permissions {
    fn check(&self) -> Result<(), Error> {
        // The Go SDK can re-emit its default ceilings after validation.
        // These are upper bounds only. There is no code runtime here.
        if self.allow_network
            || self.allow_filesystem
            || !self.allowed_paths.is_empty()
            || self.max_wasm_fuel > 1_000_000
            || self.max_memory_bytes > 16 * 1024 * 1024
        {
            return Err(Error::Permissions);
        }
        Ok(())
    }
}

// A derived serde struct can also deserialize positional arrays. The SDK
// schema requires named objects, including for the optional permissions.
fn object<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    if bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return Err(Error::Manifest);
    }
    serde_json::from_slice(bytes).map_err(|_| Error::Manifest)
}

fn read_permissions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Permissions, D::Error> {
    let raw = <&RawValue>::deserialize(d)?;
    object(raw.get().as_bytes()).map_err(|_| serde::de::Error::custom("invalid permissions"))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: String,
    id: String,
    name: String,
    version: String,
    kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    author: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    license: String,
    entry_point: String,
    sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    engine_api_min: String,
    #[serde(default, deserialize_with = "read_permissions")]
    permissions: Permissions,
}

fn text(s: &str, limit: usize) -> bool {
    s.trim()==s && s.chars().count()<=limit &&
    !s.chars().any(|ch| ch.is_control() || matches!(ch, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
}

impl Manifest {
    fn check(&self) -> Result<Kind, Error> {
        if self.schema_version != "1"
            || !matches!(self.engine_api_min.as_str(), "" | "1" | "1.0" | "1.0.0")
        {
            return Err(Error::Version);
        }
        let kind = match self.kind.as_str() {
            "show-template" => Kind::ShowTemplate,
            "controller-map" => Kind::ControllerMap,
            _ => return Err(Error::Kind),
        };
        self.permissions.check()?;
        if self.entry_point != PAYLOAD
            || self.id.is_empty()
            || !text(&self.id, 160)
            || self.id.contains("..")
            || self.id.starts_with('.')
            || self.id.ends_with('.')
            || !self
                .id
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '-' | '_'))
            || self.name.is_empty()
            || !text(&self.name, 320)
            || self.version.is_empty()
            || !text(&self.version, 64)
            || !text(&self.author, 160)
            || !text(&self.license, 160)
        {
            return Err(Error::Manifest);
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::Checksum);
        }
        Ok(kind)
    }
}

fn check_payload(payload: &[u8]) -> Result<(), Error> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(Error::Limit);
    }
    // Retain the original bytes and leave number precision and schema checks
    // to the typed importer. Do not allocate an untyped JSON tree.
    let raw = serde_json::from_slice::<&RawValue>(payload).map_err(|_| Error::Payload)?;
    if !raw.get().starts_with(['{', '[']) {
        return Err(Error::Payload);
    }
    Ok(())
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Package, Error> {
    let mut zip = archive::open(bytes)?;
    let manifest = archive::read(&mut zip, MANIFEST, MAX_MANIFEST_BYTES)?;
    checked_package(&manifest, || {
        archive::read(&mut zip, PAYLOAD, MAX_PAYLOAD_BYTES)
    })
}

/// Built-in marketplace sources already have two separate byte slices. Use
/// the same limits and digest as an imported ZIP without re-encoding JSON.
pub(crate) fn decode_parts(manifest: &[u8], payload: &[u8]) -> Result<Package, Error> {
    if manifest.len() > MAX_MANIFEST_BYTES || payload.len() > MAX_PAYLOAD_BYTES {
        return Err(Error::Limit);
    }
    checked_package(manifest, || Ok(payload.to_vec()))
}

fn checked_package(
    manifest: &[u8],
    read_payload: impl FnOnce() -> Result<Vec<u8>, Error>,
) -> Result<Package, Error> {
    let manifest: Manifest = object(manifest)?;
    let kind = manifest.check()?;
    let payload = read_payload()?;
    let sha256 = format!("{:x}", Sha256::digest(&payload));
    if !manifest.sha256.eq_ignore_ascii_case(&sha256) {
        return Err(Error::Checksum);
    }
    check_payload(&payload)?;
    Ok(Package {
        kind,
        id: manifest.id,
        name: manifest.name,
        version: manifest.version,
        author: manifest.author,
        license: manifest.license,
        sha256,
        payload,
    })
}

pub(crate) fn encode(kind: Kind, name: &str, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if name.len() > 320 * 4 || name.chars().any(char::is_control) {
        return Err(Error::Manifest);
    }
    check_payload(payload)?;
    let sha256 = format!("{:x}", Sha256::digest(payload));
    let manifest = Manifest {
        schema_version: "1".into(),
        id: format!("org.voidcast.{}.{sha256}", kind.tag()),
        name: name.trim().to_owned(),
        version: "1.0.0".into(),
        kind: kind.tag().into(),
        author: String::new(),
        license: String::new(),
        entry_point: PAYLOAD.into(),
        sha256,
        engine_api_min: String::new(),
        permissions: Permissions::default(),
    };
    manifest.check()?;
    let metadata = serde_json::to_vec(&manifest).map_err(|_| Error::Manifest)?;
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Limit);
    }
    archive::write(&metadata, payload)
}
