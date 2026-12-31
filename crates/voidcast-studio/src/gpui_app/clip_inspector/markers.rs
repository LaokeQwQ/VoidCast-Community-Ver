//! Right-clicking a marker never seeks or deletes it. Capture the frame the
//! operator picked, not the later frame when the menu item is clicked.
use super::*;
use gpui_component::menu::PopupMenu;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Marker {
    pad: pad_actions::Origin,
    generation: u64,
    in_use: bool,
    properties: bool,
    role: TrackRole,
    duration: f32,
    range: (f32, f32),
    index: usize,
    saved: Option<f32>,
}

#[derive(Clone, Copy)]
enum Command {
    Jump,
    Mark(f32),
    Clear,
}

impl Marker {
    pub(super) fn selected(ws: &StudioWorkspace, index: usize, properties: bool) -> Option<Self> {
        let a = &ws.arena;
        let (l, c) = a.selected_clip?;
        let slot = ws.clip_matrix.slot(l, c)?;
        let pad = (l, c, a.project_generation, slot.transport.media_epoch);
        ws.pad_address(Some(pad)).ok()?;
        if a.edit_pad.is_some()
            || !a.sec_clip_transport
            || !slot.has_media
            || slot.manual_only()
            || slot.effect_clip.is_some()
            || slot.offline_path.is_some()
            || !ws.slot_role_compatible(l, c)
            || !a.clip_duration_sec.is_finite()
            || a.clip_duration_sec <= 0.
        {
            return None;
        }
        Some(Self {
            pad,
            generation: slot.transport.generation,
            in_use: slot.active,
            properties,
            role: ws.track_role(l)?,
            duration: a.clip_duration_sec,
            range: a.clip_range(),
            index,
            saved: *a.clip_cues.get(index)?,
        })
    }

    fn available(self, desk: &VoidCastStudioView) -> bool {
        let (l, c, ..) = self.pad;
        if !desk.inspector_editable()
            || Self::selected(&desk.workspace, self.index, desk.pad_properties.is_some())
                != Some(self)
        {
            return false;
        }
        let Some(slot) = desk.workspace.clip_matrix.slot(l, c) else {
            return false;
        };
        // A newly selected file can still show the generator's four-second
        // fallback or metadata from the previous assignment at this address.
        if slot.media_path.is_none() {
            return slot.shader_kind.is_some();
        }
        desk.gpu.media_retry_error((l, c)).is_none()
            && desk
                .gpu
                .media_info(slot)
                .is_some_and(|m| m.is_animated && m.duration_sec == self.duration)
    }

    fn contains(self, value: f32) -> bool {
        (self.range.0..=self.range.1).contains(&value)
    }

    fn apply(self, ws: &mut StudioWorkspace, command: Command, outputs: bool) -> bool {
        if Self::selected(ws, self.index, self.properties) != Some(self) {
            return false;
        }
        match command {
            Command::Jump if !(outputs && self.in_use) && self.saved.is_some() => {
                return ws.use_clip_cue(self.index);
            }
            Command::Mark(head) if self.contains(head) => {
                ws.arena.clip_cues[self.index] = Some(head);
                ws.arena.active_cue = self.index as u8;
            }
            Command::Clear if self.saved.is_some() => ws.arena.clip_cues[self.index] = None,
            _ => return false,
        }
        true
    }
}

