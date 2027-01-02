//! The planning pass is sparse: a single clip at L256/C4096 does not
//! allocate the intervening cells, pages, or decks.
use super::*;
use crate::workspace::MAX_DECKS as DESTINATIONS;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tile {
    pub deck: usize,
    pub layer_page: u16,
    pub column_page: u16,
}

impl From<Selection> for Tile {
    fn from(page: Selection) -> Self {
        Self {
            deck: page.deck,
            layer_page: page.layer_page,
            column_page: page.column_page,
        }
    }
}

#[derive(Default)]
pub struct TileIndex([Vec<Tile>; STAGE_LAYERS.len()]);

fn picture_mask(ws: &StudioWorkspace) -> u8 {
    STAGE_LAYERS.iter().enumerate().fold(0u8, |mask, (i, &l)| {
        if ws
            .track_role(l)
            .is_some_and(|role| crate::smart_assist::AssetKind::Video.fits(role))
        {
            mask | (1 << i)
        } else {
            mask
        }
    })
}

fn free(ws: &StudioWorkspace, index: usize) -> bool {
    if ws.deck_name(index).is_some()
        || ws.deck_color(index).is_some()
        || ws.arena.imported_layers[index].iter().any(Option::is_some)
    {
        return false;
    }
    let start = index as u16 * DECK_COLUMNS;
    (start..start + DECK_COLUMNS).all(|col| {
        ws.arena.column_names[col as usize].is_none()
            && !ws.arena.custom_column_names[col as usize]
            && STAGE_LAYERS.iter().all(|&l| {
                ws.clip_matrix.slot(l, col).is_some_and(|s| {
                    !s.active
                        && !s.persistent
                        && !s.has_media
                        && s.media_path.is_none()
                        && !s.manual_only()
                        && s.offline_path.is_none()
                        && s.clip_effects.is_empty()
                        && s.shader_kind.is_none()
                        && s.effect_clip.is_none()
                        && ws.clip_matrix.active_slot_per_layer[l as usize] != Some(s.id)
                })
            })
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchPlan {
    pub start: usize,
    pub pages: Vec<Selection>,
    pub available: usize,
    pub total: usize,
    pub rows: u16,
}

impl BatchPlan {
    pub fn index_of(&self, tiles: &TileIndex, selection: Selection) -> usize {
        if self.rows == 0 {
            return 0;
        }
        let position = Tile {
            layer_page: selection.layer_page.saturating_mul(selection.rows()) / self.rows,
            ..selection.into()
        };
        tiles.0[(self.rows - 1) as usize].partition_point(|tile| *tile < position)
    }

    /// Only use unlabelled, unused destinations; never replace an occupied
    /// page, even with a prior confirmation. No wraparound or compaction.
    pub fn new(index: &TileIndex, ws: &StudioWorkspace, start: usize, fx: bool) -> Self {
        let mask = picture_mask(ws);
        let rows = mask.count_ones() as u16;
        if rows == 0 {
            return Self {
                start: 0,
                rows,
                pages: vec![],
                available: 0,
                total: 0,
            };
        }
        let tiles = &index.0[(rows - 1) as usize];
        let start = start.min(tiles.len().saturating_sub(1));
        let targets: Vec<_> = (0..ws.deck_count())
            .filter(|&i| free(ws, i))
            .chain(ws.deck_count()..DESTINATIONS)
            .collect();
        let pages = tiles
            .iter()
            .skip(start)
            .zip(&targets)
            .map(|(tile, &target)| Selection {
                deck: tile.deck,
                layer_page: tile.layer_page,
                column_page: tile.column_page,
                target,
                apply_fx: fx,
                picture_mask: mask,
                ..Selection::default()
            })
            .collect();
        Self {
            start,
            pages,
            available: targets.len(),
            total: tiles.len(),
            rows,
        }
    }

    /// Re-plan at release, then edit a private snapshot. A late lock, failed
    /// track assignment or changed destination leaves *every* deck untouched.
    pub fn apply(
        &self,
        project: &Composition,
        ws: &mut StudioWorkspace,
    ) -> Result<MigrationReport, Issue> {
        if self.rows == 0 {
            return Err(Issue::TrackRole);
        }
        let first = self.pages.first().ok_or(if self.available == 0 {
            Issue::NoSpace
        } else {
            Issue::Empty
        })?;
        if Self::new(&project.tiles(), ws, self.start, first.apply_fx) != *self {
            return Err(Issue::Selection);
        }
        if ws.mode != StudioMode::Authoring || ws.tally.structural_locked || ws.tally.on_air {
            return Err(Issue::OnAir);
        }
        if ws.arena.take_active || ws.arena.take_returning || ws.arena.take_target.is_some() {
            return Err(Issue::Take);
        }
        let mut draft = ws.clone();
        for &selection in &self.pages {
            if selection.target == draft.deck_count() {
                draft.add_deck().map_err(|_| Issue::NoSpace)?;
            }
            let page = project.page(selection)?;
            if !free(&draft, selection.target) {
                return Err(Issue::Protected);
            }
            page.apply(&mut draft, false)?;
            if page.deck.layers > page.rows || page.deck.columns > DECK_COLUMNS {
                draft.arena.imported_names[selection.target] = Some(format!(
                    "{} · L{} C{}",
                    page.deck.name,
                    page.row + 1,
                    page.col + 1
                ));
            }
        }
        draft.select_deck(first.target);
        let mut report = project.report(&self.pages)?;
        report.committed = true;
        *ws = draft;
        Ok(report)
    }
}

#[derive(Debug, Serialize)]
pub struct MigrationReport {
    schema: u8,
    pub committed: bool,
    pub source_issues: Vec<SourceIssue>,
    pub composition: String,
    pub source_version: String,
    pub source_decks: usize,
    pub source_clips: usize,
    pub source_fx: usize,
    pub source_animations: usize,
    pub source_groups: usize,
    pub source_audio: usize,
    pub source_unavailable: usize,
    pub source_unsupported: usize,
    pub source_blocked: usize,
    pub source_ambiguous: usize,
    pub source_decode_failures: usize,
    pub source_unmapped_fx: usize,
    pub unknown_fx_examples: Vec<String>,
    pub pages: Vec<PageSummary>,
    pub other_tiles: usize,
    pub linked: usize,
    pub relinked: usize,
    pub offline: usize,
    pub skipped: usize,
    pub proxies: usize,
    pub verified: usize,
    pub fx_instances: usize,
    pub animated_instances: usize,
    pub omitted_instances: usize,
    pub fx_examples: BTreeMap<String, usize>,
    pub bpm_applied: bool,
    pub layer_mix_requested: bool,
    manual_review: &'static [&'static str],
}

#[derive(Debug, Serialize)]
pub struct SourceIssue {
    pub deck: u16,
    pub layer: u16,
    pub column: u16,
    pub name: String,
    pub source_name: String,
    pub reason: &'static str,
}

#[derive(Debug, Serialize)]
pub struct PageSummary {
    pub source_deck: u16,
    pub source_name: String,
    pub layer_start: u16,
    pub target_layers: Vec<u16>,
    pub column_start: u16,
    pub target_deck: usize,
    pub slots: Vec<SlotSummary>,
}

#[cfg(feature = "gpui-ui")]
impl PageSummary {
    pub(crate) fn occupied_columns(&self) -> impl Iterator<Item = u16> + '_ {
        self.slots
            .iter()
            .filter(|slot| !slot.status.ends_with("_skipped"))
            .map(|slot| slot.target_column)
    }
}

#[derive(Debug, Serialize)]
pub struct SlotSummary {
    pub source_layer: u16,
    pub source_column: u16,
    pub target_layer: u16,
    pub target_column: u16,
    pub label: String,
    pub status: &'static str,
    pub source_name: String,
    pub imported_name: Option<String>,
    pub verified: bool,
    pub proxy_failed: bool,
    pub approximations: Vec<String>,
    pub animated_wet_lanes: Vec<u8>,
    pub omitted_fx: usize,
}

impl Composition {
    pub fn pending_files(&self) -> BTreeSet<String> {
        self.decks
            .iter()
            .flat_map(|d| d.clips.values())
            .filter(|clip| clip.source.pending())
            .map(|clip| clip.original.clone())
            .collect()
    }

    // Resolve explicitly chosen folders incrementally. Existing links, first
    // frame diagnoses and proxies are never discarded by a subsequent search.
    pub fn find_files(
        path: &Path,
        folder: &Path,
        files: BTreeSet<String>,
    ) -> Result<BTreeMap<String, Source>, String> {
        let mut resolver = Resolver::new(path, Some(folder))?;
        Ok(files
            .into_iter()
            .map(|file| {
                let source = resolver.resolve(&file);
                (file, source)
            })
            .collect())
    }

    pub fn relink(&mut self, found: &BTreeMap<String, Source>) -> usize {
        let mut claims = super::Claims::default();
        for clip in self.decks.iter().flat_map(|d| d.clips.values()) {
            let link = if clip.source.pending() {
                found.get(&clip.original).unwrap_or(&clip.source)
            } else {
                &clip.source
            };
            claims.observe(&clip.original, link);
        }
        let mut count = 0;
        for clip in self.decks.iter_mut().flat_map(|d| d.clips.values_mut()) {
            if !clip.source.pending() {
                continue;
            }
            if let Some(new) = found
                .get(&clip.original)
                .filter(|s| !matches!(s, Source::Missing))
            {
                clip.source = new.clone();
                claims.defer(&mut clip.source);
                count += usize::from(clip.source.path().is_some());
            }
        }
        count
    }

    pub fn tiles(&self) -> TileIndex {
        TileIndex(std::array::from_fn(|i| self.tiles_for(i as u16 + 1)))
    }

    fn tiles_for(&self, rows: u16) -> Vec<Tile> {
        self.decks
            .iter()
            .enumerate()
            .flat_map(|(deck, d)| {
                d.clips
                    .iter()
                    .filter(|(_, clip)| {
                        clip.usable_path().is_some()
                            || clip.source.pending()
                    })
                    .map(move |(&(c, r), _)| Tile {
                        deck,
                        layer_page: r / rows,
                        column_page: c / DECK_COLUMNS,
                    })
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn report(&self, pages: &[Selection]) -> Result<MigrationReport, Issue> {
        let mut report = MigrationReport {
            schema: 1,
            committed: false,
            source_issues: Vec::new(),
            composition: self.name.clone(),
            source_version: self.version.clone(),
            source_decks: self.decks.len(),
            source_clips: 0,
            source_fx: self.effect_count,
            source_animations: self.animation_count,
            source_groups: self.groups,
            source_audio: self.audio_tracks,
            source_unavailable: 0,
            source_unsupported: 0,
            source_blocked: 0,
            source_ambiguous: 0,
            source_decode_failures: 0,
            source_unmapped_fx: 0,
            unknown_fx_examples: vec![],
            pages: vec![],
            other_tiles: self
                .tiles_for(pages.first().copied().unwrap_or_default().rows())
                .into_iter()
                .filter(|tile| !pages.iter().any(|&page| Tile::from(page) == *tile))
                .count(),
            linked: 0,
            relinked: 0,
            offline: 0,
            skipped: 0,
            proxies: 0,
            verified: 0,
            fx_instances: 0,
            animated_instances: 0,
            omitted_instances: 0,
            fx_examples: BTreeMap::new(),
            bpm_applied: pages.iter().any(|p| p.apply_bpm)
                && self.bpm.is_some_and(|b| (40.0..=240.).contains(&b)),
            layer_mix_requested: pages.iter().any(|p| p.apply_layers),
            manual_review: &[
                "unsupported_sources_and_wire",
                "audio",
                "groups",
                "output_mapping",
                "transport_and_shortcuts",
                "non_wet_automation",
                "layer_and_master_fx_folded_to_clip_if_enabled",
                "one_bar_wet_envelopes_resampled",
                "proxy_has_no_alpha_or_audio",
                "split_layers_do_not_play_simultaneously",
            ],
        };
        let mut mapped = 0usize;
        let mut examples = BTreeSet::new();
        let chains = std::iter::once(&self.fx)
            .chain(self.layers.values().map(|l| &l.fx))
            .chain(
                self.decks
                    .iter()
                    .flat_map(|d| d.clips.values().map(|c| &c.fx)),
            );
        for chain in chains {
            mapped += chain.mapped.len();
            for name in &chain.examples {
                if examples.len() < 10 && !name.is_empty() {
                    examples.insert(name.clone());
                }
            }
        }
        report.source_unmapped_fx = self.effect_count.saturating_sub(mapped);
        report.unknown_fx_examples = examples.into_iter().collect();
        for deck in &self.decks {
            report.source_clips += deck.clips.len();
            for (&(c, r), clip) in &deck.clips {
                let (counter, reason) = match clip.source {
                    Source::Ambiguous | Source::Shared(_) => (&mut report.source_ambiguous, "ambiguous"),
                    Source::Missing => (&mut report.source_unavailable, "missing"),
                    Source::Blocked => (&mut report.source_blocked, "blocked"),
                    Source::Unsupported => (&mut report.source_unsupported, "unsupported"),
                    _ if clip.usable_path().is_none() => {
                        (&mut report.source_decode_failures, "decode_failed")
                    }
                    _ => continue,
                };
                *counter += 1;
                report.source_issues.push(SourceIssue {
                    deck: deck.index + 1,
                    layer: r + 1,
                    column: c + 1,
                    name: clip.name.clone(),
                    source_name: label(
                        clip.original.rsplit(['/', '\\']).next().unwrap_or_default(),
                    ),
                    reason,
                });
            }
        }
        for &selection in pages {
            let page = self.page(selection)?;
            let mut summary = PageSummary {
                source_deck: page.deck.index + 1,
                source_name: page.deck.name.clone(),
                layer_start: page.row + 1,
                target_layers: selection.targets().map(|i| i as u16 + 1).collect(),
                column_start: page.col + 1,
                target_deck: selection.target + 1,
                slots: Vec::new(),
            };
            let (linked, offline, skipped) = page.counts();
            report.linked += linked;
            report.offline += offline;
            report.skipped += skipped;
            for ((c, r), clip) in page.clips() {
                let status = match clip.source {
                    Source::Ambiguous | Source::Shared(_) => "ambiguous_offline",
                    Source::Missing => "missing_offline",
                    Source::Blocked => "blocked_skipped",
                    Source::Unsupported => "unsupported_skipped",
                    _ if clip.proxy().is_some() => {
                        report.proxies += 1;
                        "h264_proxy"
                    }
                    _ if clip.usable_path().is_none() => "decode_failed_skipped",
                    Source::Relinked(_) => {
                        report.relinked += 1;
                        "relinked"
                    }
                    Source::Linked(_) => "linked",
                };
                let verified = clip.proxy().is_some() || matches!(clip.check, Some(Ok(_)));
                report.verified += usize::from(verified);
                let mut slot = SlotSummary {
                    source_layer: r + 1,
                    source_column: c + 1,
                    target_layer: page.target_index(r)? as u16 + 1,
                    target_column: page.target_column + c - page.col + 1,
                    label: clip.name.clone(),
                    status,
                    verified,
                    proxy_failed: matches!(clip.proxy, Some(Err(_))),
                    source_name: label(
                        clip.original.rsplit(['/', '\\']).next().unwrap_or_default(),
                    ),
                    imported_name: clip
                        .usable_path()
                        .and_then(Path::file_name)
                        .map(|s| label(&s.to_string_lossy())),
                    approximations: Vec::new(),
                    animated_wet_lanes: Vec::new(),
                    omitted_fx: 0,
                };
                if clip.usable_path().is_some()
                    || clip.source.pending()
                {
                    for (name, fx) in page.mapped_fx(r, clip) {
                        let dst = crate::i18n::strings(crate::i18n::Locale::EnUs).browser_effects
                            [fx.kind_id as usize]
                            .0;
                        let pair = format!("{name} → {dst}");
                        *report.fx_examples.entry(pair.clone()).or_default() += 1;
                        slot.approximations.push(pair);
                        if fx.sequence.enabled {
                            slot.animated_wet_lanes.push(fx.kind_id);
                        }
                    }
                    let potential = std::iter::once(&clip.fx)
                        .chain(self.layers.get(&r).map(|l| &l.fx))
                        .chain(std::iter::once(&self.fx))
                        .map(|chain| chain.skipped + chain.mapped.len())
                        .sum::<usize>();
                    slot.omitted_fx = potential.saturating_sub(slot.approximations.len());
                    report.omitted_instances += slot.omitted_fx;
                    report.fx_instances += slot.approximations.len();
                    report.animated_instances += slot.animated_wet_lanes.len();
                }
                summary.slots.push(slot);
            }
            report.pages.push(summary);
        }
        Ok(report)
    }
}
