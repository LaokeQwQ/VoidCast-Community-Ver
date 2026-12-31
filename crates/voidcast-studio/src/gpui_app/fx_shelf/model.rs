//! Index by the contents of a rack, never by factory position or a fixed effect count.
use super::*;
use crate::fx::Trigger;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Group {
    #[default]
    All,
    Audio,
    Beat,
    Free,
}

impl Group {
    pub(super) const ALL: [Self; 4] = [Self::All, Self::Audio, Self::Beat, Self::Free];

    pub(super) fn label(self, ui: &VoidCastStudioView) -> &'static str {
        match self {
            Self::All => ui.tr(crate::msg::shared::ALL),
            Self::Audio => ui.tr(crate::msg::effects::AUDIO),
            Self::Beat => ui.tr(crate::msg::effects::BPM),
            Self::Free => ui.tr(crate::msg::effects::FREE_RUN),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    Factory(usize),
    Local(usize),
}

#[derive(Clone)]
pub(super) struct Card {
    pub(super) id: Id,
    pub(super) rack: Rack,
    names: [String; 2],
    audio: bool,
    beat: bool,
    tags: Vec<(&'static str, &'static str)>,
    search: String,
}

impl Card {
    fn new(id: Id, names: [String; 2], rack: Rack) -> Self {
        let mut tags = Vec::new();
        let mut audio = false;
        let mut beat = false;
        let mut search = names.join(" ");
        let mut add = |tag| {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        };
        for slot in &rack {
            for language in [Locale::ZhCn, Locale::EnUs] {
                if let Some((name, family, ..)) =
                    strings(language).browser_effects.get(slot.kind_id as usize)
                {
                    search.push_str(&format!(" {name} {family}"));
                }
            }
            if slot.bypassed {
                continue;
            }
            // Envelope/FFT and the per-slot audio gate are independent of BPM.
            if slot.trigger != Trigger::Off {
                audio = true;
                if matches!(slot.trigger, Trigger::Kick | Trigger::Snare | Trigger::Hats) {
                    search.push_str(" 鼓组 drum");
                }
                add(match slot.trigger {
                    Trigger::Kick => crate::msg::shared::KICK,
                    Trigger::Snare => crate::msg::shared::SNARE,
                    Trigger::Hats => crate::msg::shared::HATS_BANDS,
                    Trigger::Drum => crate::msg::shared::DRUM,
                    Trigger::Vocal => crate::msg::shared::VOCAL,
                    Trigger::Inst => crate::msg::shared::INST,
                    Trigger::BassLine => crate::msg::shared::BASS,
                    Trigger::Bass => crate::msg::effects::LOWS,
                    Trigger::Mids => crate::msg::shared::MIDS,
                    Trigger::Treble => crate::msg::effects::HIGHS,
                    Trigger::Hit => crate::msg::effects::HIT,
                    _ => crate::msg::shared::AUDIO,
                });
            } else if matches!(slot.mod_source, ModSource::Fft | ModSource::Env) {
                audio = true;
                add(crate::msg::shared::AUDIO);
            }
            if slot.sequence.enabled || slot.mod_source == ModSource::Bpm {
                beat = true;
                add(crate::msg::effects::BPM_MODEL);
            }
        }
        if !audio && !beat {
            add(crate::msg::effects::FREE_RUN);
        }
        for (zh, en) in &tags {
            search.push_str(&format!(" {zh} {en}"));
        }
        if audio {
            search.push_str(" 音频 audio");
        }
        Self {
            id,
            names,
            rack,
            audio,
            beat,
            tags,
            search: search.to_lowercase(),
        }
    }

    pub(super) fn local(entries: &[Entry]) -> Vec<Self> {
        entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                Some(Self::new(
                    Id::Local(i),
                    [entry.name.clone(), entry.name.clone()],
                    entry.rack().ok()?,
                ))
            })
            .collect()
    }

    pub(super) fn factory() -> &'static [Self] {
        static FACTORY: OnceLock<Vec<Card>> = OnceLock::new();
        FACTORY.get_or_init(|| {
            crate::fx::PRESETS
                .iter()
                .enumerate()
                .map(|(i, preset)| {
                    Self::new(
                        Id::Factory(i),
                        [preset.zh.into(), preset.en.into()],
                        preset.rack(),
                    )
                })
                .collect()
        })
    }

    pub(super) fn name(&self, locale: Locale) -> &str {
        &self.names[usize::from(locale == Locale::EnUs)]
    }

    pub(super) fn usage(&self, locale: Locale) -> String {
        self.tags
            .iter()
            .map(|(zh, en)| if locale == Locale::ZhCn { *zh } else { *en })
            .collect::<Vec<_>>()
            .join(" + ")
    }

    pub(super) fn strobe(&self) -> bool {
        self.rack
            .iter()
            .any(|slot| slot.kind_id == 3 && !slot.bypassed)
    }

    pub(super) fn matches(&self, group: Group, query: &str) -> bool {
        let in_group = match group {
            Group::All => true,
            Group::Audio => self.audio,
            Group::Beat => self.beat,
            Group::Free => !self.audio && !self.beat,
        };
        in_group && query.split_whitespace().all(|s| self.search.contains(s))
    }

    pub(super) fn current(&self, entries: &[Entry]) -> bool {
        match self.id {
            Id::Factory(_) => true,
            Id::Local(index) => entries
                .get(index)
                .is_some_and(|e| e.name == self.names[0] && e.rack().is_ok_and(|r| r == self.rack)),
        }
    }
}

