//! A GPUI drag survives a repaint. Never let a new inspector inherit a
//! gesture that began on the previous selection, even for the same control.
use super::*;
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Surface {
    layout: Layout,
    properties: bool,
    live_layer: Option<u16>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    surface: Surface,
    project: u64,
    deck: usize,
    focused_layer: usize,
    pad: (u16, u16),
    role: TrackRole,
    media: u64,
    generation: u64,
    active: bool,
    taking: bool,
}

impl Owner {
    fn capture(ws: &StudioWorkspace, surface: Option<Surface>) -> Option<Self> {
        let surface = surface?;
        let a = &ws.arena;
        if ws.mode != StudioMode::Authoring || a.edit_pad.is_some() || a.show_midi_map {
            return None;
        }
        let pad = a.selected_clip?;
        let slot = ws.clip_matrix.slot(pad.0, pad.1)?;
        if !slot.has_media
            || slot.manual_only()
            || slot.offline_path.is_some()
            || slot.effect_clip.is_some()
        {
            return None;
        }
        Some(Self {
            surface,
            project: a.project_generation,
            deck: a.active_deck,
            focused_layer: a.selected_layer,
            pad,
            role: ws.track_role(pad.0)?,
            media: slot.transport.media_epoch,
            generation: slot.transport.generation,
            active: slot.active,
            taking: a.take_active,
        })
    }
}

#[derive(Default)]
pub(in crate::gpui_app) struct Gestures {
    owner: Cell<Option<Owner>>,
    serial: Cell<u64>,
}

impl Gestures {
    fn sync(&self, ws: &StudioWorkspace, surface: Option<Surface>) -> u64 {
        let next = Owner::capture(ws, surface);
        // An intervening deselection also invalidates the old gesture, even
        // if the operator immediately returns to the exact same slot.
        if self.owner.replace(next) != next {
            self.serial.set(self.serial.get().wrapping_add(1));
        }
        self.serial.get()
    }

    fn apply(
        &self,
        ws: &mut StudioWorkspace,
        surface: Option<Surface>,
        serial: u64,
        edit: impl FnOnce(&mut StudioWorkspace),
    ) -> bool {
        // Also check at dispatch: a MIDI event can arrive after paint but
        // before the next pointer sample. Never suppress the MIDI launch.
        if self.sync(ws, surface) != serial || self.owner.get().is_none() {
            return false;
        }
        edit(ws);
        // A scrub advances the decoder generation itself. Adopt only this
        // synchronous edit; external seeks/retriggers still invalidate us.
        self.owner.set(Owner::capture(ws, surface));
        true
    }
}

impl VoidCastStudioView {
    fn clip_surface(&self) -> Option<Surface> {
        (self.desk_active
            && self.inspector_editable()
            && !self.editing_phrases()
            && self.track_rename_index.is_none())
        .then_some(Surface {
            layout: self.prefs.layout,
            properties: self.pad_properties.is_some(),
            live_layer: self.gpu.live_input_layer(),
        })
    }

    pub(in crate::gpui_app) fn sync_clip_gestures(&self) {
        self.clip_gestures
            .sync(&self.workspace, self.clip_surface());
    }
}

#[derive(Clone)]
pub(super) struct Controls {
    view: Entity<VoidCastStudioView>,
    pub(super) serial: u64,
}

impl Controls {
    pub(super) fn new(desk: &VoidCastStudioView, cx: &Context<VoidCastStudioView>) -> Self {
        Self {
            view: cx.entity().clone(),
            serial: desk
                .clip_gestures
                .sync(&desk.workspace, desk.clip_surface()),
        }
    }

    fn update(&self, window: &Window, cx: &mut App, edit: impl FnOnce(&mut StudioWorkspace)) {
        self.view.update(cx, |view, cx| {
            let surface = if window.is_window_active() {
                view.clip_surface()
            } else {
                None
            };
            if view
                .clip_gestures
                .apply(&mut view.workspace, surface, self.serial, edit)
            {
                cx.notify();
            }
        })
    }

