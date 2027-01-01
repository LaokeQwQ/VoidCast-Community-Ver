//! Build the same immutable, bounded effect program for the GPU and fallback.
//! A pass may begin with a spatial lookup and then fuse any run of local
//! operations. Never reorder effects or estimate a pixel blend from a knob.
use super::{BlendModeGpu, CrossfaderBusGpu, FxChainInput, StageCompositeParams};
use std::ops::Range;

pub const RACK_CAPACITY: usize = FxKind::ToneMap as usize;
// A legacy direct-control strip only emits the original 21 operations.
// Four clip + layer pairs and the authored + momentary master racks share one uniform.
const STRIP_CAPACITY: usize = 21;
const PER_LAYER: usize = 2 * RACK_CAPACITY + STRIP_CAPACITY;
const MASTER: usize = 2 * RACK_CAPACITY + STRIP_CAPACITY + 1; // includes the tone map
pub(super) const MAX_OPS: usize = 4 * PER_LAYER + MASTER;
// gpu.rs packs the two endpoints of every half-open pass into a u32.
const _: () = assert!(MAX_OPS <= u16::MAX as usize);
// Keep the packed header and all rack slots within a 16 KiB uniform binding.
const _: () = assert!(super::UNIFORM_BUFFER_SIZE <= 16 * 1024);

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FxKind {
    Chroma = 0,
    Shift,
    Vignette,
    Strobe,
    Bloom,
    Kaleido,
    Mirror,
    Tear,
    Refraction,
    Flow,
    Edge,
    Radial,
    Pixelate,
    Posterize,
    Hue,
    Negative,
    Blinds,
    Ink,
    Tile,
    Twist,
    Zoom,
    LightSweep,
    Duotone,
    Lens,
    ScanLines,
    SilverPrint,
    HeatMap,
    Halftone,
    /// Internal display conversion, not an editable effect.
    ToneMap,
}

impl FxKind {
    fn spatial(self) -> bool {
        use FxKind::*;
        matches!(
            self,
            Shift
                | Kaleido
                | Mirror
                | Tear
                | Refraction
                | Edge
                | Radial
                | Pixelate
                | Tile
                | Twist
                | Zoom
                | Lens
        )
    }
    fn display(self) -> bool {
        use FxKind::*;
        matches!(
            self,
            Posterize
                | Hue
                | Negative
                | Blinds
                | Ink
                | Duotone
                | ScanLines
                | SilverPrint
                | HeatMap
                | Halftone
        )
    }
}

