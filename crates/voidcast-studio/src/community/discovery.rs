//! Local-only discovery. Search and ranking never change the catalog/feed
//! order; Domo and the favorite/delete paths continue using source indices.
use super::*;
use crate::smart_assist::{BpmRelation, MoodTag, compare_bpm, materials::mood_tags};
use std::cmp::Reverse;
use std::fmt::Write as _;

#[derive(Debug, Clone)]
pub(crate) struct Card {
    text: String,
    moods: Vec<MoodTag>,
}

fn mood_name(mood: MoodTag) -> (&'static str, &'static str) {
    match mood {
        MoodTag::Calm => ("舒缓", "calm"),
        MoodTag::Dark => ("暗黑", "dark"),
        MoodTag::Dreamy => ("梦幻", "dreamy"),
        MoodTag::Driving => ("律动", "driving"),
        MoodTag::Euphoric => ("高燃", "euphoric"),
        MoodTag::Playful => ("俏皮", "playful"),
        MoodTag::Warm => ("暖色", "warm"),
        MoodTag::Cold => ("冷色", "cold"),
        MoodTag::Organic => ("自然", "organic"),
        MoodTag::Futuristic => ("未来", "futuristic"),
    }
}

impl Card {
    pub(crate) fn new(look: &Look) -> Self {
        let mut text = format!("{} {}", look.name, look.tags.join(" "));
        let mut moods = mood_tags(&text, None, None);
        let _ = write!(text, " {}", look.author);
        for id in look.layers.iter().flatten().copied() {
            moods.extend(mood_tags("", Some(id), None));
            for strings in [&crate::i18n::ZH_CN, &crate::i18n::EN_US] {
                if let Some(name) = strings.shader_names_short.get(usize::from(id)) {
                    let _ = write!(text, " {name}");
                }
            }
        }
        moods.sort_unstable();
        moods.dedup();
        for &mood in &moods {
            let (zh, en) = mood_name(mood);
            let _ = write!(text, " {zh} {en}");
        }
        Self {
            text: text.to_lowercase(),
            moods,
        }
    }
}

impl CommunityLibrary {
    pub(crate) fn card(&self, index: usize) -> Option<&Card> {
        self.index.get(index).map(|entry| &entry.card)
    }
}

#[derive(Default)]
pub(crate) struct Query {
    words: Vec<String>,
    bpm: Option<(f32, f32)>,
}

impl Query {
    pub(crate) fn parse(text: &str) -> Self {
        let mut query = Self::default();
        for raw in text.split_whitespace() {
            let word = raw.trim_start_matches(['#', '＃']).to_lowercase();
            if word.is_empty() || (word == "bpm" && query.bpm.is_some()) {
                continue;
            }
            let value = word.strip_suffix("bpm").unwrap_or(&word);
            let tempo = |s: &str| s.parse::<f32>().ok().filter(|b| (40.0..=240.0).contains(b));
            if query.bpm.is_none() && !raw.starts_with(['#', '＃']) {
                if let Some((lo, hi)) = value
                    .split_once(['-', '–', '~', '～'])
                    .and_then(|(lo, hi)| Some((tempo(lo)?, tempo(hi)?)))
                    .filter(|(lo, hi)| lo <= hi)
                {
                    query.bpm = Some((lo, hi));
                    continue;
                }
                if let Some(bpm) = tempo(value) {
                    query.bpm = Some((bpm, bpm));
                    continue;
                }
            }
            query.words.push(word);
        }
        query
    }

    pub(crate) fn matches(&self, card: &Card, look: &Look) -> bool {
        let tempo = self.bpm.is_none_or(|(lo, hi)| {
            if lo == hi && lo.fract() == 0.0 {
                look.bpm.round() == lo
            } else {
                (lo..=hi).contains(&look.bpm)
            }
        });
        tempo
            && self
                .words
                .iter()
                .all(|term| card.text.contains(term.as_str()))
    }
}

/// A snapshot is taken on the operator's click. A tempo change halfway
/// through a mouse gesture must never put a different Look under the cursor.
#[derive(Clone, Debug)]
pub(crate) struct Reference {
    pub(crate) bpm: f32,
    moods: Vec<MoodTag>,
}

