//! Stable numeric ids shared by the inspector, saved shows and native compositor.
use crate::i18n::{strings, Locale};
use crate::workspace::{ArenaEffectSlot, BlendMode, ModSource, StudioMode, StudioWorkspace};
use serde::{Deserialize, Serialize};

#[cfg(feature = "gpui-ui")]
pub(crate) mod response;
pub mod sequence;

/// Factory values only. Live overrides still live in DrumPadConfig and the
/// MIDI and show formats continue to address pads by zero-based slot.
#[derive(Clone, Copy)]
pub(crate) struct DrumDefault {
    pub letter: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub strength: u16,
    pub tail: u16,
    pub rgb: u16,
    pub zoom: u16,
    #[allow(dead_code)] // Only consumed by the GPU compositor.
    pub full: f32,
    #[allow(dead_code)]
    pub ceiling: f32,
}

#[cfg(any(feature = "gpui-ui", test))]
struct SampleLabels {
    original: &'static str,
    after: &'static str,
    manual_only: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/fx_catalog.rs"));
pub use ids::FRAME_ZOOM;
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) use ids::LENS;

/// This is a gate, not the legacy bipolar FFT modulation. Each rack slot
/// can listen to a different band, independent of its own animation source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    #[default]
    Off,
    Band,
    Bass,
    Mids,
    Treble,
    Hit,
    // Bass above is the legacy low-band gate. Keep its wire meaning intact.
    Kick,
    Vocal,
    BassLine,
    Snare,
    Hats,
    // Combined percussion and tonal instruments have separate PCM envelopes.
    // Keep Kick, Snare and Hats readable in projects from earlier releases.
    Drum,
    Inst,
}

