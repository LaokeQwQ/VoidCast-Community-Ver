//! A one-bar automation lane. The exported rack stores this pattern only,
//! never playhead time, device selection, or a running performance session.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Pulse,
    Hold,
    Glide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sequence {
    pub enabled: bool,
    /// Four groups of four sixteenths; values are quarters of peak.
    pub levels: [u8; 16],
    pub curve: Curve,
    /// Sample on quarters, eighths, or sixteenths. No hidden steps are lost.
    pub steps: u8,
    /// A depth of 50 keeps the effect at half strength during rests.
    pub depth: u8,
}

impl Default for Sequence {
    fn default() -> Self {
        Self {
            enabled: false,
            levels: GRIDS[0],
            curve: Curve::Pulse,
            steps: 4,
            depth: 100,
        }
    }
}

pub const GRIDS: [[u8;16];5] = [
    [4,0,0,0, 3,0,0,0, 4,0,0,0, 3,0,0,0],
    [0,0,4,0, 0,0,3,0, 0,0,4,0, 0,0,3,0],
    [4,0,0,3, 0,0,3,0, 4,0,0,3, 0,0,3,0],
    [0,0,1,0, 1,0,1,0, 2,0,3,0, 3,0,4,0],
    [1,0,0,0, 2,0,0,0, 4,0,0,0, 2,0,0,0],
];

impl Sequence {
    pub fn valid(self) -> bool {
        self.depth <= 100 && matches!(self.steps,4|8|16) && self.levels.iter().all(|&n| n <= 4)
    }

    pub(super) fn unchanged(&self) -> bool { *self == Self::default() }

    /// Use the calibrated clock, never a rendered frame count. Dropping a
    /// frame cannot replay a missed beat. Both ends of the bar are legal.
    pub fn position(self, bar:f32) -> (usize,f32) {
        if !bar.is_finite() || !matches!(self.steps,4|8|16) {
            return (0,0.);
        }
        let pos = bar.rem_euclid(4.) * (f32::from(self.steps)*0.25);
        let stride = 16 / usize::from(self.steps);
        (pos as usize * stride % 16, pos.fract())
    }

    pub fn sample(self, bar:f32) -> f32 {
        if !self.enabled || !bar.is_finite() || !self.valid() {
            return 1.;
        }
        let (i,t) = self.position(bar);
        let level = f32::from(self.levels[i]) * 0.25;
        let ease = |t:f32| t*t*(3.-2.*t);
        let wet = match self.curve {
            Curve::Hold => level,
            Curve::Pulse => level * (1. - ease(((t - 0.13)/0.87).clamp(0.,1.))),
            Curve::Glide => {
                let next = (i + 16 / self.steps as usize) % 16;
                level + (f32::from(self.levels[next]) * 0.25 - level) * ease(t)
            }
        };
        (1. - (1. - wet) * (f32::from(self.depth) * 0.01)).clamp(0.,1.)
    }

    pub fn preset(i:usize) -> Option<Self> {
        let levels = *GRIDS.get(i)?;
        Some(Self {
            enabled:true,
            levels,
            curve: if i>=3 {Curve::Glide} else {Curve::Pulse},
            steps: [4,8,16,8,4][i],
            depth: if i==4 {70}else{100},
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_legacy_racks_pass_through_without_a_clock() {
        let old=Sequence::default();
        assert!(old.unchanged());
        for pos in [0.,-0.01,2.,4.,98.,f32::NAN] { assert_eq!(old.sample(pos),1.); }
        let bad = Sequence {steps:0,enabled:true,..old};
        assert!(!bad.valid());
        assert_eq!(bad.sample(0.),1.);
        for i in 0..GRIDS.len() {
            let active=Sequence::preset(i).unwrap();
            assert!(active.valid());
            assert_eq!(active.sample(0.),active.sample(4.));
            for n in -800..800 {
                let v=active.sample(n as f32 / 100.);
                assert!((0.0..=1.).contains(&v));
            }
        }
        assert!(Sequence::preset(GRIDS.len()).is_none());
    }

    #[test]
    fn offbeat_glide_and_depth_are_bar_locked_and_reversible() {
        let off=Sequence::preset(1).unwrap();
        assert_eq!(off.sample(0.),0.);
        assert_eq!(off.sample(0.5),1.);
        assert_eq!(off.sample(4.5),1.);
        assert_eq!(off.position(-0.4).0,14);
        let half=Sequence{depth:50,curve:Curve::Hold,..off};
        assert_eq!(half.sample(0.),0.5);
        assert_eq!(half.sample(0.85),1.);
        let flow=Sequence::preset(4).unwrap();
        assert!((flow.sample(3.9999)-flow.sample(0.)).abs()<0.0001);
        assert!(flow.sample(1.)<flow.sample(1.5));
        let mut saved=super::super::new_slot(20).unwrap();
        saved.sequence=off;
        let json=serde_json::to_string(&super::super::Effect::from(&saved)).unwrap();
        let restored:super::super::Effect=serde_json::from_str(&json).unwrap();
        assert_eq!(restored.decode().unwrap().sequence,off);
        let mut bad=restored;
        bad.sequence.levels[15]=5;
        assert!(bad.decode().is_none());
    }
}
