//! A/B shots per part in score::PARTS order. Each column can also be
//! launched by hand. Surface, motion, light and optional fourth texture
//! are designed to read together even with no audio input.
use crate::{
    autoshow::{
        AutoFx::{self, *},
        Style,
    },
    fx::{
        ids::*,
        sequence::{Curve, Sequence},
    },
    msg::{desk, Text},
    workspace::DECK_COLUMNS,
};

// Stable .voidshow generator IDs. The headless model does not depend on
// voidcast-native. Test bars are intentionally not a source in any pack.
const RINGS: u8 = 0;
const BEAMS: u8 = 1;
const WAVE: u8 = 2;
const SCAN: u8 = 3;
const GRID: u8 = 5;
const STONE: u8 = 6;
const CHROME: u8 = 7;
const TUNNEL: u8 = 8;
const LASER: u8 = 9;
const GLASS: u8 = 10;
const SILK: u8 = 11;

#[derive(Clone, Copy)]
pub(super) struct Shot {
    pub sources: [u8; 4],
    pub beats: u8,
    pub fx: AutoFx,
}

const fn shot(sources: [u8; 4], beats: u8, fx: AutoFx) -> Shot {
    Shot { sources, beats, fx }
}

pub(super) struct Pack {
    pub title: Text,
    pub color: u8,
    pub bpm: u16,
    pub bars: [u16; 7],
    pub opacity: [f32; 4],
    pub pendulum: bool,
    // Clip FX: catalog ID, parameter, mix. Only the motion layer's
    // treatment follows the sixteen-step envelope; the grade stays still.
    pub rack: [(u8, f32, f32); 4],
    pub rhythm: Sequence,
    pub shots: [Shot; DECK_COLUMNS as usize],
    pub fade_beats: [f32; 5],
    pub wet: f32,
}

impl Style {
    pub(super) fn pack(self) -> &'static Pack {
        match self {
            Self::Techno => &TECHNO,
            Self::Edm => &EDM,
            Self::House => &HOUSE,
            Self::Trap => &TRAP,
            Self::Guofeng => &GUOFENG,
            Self::Livehouse => &LIVEHOUSE,
            Self::Corporate => &CORPORATE,
            Self::Ambient => &AMBIENT,
        }
    }
}

const fn pattern(curve: Curve, depth: u8, levels: [u8; 16]) -> Sequence {
    Sequence {
        enabled: true,
        curve,
        steps: 16,
        levels,
        depth,
    }
}

// Cold graphite, four square shutter strokes, hard corridor cuts.
const TECHNO: Pack = Pack {
    title: desk::PACK_TECHNO,
    color: 7,
    bpm: 134,
    bars: [16, 16, 16, 8, 8, 16, 8],
    opacity: [1.0, 0.61, 0.48, 0.22],
    pendulum: false,
    rack: [
        (SILVER_PRINT, 3.8, 0.91),
        (BEAT_SHUTTER, 3.0, 0.83),
        (SCAN_LINES, 2.5, 0.6),
        (CHROMA_GRADE, 0.0, 0.87),
    ],
    rhythm: pattern(
        Curve::Pulse,
        86,
        [4, 0, 0, 0, 3, 0, 0, 1, 4, 0, 0, 0, 3, 0, 2, 0],
    ),
    fade_beats: [2.0, 0.5, 0.0, 2.0, 3.0],
    wet: 0.54,
    shots: [
        shot([STONE, GRID, SCAN, WAVE], 16, Off),
        shot([GRID, STONE, LASER, RINGS], 16, Mirror),
        shot([TUNNEL, SCAN, LASER, GRID], 8, Mirror),
        shot([STONE, LASER, WAVE, SCAN], 8, Bloom),
        shot([TUNNEL, GRID, LASER, SCAN], 4, Mirror),
        shot([GRID, WAVE, BEAMS, RINGS], 4, Glitch),
        shot([STONE, GLASS, WAVE, GRID], 24, Off),
        shot([CHROME, SCAN, GRID, RINGS], 16, Mirror),
        shot([GRID, SCAN, BEAMS, WAVE], 16, Bloom),
        shot([STONE, WAVE, LASER, GRID], 24, Off),
    ],
};