impl Trigger {
    fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

pub type Rack = Vec<ArenaEffectSlot>;

pub struct Control {
    zh: &'static str,
    en: &'static str,
    min: f32,
    max: f32,
    pub reset: f32,
    unit: Unit,
}
#[derive(Clone, Copy)]
enum Unit {
    Scalar,
    Pixel(f32),
    Percent(f32),
    Beat,
    Folds,
    Degrees,
}

impl Control {
    pub fn label(&self, locale: Locale) -> &'static str {
        if locale == Locale::ZhCn {
            self.zh
        } else {
            self.en
        }
    }
    pub fn norm(&self, value: f32) -> f32 {
        ((value - self.min) / (self.max - self.min)).clamp(0., 1.)
    }
    pub fn value(&self, norm: f32) -> f32 {
        let v = self.min + norm.clamp(0., 1.) * (self.max - self.min);
        match self.unit {
            Unit::Beat => v.round(),
            Unit::Folds => (v * 2.).round() * 0.5,
            _ => v,
        }
    }
    pub fn display(&self, raw: f32, locale: Locale) -> String {
        let v = raw.clamp(self.min, self.max);
        let zh = locale == Locale::ZhCn;
        match self.unit {
            Unit::Scalar => format!("{v:.2}"),
            Unit::Pixel(n) => format!("{:.1} px", v * n),
            Unit::Percent(n) => format!("{:.0}%", v * n),
            Unit::Beat => format!("{:.0}{}", v.round(), if zh { BEAT_ZH } else { BEAT_EN }),
            Unit::Folds => format!(
                "{:.0}{}",
                6. + ((v - 1.) * 2.).round(),
                if zh { FOLDS_ZH } else { FOLDS_EN }
            ),
            Unit::Degrees => format!("{:.0}°", v * 90.),
        }
    }
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn sample_value(id: u8) -> Option<f32> {
    SAMPLE_VALUES.get(usize::from(id)).copied().flatten()
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn sample_caption(id: u8, english: bool, after: bool) -> &'static str {
    let labels = if english { &SAMPLE_EN } else { &SAMPLE_ZH };
    if sample_value(id).is_none() {
        labels.manual_only
    } else if after {
        labels.after
    } else {
        labels.original
    }
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn pad_caption(id: u8, english: bool, inline: bool) -> &'static str {
    let labels = if english { &PADS_EN } else { &PADS_ZH };
    let Some(&(full, short)) = labels.get(usize::from(id)) else {
        return "FX";
    };
    if inline { short } else { full }
}

pub fn new_slot(id: u8) -> Option<ArenaEffectSlot> {
    let ctrl = CONTROLS.get(id as usize)?;
    let (name, summary, _, _) = strings(Locale::ZhCn).browser_effects[id as usize];
    Some(ArenaEffectSlot {
        kind_id: id,
        name,
        param_summary: summary,
        expanded: true,
        bypassed: false,
        opacity: OPACITY[id as usize],
        trigger: Trigger::Off,
        sequence: Default::default(),
        blend_mode: BlendMode::Alpha,
        param_value: ctrl.reset,
        mod_source: ModSource::None,
    })
}

pub fn matches_query(id: usize, query: &str) -> bool {
    matches_terms(id, &query.to_lowercase())
}

// The browser normalizes its filter once per query, not for each effect.
pub(crate) fn matches_terms(id: usize, lowercase: &str) -> bool {
    SEARCH
        .get(id)
        .is_some_and(|entry| lowercase.split_whitespace().all(|term| entry.contains(term)))
}

pub struct Preset {
    pub zh: &'static str,
    pub en: &'static str,
    // (id, amount, opacity, modulation, audio gate)
    slots: &'static [(u8, f32, f32, ModSource, Trigger)],
}
impl Preset {
    pub fn rack(&self) -> Rack {
        self.slots
            .iter()
            .map(|&(id, value, mix, src, gate)| {
                let mut fx = new_slot(id).expect("unknown factory id");
                fx.param_value = value;
                fx.opacity = mix;
                fx.mod_source = src;
                fx.trigger = gate;
                fx
            })
            .collect()
    }
}

pub fn validate(rack: &[ArenaEffectSlot]) -> bool {
    let mut used = [false; COUNT];
    rack.len() <= COUNT
        && rack.iter().all(|fx| {
            used.get_mut(fx.kind_id as usize)
                .is_some_and(|seen| !std::mem::replace(seen, true))
                && (0.0..=4.0).contains(&fx.param_value)
                && (0.0..=1.0).contains(&fx.opacity)
        })
}

/// A draft is never part of the program bus, even when a show is saved during rehearsal.
#[derive(Debug, Clone, Default)]
pub struct Audition {
    pub draft: Option<Rack>,
    pub previous: Option<Rack>,
    pub compare: bool,
    /// A one-shot change armed for the next local transport beat.
    pub next_beat: bool,
}

impl StudioWorkspace {
    pub fn audition_rack(&mut self, rack: Rack) -> bool {
        if self.mode == StudioMode::OnAir || self.arena.take_active || !validate(&rack) {
            return false;
        }
        let ar = &mut self.arena.audition;
        ar.draft = Some(rack);
        ar.compare = false;
        ar.next_beat = false;
        true
    }

    pub fn cancel_rack(&mut self) {
        let ar = &mut self.arena.audition;
        ar.draft = None;
        ar.compare = false;
        ar.next_beat = false;
    }

    pub fn edited_rack(&self) -> &Rack {
        self.arena
            .audition
            .draft
            .as_ref()
            .unwrap_or(&self.arena.effects_stack)
    }

    /// Reject stale drag callbacks when the operator switches back to Program.
    pub fn edited_rack_mut(&mut self, preview: bool) -> Option<&mut Rack> {
        let ar = &mut self.arena;
        if preview != ar.audition.draft.is_some() || (preview && self.mode == StudioMode::OnAir) {
            return None;
        }
        ar.audition.next_beat = false;
        ar.audition.compare = false;
        Some(ar.audition.draft.as_mut().unwrap_or(&mut ar.effects_stack))
    }

    /// Comparison never confirms (or keeps an outstanding promise to send)
    /// a hidden rack. Returning to the draft requires a new explicit intent.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn compare_rack(&mut self, original: bool) -> bool {
        let a = &mut self.arena.audition;
        if a.draft.is_none() || original == a.compare {
            return false;
        }
        a.next_beat = false;
        a.compare = original;
        true
    }

