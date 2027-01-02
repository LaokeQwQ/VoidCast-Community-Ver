//! Self-contained AutoShow templates. The result is regular editable pads,
//! clip racks and cues, not a second playback engine or a path to a preset.
pub use crate::autoshow::Style;
use crate::{
    autoshow::{self, AutoShow, SongAnalysis},
    fx,
    i18n::{strings, Locale},
    msg::{self, desk},
    smart_assist::AssetKind,
    workspace::{
        track_index_for_layer, StudioMode, StudioWorkspace, DECK_COLUMNS, MAX_DECKS, STAGE_LAYERS,
    },
};
use score::PARTS;
use std::ops::Range;

mod library;
mod score;
#[cfg(test)]
mod tests;

impl Style {
    pub fn pack_name(self, english: bool) -> &'static str {
        msg::get(english, self.pack().title)
    }

    pub fn bpm(self) -> f32 {
        f32::from(self.pack().bpm)
    }
}

fn columns(deck: usize) -> Range<u16> {
    let start = deck as u16 * DECK_COLUMNS;
    start..start + DECK_COLUMNS
}

// A seemingly blank deck can contain a saved FX rack, an offline file,
// a custom name, a pinned pad, or an operator's pending edit. Don't reuse it.
fn blank(ws: &StudioWorkspace, deck: usize) -> bool {
    let a = &ws.arena;
    let matrix = &ws.clip_matrix;
    ws.deck_name(deck).is_none()
        && ws.deck_color(deck).is_none()
        && a.imported_layers[deck].iter().all(Option::is_none)
        && columns(deck).all(|col| {
            let i = usize::from(col);
            !a.custom_column_names[i]
                && a.column_names[i].is_none()
                && a.selected_clip.is_none_or(|(_, c)| c != col)
                && a.edit_pad.is_none_or(|(_, c)| c != col)
                && STAGE_LAYERS.into_iter().all(|layer| {
                    matrix.slot(layer, col).is_some_and(|s| {
                        (s.layer, s.column) == (layer, col)
                            && s.id == u32::from(layer) * u32::from(matrix.columns) + u32::from(col)
                            && matrix
                                .active_slot_per_layer
                                .get(usize::from(layer))
                                .is_some_and(|&id| id != Some(s.id))
                            && !s.active
                            && !s.persistent
                            && !s.has_media
                            && s.shader_kind.is_none()
                            && s.effect_clip.is_none()
                            && s.media_path.is_none()
                            && s.offline_path.is_none()
                            && s.lyrics.is_none()
                            && s.audio_input.is_none()
                            && s.clip_effects.is_empty()
                    })
                })
        })
}

/// Shared by the folder importer; never reuse a partially authored page.
pub(crate) fn vacant_page(ws: &StudioWorkspace) -> Option<usize> {
    (0..ws.deck_count().min(MAX_DECKS)).find(|&d| blank(ws, d))
}

pub fn install(
    ws: &mut StudioWorkspace,
    style: Style,
    song: Option<SongAnalysis>,
) -> Result<AutoShow, String> {
    install_localized(ws, style, song, false)
}

/// Create one full deck and a score scoped to it. The caller decides when
/// to replace the current score and move the viewport. Never cue a clip,
/// set the operator's tempo, change track roles or turn on an output here.
pub fn install_localized(
    ws: &mut StudioWorkspace,
    style: Style,
    song: Option<SongAnalysis>,
    english: bool,
) -> Result<AutoShow, String> {
    let a = &ws.arena;
    if ws.mode != StudioMode::Authoring
        || ws.tally.structural_locked
        || ws.tally.on_air
        || a.take_active
        || a.take_returning
        || a.take_target.is_some()
        || a.audition.draft.is_some()
        || a.audition.next_beat
        || a.show_midi_map
        || a.midi_learn_armed.is_some()
    {
        return Err(msg::get(english, desk::PACK_LOCKED).into());
    }
    let bad = msg::get(english, desk::PACK_BAD_TARGET);
    if ws.deck_count() > MAX_DECKS {
        return Err(bad.into());
    }
    // Map the artwork bottom-up, but address the saved score by *physical*
    // track index. Lyrics, device inputs and effect pads remain manual.
    let tracks: Vec<usize> = ws
        .layer_order()
        .into_iter()
        .filter(|&l| {
            ws.track_role(l)
                .is_some_and(|role| AssetKind::Generator.fits(role))
        })
        .filter_map(|l| track_index_for_layer(usize::from(l)))
        .collect();
    if tracks.len() < 2 {
        return Err(msg::get(english, desk::PACK_TRACKS).into());
    }

    let pack = style.pack();
    let song = song.unwrap_or_else(|| pack.score());
    let explain = |error: String| autoshow::message(&error, english).to_owned();
    song.validate().map_err(explain)?;

    // Work on a snapshot even when appending a new deck. Late errors (for
    // example a rejected score) must not consume a page or leave half a rack.
    let mut next = ws.clone();
    let deck = match vacant_page(ws) {
        Some(d) => d,
        None => {
            let d = next
                .add_deck()
                .map_err(|_| msg::get(english, desk::PACK_FULL))?;
            if !blank(&next, d) {
                return Err(bad.into());
            }
            d
        }
    };
    next.set_deck_metadata(deck, Some(style.pack_name(english)), Some(pack.color))
        .map_err(|_| bad)?;
    let names = &strings(if english { Locale::EnUs } else { Locale::ZhCn }).shader_names_short;
    for (i, col) in columns(deck).enumerate() {
        let shot = pack.shots[i];
        for (lane, &track) in tracks.iter().enumerate() {
            let shader = shot.sources[lane];
            let layer = STAGE_LAYERS[track];
            let name = names.get(usize::from(shader)).ok_or(bad)?;
            next.set_slot_shader(layer, col, shader, name)
                .map_err(|_| bad)?;
            let pad = next.clip_matrix.slot_mut(layer, col).ok_or(bad)?;
            // Each generator travels one pass in a whole number of beats.
            // Its transport and FX can subsequently be edited independently.
            let t = &mut pad.transport;
            let beats = f32::from(shot.beats) * [1.0, 0.5, 0.5, 1.0][lane];
            t.speed = (t.duration * song.bpm / (60.0 * beats)).clamp(0.1, 4.0);
            t.opacity = pack.opacity[lane];
            t.scale = [1.0, 1.08, 1.0, 1.25][lane];
            if pack.pendulum && lane < 2 {
                t.mode = crate::workspace::ClipPlayMode::Bounce;
            }

            let (id, amount, mix) = pack.rack[lane];
            let mut effect = fx::new_slot(id).ok_or(bad)?;
            effect.param_value = amount;
            effect.opacity = mix;
            if lane == 1 {
                effect.sequence = pack.rhythm;
            }
            pad.clip_effects.push(effect);
        }
        let part = PARTS[i / 2].label(english);
        let variant = if i % 2 == 0 { 'A' } else { 'B' };
        next.arena.column_names[usize::from(col)] = Some(format!("{part} {variant}"));
        next.arena.custom_column_names[usize::from(col)] = true;
    }

    let mut show = AutoShow::generate_in(&next, song, style, columns(deck)).map_err(explain)?;
    pack.arrange(&mut show, columns(deck).start, &tracks);
    show.validate_workspace(&next).map_err(explain)?;
    show.check_size().map_err(explain)?;
    *ws = next;
    Ok(show)
}
