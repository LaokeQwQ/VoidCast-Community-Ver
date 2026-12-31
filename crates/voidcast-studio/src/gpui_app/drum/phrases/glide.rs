//! A two-axis performance instrument. A gesture belongs to exactly one
//! surface and pad pair. Moving the mouse can never *start* a gesture.
use super::super::phrase_presets::{level, voice};
use super::*;
use gpui::{Bounds, MouseButton, Pixels};
use std::{cell::Cell, collections::VecDeque, rc::Rc};
mod pad;
mod surface;

type Pair = [usize; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bus {
    Monitor,
    Program,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    bus: Bus,
    project: u64,
    pads: Pair,
    patch: [(Option<u8>, DrumPadConfig); 2],
}
impl Target {
    fn new(bus: Bus, project: u64, pads: Pair, drum: &DrumState) -> Option<Self> {
        if pads[0] == pads[1]
            || pads
                .iter()
                .any(|&id| id >= DRUM_PADS.len() || voice(drum, id).is_none())
        {
            return None;
        }
        Some(Self {
            bus,
            project,
            pads,
            patch: pads.map(|i| (drum.effect(i), drum.config(i))),
        })
    }
}

struct Touch {
    target: Target,
    xy: (f32, f32),
    pressure: [u8; 2],
    soft: bool,
}

pub(super) struct Glide {
    pads: Pair,
    touch: Option<Touch>,
    trail: VecDeque<(Instant, (f32, f32))>,
    live_open: bool,
    live_side: Option<usize>,
}
impl Default for Glide {
    fn default() -> Self {
        Self {
            pads: [0, 6],
            touch: None,
            trail: VecDeque::new(),
            live_open: false,
            live_side: None,
        }
    }
}

fn location(b: Bounds<Pixels>, pos: gpui::Point<Pixels>) -> Option<(f32, f32)> {
    let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
    if width < 32. || height < 24. || !width.is_finite() || !height.is_finite() {
        return None;
    }
    let x = f32::from(pos.x - b.left()) / width;
    let y = 1. - f32::from(pos.y - b.top()) / height;
    ((0.0..=1.).contains(&x) && (0.0..=1.).contains(&y)).then_some((x, y))
}

// Linear sum, not two full-strength effects in the centre. A short
// landing zone at each edge makes it possible to play one voice alone.
fn pressure((x, y): (f32, f32), soft: bool) -> [u8; 2] {
    if !x.is_finite() || !y.is_finite() {
        return [0; 2];
    }
    let pan = ((x - 0.045) / 0.91).clamp(0., 1.);
    let full = (y * 1.055).clamp(0., 1.);
    let total = (full * if soft { 64. } else { 127. }).round() as u8;
    let right = (pan * f32::from(total)).round() as u8;
    [total - right, right]
}

const MAX_POINTS: usize = 32;
const TRAIL_SEC: f32 = 0.32;
impl Glide {
    fn push(&mut self, xy: (f32, f32), now: Instant) {
        if let Some((t, last)) = self.trail.back_mut() {
            if now.saturating_duration_since(*t).as_millis() < 8 {
                *last = xy;
                return;
            }
        }
        if self.trail.len() == MAX_POINTS {
            self.trail.pop_front();
        }
        self.trail.push_back((now, xy));
    }
    fn trace(&self, now: Instant) -> Vec<(f32, f32, f32)> {
        if self
            .trail
            .back()
            .is_none_or(|(t, _)| now.saturating_duration_since(*t).as_secs_f32() >= TRAIL_SEC)
        {
            return Vec::new();
        }
        self.trail
            .iter()
            .filter_map(|&(t, (x, y))| {
                let alpha = 1. - now.saturating_duration_since(t).as_secs_f32() / TRAIL_SEC;
                (alpha > 0.).then_some((x, y, alpha))
            })
            .collect()
    }
}

impl VoidCastStudioView {
    fn glide_bus(&self) -> Option<Bus> {
        if self.editing_phrases() && self.phrases.page == Page::Glide {
            Some(Bus::Monitor)
        } else if self.phrase_strip_open() && self.phrases.glide.live_open {
            Some(Bus::Program)
        } else {
            None
        }
    }
    fn glide_target(&self) -> Option<Target> {
        let bus = self.glide_bus()?;
        if !self.desk_active
            || self.stage_disconnected
            || self.command_surface.is_some()
            || self.phrases.project != self.workspace.arena.project_generation
            || !self.drums_enabled()
            || self.on_air_hold.armed()
            || self.domo.expanded
            || !self.phrase_surface_allowed()
            || self.picture_warning().is_some()
            || (bus == Bus::Monitor && !self.may_try_phrase())
        {
            return None;
        }
        Target::new(
            bus,
            self.phrases.project,
            self.phrases.glide.pads,
            &self.workspace.arena.drum,
        )
    }

    /// Only release pads in the original bus. A private gesture must not
    /// send even a single pointer event into the performance transport.
    pub(in crate::gpui_app::drum) fn release_glide(&mut self) -> bool {
        let Some(touch) = self.phrases.glide.touch.take() else {
            return false;
        };
        let t = touch.target;
        if t.project == self.workspace.arena.project_generation {
            for (pad, value) in t.pads.into_iter().zip(touch.pressure) {
                if value == 0 {
                    continue;
                }
                match t.bus {
                    Bus::Monitor => self.phrases.practice.release(Hand::Pointer, pad),
                    Bus::Program => {
                        self.workspace.arena.drum.glide_pressure(pad, 0);
                    }
                }
            }
        }
        true
    }
    pub(super) fn reset_glide_surface(&mut self) {
        self.release_glide();
        self.phrases.glide.trail.clear();
        self.phrases.glide.live_open = false;
        self.phrases.glide.live_side = None;
    }
    pub(super) fn guard_glide(&mut self) {
        if let Some(touch) = &self.phrases.glide.touch {
            if self.glide_target() != Some(touch.target) || !self.phrases.owns_focus {
                self.release_glide();
            }
        }
    }
    pub(super) fn cancel_glide_choice(&mut self) -> bool {
        self.phrases.glide.live_side.take().is_some()
    }
    pub(super) fn glide_choosing(&self) -> bool {
        self.glide_is_live() && self.phrases.glide.live_side.is_some()
    }
    pub(super) fn glide_is_live(&self) -> bool {
        self.phrase_strip_open() && self.phrases.glide.live_open
    }

    fn move_glide(
        &mut self,
        target: Target,
        xy: (f32, f32),
        first: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !w.is_window_active() || self.glide_target() != Some(target) {
            if self.release_glide() {
                cx.notify();
            }
            return;
        }
        if let Some(soft) = first {
            self.release_glide();
            self.release_mouse_pad();
            self.focus_handle.focus(w);
            self.phrases.glide.trail.clear();
            self.cancel_glide_choice();
            self.phrases.glide.touch = Some(Touch {
                target,
                xy,
                pressure: [0; 2],
                soft,
            });
        }
        let Some(touch) = self.phrases.glide.touch.as_mut() else {
            return;
        };
        if touch.target != target {
            self.release_glide();
            return;
        }
        let next = pressure(xy, touch.soft);
        let velocities =
            std::array::from_fn(|i| level(&self.workspace.arena.drum, target.pads[i], next[i]));
        let old = touch.pressure;
        touch.xy = xy;
        touch.pressure = velocities;
        let now = Instant::now();
        self.phrases.glide.push(xy, now);
        if old != velocities {
            let mut ok = true;
            match target.bus {
                Bus::Monitor => {
                    ok = self.preview_glide(target.pads, old, velocities);
                }
                Bus::Program => {
                    for i in 0..2 {
                        if old[i] != velocities[i] {
                            ok &= self
                                .workspace
                                .arena
                                .drum
                                .glide_pressure(target.pads[i], velocities[i]);
                            if ok && old[i] == 0 {
                                self.register_pad_hit(target.pads[i]);
                            }
                        }
                    }
                }
            }
            if !ok {
                self.release_glide();
            } else if first.is_some() {
                self.domo.strike();
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glide_targets_reject_strobe_silent_and_duplicate_routes() {
        let mut drum = DrumState::default();
        let target = |d: &DrumState, pads| Target::new(Bus::Program, 9, pads, d);
        assert!(target(&drum, [0, 0]).is_none());
        assert!(target(&drum, [0, 8]).is_none());
        assert_ne!(
            target(&drum, [0, 6]),
            Target::new(Bus::Monitor, 9, [0, 6], &drum)
        );
        for effect in [3, 15, 16] {
            assert!(drum.set_effect(6, Some(effect)));
            assert_eq!(target(&drum, [0, 6]), None);
        }
        assert!(drum.set_effect(6, None));
        let mut config = drum.config(6);
        config.strength = 0;
        drum.set_config(6, config);
        assert!(target(&drum, [0, 6]).is_none());
    }
    #[test]
    fn glide_x_is_a_blend_not_a_gain_boost_and_shift_caps_the_whole_take() {
        for y in 0..=100 {
            let y = y as f32 / 100.;
            for soft in [true, false] {
                let [left, right] = pressure((0., y), soft);
                assert_eq!(right, 0);
                assert!(left <= if soft { 64 } else { 127 });
                for x in 0..=100 {
                    let [a, b] = pressure((x as f32 / 100., y), soft);
                    assert_eq!(a + b, left);
                }
                assert_eq!(pressure((0.99, y), soft), [0, left]);
            }
        }
        assert_eq!(pressure((0.5, f32::NAN), false), [0; 2]);
        assert_eq!(pressure((1., 0.), false), [0; 2]);
        assert_eq!(pressure((0., 1.), false), [127, 0]);
    }
    #[test]
    fn glide_geometry_releases_outside_and_trail_expires() {
        let rect = Bounds::new(point(px(20.), px(60.)), size(px(500.), px(180.)));
        assert_eq!(location(rect, point(px(270.), px(195.))), Some((0.5, 0.25)));
        assert_eq!(location(rect, point(px(270.), px(241.))), None);
        assert_eq!(location(rect, point(px(f32::NAN), px(90.))), None);
        let t = Instant::now();
        let mut pad = Glide::default();
        for n in 0..8000 {
            pad.push((0.6, 0.5), t + std::time::Duration::from_millis(n));
        }
        assert_eq!(pad.trail.len(), MAX_POINTS);
        assert_eq!(
            pad.trace(t + std::time::Duration::from_secs(8)).len(),
            MAX_POINTS
        );
        assert!(pad.trace(t + std::time::Duration::from_secs(9)).is_empty());
    }
}