    pub fn arm_rack(&mut self) -> bool {
        let ar = &mut self.arena;
        // A request to cancel must never be reinterpreted as a new launch.
        if ar.audition.next_beat {
            ar.audition.next_beat = false;
            return true;
        }
        if ar.blackout
            || ar.show_test_card
            || ar.audition.compare
            || ar.global_bypass
            || self.mode == StudioMode::OnAir
            || ar.take_active
            || ar.freeze_hold
            || ar
                .audition
                .draft
                .as_ref()
                .is_none_or(|rack| !validate(rack))
        {
            return false;
        }
        ar.audition.next_beat = true;
        ar.audition.compare = false;
        true
    }

    pub fn apply_rack(&mut self) -> bool {
        if self.mode == StudioMode::OnAir
            || self.arena.take_active
            || self.arena.freeze_hold
            || self.arena.blackout
            || self.arena.show_test_card
            || self.arena.audition.compare
            || self.arena.global_bypass
        {
            self.arena.audition.next_beat = false;
            return false;
        }
        let ar = &mut self.arena;
        let Some(next) = ar.audition.draft.as_ref() else {
            return false;
        };
        if !validate(next) {
            return false;
        }
        let rack = ar.audition.draft.take().unwrap();
        ar.audition.previous = Some(std::mem::replace(&mut ar.effects_stack, rack));
        ar.audition.compare = false;
        ar.audition.next_beat = false;
        true
    }

    pub fn swap_rack(&mut self) -> bool {
        let ar = &mut self.arena;
        if self.mode == StudioMode::OnAir
            || ar.take_active
            || ar.freeze_hold
            || ar.audition.draft.is_some()
        {
            return false;
        }
        let Some(prev) = ar.audition.previous.as_mut() else {
            return false;
        };
        std::mem::swap(&mut ar.effects_stack, prev);
        true
    }
}

pub(crate) const MOD: [ModSource; 5] = [
    ModSource::None,
    ModSource::Fft,
    ModSource::Bpm,
    ModSource::Lfo,
    ModSource::Env,
];
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Effect {
    pub(crate) kind_id: u8,
    pub(crate) opacity: f32,
    /// Stable numeric blend mode; omitted by pre-v4 shows and therefore defaults to Alpha.
    #[serde(default)]
    pub(crate) blend_mode: u8,
    pub(crate) value: f32,
    pub(crate) mod_source: u8,
    #[serde(default, skip_serializing_if = "Trigger::is_off")]
    pub(crate) trigger: Trigger,
    #[serde(default, skip_serializing_if = "sequence::Sequence::unchanged")]
    pub(crate) sequence: sequence::Sequence,
    pub(crate) bypass: bool,
    pub(crate) expanded: bool,
}

impl From<&ArenaEffectSlot> for Effect {
    fn from(fx: &ArenaEffectSlot) -> Self {
        Self {
            kind_id: fx.kind_id,
            opacity: fx.opacity,
            blend_mode: fx.blend_mode.to_u8(),
            value: fx.param_value,
            trigger: fx.trigger,
            sequence: fx.sequence,
            mod_source: MOD
                .iter()
                .position(|v| *v == fx.mod_source)
                .expect("known source") as u8,
            bypass: fx.bypassed,
            expanded: fx.expanded,
        }
    }
}

impl Effect {
    pub(crate) fn decode(&self) -> Option<ArenaEffectSlot> {
        let mut slot = new_slot(self.kind_id)?;
        slot.opacity = self.opacity;
        slot.blend_mode = BlendMode::from_u8(self.blend_mode)?;
        slot.param_value = self.value;
        slot.trigger = self.trigger;
        if !self.sequence.valid() {
            return None;
        }
        slot.sequence = self.sequence;
        slot.mod_source = *MOD.get(self.mod_source as usize)?;
        slot.bypassed = self.bypass;
        slot.expanded = self.expanded;
        Some(slot)
    }
}

pub mod library;

#[cfg(test)]
mod tests {
    use super::*;
    use ids::{DUOTONE, HALFTONE, HEAT_MAP, LIGHT_SWEEP, SCAN_LINES, SILVER_PRINT};
    use ModSource::{Bpm, Env, Lfo, None as Fixed};