/// A single operation in physical units. Opacity is applied exactly once to
/// the dry/wet pixel pair. It is not a substitute for radius, hue or tempo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxOp {
    pub kind: FxKind,
    pub value: f32,
    pub mix: f32,
    pub blend: BlendModeGpu,
}
const EMPTY: FxOp = FxOp {
    kind: FxKind::Chroma,
    value: 1.,
    mix: 0.,
    blend: BlendModeGpu::Alpha,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxRack {
    ops: [FxOp; RACK_CAPACITY],
    len: u8,
}
impl Default for FxRack {
    fn default() -> Self {
        Self {
            ops: [EMPTY; RACK_CAPACITY],
            len: 0,
        }
    }
}
impl FxRack {
    pub fn as_slice(&self) -> &[FxOp] {
        &self.ops[..usize::from(self.len)]
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether this rack can change with elapsed time or beat phase alone.
    /// Keep this exhaustive alongside ordered_fx.wgsl and the CPU evaluator:
    /// a new animated operation must never be mistaken for a static frame.
    pub fn uses_clock(&self) -> bool {
        use FxKind::*;
        self.as_slice().iter().any(|op| match op.kind {
            Strobe | Tear | Refraction | Flow | Edge | Blinds | Ink | Twist | LightSweep
            | ScanLines | HeatMap => true,
            Chroma | Shift | Vignette | Bloom | Kaleido | Mirror | Radial | Pixelate
            | Posterize | Hue | Negative | Tile | Zoom | Duotone | Lens | SilverPrint
            | Halftone | ToneMap => false,
        })
    }

    /// Convert the stable on-disk Studio id and knob value to shader units.
    /// Modulation changes mix instead of bending phase or rounding through
    /// different segment counts as the operator moves the fader.
    pub fn push(
        &mut self,
        id: u8,
        value: f32,
        opacity: f32,
        modulation: f32,
        blend: BlendModeGpu,
    ) -> bool {
        use FxKind::*;
        if !value.is_finite() || !opacity.is_finite() || !modulation.is_finite() || opacity <= 0. {
            return false;
        }
        let value = value.clamp(0., 4.);
        let amount = (1. + 2. * modulation).max(0.);
        let mut mix = opacity.clamp(0., 1.);
        let (kind, v) = match id {
            0 => (Chroma, (value + modulation).clamp(0., 4.)),
            1 => (Shift, (value * amount).min(16.)),
            2 => (Vignette, (value + modulation).clamp(0.15, 1.5)),
            3 => {
                mix *= amount;
                (Strobe, value.round().clamp(1., 4.))
            }
            4 => (Bloom, (value * amount).min(4.)),
            5 => {
                mix *= amount;
                (Kaleido, 6. + ((value - 1.).max(0.) * 2.).round())
            }
            6 => (Mirror, (value * amount).min(4.)),
            7 => (Tear, (value * amount * 0.25).min(1.)),
            8 => (Refraction, (value * amount * 0.25).min(1.)),
            9 => (Flow, (value * amount * 0.25).min(1.)),
            10 => (Edge, (value * amount * 0.25).min(1.)),
            11 => (Radial, (value * amount * 3.).min(12.)),
            12 => (Pixelate, (value * amount * 16.).min(64.)),
            13 => {
                mix *= amount;
                (Posterize, value * 0.25)
            }
            14 => {
                mix *= amount;
                (Hue, (value * 0.25).fract())
            }
            15 => (Negative, (value * amount * 0.25).min(1.)),
            16 => (Blinds, (value * amount * 0.25).min(1.)),
            17 => (Ink, (value * amount * 0.25).min(1.)),
            18 => (Tile, (value * amount * 0.25).min(1.)),
            19 => (Twist, (value * amount * 0.25).min(1.)),
            // Extra magnification above 1x. At rest skip the pass entirely.
            20 => (Zoom, (value * amount * 0.25).min(1.)),
            21 => (LightSweep, (value * amount * 0.25).min(1.)),
            22 => (Duotone, (value * amount * 0.25).min(1.)),
            23 => (Lens, (value * amount * 0.25).min(1.)),
            24 => (ScanLines, (value * amount * 0.25).min(1.)),
            25 => (SilverPrint, (value * amount * 0.25).min(1.)),
            26 => (HeatMap, (value * amount * 0.25).min(1.)),
            27 => (Halftone, (value * amount * 0.25).min(1.)),
            _ => return false,
        };
        let Some(slot) = self.ops.get_mut(usize::from(self.len)) else {
            return false;
        };
        if mix <= 0. || (v == 0. && kind != Chroma) {
            return false;
        }
        *slot = FxOp {
            kind,
            value: v,
            mix: mix.clamp(0., 1.),
            blend,
        };
        self.len += 1;
        true
    }
}

pub(super) struct Plan {
    pub ops: [FxOp; MAX_OPS],
    pub sources: [Range<usize>; 4],
    pub master: Range<usize>,
    pub len: usize,
}
impl Plan {
    pub fn new(params: &StageCompositeParams) -> Self {
        let mut plan = Self {
            ops: [EMPTY; MAX_OPS],
            sources: Default::default(),
            master: 0..0,
            len: 0,
        };
        if params.global_bypass || params.blackout || params.master_opacity <= 0. {
            return plan;
        }
        for (i, layer) in params.layers.iter().enumerate() {
            if !layer.active
                || layer.bypassed
                || layer.opacity <= 0.
                || (layer.bus == CrossfaderBusGpu::BusA && params.crossfader >= 1.)
                || (layer.bus == CrossfaderBusGpu::BusB && params.crossfader <= 0.)
            {
                continue;
            }
            let start = plan.len;
            for &op in layer
                .clip_fx
                .as_slice()
                .iter()
                .chain(layer.fx.rack.as_slice())
            {
                plan.add(op);
            }
            plan.strip(&layer.fx);
            plan.print(&layer.fx);
            plan.sources[i] = start..plan.len;
        }

        let start = plan.len;
        plan.strip(&params.fx);
        // Tone-map once at the first display operation. Preserve the explicit
        // rack order on both sides of that boundary (e.g. invert then hue).
        let mut mapped = false;
        for &op in params
            .fx
            .rack
            .as_slice()
            .iter()
            .chain(params.fx.performance.as_slice())
        {
            if !mapped && op.kind.display() {
                plan.aces();
                mapped = true;
            }
            plan.add(op);
        }
        if !mapped {
            plan.aces()
        }
        plan.print(&params.fx);
        if plan.len == start + 1 {
            // With no post effects the main stage pass already maps to BGRA.
            plan.len = start;
        } else {
            plan.master = start..plan.len;
        }
        plan
    }

    fn add(&mut self, op: FxOp) {
        self.ops[self.len] = op;
        self.len += 1;
    }
    fn aces(&mut self) {
        self.add(FxOp {
            kind: FxKind::ToneMap,
            value: 1.,
            mix: 1.,
            blend: BlendModeGpu::Alpha,
        });
    }
    fn control(&mut self, kind: FxKind, value: f32, mix: f32) {
        if value.is_finite()
            && mix.is_finite()
            && mix > 0.
            && (value != 0. || kind == FxKind::Chroma)
        {
            self.add(FxOp {
                kind,
                value,
                mix: mix.min(1.),
                blend: BlendModeGpu::Alpha,
            })
        }
    }
    // Existing knob, flash pad and direct renderer controls compile to the
    // very same operations as inspector racks. No duplicate shader path.
    fn strip(&mut self, f: &FxChainInput) {
        use FxKind::*;
        if f.kaleidoscope_segments >= 2. {
            self.control(
                Kaleido,
                f.kaleidoscope_segments.min(64.),
                f.kaleidoscope_mix,
            )
        }
        if f.mirror_x {
            self.control(Mirror, f.mirror_mix.clamp(0., 1.), 1.)
        }
        self.control(Refraction, f.beat_refraction.clamp(0., 1.), 1.);
        self.control(Tear, f.glitch_tear.clamp(0., 1.), 1.);
        self.control(Tile, f.prism_tile.clamp(0., 1.), 1.);
        self.control(Twist, f.orbit_twist.clamp(0., 1.), 1.);
        self.control(Pixelate, f.pixelate_px.clamp(0., 64.), 1.);
        if f.rgb_shift_enabled {
            self.control(Shift, f.rgb_shift_px.clamp(0., 32.), 1.)
        }
        self.control(Zoom, f.punch_zoom.clamp(0., 1.), 1.);
        self.control(Radial, f.radial_shift_px.clamp(0., 32.), 1.);
        self.control(Edge, f.edge_glow.clamp(0., 1.), 1.);
        self.control(Flow, f.color_flow.clamp(0., 1.), 1.);
        self.control(Bloom, f.bloom_intensity.clamp(0., 2.5), 1.);
        if f.chroma_enabled && f.chroma_sat != 1. {
            self.control(Chroma, f.chroma_sat.clamp(0., 4.), 1.)
        }
        if f.vignette_enabled {
            self.control(Vignette, f.vignette_radius.clamp(0.1, 2.), f.vignette_mix)
        }
        if f.strobe_enabled {
            let rate = f.strobe_rate.clamp(1., 16.);
            self.control(
                Strobe,
                if f.strobe_beat_sync { rate } else { -rate },
                f.strobe_mix,
            )
        }
    }
    fn print(&mut self, f: &FxChainInput) {
        use FxKind::*;
        self.control(Hue, f.hue_turns.rem_euclid(1.), f.hue_mix);
        self.control(Posterize, f.posterize.clamp(0., 1.), f.posterize_mix);
        self.control(Negative, f.invert_mix.clamp(0., 1.), 1.);
        self.control(Ink, f.ink_tide.clamp(0., 1.), 1.);
        self.control(Blinds, f.beat_blinds.clamp(0., 1.), 1.);
    }
    /// Only a neighbourhood operation needs the previous pass as a texture.
    pub fn passes(&self, mut range: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        std::iter::from_fn(move || {
            let start = range.next()?;
            while range.start < range.end && !self.ops[range.start].kind.spatial() {
                range.start += 1
            }
            Some(start..range.start)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_dependency_distinguishes_animated_and_static_racks() {
        let mut rack = FxRack::default();
        assert!(!rack.uses_clock());
        for id in [1, 4, 5, 11, 12, 14, 20, 23, 25, 27] {
            assert!(rack.push(id, 1., 1., 0., BlendModeGpu::Alpha));
        }
        assert!(!rack.uses_clock());
        for id in [3, 7, 8, 9, 10, 16, 17, 19, 21, 24, 26] {
            let mut mixed = rack;
            assert!(mixed.push(id, 1., 1., 0., BlendModeGpu::Alpha));
            assert!(mixed.uses_clock(), "animated rack operation {id}");
        }
    }

    #[test]
    fn live_zoom_uses_no_rack_slot_and_disappears_when_released() {
        let mut s = StageCompositeParams::default();
        for _ in 0..RACK_CAPACITY {
            assert!(s.fx.rack.push(0, 0.9, 1., 0., BlendModeGpu::Alpha));
        }
        let dry = Plan::new(&s);
        s.fx.punch_zoom = 1.4;
        s.fx.radial_shift_px = 28.;
        let wet = Plan::new(&s);
        assert_eq!(wet.len, dry.len + 2);
        assert_eq!(wet.ops[0].kind, FxKind::Zoom);
        assert_eq!(wet.ops[0].value, 1.);
        assert_eq!(wet.ops[0].mix, 1.);
        assert_eq!(wet.ops[1].kind, FxKind::Radial);
        assert_eq!(&wet.ops[2..wet.len], &dry.ops[..dry.len]);
        s.fx.radial_shift_px = 0.;
        for depth in [0., -0.3, f32::NAN] {
            s.fx.punch_zoom = depth;
            assert_eq!(Plan::new(&s).ops, dry.ops);
        }
    }

    #[test]
    fn performance_is_master_only_and_shares_the_display_boundary() {
        use FxKind::*;
        let mut s = StageCompositeParams::default();
        assert!(
            s.fx.performance
                .push(Lens as u8, 2., 0.6, 0., BlendModeGpu::Add)
        );
        s.layers[0].active = true;
        s.layers[0].fx.performance = s.fx.performance;
        let live = Plan::new(&s);
        assert!(live.sources[0].is_empty());
        assert_eq!(live.master, 0..2);
        assert_eq!(live.ops[0], s.fx.performance.as_slice()[0]);
        assert_eq!(live.ops[1].kind, ToneMap);
        assert!(
            s.fx.rack
                .push(Negative as u8, 2., 1., 0., BlendModeGpu::Alpha)
        );
        assert!(
            s.fx.performance
                .push(Duotone as u8, 1., 1., 0., BlendModeGpu::Alpha)
        );
        let mixed = Plan::new(&s);
        assert_eq!(mixed.master, 0..4);
        assert_eq!(mixed.ops[0].kind, ToneMap);
        assert_eq!(mixed.ops[1], s.fx.rack.as_slice()[0]);
        assert_eq!(&mixed.ops[2..4], s.fx.performance.as_slice());
        s.fx.performance = FxRack::default();
        let released = Plan::new(&s);
        assert_eq!(released.master, 0..2);
        assert_eq!(&released.ops[..2], &mixed.ops[..2]);
    }

    #[test]
    fn performance_respects_bypass_blackout_and_master_opacity() {
        let mut s = StageCompositeParams::default();
        assert!(s.fx.performance.push(15, 4., 1., 0., BlendModeGpu::Alpha));
        assert_eq!(Plan::new(&s).len, 2);
        s.global_bypass = true;
        assert_eq!(Plan::new(&s).len, 0);
        s.global_bypass = false;
        s.blackout = true;
        assert_eq!(Plan::new(&s).len, 0);
        s.blackout = false;
        s.master_opacity = 0.;
        assert_eq!(Plan::new(&s).len, 0);
    }

    #[test]
    fn all_strip_controls_and_full_racks_fit_the_shader_buffer() {
        let mut fx = FxChainInput {
            chroma_enabled: true,
            chroma_sat: 0.5,
            rgb_shift_enabled: true,
            rgb_shift_px: 1.,
            vignette_enabled: true,
            strobe_enabled: true,
            kaleidoscope_segments: 6.,
            mirror_x: true,
            bloom_intensity: 1.,
            glitch_tear: 1.,
            beat_refraction: 1.,
            color_flow: 1.,
            edge_glow: 1.,
            punch_zoom: 1.,
            radial_shift_px: 1.,
            pixelate_px: 12.,
            posterize: 1.,
            hue_turns: 0.5,
            invert_mix: 1.,
            beat_blinds: 1.,
            ink_tide: 1.,
            prism_tile: 1.,
            orbit_twist: 1.,
            ..Default::default()
        };
        for _ in 0..RACK_CAPACITY {
            assert!(fx.rack.push(0, 0.9, 1., 0., BlendModeGpu::Alpha));
        }
        for id in 0..RACK_CAPACITY as u8 {
            assert!(fx.performance.push(id, 2., 1., 0., BlendModeGpu::Alpha));
        }
        assert!(!fx.performance.push(0, 1., 1., 0., BlendModeGpu::Alpha));
        let mut s = StageCompositeParams {
            fx,
            ..Default::default()
        };
        for layer in &mut s.layers {
            layer.active = true;
            layer.clip_fx = fx.rack;
            layer.fx = fx;
        }
        let plan = Plan::new(&s);
        assert_eq!(plan.len, MAX_OPS);
        assert_eq!(plan.master.len(), MASTER);
        assert!(plan.sources.iter().all(|r| r.len() == PER_LAYER));
        let bound = format!("ops: array<vec4<f32>, {MAX_OPS}>");
        assert!(crate::renderer::STAGE_COMPOSITOR_WGSL.contains(&bound));
        let packed =
            crate::renderer::pack_uniforms(&s, &Default::default(), [None; 4], 64, 36, &plan);
        let tail = &packed[packed.len() - 16..];
        assert_eq!(&tail[..4], &(FxKind::Blinds as u8 as f32).to_le_bytes());
    }

    #[test]
    fn live_accents_fuse_around_the_lens_and_skip_zero_depth() {
        let mut scene = StageCompositeParams::default();
        let rack = &mut scene.fx.rack;
        for kind in [
            FxKind::LightSweep,
            FxKind::Lens,
            FxKind::Duotone,
            FxKind::ScanLines,
        ] {
            assert!(!rack.push(kind as u8, 0., 1., 1., BlendModeGpu::Add));
            assert!(rack.push(kind as u8, 2., 1., 0., BlendModeGpu::Alpha));
            let op = rack.as_slice().last().unwrap();
            assert_eq!(op.kind, kind);
            assert_eq!(op.value, 0.5);
        }
        // The lens samples the previous surface, the three local effects
        // and the tone map need no additional HDR surfaces.
        let plan = Plan::new(&scene);
        assert_eq!(plan.ops[2].kind, FxKind::ToneMap);
        assert_eq!(
            plan.passes(plan.master.clone()).collect::<Vec<_>>(),
            [0..1, 1..5]
        );
    }
}
