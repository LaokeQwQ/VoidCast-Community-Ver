//! The patch is a receive-only personality, not a lighting output. A fixture
//! reserves its whole footprint. Reuse its start and size to patch other
//! parameters within it; a 16-bit parameter occupies two adjacent channels.
use super::DmxRouter;
use crate::workspace::MAX_STAGE_COLUMNS;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub(super) const MAX_UNIVERSE: u16 = 0x7fff;
const MAX_PATCHES: usize = 5 * MAX_STAGE_COLUMNS as usize + 4 + 16 + 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DmxTarget {
    MasterOpacity,
    Crossfader,
    /// Stable desk row, not the sparse model index. Rows, columns and rack
    /// positions all start at zero, as in MIDI and the show model.
    LayerOpacity(u8),
    ClipTrigger(u8, u16),
    ColumnTrigger(u16),
    FxOpacity(u8),
    FxParameter(u8),
    ClipSpeed,
}

impl DmxTarget {
    pub(super) fn valid(self) -> bool {
        match self {
            Self::LayerOpacity(row) => row < 4,
            Self::ClipTrigger(row, col) => row < 4 && col < MAX_STAGE_COLUMNS,
            Self::ColumnTrigger(col) => col < MAX_STAGE_COLUMNS,
            Self::FxOpacity(slot) | Self::FxParameter(slot) => slot < 8,
            Self::MasterOpacity | Self::Crossfader | Self::ClipSpeed => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DmxBinding {
    /// Art-Net Port-Address, starting at zero.
    pub universe: u16,
    /// Fixture start address, starting at one.
    pub channel: u16,
    pub target: DmxTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DmxPatch {
    pub binding: DmxBinding,
    pub footprint: u16,
    /// Zero-based relative offset within the footprint.
    pub offset: u16,
    pub fine: bool,
}

impl DmxPatch {
    pub(crate) fn coarse(self) -> u16 {
        self.binding.channel.saturating_add(self.offset)
    }

    fn valid(self) -> bool {
        let b = self.binding;
        b.target.valid()
            && b.universe <= MAX_UNIVERSE
            && (1..=512).contains(&b.channel)
            && (1..=513 - b.channel).contains(&self.footprint)
            && self.offset < self.footprint
            && (!self.fine || self.offset + 1 < self.footprint)
    }

    // Both rows have passed valid(), so half-open ends can be at most 513.
    fn overlaps(self, other: Self) -> bool {
        let (a, b) = (self.binding, other.binding);
        if a.universe != b.universe {
            return false;
        }
        if a.channel == b.channel && self.footprint == other.footprint {
            return self.offset <= other.offset + u16::from(other.fine)
                && other.offset <= self.offset + u16::from(self.fine);
        }
        a.channel < b.channel + other.footprint && b.channel < a.channel + self.footprint
    }

    pub(super) fn read(self, channels: &[u8]) -> Option<u16> {
        if !self.valid() {
            return None;
        }
        let i = usize::from(self.coarse() - 1);
        let high = *channels.get(i)?;
        Some(if self.fine {
            u16::from_be_bytes([high, *channels.get(i + 1)?])
        } else {
            u16::from(high)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DmxPreset {
    Faders,
    FineFaders,
    Playback,
}

impl DmxPreset {
    fn rows(self, universe: u16, channel: u16) -> [DmxPatch; 8] {
        use DmxTarget::*;
        let targets = match self {
            Self::Faders | Self::FineFaders => [
                MasterOpacity,
                Crossfader,
                LayerOpacity(0),
                LayerOpacity(1),
                LayerOpacity(2),
                LayerOpacity(3),
                FxOpacity(0),
                FxParameter(0),
            ],
            Self::Playback => std::array::from_fn(|col| ColumnTrigger(col as u16)),
        };
        let fine = self == Self::FineFaders;
        let stride = if fine { 2 } else { 1 };
        std::array::from_fn(|index| DmxPatch {
            binding: DmxBinding {
                universe,
                channel,
                target: targets[index],
            },
            footprint: 8 * stride,
            offset: index as u16 * stride,
            fine,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: u8,
    source: Option<IpAddr>,
    patches: Vec<DmxPatch>,
}

fn valid(rows: &[DmxPatch]) -> bool {
    rows.len() <= MAX_PATCHES
        && rows.iter().enumerate().all(|(index, row)| {
            row.valid()
                && !rows[..index]
                    .iter()
                    .any(|old| old.binding.target == row.binding.target || old.overlaps(*row))
        })
}

impl DmxRouter {
    pub(crate) fn patches(&self) -> &[DmxPatch] {
        &self.patches
    }

    // Replace by target only. Never steal a channel from another control,
    // even when applying a factory layout. Reject the whole set on conflict.
    fn can_replace(&self, next: &[DmxPatch]) -> bool {
        valid(next)
            && self.patches.iter().all(|old| {
                next.iter()
                    .any(|row| row.binding.target == old.binding.target)
                    || next.iter().all(|row| !row.overlaps(*old))
            })
    }

    fn replace(&mut self, next: &[DmxPatch]) -> bool {
        if !self.can_replace(next) {
            return false;
        }
        self.set_manual(true);
        self.patches.retain(|old| {
            !next
                .iter()
                .any(|row| row.binding.target == old.binding.target)
        });
        self.patches.extend_from_slice(next);
        self.patches
            .sort_by_key(|r| (r.binding.universe, r.coarse()));
        true
    }

    pub(crate) fn can_patch(&self, patch: DmxPatch) -> bool {
        self.can_replace(&[patch])
    }

    pub(crate) fn patch(&mut self, patch: DmxPatch) -> bool {
        self.replace(&[patch])
    }

    pub(crate) fn can_preset(&self, preset: DmxPreset, universe: u16, channel: u16) -> bool {
        self.can_replace(&preset.rows(universe, channel))
    }

    pub(crate) fn preset(&mut self, preset: DmxPreset, universe: u16, channel: u16) -> bool {
        self.replace(&preset.rows(universe, channel))
    }

    pub(crate) fn remove(&mut self, target: DmxTarget) {
        self.set_manual(true);
        self.patches.retain(|row| row.binding.target != target);
    }

    pub(crate) fn clear(&mut self) {
        self.set_manual(true);
        self.patches.clear();
    }

    // Never serialize Live, pending Learn, peer discovery or any show state.
    pub(crate) fn export_json(&self) -> String {
        serde_json::to_string_pretty(&Profile {
            version: 1,
            source: self.preferred,
            patches: self.patches.clone(),
        })
        .expect("DMX profiles contain only serializable values")
    }

    pub(crate) fn import_json(&mut self, text: &str) -> bool {
        if text.len() > 256 * 1024 {
            return false;
        }
        let Ok(mut file) = serde_json::from_str::<Profile>(text.trim_start_matches('\u{feff}'))
        else {
            return false;
        };
        if file.version != 1
            || !valid(&file.patches)
            || file.source.is_some_and(|ip| !super::usable(ip))
        {
            return false;
        }
        self.set_manual(true);
        self.set_source(file.source);
        file.patches
            .sort_by_key(|r| (r.binding.universe, r.coarse()));
        self.patches = file.patches;
        true
    }
}