    #[test]
    fn card_samples_are_isolated_from_live_controls_and_skip_the_strobe() {
        assert_eq!(sample_value(u8::MAX), None);
        for id in 0..COUNT as u8 {
            let control = &CONTROLS[usize::from(id)];
            let value = sample_value(id);
            assert_eq!(value.is_none(), id == ids::BEAT_STROBE);
            if let Some(value) = value {
                assert!((control.min..=control.max).contains(&value));
                assert_eq!(new_slot(id).unwrap().param_value, control.reset);
            }
            for english in [false, true] {
                let before = sample_caption(id, english, false);
                let after = sample_caption(id, english, true);
                assert!(!before.is_empty() && !after.is_empty());
                assert_eq!(before == after, id == ids::BEAT_STROBE);
            }
        }
    }

    #[test]
    fn drum_captions_fit_the_narrow_bank_without_masking_desk_shortcuts() {
        for (pad, (zh, en)) in pads::DEFAULTS.iter().zip(pads::INLINE) {
            assert!(!matches!(pad.letter, "B" | "F" | "J" | "M"));
            assert!((1..=2).contains(&zh.chars().count()));
            assert!((1..=4).contains(&en.chars().count()));
        }
    }

    #[test]
    fn published_fx_keys_and_pad_labels_preserve_old_show_numbers() {
        // This is the published file format, not browser order. New IDs append.
        assert_eq!(
            KEYS[..28].join(" "),
            concat!(
                "chroma_grade rgb_shift vignette beat_strobe stage_bloom hex_kaleido ",
                "mirror_x glitch_tear beat_refraction luma_flow color_edges radial_split ",
                "pixelate posterize hue_rotate invert beat_shutter ink_tide prism_tiles ",
                "orbit_twist frame_zoom light_sweep duotone lens scan_lines silver_print ",
                "heat_map halftone"
            )
        );
        assert!(matches_query(1, "色散 CHROMATIC rgb_shift"));
        assert_eq!(pad_caption(5, false, false), "万花筒");
        assert_eq!(pad_caption(5, false, true), "万花");
        assert_eq!(pad_caption(25, true, true), "Film");
        assert_eq!(pad_caption(u8::MAX, false, false), "FX");
        assert_eq!(new_slot(ids::BEAT_STROBE).unwrap().opacity, 0.20);
        for id in 0..COUNT as u8 {
            assert!(matches_query(id as usize, KEYS[id as usize]));
            assert_eq!(new_slot(id).unwrap().kind_id, id);
        }
    }

    #[test]
    fn controls_search_and_factory_racks_share_the_same_ids() {
        assert!(matches_query(17, "墨潮 ink"));
        assert!(matches_query(14, "Hue 角度"));
        assert!(matches_query(16, "节奏 shutter"));
        assert!(matches_query(FRAME_ZOOM as usize, "缩放 ZOOM"));
        assert!(matches_query(FRAME_ZOOM as usize, "放大 频段"));
        assert!(!matches_query(17, "ink 几何"));
        assert!(!matches_query(COUNT, ""));
        for (i, ctrl) in CONTROLS.iter().enumerate() {
            let slot = new_slot(i as u8).unwrap();
            assert!((slot.param_value - ctrl.value(ctrl.norm(slot.param_value))).abs() < 0.0001);
            assert!(!ctrl.label(Locale::ZhCn).is_empty());
            assert!(!ctrl.display(slot.param_value, Locale::ZhCn).is_empty());
        }
        for preset in PRESETS {
            assert!(validate(&preset.rack()));
            assert!(
                !preset.rack().iter().any(|fx| fx.kind_id == 3),
                "no surprise strobe"
            );
        }
    }

