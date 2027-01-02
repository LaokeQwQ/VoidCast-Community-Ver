//! Generic layouts only: no device detection, hidden Learn or hardware-specific
//! claims. Build in a scratch router, through the same Learn path as physical input.
use super::*;
use crate::real_midi::DRUM_PADS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Family {
    Grid,
    Pads,
    Faders,
    Dials,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Profile {
    pub family: Family,
    pub channel: u8,
    pub first: u8,
    pub stride: u8,
    pub flip: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self::new(Family::Grid)
    }
}

impl Profile {
    pub fn new(family: Family) -> Self {
        let (channel, first) = match family {
            Family::Grid => (1, 0),
            Family::Pads => (10, 36),
            Family::Faders => (1, 1),
            Family::Dials => (1, 48),
        };
        Self {
            family,
            channel,
            first,
            stride: 8,
            flip: false,
        }
    }

    pub fn cc(self) -> bool {
        matches!(self.family, Family::Faders | Family::Dials)
    }

    pub fn limit(self) -> u8 {
        match self.family {
            Family::Grid => 127_u8.saturating_sub(7 * self.stride + 7),
            Family::Pads => 128 - DRUM_PADS.len() as u8,
            // 120..127 are MIDI channel mode messages, not ordinary CCs.
            Family::Faders => 114,
            Family::Dials => 112,
        }
    }

    pub fn bindings(self, deck_start: u16) -> Result<String, MemoryError> {
        if !(1..=16).contains(&self.channel)
            || ![8, 10, 16].contains(&self.stride)
            || self.first > self.limit()
        {
            return Err(MemoryError::Invalid);
        }
        let mut router = UserMidiRouter::new();
        let mut add = |target: MidiTarget, offset: u8| -> Result<(), MemoryError> {
            let status = if self.cc() { 0xb0 } else { 0x90 };
            let message = [
                status | (self.channel - 1),
                self.first.checked_add(offset).ok_or(MemoryError::Invalid)?,
                127,
            ];
            router.arm_learn(target);
            let actions = router.ingest_routed(message, MidiRouting::LearnOnly);
            if !actions.is_empty() || router.armed_target().is_some() {
                return Err(MemoryError::Invalid);
            }
            Ok(())
        };
        match self.family {
            Family::Grid => {
                let base = usize::from(deck_start);
                let address =
                    |row: u8, col: u8| (if self.flip { 7 - row } else { row }) * self.stride + col;
                for (row, l) in STAGE_LAYERS.iter().copied().enumerate() {
                    for c in 0..8 {
                        add(
                            MidiTarget::ClipTrigger(usize::from(l), base + usize::from(c)),
                            address(row as u8, c),
                        )?;
                    }
                }
                for col in 0..8 {
                    add(
                        MidiTarget::ColumnTrigger(base + usize::from(col)),
                        address(4, col),
                    )?;
                }
                // Two rows stay free for gestures the operator picks.
                for i in 0..DRUM_PADS.len().min(8) {
                    add(MidiTarget::DrumPad(i), address(5, i as u8))?;
                }
            }
            Family::Pads => {
                for i in 0..DRUM_PADS.len() {
                    add(MidiTarget::DrumPad(i), i as u8)?;
                }
            }
            Family::Faders => {
                for (idx, l) in STAGE_LAYERS.iter().copied().enumerate() {
                    add(MidiTarget::LayerOpacity(usize::from(l)), idx as u8)?;
                }
                add(MidiTarget::MasterOpacity, 4)?;
                add(MidiTarget::Crossfader, 5)?;
            }
            Family::Dials => {
                for i in 0..8 {
                    add(MidiTarget::DashboardKnob(i), i as u8)?;
                }
            }
        }
        midi_memory::checked_json(&router.export_json()).map(|v| v.0)
    }
}

fn collides(a: &MidiBinding, b: &MidiBinding) -> bool {
    a.target == b.target
        || (a.channel == b.channel
            && a.kind == b.kind
            && (a.kind == MidiMsgKind::PitchBend || a.number == b.number))
}

pub(super) struct Proposal {
    pub title: String,
    pub incoming: Vec<MidiBinding>,
    pub replaced: usize,
    pub retained: usize,
    pub merged: Option<String>,
    pub json: String,
    old: String,
    project: u64,
    columns: u16,
    page: u16,
}