impl Reference {
    pub(crate) fn capture(ws: &StudioWorkspace, uploaded: impl Fn(u16) -> bool) -> Self {
        let mut moods = vec![];
        let visible = |slot: &crate::workspace::ClipSlot| {
            slot.has_media
                && !slot.manual_only()
                && slot.effect_clip.is_none()
                && slot.offline_path.is_none()
                && ws
                    .track_role(slot.layer)
                    .is_some_and(|role| AssetKind::Generator.fits(role))
        };
        let route = ws.picture_route();
        for (i, layer) in LOOK_LAYERS.into_iter().enumerate() {
            if !route.visible_if(ws, i, None, false) || !uploaded(layer) {
                continue;
            }
            if let Some(slot) = ws.running_slot(layer).filter(|s| visible(s)) {
                moods.extend(mood_tags(&slot.label, slot.shader_kind, None));
            }
        }
        if moods.is_empty() {
            if let Some(slot) = ws
                .arena
                .selected_clip
                .and_then(|(l, c)| ws.clip_matrix.slot(l, c))
                .filter(|s| visible(s))
            {
                moods = mood_tags(&slot.label, slot.shader_kind, None);
            }
        }
        moods.sort_unstable();
        moods.dedup();
        Self {
            bpm: ws.arena.bpm,
            moods,
        }
    }

    pub(crate) fn rank(
        &self,
        look: &Look,
        card: &Card,
        available: usize,
    ) -> (bool, u8, Reverse<usize>, u32) {
        let common = card.moods.iter().filter(|m| self.moods.contains(m)).count();
        let union = (self.moods.len() + card.moods.len() - common).max(1);
        let (family, delta) = compare_bpm(self.bpm, look.bpm).map_or((3u8, u32::MAX), |tempo| {
            let family = match tempo.relation {
                BpmRelation::Exact => 0,
                BpmRelation::Near | BpmRelation::HalfTime | BpmRelation::DoubleTime => 1,
                BpmRelation::Mismatch => 2,
            };
            (family, (tempo.delta_percent * 100.).round() as u32)
        });
        (
            look.layers.iter().flatten().count() > available,
            family,
            Reverse(100 * common / union),
            delta,
        )
    }

    pub(crate) fn reason(&self, look: &Look, card: &Card, english: bool) -> String {
        let choose = |zh: &'static str, en: &'static str| if english { en } else { zh };
        let mut reason = match compare_bpm(self.bpm, look.bpm).map(|b| b.relation) {
            Some(BpmRelation::Exact) => crate::msg::with(crate::msg::exchange::SAME_TEMPO, choose),
            Some(BpmRelation::Near) => crate::msg::with(crate::msg::exchange::NEARBY, choose),
            Some(BpmRelation::HalfTime) => crate::msg::with(crate::msg::exchange::HALF_TIME, choose),
            Some(BpmRelation::DoubleTime) => crate::msg::with(crate::msg::exchange::DOUBLE_TIME, choose),
            Some(BpmRelation::Mismatch) => crate::msg::with(crate::msg::exchange::OTHER_TEMPO, choose),
            None => crate::msg::with(crate::msg::exchange::NO_TEMPO, choose),
        }
        .to_owned();
        if let Some(&shared) = card.moods.iter().find(|m| self.moods.contains(m)) {
            let (zh, en) = mood_name(shared);
            let _ = write!(reason, " · {}", choose(zh, en));
        }
        reason
    }
}

/// No role edits from the exchange. Prefer the same physical rows; if a
/// preset uses an FX, lyric or audio row, preserve stack order and move
/// the fewest layers possible. Never drop a generator to make it fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lanes(u8);

impl Lanes {
    pub(crate) fn read(ws: &StudioWorkspace) -> Self {
        let mut mask = 0;
        for (row, layer) in LOOK_LAYERS.into_iter().enumerate() {
            if ws
                .track_role(layer)
                .is_some_and(|r| AssetKind::Generator.fits(r))
            {
                mask |= 1 << row;
            }
        }
        Self(mask)
    }
    pub(crate) fn count(self) -> usize {
        self.0.count_ones() as usize
    }