// Moving spectral palette. A rising run of eighths opens into fan beams.
const EDM: Pack = Pack {
    title: desk::PACK_EDM,
    color: 6,
    bpm: 128,
    bars: [8, 16, 16, 8, 8, 16, 8],
    opacity: [1.0, 0.76, 0.68, 0.32],
    pendulum: false,
    rack: [
        (LUMA_FLOW, 3.2, 0.84),
        (FRAME_ZOOM, 1.25, 0.76),
        (STAGE_BLOOM, 1.1, 0.64),
        (COLOR_EDGES, 1.8, 0.61),
    ],
    rhythm: pattern(
        Curve::Pulse,
        91,
        [4, 0, 0, 0, 2, 0, 1, 0, 2, 0, 3, 0, 3, 0, 4, 2],
    ),
    fade_beats: [2.0, 0.75, 0.0, 3.0, 2.0],
    wet: 0.7,
    shots: [
        shot([GLASS, RINGS, BEAMS, SILK], 16, Bloom),
        shot([SILK, GLASS, LASER, SCAN], 12, Mirror),
        shot([GRID, RINGS, LASER, BEAMS], 8, Bloom),
        shot([TUNNEL, SILK, BEAMS, SCAN], 8, Kaleidoscope),
        shot([BEAMS, TUNNEL, LASER, RINGS], 4, Bloom),
        shot([TUNNEL, GLASS, BEAMS, SILK], 4, Kaleidoscope),
        shot([GLASS, SILK, SCAN, STONE], 24, Off),
        shot([CHROME, RINGS, BEAMS, GLASS], 16, Bloom),
        shot([SILK, BEAMS, LASER, WAVE], 12, Mirror),
        shot([GLASS, RINGS, SILK, BEAMS], 24, Bloom),
    ],
};

// Warm satin and a syncopated lens. The two terraces trade the lead.
const HOUSE: Pack = Pack {
    title: desk::PACK_HOUSE,
    color: 3,
    bpm: 122,
    bars: [16, 8, 16, 16, 8, 16, 16],
    opacity: [1.0, 0.66, 0.41, 0.21],
    pendulum: true,
    rack: [
        (DUOTONE, 3.5, 0.79),
        (LENS, 2.1, 0.74),
        (HUE_ROTATE, 0.43, 0.65),
        (LIGHT_SWEEP, 1.5, 0.53),
    ],
    rhythm: pattern(
        Curve::Glide,
        74,
        [0, 1, 4, 2, 0, 1, 3, 1, 0, 1, 4, 2, 0, 0, 3, 2],
    ),
    fade_beats: [3.0, 1.5, 0.75, 4.0, 3.0],
    wet: 0.42,
    shots: [
        shot([SILK, CHROME, GLASS, SCAN], 16, Bloom),
        shot([GLASS, SILK, BEAMS, RINGS], 16, Off),
        shot([CHROME, RINGS, SILK, GLASS], 12, Mirror),
        shot([SILK, GRID, BEAMS, WAVE], 8, Bloom),
        shot([CHROME, SILK, LASER, RINGS], 8, Mirror),
        shot([SILK, RINGS, BEAMS, GLASS], 8, Kaleidoscope),
        shot([GLASS, CHROME, RINGS, WAVE], 24, Off),
        shot([SILK, GLASS, BEAMS, SCAN], 16, Bloom),
        shot([CHROME, GRID, SILK, WAVE], 16, Mirror),
        shot([GLASS, SILK, RINGS, BEAMS], 24, Off),
    ],
};

