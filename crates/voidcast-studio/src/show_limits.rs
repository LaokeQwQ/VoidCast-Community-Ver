//! One budget for project writes, new lyrics and pad duplicates.
#[cfg(any(feature = "gpui-ui", test))]
use crate::{
    lyrics::LyricVisual,
    workspace::{StudioWorkspace, STAGE_LAYERS},
};
#[cfg(any(feature = "gpui-ui", test))]
use std::io::Write;

pub(crate) const MAX_BYTES: u64 = 1_048_576;

/// Refuse an import if embedded documents alone cannot fit. This
/// lower bound is independent of the eventual save location, file references
/// and edited labels. Count compact JSON bytes, including escaping and timing
/// records, without cloning documents or allocating an output buffer on the UI.
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn lyric_fits(ws: &StudioWorkspace, pad: &LyricVisual) -> bool {
    struct Remaining(u64);
    impl Write for Remaining {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len() as u64)
                .ok_or_else(|| std::io::Error::other("Lyrics exceed project size"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut budget = Remaining(MAX_BYTES);
    if ws.auto_show.as_ref().is_some_and(|timeline| {
        serde_json::to_writer(&mut budget, timeline).is_err()
    }) || ws.drum_phrases.as_ref().is_some_and(|slots| {
        serde_json::to_writer(&mut budget, slots).is_err()
    }) {
        return false;
    }
    std::iter::once(pad)
        .chain(
            ws.clip_matrix
                .slots
                .iter()
                .filter(|slot| slot.column < ws.stage_columns() && STAGE_LAYERS.contains(&slot.layer))
                .filter_map(|slot| slot.lyrics.as_ref()),
        )
        .all(|visual| serde_json::to_writer(&mut budget, visual).is_ok())
}
