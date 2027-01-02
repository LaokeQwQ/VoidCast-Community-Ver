//! Optional v8 authoring records. Keep transport, routing and local favorites
//! out of the project, even when a timeline was playing at capture time.
use crate::{autoshow::AutoShow, real_midi::DrumPhrase};
use serde::{de::Error, Deserialize, Deserializer};
use serde_json::value::RawValue;

type PhraseSlots = [Option<DrumPhrase>; 4];

// serde's struct visitor also accepts positional arrays. Require objects
// here, preserving duplicate keys for the strict typed deserializer.
fn object<'de, T: Deserialize<'de>, E: Error>(raw: &'de RawValue) -> Result<T, E> {
    if !raw.get().starts_with('{') {
        return Err(E::custom("Expected an authoring record"));
    }
    serde_json::from_str(raw.get()).map_err(E::custom)
}

pub(super) fn read_timeline<'de, D: Deserializer<'de>>(d: D) -> Result<Option<AutoShow>, D::Error> {
    let raw = Box::<RawValue>::deserialize(d)?;
    object(&raw).map(Some)
}

pub(super) fn read_phrases<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<PhraseSlots>, D::Error> {
    let raw = <[Option<Box<RawValue>>; 4]>::deserialize(d)?;
    let mut slots = PhraseSlots::default();
    for (slot, source) in slots.iter_mut().zip(raw) {
        if let Some(record) = source {
            // Reuse DrumPhrase's exact tick/voice bounds and velocity checks.
            *slot = Some(object::<DrumPhrase, D::Error>(&record)?);
        }
    }
    Ok(Some(slots))
}

/// Explicit authoring actions only, never playback or periodic edit checks.
/// Measure the full compact projection with the current path spellings; the
/// writer checks again after rebasing to the chosen destination. Stop at the
/// first overflow instead of allocating an unbounded JSON buffer in the UI.
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn check_project_budget(ws: &crate::workspace::StudioWorkspace) -> Result<(), String> {
    struct Budget(u64);
    impl std::io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len() as u64)
                .ok_or(std::io::ErrorKind::FileTooLarge)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let projection = super::edit_key(ws)?;
    serde_json::to_writer(Budget(super::MAX_BYTES), &projection.0)
        .map_err(|_| super::SHOW_TOO_LARGE.to_owned())
}

#[cfg(test)]
mod tests;