// Printed thermal contours, half-time displacement, short end-of-bar fill.
const TRAP: Pack = Pack {
    title: desk::PACK_TRAP,
    color: 4,
    bpm: 144,
    bars: [8, 8, 16, 8, 8, 16, 8],
    opacity: [1.0, 0.68, 0.48, 0.26],
    pendulum: false,
    rack: [
        (HEAT_MAP, 3.6, 0.83),
        (GLITCH_TEAR, 2.4, 0.76),
        (HALFTONE, 3.6, 0.82),
        (RGB_SHIFT, 2.65, 0.72),
    ],
    rhythm: pattern(
        Curve::Hold,
        90,
        [4, 2, 0, 0, 0, 0, 2, 0, 4, 0, 0, 0, 0, 3, 0, 2],
    ),
    fade_beats: [1.0, 0.5, 0.0, 2.0, 1.5],
    wet: 0.48,
    shots: [
        shot([CHROME, WAVE, RINGS, GRID], 24, Off),
        shot([STONE, SCAN, WAVE, LASER], 16, Mirror),
        shot([GRID, WAVE, SCAN, BEAMS], 12, Glitch),
        shot([CHROME, RINGS, LASER, WAVE], 8, Bloom),
        shot([STONE, WAVE, LASER, SCAN], 8, Glitch),
        shot([TUNNEL, SCAN, RINGS, WAVE], 8, Mirror),
        shot([CHROME, SILK, WAVE, GLASS], 24, Off),
        shot([GRID, RINGS, WAVE, SCAN], 16, Bloom),
        shot([STONE, RINGS, SCAN, GRID], 16, Mirror),
        shot([CHROME, WAVE, BEAMS, GLASS], 24, Off),
    ],
};

// Paper, ink and cinnabar. The ribbon's stroke blooms into a folded fan.
const GUOFENG: Pack = Pack {
    title: desk::PACK_GUOFENG,
    color: 5,
    bpm: 104,
    bars: [8, 8, 16, 8, 8, 16, 8],
    opacity: [1.0, 0.66, 0.34, 0.19],
    pendulum: true,
    rack: [
        (INK_TIDE, 4.0, 1.0),
        (INK_TIDE, 3.8, 0.95),
        (SILVER_PRINT, 3.5, 0.82),
        (VIGNETTE, 0.76, 0.5),
    ],
    rhythm: pattern(
        Curve::Glide,
        65,
        [4, 4, 3, 2, 1, 0, 1, 3, 4, 3, 2, 1, 0, 1, 1, 2],
    ),
    fade_beats: [4.0, 2.0, 1.0, 4.0, 4.0],
    wet: 0.46,
    shots: [
        shot([CHROME, GLASS, SILK, BEAMS], 24, Off),
        shot([GLASS, SILK, RINGS, CHROME], 16, Bloom),
        shot([SILK, GLASS, BEAMS, RINGS], 16, Mirror),
        shot([CHROME, SILK, GLASS, SCAN], 8, Bloom),
        shot([SILK, RINGS, BEAMS, GLASS], 8, Kaleidoscope),
        shot([GLASS, SILK, LASER, RINGS], 8, Mirror),
        shot([STONE, GLASS, SILK, RINGS], 24, Off),
        shot([CHROME, BEAMS, GLASS, SILK], 24, Bloom),
        shot([SILK, CHROME, RINGS, BEAMS], 16, Mirror),
        shot([GLASS, CHROME, SILK, RINGS], 32, Off),
    ],
};

// Broad analogue curtains, restrained backbeat and a warm encore.
const LIVEHOUSE: Pack = Pack {
    title: desk::PACK_LIVEHOUSE,
    color: 4,
    bpm: 112,
    bars: [8, 16, 8, 8, 16, 16, 8],
    opacity: [1.0, 0.64, 0.55, 0.25],
    pendulum: false,
    rack: [
        (DUOTONE, 3.8, 0.68),
        (LIGHT_SWEEP, 3.1, 0.8),
        (SILVER_PRINT, 3.1, 0.8),
        (HALFTONE, 2.8, 0.65),
    ],
    rhythm: pattern(
        Curve::Pulse,
        74,
        [1, 0, 0, 0, 4, 0, 0, 0, 2, 0, 0, 1, 4, 0, 1, 0],
    ),
    fade_beats: [2.0, 1.0, 0.5, 3.0, 2.0],
    wet: 0.39,
    shots: [
        shot([GRID, BEAMS, GLASS, STONE], 16, Off),
        shot([BEAMS, GRID, SILK, WAVE], 16, Bloom),
        shot([STONE, WAVE, BEAMS, RINGS], 12, Bloom),
        shot([GRID, BEAMS, LASER, WAVE], 8, Mirror),
        shot([BEAMS, RINGS, LASER, GRID], 8, Bloom),
        shot([STONE, BEAMS, SILK, SCAN], 8, Mirror),
        shot([SILK, GLASS, WAVE, BEAMS], 24, Off),
        shot([STONE, SILK, GLASS, GRID], 16, Bloom),
        shot([GRID, SILK, BEAMS, GLASS], 16, Mirror),
        shot([BEAMS, GLASS, WAVE, SILK], 24, Bloom),
    ],
};