    pub(crate) fn fit(self, look: &Look) -> Option<[Option<u8>; 4]> {
        let src = look
            .layers
            .iter()
            .enumerate()
            .filter_map(|(i, id)| id.map(|id| (i, id)));
        let count = src.clone().count();
        if count == 0 || count > self.count() {
            return None;
        }
        let rows = |mask: u8| (0usize..4).filter(move |&i| mask & (1 << i) != 0);
        let dest = (1u8..16)
            .filter(|&mask| mask & !self.0 == 0 && mask.count_ones() as usize == count)
            .min_by_key(|&mask| {
                src.clone()
                    .zip(rows(mask))
                    .map(|((i, _), j)| i.abs_diff(j))
                    .sum::<usize>()
            })?;
        let mut layers = [None; 4];
        for ((_, id), j) in src.zip(rows(dest)) {
            layers[j] = Some(id);
        }
        Some(layers)
    }
}

pub(crate) fn can_replace(ws: &StudioWorkspace, column: u16) -> bool {
    check_destination(ws, column, true).is_ok()
        && LOOK_LAYERS.into_iter().all(|layer| {
            ws.clip_matrix
                .slot(layer, column)
                .is_some_and(|slot| !slot.manual_only() && slot.offline_path.is_none())
        })
}

/// The edit cursor and Preview intentionally differ after selecting a blank
/// pad, dropping files or pasting. A stale cursor must never fall through to
/// an unrelated Preview when choosing a destructive destination.
pub(crate) fn selected_column(ws: &StudioWorkspace) -> Option<u16> {
    let (layer, col) = ws.arena.edit_pad.or(ws.arena.selected_clip)?;
    let start = ws.deck_start();
    (usize::from(layer) == ws.arena.selected_layer
        && LOOK_LAYERS.contains(&layer)
        && (start..start + DECK_COLUMNS).contains(&col)
        && ws.clip_matrix.slot(layer, col).is_some())
    .then_some(col)
}