    #[test]
    fn zoom_and_trigger_are_append_only_and_no_trigger_is_written_to_old_racks() {
        assert_eq!(FRAME_ZOOM, 20);
        assert_eq!(&MOD[..5], &[Fixed, ModSource::Fft, Bpm, Lfo, Env]);
        let old: Effect = serde_json::from_str(
            r#"{"kind_id":19,"opacity":1,"value":2,"mod_source":1,"bypass":false,"expanded":true}"#,
        )
        .unwrap();
        let slot = old.decode().unwrap();
        assert_eq!(slot.mod_source, ModSource::Fft);
        assert_eq!(slot.trigger, Trigger::Off);
        assert!(serde_json::to_value(Effect::from(&slot)).unwrap().get("trigger").is_none());

        let mut zoom = new_slot(FRAME_ZOOM).unwrap();
        assert_eq!(zoom.opacity, 1.);
        assert_eq!(CONTROLS[FRAME_ZOOM as usize].display(zoom.param_value, Locale::ZhCn), "50%");
        zoom.mod_source = ModSource::Lfo;
        for trigger in [
            Trigger::Off, Trigger::Band, Trigger::Bass,
            Trigger::Mids, Trigger::Treble, Trigger::Hit,
            Trigger::Kick, Trigger::Vocal, Trigger::BassLine, Trigger::Snare, Trigger::Hats,
            Trigger::Drum, Trigger::Inst,
        ] {
            zoom.trigger = trigger;
            let mut json = serde_json::to_value(Effect::from(&zoom)).unwrap();
            let decoded: Effect = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(decoded.decode().unwrap(), zoom);
            json["trigger"] = serde_json::json!("not_an_audio_trigger");
            assert!(serde_json::from_value::<Effect>(json).is_err());
        }
    }

    #[test]
    fn performance_effects_are_bilingual_and_keep_their_wire_ids() {
        assert_eq!([LIGHT_SWEEP, DUOTONE, LENS, SCAN_LINES], [21, 22, 23, 24]);
        for (id, keywords) in [
            (LIGHT_SWEEP, "扫光 sweep"),
            (DUOTONE, "双色调 duotone"),
            (LENS, "鱼眼 lens"),
            (SCAN_LINES, "扫描线 scan"),
        ] {
            let i = usize::from(id);
            assert!(matches_query(i, keywords));
            let knob = &CONTROLS[i];
            assert_eq!((knob.value(0.), knob.reset, knob.value(1.)), (0., 2., 4.));
            for locale in [Locale::ZhCn, Locale::EnUs] {
                assert_eq!(knob.display(knob.reset, locale), "50%");
            }
            let slot = new_slot(id).unwrap();
            assert_eq!(Effect::from(&slot).decode(), Some(slot));
            assert!(PRESETS.iter().any(|p| p.rack().iter().any(|s| s.kind_id == id)));
        }
    }

    #[test]
    fn print_filters_roundtrip_with_their_modulation_and_pad_codes() {
        use crate::workspace::EffectClipKind;
        assert_eq!([SILVER_PRINT, HEAT_MAP, HALFTONE], [25, 26, 27]);
        for (id, keywords) in [
            (SILVER_PRINT, "银盐 silver"),
            (HEAT_MAP, "热谱 heat"),
            (HALFTONE, "网点 halftone"),
        ] {
            assert!(matches_query(usize::from(id), keywords));
            let pad = EffectClipKind::Rack(id);
            assert_eq!(pad.code(), Some(id + 5));
            assert_eq!(EffectClipKind::from_code(id + 5), Some(pad));
            let mut slot = new_slot(id).unwrap();
            assert_eq!(slot.param_value, 3.2);
            assert_eq!(slot.trigger, Trigger::Off);
            slot.trigger = Trigger::Drum;
            slot.sequence.enabled = true;
            slot.mod_source = ModSource::Bpm;
            let saved = serde_json::to_vec(&Effect::from(&slot)).unwrap();
            let back: Effect = serde_json::from_slice(&saved).unwrap();
            assert_eq!(back.decode(), Some(slot));
            assert!(
                PRESETS
                    .iter()
                    .any(|preset| preset.rack().iter().any(|s| s.kind_id == id))
            );
        }
        assert!(new_slot(COUNT as u8).is_none());
    }