pub(super) const PAGE: usize = 4;

pub(super) fn page_bounds(count: usize, page: usize) -> (usize, usize) {
    let pages = count.div_ceil(PAGE).max(1);
    (page.min(pages - 1), pages)
}

/// A shelf candidate remains ours only while its base, target and draft are intact.
/// Opening another preset must never consume another tool's preview or beat queue.
pub(super) struct Trial {
    project: u64,
    live: Rack,
    draft: Rack,
    source: Source,
}

enum Source {
    Factory(usize),
    Local(String),
}

impl Trial {
    pub(super) fn started(ws: &StudioWorkspace, card: Card) -> Self {
        let source = match card.id {
            Id::Factory(index) => Source::Factory(index),
            Id::Local(_) => Source::Local(card.names[0].clone()),
        };
        Self {
            project: ws.arena.project_generation,
            live: ws.arena.effects_stack.clone(),
            draft: card.rack,
            source,
        }
    }

    // Saving inserts at index zero. Two local names can have identical chains;
    // neither the old slot number nor equality of racks alone identifies a row.
    pub(super) fn selected(&self, ws: &StudioWorkspace, card: &Card) -> bool {
        self.owns_draft(ws)
            && self.draft == card.rack
            && match (&self.source, card.id) {
                (Source::Factory(i), Id::Factory(j)) => *i == j,
                (Source::Local(name), Id::Local(_)) => name == &card.names[0],
                _ => false,
            }
    }

    fn owns_draft(&self, ws: &StudioWorkspace) -> bool {
        let a = &ws.arena;
        self.project == a.project_generation
            && self.live == a.effects_stack
            && a.audition.draft.as_ref() == Some(&self.draft)
    }

    fn active(&self, ws: &StudioWorkspace) -> bool {
        self.owns_draft(ws) && !ws.arena.audition.compare && !ws.arena.audition.next_beat
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gate {
    Locked,
    KeepDraft,
    Queued,
    Compare,
    Preview,
    Live,
}

impl Gate {
    pub(super) fn get(target: FxTarget, ws: &StudioWorkspace, trial: Option<&Trial>) -> Self {
        let a = &ws.arena;
        if ws.mode != StudioMode::Authoring
            || a.take_active
            || a.freeze_hold
            || a.show_test_card
            || a.blackout
            || a.global_bypass
        {
            Self::Locked
        } else if a.audition.next_beat {
            Self::Queued
        } else if a.audition.compare {
            Self::Compare
        } else if a.audition.draft.is_some()
            && (target != FxTarget::Preview || !trial.is_some_and(|t| t.active(ws)))
        {
            Self::KeepDraft
        } else if matches!(target, FxTarget::Layer(_) | FxTarget::Clip { .. }) {
            Self::Live
        } else {
            Self::Preview
        }
    }

    pub(super) fn allowed(self) -> bool {
        matches!(self, Self::Preview | Self::Live)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Use,
    Remove,
}

pub(super) struct Confirmation {
    pub(super) action: Action,
    pub(super) key: Key,
    pub(super) card: Card,
    pub(super) before: Rack,
    pub(super) opened: Instant,
}

impl Confirmation {
    pub(super) fn current(
        &self,
        key: Key,
        target: FxTarget,
        ws: &StudioWorkspace,
        entries: &[Entry],
    ) -> bool {
        self.key == key && self.card.current(entries) && target.rack(ws) == Some(&self.before)
    }

    pub(super) fn ready(&self, clicks: usize, now: Instant) -> bool {
        clicks == 1 && now.saturating_duration_since(self.opened) >= Duration::from_millis(450)
    }
}
