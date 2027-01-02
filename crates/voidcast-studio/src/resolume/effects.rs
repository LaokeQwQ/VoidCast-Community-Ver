//! Map only recognised visual effects in a clip, layer or composition's own
//! VideoTrack. Never interpret names inside sources, plugins, MIDI or audio.
use super::*;
use crate::fx::{
    self, ids,
    sequence::{Curve, Sequence},
};
use crate::workspace::ArenaEffectSlot;

#[derive(Debug, Default)]
pub struct FxChain {
    pub mapped: Vec<(String, ArenaEffectSlot)>,
    pub skipped: usize,
    pub examples: Vec<String>,
}

fn own_params<'a, 'b>(node: Node<'a, 'b>) -> impl Iterator<Item = Node<'a, 'b>> {
    node.children()
        .filter(|n| n.has_tag_name("Params") && n.attribute("name").unwrap_or("Params") == "Params")
        .flat_map(|n| n.children())
        .filter(Node::is_element)
}

fn number(raw: &str) -> Option<f32> {
    raw.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn unit(raw: &str) -> Option<f32> {
    number(raw).filter(|v| (0.0..=1.).contains(v))
}

fn animated(n: Node<'_, '_>) -> bool {
    n.children().any(|child| {
        let name = child.tag_name().name();
        name.starts_with("PhaseSource")
            && name != "PhaseSourceStatic"
            && !name.starts_with("PhaseSourceTransport")
    })
}

pub(super) fn animation_count(comp: Node<'_, '_>) -> usize {
    comp.descendants()
        .filter(|n| n.tag_name().name().starts_with("Param") && animated(*n))
        .count()
}

// Resample a normalized, monotone envelope to the native one-bar wet lane.
// No free-running, dashboard, FFT, arbitrary script or transport clocks are
// inferred. The original timeline speed, loop direction and easing do not
// survive: this is deliberately reported as a musical approximation.
fn envelope(opacity: Node<'_, '_>) -> Option<Sequence> {
    let phase = opacity
        .children()
        .find(|n| n.tag_name().name().starts_with("PhaseSource"))?;
    if !matches!(
        phase.tag_name().name(),
        "PhaseSourceTimeline" | "PhaseSourceBPM" | "PhaseSourceBpm" | "PhaseSourceBeat"
    ) {
        return None;
    }
    let behaviour = tag(opacity, "BehaviourDouble")?;
    let modifier = tag(behaviour, "Modifier")?;
    let container = tag(tag(modifier, "ModifierEnvelope")?, "points")?;
    let mut points = Vec::<(f32, f32)>::new();
    for point in container.children().filter(Node::is_element) {
        if !point.has_tag_name("point") || points.len() >= 128 {
            return None;
        }
        let x = unit(point.attribute("x")?)?;
        let y = unit(point.attribute("y")?)?;
        if points.last().is_some_and(|p| p.0 >= x) {
            return None;
        }
        points.push((x, y));
    }
    if points.first()?.0 != 0. || points.last()?.0 != 1. {
        return None;
    }
    let mut levels = [0u8; 16];
    for (i, level) in levels.iter_mut().enumerate() {
        let t = i as f32 / 16.;
        let segment = points.windows(2).find(|pair| pair[1].0 >= t)?;
        let (a, v) = segment[0];
        let (b, w) = segment[1];
        *level = ((v + (w - v) * (t - a) / (b - a)).clamp(0., 1.) * 4.).round() as u8;
    }
    Some(Sequence {
        enabled: true,
        levels,
        curve: Curve::Glide,
        steps: 16,
        depth: 100,
    })
}

fn slot(n: Node<'_, '_>, name: &str, wrapper: Node<'_, '_>) -> Option<ArenaEffectSlot> {
    // Source controls have different units; never feed unbounded XML values
    // straight into a live renderer. Missing controls use the catalog default.
    let (id, key) = match name {
        "ShiftRGB" | "RGBShift" => (ids::RGB_SHIFT, "Distance"),
        "HueRotate" => (ids::HUE_ROTATE, "Hue Rotate"),
        "Invert" | "InvertRGB" => (ids::INVERT, "Amount"),
        "Mirror" | "MirrorQuad" | "MirrorX" => (ids::MIRROR_X, "Amount"),
        "Pixelate" | "Pixelator" | "Pixelation" => (ids::PIXELATE, "Size"),
        "Posterize" => (ids::POSTERIZE, "Amount"),
        "Kaleidoscope" | "PolarKaleido" | "Kaleido" => (ids::HEX_KALEIDO, "Parts"),
        "Bloom" | "Glow" => (ids::STAGE_BLOOM, "Amount"),
        "Vignette" => (ids::VIGNETTE, "Amount"),
        "ScanLines" | "Scanlines" => (ids::SCAN_LINES, "Amount"),
        "TwitchEffect" | "Glitch" => (ids::GLITCH_TEAR, "Global Twitch"),
        "WaveWarp" => (ids::BEAT_REFRACTION, "Height"),
        "Halftone" => (ids::HALFTONE, "Amount"),
        "Twirl" | "Twist" => (ids::ORBIT_TWIST, "Amount"),
        _ => return None,
    };
    let mut result = fx::new_slot(id)?;
    result.expanded = false;
    if let Some(raw) = param(n, key) {
        let value = number(raw)?;
        let scaled = match id {
            ids::HEX_KALEIDO => ((value - 6.) / 6.).clamp(0., 1.),
            ids::HUE_ROTATE if value.abs() > 1. => value.rem_euclid(360.) / 360.,
            ids::HUE_ROTATE if value < 0. => 1. + value,
            _ => value.abs(),
        };
        result.param_value = fx::CONTROLS[usize::from(id)].value(scaled);
    }
    result.bypassed = [wrapper, n].into_iter().any(|p| {
        ["Bypass", "Bypassed", "Disabled"]
            .iter()
            .any(|key| matches!(param(p, key), Some("1" | "true")))
            || matches!(p.attribute("bypassed"), Some("1" | "true"))
            || matches!(
                p.attribute("enabled").or_else(|| param(p, "Enabled")),
                Some("0" | "false")
            )
    });
    result.opacity = 1.;
    if let Some(opacity) = own_params(wrapper)
        .chain(own_params(n))
        .find(|p| p.attribute("name") == Some("Opacity"))
    {
        result.opacity = unit(opacity.attribute("value")?)?;
        if let Some(sequence) = envelope(opacity) {
            result.sequence = sequence;
            result.opacity = 1.;
        }
    }
    if let Some(mixer) = tag(wrapper, "ChoosableMixer").and_then(|m| tag(m, "RenderPass")) {
        result.blend_mode = match mixer
            .attribute("type")
            .or_else(|| mixer.attribute("name"))?
        {
            "Alpha" => BlendMode::Alpha,
            "Add" => BlendMode::Add,
            "50 Add" => BlendMode::FiftyAdd,
            "Screen" => BlendMode::Screen,
            "Multiply" => BlendMode::Multiply,
            "Luma Key" | "LumaKey" => BlendMode::LumaKey,
            _ => return None,
        };
    }
    Some(result)
}

impl FxChain {
    pub(super) fn read(owner: Node<'_, '_>) -> Self {
        let mut out = Self::default();
        if let Some(track) = tag(owner, "VideoTrack") {
            for pass in track.children().filter(|n| n.has_tag_name("RenderPass")) {
                if pass.attribute("type") == Some("RenderPassChain") {
                    for child in pass.children().filter(|n| n.has_tag_name("RenderPass")) {
                        out.inspect(child);
                    }
                } else {
                    out.inspect(pass);
                }
            }
        }
        out
    }
    fn inspect(&mut self, wrapper: Node<'_, '_>) {
        let n = if wrapper.attribute("type") == Some("DryWetEffect") {
            let Some(n) = tag(wrapper, "RenderPass") else {
                return;
            };
            n
        } else {
            wrapper
        };
        if n.attribute("baseType") != Some("Effect")
            || n.attribute("type") == Some("TransformEffect")
        {
            return;
        }
        let name = n.attribute("type").unwrap_or_default();
        if let Some(effect) = slot(n, name, wrapper).filter(|effect| {
            !self
                .mapped
                .iter()
                .any(|(_, prev)| prev.kind_id == effect.kind_id)
        }) {
            self.mapped.push((label(name), effect));
        } else {
            self.skipped += 1;
            if self.examples.len() < 4 {
                self.examples.push(label(name));
            }
        }
    }
}

impl Page<'_> {
    // Fold higher scopes onto imported pads only, conservatively keeping the
    // most local of repeated kinds. Existing global and layer racks belong to
    // the host show, not to this import.
    pub(super) fn mapped_fx<'a>(
        &'a self,
        row: u16,
        clip: &'a Clip,
    ) -> Vec<(&'a str, &'a ArenaEffectSlot)> {
        if !self.selection.apply_fx {
            return vec![];
        }
        let mut used = [false; fx::COUNT];
        std::iter::once(&clip.fx)
            .chain(self.project.layers.get(&row).map(|l| &l.fx))
            .chain(std::iter::once(&self.project.fx))
            .flat_map(|chain| chain.mapped.iter())
            .filter(|(_, slot)| !std::mem::replace(&mut used[slot.kind_id as usize], true))
            .map(|(name, slot)| (name.as_str(), slot))
            .collect()
    }
}