impl Proposal {
    pub fn new(
        ws: &StudioWorkspace,
        live: &UserMidiRouter,
        title: String,
        json: String,
    ) -> Result<Self, MemoryError> {
        let (json, _) = midi_memory::checked_json(&json)?;
        let mut src = UserMidiRouter::new();
        src.import_json(&json).map_err(|_| MemoryError::Invalid)?;
        if src.bindings().is_empty() {
            return Err(MemoryError::Invalid);
        }
        let mut scratch = UserMidiRouter::new();
        let mut replaced = 0;
        for item in live.bindings() {
            if src.bindings().iter().any(|new| collides(new, item)) {
                if !src.bindings().contains(item) {
                    replaced += 1;
                }
            } else {
                scratch.upsert_binding(item.clone());
            }
        }
        let retained = scratch.bindings().len();
        for item in src.bindings() {
            scratch.upsert_binding(item.clone());
        }
        let merged = if retained > 0 && scratch.bindings().len() == retained + src.bindings().len()
        {
            midi_memory::checked_json(&scratch.export_json())
                .ok()
                .map(|v| v.0)
        } else {
            None
        };
        Ok(Self {
            title,
            incoming: src.bindings().to_vec(),
            replaced,
            retained,
            merged,
            json,
            old: live.export_json(),
            project: ws.arena.project_generation,
            columns: ws.stage_columns(),
            page: ws.deck_start(),
        })
    }

    pub fn current(&self, ws: &StudioWorkspace, live: &UserMidiRouter) -> bool {
        self.project == ws.arena.project_generation
            && self.columns == ws.stage_columns()
            && self.page == ws.deck_start()
            && self.old == live.export_json()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eight_by_eight_covers_the_specified_page_without_scratch_or_emergency_keys() {
        let mut p = Profile::default();
        p.channel = 16;
        p.stride = 10;
        p.first = 11;
        p.flip = true;
        let mut r = UserMidiRouter::new();
        r.import_json(&p.bindings(50).unwrap()).unwrap();
        assert_eq!(r.bindings().len(), 48);
        let target = |n| {
            r.bindings()
                .iter()
                .find(|b| b.channel == 16 && b.number == n)
                .map(|b| b.target)
        };
        assert_eq!(target(81), Some(MidiTarget::ClipTrigger(0, 50)));
        assert_eq!(target(58), Some(MidiTarget::ClipTrigger(4, 57)));
        assert_eq!(target(41), Some(MidiTarget::ColumnTrigger(50)));
        assert_eq!(target(31), Some(MidiTarget::DrumPad(0)));
        assert!(target(11).is_none());
        assert!(r.bindings().iter().all(|b| !matches!(
            b.target,
            MidiTarget::ClipTrigger(2, _) | MidiTarget::Blackout | MidiTarget::Freeze
        )));
    }
    #[test]
    fn templates_round_trip_and_never_use_cc_channel_modes() {
        for family in [Family::Grid, Family::Pads, Family::Faders, Family::Dials] {
            let mut profile = Profile::new(family);
            profile.first = profile.limit();
            let mut reader = UserMidiRouter::new();
            reader.import_json(&profile.bindings(0).unwrap()).unwrap();
            assert!(!reader.bindings().is_empty());
            if profile.cc() {
                assert!(reader.bindings().iter().all(|b| b.pickup && b.number < 120));
            }
            profile.first += 1;
            assert!(profile.bindings(0).is_err());
        }
    }
    #[test]
    fn merge_is_nonperforming_preserves_other_controls_and_rejects_stale_previews() {
        let mut ws = StudioWorkspace::default();
        let mut live = default_user_midi_router();
        let old = live.export_json();
        let mut p = Profile::new(Family::Dials);
        p.first = 1;
        let proposal = Proposal::new(&ws, &live, "dials".into(), p.bindings(0).unwrap()).unwrap();
        assert_eq!(live.export_json(), old);
        assert!(proposal.current(&ws, &live));
        assert!(proposal.replaced >= 12);
        let mut merged = UserMidiRouter::new();
        merged
            .import_json(proposal.merged.as_ref().unwrap())
            .unwrap();
        assert!(merged
            .bindings()
            .iter()
            .any(|b| b.target == MidiTarget::BpmTap));
        assert!(merged
            .bindings()
            .iter()
            .any(|b| b.target == MidiTarget::DashboardKnob(0) && b.number == 1));
        assert!(!merged
            .bindings()
            .iter()
            .any(|b| b.target == MidiTarget::LayerOpacity(0)));
        ws.arena.project_generation = ws.arena.project_generation.wrapping_add(1);
        assert!(!proposal.current(&ws, &live));
        ws.arena.project_generation = ws.arena.project_generation.wrapping_sub(1);
        live.remove_binding(&MidiTarget::BpmTap);
        assert!(!proposal.current(&ws, &live));
    }
}