pub(super) fn menu(
    mut menu: PopupMenu,
    desk: &Entity<VoidCastStudioView>,
    marker: Option<Marker>,
    cx: &App,
) -> PopupMenu {
    let ui = desk.read(cx);
    let Some(m) = marker.filter(|m| m.available(ui)) else {
        return menu.label(ui.tr(crate::msg::clips::MARKER_UNAVAILABLE));
    };
    let item = |command: Command, row: PopupMenuItem| {
        let owner = desk.downgrade();
        row.on_click(move |_, _, cx| {
            let _ = owner.update(cx, |v, cx| {
                if !v.show_action_allowed(false, cx) {
                    return;
                }
                let outputs = v.has_outputs();
                if !m.available(v) || !m.apply(&mut v.workspace, command, outputs) {
                    v.flash(v.tr(crate::msg::clips::CLIP_CHANGED_SELECT_MARKER_AGAIN));
                }
                cx.notify();
            });
        })
    };
    let p = ui.theme.palette;
    let clock = |pos| clip_time(m.duration * pos);
    let title = format!("{} {}", ui.tr(crate::msg::clips::MARKER), m.index + 1);
    let stamp = m
        .saved
        .map(clock)
        .unwrap_or_else(|| ui.tr(crate::msg::clips::EMPTY).into());
    menu = context_ui::panel(menu, p, title, stamp);
    if let Some(pos) = m.saved {
        let reason = if !m.contains(pos) {
            Some(ui.tr(crate::msg::clips::OUT_RANGE))
        } else if m.in_use && ui.has_outputs() {
            Some(ui.tr(crate::msg::clips::AIR))
        } else {
            None
        };
        let jump = context_ui::action(
            p,
            "icons/skip-back.svg",
            ui.tr(crate::msg::clips::JUMP_HERE),
            reason.unwrap_or(""),
        );
        menu = menu.item(item(Command::Jump, jump.disabled(reason.is_some())));
    }
    let head = ui.workspace.arena.clip_playhead;
    if m.contains(head) {
        let label = if m.saved.is_some() {
            ui.tr(crate::msg::clips::MOVE_MARKER)
        } else {
            ui.tr(crate::msg::clips::MARK_HERE)
        };
        menu = menu.item(item(
            Command::Mark(head),
            context_ui::action(p, "icons/clock.svg", label, clock(head)),
        ));
    }
    if m.saved.is_some() {
        menu = menu.separator().item(item(
            Command::Clear,
            context_ui::danger(p, "icons/trash.svg", ui.tr(crate::msg::clips::CLEAR_MARKER), ""),
        ));
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 8, 1, "Intro").unwrap();
        ws.select_clip_for_preview(0, 8).unwrap();
        ws.arena.sec_clip_transport = true;
        ws.arena.clip_cues = [None; 6];
        ws
    }

    #[test]
    fn mark_uses_the_requested_frame_without_seeking_and_only_clears_one() {
        let mut ws = sample();
        ws.arena.clip_cues[0] = Some(0.1);
        let empty = Marker::selected(&ws, 5, true).unwrap();
        assert!(!empty.apply(&mut ws, Command::Jump, false));
        ws.arena.clip_playhead = 0.7;
        assert!(empty.apply(&mut ws, Command::Mark(0.2), false));
        assert_eq!(ws.arena.clip_playhead, 0.7);
        assert_eq!(ws.arena.clip_cues[5], Some(0.2));
        assert_eq!(ws.arena.active_cue, 5);
        let saved = Marker::selected(&ws, 5, true).unwrap();
        assert!(saved.apply(&mut ws, Command::Mark(0.5), false));
        assert!(!saved.apply(&mut ws, Command::Clear, false));
        let updated = Marker::selected(&ws, 5, true).unwrap();
        assert!(updated.apply(&mut ws, Command::Jump, false));
        assert_eq!(ws.arena.clip_playhead, 0.5);
        let fresh = Marker::selected(&ws, 5, true).unwrap();
        assert!(fresh.apply(&mut ws, Command::Clear, false));
        assert_eq!(
            ws.arena.clip_cues,
            [Some(0.1), None, None, None, None, None]
        );
        assert_eq!(ws.arena.clip_playhead, 0.5);
    }

    #[test]
    fn stale_menu_never_follows_the_selection_assignment_or_properties_card() {
        let mut ws = sample();
        let initial = Marker::selected(&ws, 0, false).unwrap();
        assert!(Marker::selected(&ws, 0, true) != Some(initial));
        assert!(Marker::selected(&ws, 6, false).is_none());
        ws.arena.take_target = Some((0, 1));
        assert!(!initial.apply(&mut ws, Command::Mark(0.1), false));
        ws.arena.take_target = None;
        ws.select_clip_for_preview(0, 0).unwrap();
        assert!(!initial.apply(&mut ws, Command::Mark(0.1), false));
        ws.assign_slot_shader(0, 8, 1, "Intro").unwrap();
        ws.select_clip_for_preview(0, 8).unwrap();
        ws.arena.clip_cues = [None; 6];
        assert!(!initial.apply(&mut ws, Command::Mark(0.1), false));
        ws.mode = StudioMode::OnAir;
        assert!(Marker::selected(&ws, 0, false).is_none());
    }

    #[test]
    fn menu_cannot_jump_across_a_trim_or_seek_the_running_output() {
        let mut ws = sample();
        ws.trigger_clip_live(0, 8).unwrap();
        assert!(ws.set_clip_trim(0.2, 0.8));
        ws.arena.clip_cues[0] = Some(0.);
        ws.arena.clip_cues[1] = Some(0.7);
        let head = ws.arena.clip_playhead;
        let outside = Marker::selected(&ws, 0, false).unwrap();
        assert!(!outside.apply(&mut ws, Command::Jump, false));
        assert!(!outside.apply(&mut ws, Command::Mark(0.9), false));
        let live = Marker::selected(&ws, 1, false).unwrap();
        assert!(!live.apply(&mut ws, Command::Jump, true));
        assert_eq!(ws.arena.clip_playhead, head);
        assert!(live.apply(&mut ws, Command::Jump, false));
        assert_eq!(ws.arena.clip_playhead, 0.7);
    }
}