    pub(super) fn change(
        &self,
        edit: fn(&mut StudioWorkspace, f32),
    ) -> impl Fn(f32, &mut Window, &mut App) + 'static {
        let controls = self.clone();
        move |value, window, cx| {
            if value.is_finite() {
                controls.update(window, cx, |ws| edit(ws, value));
            }
        }
    }

    pub(super) fn reset(
        &self,
        edit: fn(&mut StudioWorkspace),
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let controls = self.clone();
        move |window, cx| controls.update(window, cx, edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESK: Option<Surface> = Some(Surface {
        layout: Layout::Studio,
        properties: false,
        live_layer: None,
    });

    #[test]
    fn midi_launch_between_paint_and_pointer_sample_cannot_retarget_the_drag() {
        let mut ws = StudioWorkspace::new();
        let guard = Gestures::default();
        ws.select_clip_for_preview(0, 0).unwrap();
        let a = guard.sync(&ws, DESK);
        assert!(guard.apply(&mut ws, DESK, a, |ws| ws.arena.clip_opacity = 0.75));
        ws.trigger_clip_live(0, 1).unwrap();
        let before = ws.arena.clip_opacity;
        assert!(!guard.apply(&mut ws, DESK, a, |ws| ws.arena.clip_opacity = 0.));
        assert_eq!(ws.arena.clip_opacity, before);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
        assert_eq!(ws.clip_transport((0, 0)).unwrap().opacity, 0.75);
        let b = guard.sync(&ws, DESK);
        ws.trigger_clip_live(0, 1).unwrap();
        assert!(!guard.apply(&mut ws, DESK, b, |_| panic!("retrigger")));
    }

    #[test]
    fn every_pointer_seek_renews_only_its_own_generation() {
        let mut ws = StudioWorkspace::new();
        let guard = Gestures::default();
        ws.select_clip_for_preview(0, 0).unwrap();
        let marker = guard.sync(&ws, DESK);
        for pos in [0.12, 0.23, 0.54, 0.97] {
            assert!(guard.apply(&mut ws, DESK, marker, |ws| ws.seek_selected_clip(pos)));
            assert_eq!(ws.arena.clip_playhead, pos);
            assert_eq!(guard.sync(&ws, DESK), marker);
        }
        ws.seek_selected_clip(0.4);
        assert!(!guard.apply(&mut ws, DESK, marker, |_| panic!("external seek")));
        let cue = guard.sync(&ws, DESK);
        ws.start_take_transition();
        ws.advance_playback(10.);
        assert!(ws.running_slot(0).is_some());
        assert!(!guard.apply(&mut ws, DESK, cue, |_| panic!("promoted")));
    }

    #[test]
    fn returning_from_another_deck_layer_or_surface_does_not_resume_the_drag() {
        let mut ws = StudioWorkspace::new();
        let guard = Gestures::default();
        ws.select_clip_for_preview(0, 0).unwrap();
        let old = guard.sync(&ws, DESK);
        ws.select_deck(1);
        guard.sync(&ws, DESK);
        ws.select_deck(0);
        ws.select_clip_for_preview(0, 0).unwrap();
        assert!(!guard.apply(&mut ws, DESK, old, |_| panic!("deck")));
        let old = guard.sync(&ws, DESK);
        ws.arena.selected_layer = 1;
        guard.sync(&ws, DESK);
        ws.arena.selected_layer = 0;
        assert!(!guard.apply(&mut ws, DESK, old, |_| panic!("focus")));
        let old = guard.sync(&ws, DESK);
        guard.sync(&ws, None);
        assert!(!guard.apply(&mut ws, DESK, old, |_| panic!("dismissed")));
        let old = guard.sync(&ws, DESK);
        ws.arena.project_generation += 1;
        assert!(!guard.apply(&mut ws, DESK, old, |_| panic!("project")));
        let old = guard.sync(&ws, DESK);
        ws.assign_slot_shader(0, 0, 1, "Other").unwrap();
        assert!(!guard.apply(&mut ws, DESK, old, |_| panic!("replacement")));
        let old = guard.sync(&ws, DESK);
        let panel = DESK.map(|s| Surface {
            properties: true,
            ..s
        });
        assert!(!guard.apply(&mut ws, panel, old, |_| panic!("properties")));
    }
}
