//! Editing transactions are local to one AutoShow. No workspace mutations,
//! no shared undo queue and no replay of external controller actions.
use super::{
    catalog::Catalog,
    plan::{Composer, Render},
    *,
};
use std::{collections::VecDeque, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edit {
    Lock(usize, bool),
    LockLayer(usize, usize, bool),
    Regenerate(usize),
    RegenerateLayer(usize, usize),
    Rate(usize, u16),
    Strength(usize, f32),
    Kind(usize, SectionKind),
    Style(Style),
    /// Section, cue, physical lane index 0..4, absolute column 0..60.
    Assign(usize, usize, usize, u16),
    Fx(usize, usize, AutoFx),
    Transition(usize, usize, Transition),
    Intensity(usize, usize, f32),
    Opacity(usize, usize, usize, f32),
    MoveCue(usize, usize, u32),
}

// Avoid copying the last N waveforms into every Preview workspace clone.
// Each entry is a leaf snapshot with empty past and future queues.
const HISTORY_LIMIT: usize = 16;
#[derive(Debug, Clone, Default)]
pub(super) struct History {
    past: VecDeque<Arc<AutoShow>>,
    future: Vec<Arc<AutoShow>>,
}

impl Section {
    fn check_layer(&self, index: usize) -> Result<(), String> {
        if *self.layer_locks.get(index).ok_or(BAD_EDIT)? {
            return Err(LOCKED.into());
        }
        Ok(())
    }

    fn cue_mut(&mut self, index: usize) -> Result<&mut Cue, String> {
        self.cues.get_mut(index).ok_or_else(|| BAD_EDIT.into())
    }

    fn set_strength(&mut self, ws: &StudioWorkspace, value: f32) -> Result<(), String> {
        if !unit(value) {
            return Err(BAD_EDIT.into());
        }
        let delta = value - self.strength;
        let order = ws.layer_indices();
        for cue in &mut self.cues {
            if cue.fx != AutoFx::Off {
                cue.intensity = (cue.intensity + delta * 0.8).clamp(0., 1.);
            }
            // Keep the foundation and intentionally silent layers unchanged.
            let mut visible = order
                .into_iter()
                .map(usize::from)
                .filter(|&i| cue.columns[i].is_some() && cue.opacity[i] > 0.);
            let base = visible.next();
            for i in 0..4 {
                if Some(i) != base
                    && !self.layer_locks[i]
                    && cue.columns[i].is_some()
                    && cue.opacity[i] > 0.
                {
                    cue.opacity[i] = (cue.opacity[i] + delta * 0.55).clamp(0.02, 1.);
                }
            }
        }
        self.strength = value;
        Ok(())
    }

    fn move_cue(&mut self, index: usize, ms: u32) -> Result<(), String> {
        if self.layer_locks.contains(&true) {
            return Err(LOCKED.into());
        }
        if index == 0
            || index >= self.cues.len()
            || self.cues[index - 1].at_ms >= ms
            || ms
                >= self
                    .cues
                    .get(index + 1)
                    .map_or(self.segment.end_ms, |c| c.at_ms)
        {
            return Err(BAD_TIME.into());
        }
        self.cues[index].at_ms = ms;
        Ok(())
    }
}

impl AutoShow {
    pub fn can_undo(&self) -> bool {
        !self.history.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.history.future.is_empty()
    }

    fn install(&mut self, mut next: Self) -> Arc<Self> {
        next.history = std::mem::take(&mut self.history);
        next.revision = next_revision();
        Arc::new(std::mem::replace(self, next))
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.history.past.pop_back() else {
            return false;
        };
        let current = self.install(Arc::unwrap_or_clone(previous));
        self.history.future.push(current);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.history.future.pop() else {
            return false;
        };
        let current = self.install(Arc::unwrap_or_clone(next));
        self.history.past.push_back(current);
        true
    }

    /// Explicit whole-song replacement, including locked sections. Ordinary
    /// edits below never replace a locked segment. Only project data is
    /// restored by Undo; the playhead and live devices are not part of it.
    pub fn replace(&mut self, next: Self) -> Result<(), String> {
        next.validate()?;
        if self == &next {
            return Ok(());
        }
        next.check_size()?;
        let previous = self.install(next);
        self.history.future.clear();
        self.history.past.push_back(previous);
        if self.history.past.len() > HISTORY_LIMIT {
            self.history.past.pop_front();
        }
        Ok(())
    }

    pub fn edit(&mut self, ws: &StudioWorkspace, edit: Edit) -> Result<(), String> {
        self.edit_with(ws, edit, &Preferences::default())
    }

    pub fn edit_with(
        &mut self,
        ws: &StudioWorkspace,
        edit: Edit,
        prefs: &Preferences,
    ) -> Result<(), String> {
        self.validate_columns(ws.stage_columns())?;
        let mut next = self.snapshot();
        next.apply(ws, edit, prefs)?;
        // Keep the original revision, redo branch and timeline on any error.
        self.replace(next)
    }

    fn editable(&mut self, i: usize) -> Result<&mut Section, String> {
        let s = self.sections.get_mut(i).ok_or(BAD_EDIT)?;
        if s.locked {
            return Err(LOCKED.into());
        }
        Ok(s)
    }

    fn apply(
        &mut self,
        ws: &StudioWorkspace,
        edit: Edit,
        prefs: &Preferences,
    ) -> Result<(), String> {
        match edit {
            Edit::Lock(i, value) => self.sections.get_mut(i).ok_or(BAD_EDIT)?.locked = value,
            Edit::LockLayer(i, lane, value) => {
                *self
                    .editable(i)?
                    .layer_locks
                    .get_mut(lane)
                    .ok_or(BAD_EDIT)? = value;
            }
            Edit::Strength(i, value) => self.editable(i)?.set_strength(ws, value)?,
            Edit::MoveCue(i, c, ms) => self.editable(i)?.move_cue(c, ms)?,
            Edit::Opacity(i, c, lane, value) => {
                let s = self.editable(i)?;
                s.check_layer(lane)?;
                if !unit(value) {
                    return Err(BAD_EDIT.into());
                }
                let cue = s.cue_mut(c)?;
                if cue.columns[lane].is_none() {
                    return Err(EMPTY_LAYER.into());
                }
                cue.opacity[lane] = value;
            }
            Edit::Assign(i, c, lane, column) => {
                let s = self.editable(i)?;
                s.check_layer(lane)?;
                let layer = STAGE_LAYERS[lane];
                if prefs.excluded(layer, column) || !is_visual(ws, layer, column) {
                    return Err(MISSING.into());
                }
                let cue = s.cue_mut(c)?;
                if cue.columns[lane].is_none() {
                    cue.opacity[lane] = 0.6;
                }
                cue.columns[lane] = Some(column);
            }
            Edit::Intensity(i, c, value) => {
                if !unit(value) {
                    return Err(BAD_EDIT.into());
                }
                let cue = self.editable(i)?.cue_mut(c)?;
                if value > 0. && cue.fx == AutoFx::Off {
                    cue.fx = AutoFx::Bloom;
                }
                cue.intensity = value;
            }
            Edit::Fx(i, c, fx) => {
                let s = self.editable(i)?;
                let strength = s.strength;
                let cue = s.cue_mut(c)?;
                cue.fx = fx;
                if fx == AutoFx::Off {
                    cue.intensity = 0.;
                } else if cue.intensity == 0. {
                    cue.intensity = strength.max(0.2);
                }
            }
            Edit::Transition(i, c, transition) => {
                let bpm = self.song.bpm;
                let s = self.editable(i)?;
                let end = s
                    .cues
                    .get(c.saturating_add(1))
                    .map_or(s.segment.end_ms, |next| next.at_ms);
                let cue = s.cue_mut(c)?;
                cue.transition = transition;
                cue.fade_ms = match transition {
                    Transition::Cut => 0,
                    Transition::Fade => plan::fade_duration(bpm, end - cue.at_ms),
                };
            }
            Edit::Rate(i, rate) => {
                if !(1..=128).contains(&rate) {
                    return Err(BAD_EDIT.into());
                }
                let s = self.editable(i)?;
                if s.beats_per_cue == rate {
                    return Ok(());
                }
                s.beats_per_cue = rate;
                self.rerender(ws, prefs, i, Render::Rate)?;
            }
            Edit::RegenerateLayer(i, lane) => {
                self.editable(i)?.check_layer(lane)?;
                self.rerender(ws, prefs, i, Render::Layer(lane))?;
            }
            Edit::Regenerate(i) => {
                self.editable(i)?;
                self.rerender(ws, prefs, i, Render::Regenerate)?;
            }
            Edit::Kind(i, kind) => {
                let style = self.style;
                let s = self.editable(i)?;
                if s.segment.kind == kind {
                    return Ok(());
                }
                s.segment.kind = kind;
                s.beats_per_cue = style.rate(s.segment);
                self.song.segments[i].kind = kind;
                self.rerender(ws, prefs, i, Render::Regenerate)?;
            }
            Edit::Style(style) => {
                if self.sections.iter().all(|s| s.locked) {
                    return Err(LOCKED.into());
                }
                let scope = prefs.columns.as_ref().or(self.columns.as_ref()).cloned();
                let catalog = Catalog::new(ws, prefs, &scope, style, self.song.bpm)?;
                self.variation = self.variation.wrapping_add(1);
                let composer = Composer {
                    song: &self.song,
                    catalog: &catalog,
                    style,
                    variation: self.variation,
                };
                for s in self.sections.iter_mut().filter(|s| !s.locked) {
                    if s.beats_per_cue == self.style.rate(s.segment) {
                        s.beats_per_cue = style.rate(s.segment);
                    }
                    if s.strength == self.style.strength(s.segment) {
                        s.strength = style.strength(s.segment);
                    }
                    composer.render(s, Render::Regenerate)?;
                }
                self.style = style;
                self.columns = scope;
            }
        }
        Ok(())
    }

    fn rerender(
        &mut self,
        ws: &StudioWorkspace,
        prefs: &Preferences,
        i: usize,
        mode: Render,
    ) -> Result<(), String> {
        let scope = prefs.columns.as_ref().or(self.columns.as_ref()).cloned();
        let catalog = Catalog::new(ws, prefs, &scope, self.style, self.song.bpm)?;
        if mode != Render::Rate {
            self.variation = self.variation.wrapping_add(1);
        }
        let composer = Composer {
            song: &self.song,
            catalog: &catalog,
            style: self.style,
            variation: self.variation,
        };
        composer.render(&mut self.sections[i], mode)
    }
}