/// Prefer the explicitly selected empty column on the visible deck. When
/// the deck is full, offer a named destination on another deck instead.
pub(crate) fn empty_target(ws: &StudioWorkspace) -> Option<u16> {
    let first = ws.deck_start();
    let current = first..first + DECK_COLUMNS;
    selected_column(ws)
        .filter(|&c| check_destination(ws, c, false).is_ok())
        .or_else(|| first_empty_column_in(ws, current))
        .or_else(|| first_empty_column(ws, ws.stage_columns()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_tempo_tag_author_and_translated_shader_together() {
        let mut item = collection().remove(1);
        item.bpm = 128.2;
        let card = Card::new(&item);
        for text in [
            "128 bpm #Techno",
            "120–132BPM VoidCast",
            "八角隧道 laser",
            "128.2bpm #隧道",
            "futuristic 未来",
        ] {
            assert!(Query::parse(text).matches(&card, &item), "{text}");
        }
        for text in ["120-125", "128 ambient", "128.1bpm", "130bpm"] {
            assert!(!Query::parse(text).matches(&card, &item), "{text}");
        }
    }

    #[test]
    fn musical_relations_and_matching_moods_do_not_reorder_source_ids() {
        let reference = Reference {
            bpm: 128.,
            moods: vec![MoodTag::Cold, MoodTag::Dreamy],
        };
        let mut looks = collection();
        let mut ids = vec![0usize, 1, 2];
        looks[0].bpm = 128.;
        looks[1].bpm = 64.;
        looks[2].bpm = 128.;
        let original = looks.clone();
        ids.sort_by_key(|&i| reference.rank(&looks[i], &Card::new(&looks[i]), 4));
        assert_eq!(ids, [0, 2, 1]);
        assert!(
            reference
                .reason(&looks[1], &Card::new(&looks[1]), true)
                .contains("Half-time")
        );
        let faster = Reference {
            bpm: 64.,
            moods: vec![],
        };
        assert!(
            faster
                .reason(&looks[0], &Card::new(&looks[0]), true)
                .contains("Double-time")
        );
        assert_eq!(looks, original);
    }

    #[test]
    fn style_hints_ignore_muted_and_unavailable_program_layers() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.arena.selected_clip = None;
        ws.arena.layer_strips[0].bypassed = false;
        ws.clip_matrix.layer_opacity[0] = 1.;
        ws.arena.crossfader = 0.5;
        assert!(Reference::capture(&ws, |_| false).moods.is_empty());
        assert!(
            Reference::capture(&ws, |layer| layer == 0)
                .moods
                .contains(&MoodTag::Dark)
        );
        ws.arena.layer_strips[0].bypassed = true;
        assert!(Reference::capture(&ws, |layer| layer == 0).moods.is_empty());
    }

    #[test]
    fn every_lane_layout_keeps_stack_order_or_declines_in_full() {
        let mut item = collection().remove(0);
        for available in 0u8..16 {
            let lanes = Lanes(available);
            for occupied in 1u8..16 {
                item.layers =
                    std::array::from_fn(|i| (occupied & (1 << i) != 0).then_some(i as u8));
                let fit = lanes.fit(&item);
                assert_eq!(
                    fit.is_some(),
                    occupied.count_ones() <= available.count_ones()
                );
                if let Some(rows) = fit {
                    assert!(rows.iter().flatten().eq(item.layers.iter().flatten()));
                    assert!(
                        rows.iter()
                            .enumerate()
                            .all(|(i, id)| id.is_none() || (available & (1 << i) != 0))
                    );
                    if occupied & !available == 0 {
                        assert_eq!(rows, item.layers);
                    }
                }
            }
        }
    }

    #[test]
    fn fallback_can_target_a_later_deck_but_never_allocates_one() {
        let mut ws = StudioWorkspace::new();
        for col in 0..ws.stage_columns() {
            ws.clip_matrix.slot_mut(0, col).unwrap().persistent = true;
        }
        assert_eq!(empty_target(&ws), None);
        assert_eq!(ws.add_deck().unwrap(), 2);
        assert_eq!(empty_target(&ws), Some(20));
        ws.select_deck(2);
        ws.arena.selected_layer = 0;
        ws.arena.edit_pad = Some((0, 29));
        assert_eq!(empty_target(&ws), Some(29));
        assert_eq!(ws.deck_count(), 3);
    }

    #[test]
    fn explicit_grid_cursor_beats_old_preview_and_stale_cursor_cannot_redirect() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 1).unwrap();
        let last = DECK_COLUMNS - 1;
        ws.arena.edit_pad = Some((1, last));
        ws.arena.selected_layer = 1;
        assert_eq!(selected_column(&ws), Some(last));
        assert_eq!(empty_target(&ws), Some(last));
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));

        ws.arena.selected_layer = 0;
        assert_eq!(selected_column(&ws), None);
        ws.arena.edit_pad = Some((0, DECK_COLUMNS));
        assert_eq!(selected_column(&ws), None);
        ws.arena.edit_pad = None;
        assert_eq!(selected_column(&ws), Some(1));
        ws.select_deck(1);
        assert_eq!(selected_column(&ws), None);
        ws.arena.edit_pad = Some((0, DECK_COLUMNS + 7));
        assert_eq!(empty_target(&ws), Some(DECK_COLUMNS + 7));
    }

    #[test]
    fn a_fitted_preview_keeps_the_fx_track_program_and_clock_untouched() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let column = DECK_COLUMNS - 1;
        ws.select_clip_for_preview(0, column).unwrap();
        assert_eq!(empty_target(&ws), Some(column));
        let mut item = collection().remove(1);
        assert_eq!(ws.track_role(4), Some(TrackRole::Effect));
        let roles = ws.arena.track_metadata.clone();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let bpm = ws.arena.bpm;
        item.layers = Lanes::read(&ws).fit(&item).unwrap();
        assert_eq!(item.layers, [Some(8), Some(1), Some(9), None]);
        item.stage(&mut ws, column, false).unwrap();
        assert_eq!(ws.arena.track_metadata, roles);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        assert_eq!(ws.arena.bpm, bpm);
        assert_ne!(empty_target(&ws), Some(column));
        assert!(!can_replace(&ws, 0));
        for c in 0..DECK_COLUMNS {
            ws.clip_matrix.slot_mut(0, c).unwrap().persistent = true;
        }
        assert_eq!(empty_target(&ws), Some(DECK_COLUMNS));
        ws.arena.take_target = Some((0, 1));
        assert_eq!(empty_target(&ws), None);
        assert!(!can_replace(&ws, column));
    }
}