    #[test]
    fn instrument_racks_keep_a_quiet_base_and_separate_bass_from_low() {
        assert_eq!(serde_json::to_string(&Trigger::Bass).unwrap(), r#""bass""#);
        assert_eq!(serde_json::to_string(&Trigger::BassLine).unwrap(), r#""bass_line""#);
        for instrument in [
            Trigger::Kick, Trigger::Vocal, Trigger::BassLine, Trigger::Snare, Trigger::Hats,
            Trigger::Drum, Trigger::Inst,
        ] {
            let rack = PRESETS.iter().map(Preset::rack)
                .find(|r| r.iter().any(|s| s.trigger == instrument)).unwrap();
            assert!(rack.iter().any(|s| s.trigger == Trigger::Off && s.opacity > 0.));
            assert!(rack.iter().all(|s| s.mod_source == Fixed));
        }
    }

    #[test]
    fn effect_blend_mode_has_a_stable_numeric_mapping_and_legacy_default() {
        for (id, mode) in BlendMode::ALL.into_iter().enumerate() {
            assert_eq!(mode.to_u8(), id as u8);
            assert_eq!(BlendMode::from_u8(id as u8), Some(mode));
        }
        assert_eq!(BlendMode::from_u8(BlendMode::ALL.len() as u8), None);

        let mut slot = new_slot(0).unwrap();
        assert_eq!(slot.blend_mode, BlendMode::Alpha);
        slot.blend_mode = BlendMode::LumaKey;
        let serialized = Effect::from(&slot);
        assert_eq!(serialized.blend_mode, BlendMode::LumaKey.to_u8());
        assert_eq!(serialized.decode().unwrap().blend_mode, BlendMode::LumaKey);

        let legacy = r#"{"kind_id":0,"opacity":0.8,"value":1.0,"mod_source":0,"bypass":false,"expanded":true}"#;
        let decoded: Effect = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.decode().unwrap().blend_mode, BlendMode::Alpha);
    }

    #[test]
    fn only_apply_changes_live_effects_and_a_stale_drag_cannot_escape() {
        let mut ws = StudioWorkspace::new();
        let live = ws.arena.effects_stack.clone();
        let next = PRESETS[1].rack();
        assert!(ws.audition_rack(next.clone()));
        ws.toggle_or_add_effect(17, "墨潮", "光影");
        assert_eq!(ws.edited_rack().len(), next.len() + 1);
        assert!(ws.edited_rack_mut(false).is_none());
        assert_eq!(ws.arena.effects_stack, live);
        ws.cancel_rack();
        assert!(ws.edited_rack_mut(true).is_none());
        assert!(!ws.swap_rack());
        assert!(ws.audition_rack(next.clone()));
        assert!(ws.apply_rack());
        assert_eq!(ws.arena.effects_stack, next);
        assert!(ws.swap_rack());
        assert_eq!(ws.arena.effects_stack, live);
        assert!(ws.swap_rack());
        assert_eq!(ws.arena.effects_stack, next);
    }

    #[test]
    fn freeze_blocks_rack_switches_without_consuming_the_draft_or_history() {
        let mut ws = StudioWorkspace::new();
        let live = ws.arena.effects_stack.clone();
        let next = PRESETS[1].rack();
        assert!(ws.audition_rack(next.clone()));
        ws.arena.freeze_hold = true;
        assert!(!ws.arm_rack());
        assert!(!ws.apply_rack());
        assert_eq!(ws.arena.effects_stack, live);
        assert_eq!(ws.edited_rack(), &next);
        ws.arena.freeze_hold = false;
        assert!(ws.apply_rack());
        ws.arena.freeze_hold = true;
        assert!(!ws.swap_rack());
        assert_eq!(ws.arena.effects_stack, next);
        ws.arena.freeze_hold = false;
        assert!(ws.swap_rack());
        assert_eq!(ws.arena.effects_stack, live);
    }

    #[test]
    fn comparing_live_cancels_the_edge_and_never_confirms_unseen_fx() {
        let mut ws = StudioWorkspace::new();
        let live = ws.arena.effects_stack.clone();
        let next = PRESETS[1].rack();
        assert!(!ws.compare_rack(true));
        assert!(ws.audition_rack(next.clone()) && ws.arm_rack());
        assert!(ws.compare_rack(true));
        assert!(!ws.arena.audition.next_beat);
        assert!(!ws.apply_rack() && !ws.arm_rack());
        assert!(ws.compare_rack(false));
        ws.advance_playback(2.);
        assert_eq!(ws.arena.effects_stack, live);
        assert_eq!(ws.edited_rack(), &next);
        assert!(ws.arm_rack());
        ws.arena.global_bypass = true;
        ws.advance_playback(2.);
        assert!(!ws.arena.audition.next_beat && !ws.apply_rack() && !ws.arm_rack());
        assert_eq!(ws.arena.effects_stack, live);
        ws.arena.global_bypass = false;
        assert!(ws.apply_rack());
    }

    #[test]
    fn no_queued_fx_survive_a_cover_but_the_draft_is_still_usable() {
        for cover in 0..3 {
            let mut ws = StudioWorkspace::new();
            let live = ws.arena.effects_stack.clone();
            let draft = PRESETS[1].rack();
            assert!(ws.audition_rack(draft.clone()));
            assert!(ws.arm_rack());
            match cover {
                0 => ws.arena.blackout = true,
                1 => ws.arena.freeze_hold = true,
                _ => {
                    ws.set_test_card(true);
                    assert!(!ws.arena.audition.next_beat);
                }
            }
            // Even a late reservation must not fire on this beat.
            ws.arena.audition.next_beat = true;
            ws.advance_playback(2.);
            assert!(!ws.arena.audition.next_beat);
            assert!(!ws.arm_rack());
            assert_eq!(ws.arena.effects_stack, live);
            assert_eq!(ws.edited_rack(), &draft);
            ws.arena.audition.next_beat = true;
            assert!(ws.arm_rack());
            assert!(!ws.arena.audition.next_beat);
            ws.arena.blackout = false;
            ws.arena.freeze_hold = false;
            ws.set_test_card(false);
            ws.advance_playback(2.);
            assert_eq!(ws.arena.effects_stack, live);
            assert!(ws.arm_rack());
            ws.advance_playback(2.);
            assert_eq!(ws.arena.effects_stack, draft);
        }
    }

    #[test]
    fn quantized_take_is_one_shot_and_rehearsal_cannot_leak_into_on_air() {
        let mut ws = StudioWorkspace::new();
        ws.arena.bpm = 120.;
        ws.arena.beat_phase = 0.;
        let live = ws.arena.effects_stack.clone();
        let new = PRESETS[2].rack();
        assert!(ws.audition_rack(new.clone()));
        assert!(ws.arm_rack());
        ws.advance_playback(0.45);
        assert_eq!(ws.arena.effects_stack, live);
        ws.advance_playback(0.10);
        assert_eq!(ws.arena.effects_stack, new);
        ws.advance_playback(1.5);
        assert_eq!(ws.arena.effects_stack, new);
        ws.audition_rack(PRESETS[4].rack());
        ws.arm_rack();
        ws.edited_rack_mut(true).unwrap()[0].opacity = 0.;
        ws.advance_playback(1.);
        assert!(!ws.arena.audition.next_beat);
        assert_eq!(ws.arena.effects_stack, new);
        assert!(ws.arm_rack());
        ws.enter_on_air().unwrap();
        assert!(ws.arena.audition.draft.is_none());
        assert!(!ws.audition_rack(PRESETS[3].rack()));
        assert!(!ws.apply_rack());
        assert!(!ws.swap_rack());
        assert_eq!(ws.arena.effects_stack, new);
    }

    #[test]
    fn duplicate_or_invalid_effect_is_rejected_without_dropping_an_existing_draft() {
        let mut ws = StudioWorkspace::new();
        let next = PRESETS[3].rack();
        assert!(ws.audition_rack(next.clone()));
        let mut bad = next.clone();
        bad.push(next[0].clone());
        assert!(!ws.audition_rack(bad));
        let mut bad = next.clone();
        bad[1].opacity = f32::NAN;
        assert!(!ws.audition_rack(bad));
        assert_eq!(ws.edited_rack(), &next);
        ws.arena.take_active = true;
        assert!(!ws.apply_rack());
    }
}