// A graphic reveal framed with a measured, repeating light sweep.
const CORPORATE: Pack = Pack {
    title: desk::PACK_CORPORATE,
    color: 1,
    bpm: 96,
    bars: [8, 8, 8, 16, 8, 8, 8],
    opacity: [0.95, 0.46, 0.31, 0.14],
    pendulum: true,
    rack: [
        (CHROMA_GRADE, 0.48, 0.67),
        (LIGHT_SWEEP, 2.0, 0.53),
        (COLOR_EDGES, 1.0, 0.37),
        (VIGNETTE, 0.91, 0.5),
    ],
    rhythm: pattern(
        Curve::Glide,
        53,
        [0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 3, 2, 2, 1, 0],
    ),
    fade_beats: [4.0, 2.0, 1.5, 3.0, 4.0],
    wet: 0.28,
    shots: [
        shot([GRID, GLASS, SILK, BEAMS], 24, Off),
        shot([SILK, GRID, GLASS, STONE], 16, Bloom),
        shot([STONE, GLASS, GRID, SILK], 16, Mirror),
        shot([GRID, SILK, BEAMS, GLASS], 12, Bloom),
        shot([STONE, BEAMS, GLASS, GRID], 8, Bloom),
        shot([SILK, GLASS, GRID, BEAMS], 12, Mirror),
        shot([GLASS, GRID, SILK, CHROME], 24, Off),
        shot([CHROME, SILK, GLASS, GRID], 24, Bloom),
        shot([STONE, GRID, GLASS, BEAMS], 16, Bloom),
        shot([GRID, SILK, GLASS, CHROME], 32, Off),
    ],
};

// Sparse, low-contrast background for presenters. No hard cuts or glitch.
const AMBIENT: Pack = Pack {
    title: desk::PACK_AMBIENT,
    color: 0,
    bpm: 76,
    bars: [16, 16, 16, 16, 16, 16, 16],
    opacity: [0.8, 0.38, 0.19, 0.11],
    pendulum: true,
    rack: [
        (HUE_ROTATE, 0.48, 0.59),
        (LENS, 1.5, 0.37),
        (VIGNETTE, 0.78, 0.69),
        (CHROMA_GRADE, 0.63, 0.5),
    ],
    rhythm: pattern(
        Curve::Glide,
        42,
        [2, 2, 3, 3, 4, 4, 4, 3, 3, 2, 2, 1, 1, 1, 1, 2],
    ),
    fade_beats: [5.0, 4.0, 3.0, 5.0, 5.0],
    wet: 0.2,
    shots: [
        shot([GLASS, CHROME, SILK, BEAMS], 32, Off),
        shot([CHROME, GLASS, BEAMS, SILK], 32, Bloom),
        shot([SILK, GLASS, CHROME, GRID], 24, Off),
        shot([CHROME, SILK, GLASS, BEAMS], 24, Bloom),
        shot([GLASS, SILK, BEAMS, CHROME], 16, Bloom),
        shot([SILK, CHROME, GLASS, GRID], 16, Off),
        shot([CHROME, GLASS, SILK, GRID], 32, Off),
        shot([GLASS, CHROME, BEAMS, SILK], 32, Bloom),
        shot([SILK, GLASS, BEAMS, CHROME], 24, Bloom),
        shot([GLASS, SILK, CHROME, BEAMS], 32, Off),
    ],
};
