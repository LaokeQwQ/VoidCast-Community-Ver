//! A shelf drop identifies one pad, never the first free cell on a layer.
//! The filesystem check runs off-thread; all UI guards run on both sides.
use super::*;
use pad_actions::Origin;

#[derive(PartialEq)]
struct DropTarget {
    origin: Origin,
    selection: MediaTarget,
    role: TrackRole,
    serial: u64,
    preset: Vec<crate::workspace::ArenaEffectSlot>,
}

impl DropTarget {
    fn accepts(ws: &StudioWorkspace, live: Option<u16>, origin: Origin) -> bool {
        let (layer, col, project, epoch) = origin;
        if ws.arena.browser_tab != ArenaBrowserTab::Files
            || ws.arena.project_generation != project
            || ws.tally.on_air
            || ws.tally.structural_locked
            || live == Some(layer)
        {
            return false;
        }
        // Match MediaTarget::file: only the explicit editing cursor can
        // fill a pre-armed blank. Both paths check deck, buses and TAKE.
        let current = if ws.edit_pad() == Some((layer, col)) {
            ws.visual_pad_epoch(layer, col)
        } else {
            MediaTarget::writable_epoch(ws, layer, col)
        };
        current == Some(epoch)
    }

    fn capture(ws: &StudioWorkspace, live: Option<u16>, origin: Origin) -> Option<Self> {
        if !Self::accepts(ws, live, origin) {
            return None;
        }
        Some(Self {
            origin,
            selection: MediaTarget::current(ws)?,
            role: ws.track_role(origin.0)?,
            serial: ws.take_serial(),
            preset: ws
                .clip_matrix
                .slot(origin.0, origin.1)?
                .clip_effects
                .clone(),
        })
    }

    fn current(&self, ws: &StudioWorkspace, live: Option<u16>) -> bool {
        Self::capture(ws, live, self.origin).as_ref() == Some(self)
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn can_drop_shelf_file(&self, origin: Origin) -> bool {
        self.media_grid_ready()
            && self.command_surface.is_none()
            && self.waiting_spout_layer() != Some(origin.0)
            && DropTarget::accepts(&self.workspace, self.gpu.live_input_layer(), origin)
    }

    pub(in crate::gpui_app) fn drop_shelf_file(
        &mut self,
        origin: Origin,
        drag: &ShelfDrag,
        cx: &mut Context<Self>,
    ) {
        if !drag.current(self, cx)
            || self.waiting_spout_layer() == Some(origin.0)
            || !self.show_action_allowed(false, cx)
        {
            return;
        }
        let Some(target) =
            DropTarget::capture(&self.workspace, self.gpu.live_input_layer(), origin)
        else {
            return;
        };
        if !MediaBatch::supported(&drag.path) {
            self.flash(self.tr(crate::msg::desk::CHOOSE_SUPPORTED_LOCAL_IMAGE_VIDEO_CONVERT));
            cx.notify();
            return;
        }
        let Some(token) = self.file_browser.begin_file_check(drag.index, &drag.path) else {
            self.flash(self.tr(crate::msg::clips::STILL_READING_MEDIA_TRY_AGAIN_SHORTLY));
            cx.notify();
            return;
        };
        let drag = drag.clone();
        cx.spawn(async move |this, cx| {
            let path = drag.path.clone();
            let regular = cx
                .background_executor()
                .spawn(async move { MediaBatch::regular_file(&path) })
                .await;
            let _ = this.update(cx, |desk, cx| {
                if !desk.file_browser.finish_file_check(token) {
                    return;
                }
                if !drag.current(desk, cx)
                    || desk.waiting_spout_layer() == Some(origin.0)
                    || !target.current(&desk.workspace, desk.gpu.live_input_layer())
                {
                    if desk.context_editable() {
                        desk.flash(desk.tr(crate::msg::clips::TARGET_CHANGED_IMPORT_CANCELLED));
                        cx.notify();
                    }
                    return;
                }
                if !desk.show_action_allowed(false, cx) {
                    return;
                }
                if !regular {
                    desk.flash(desk.tr(crate::msg::desk::FILE_MISSING_LINKED_REFRESH_FILES));
                } else if !desk.place_file_in_pad(&drag.path, origin.0, origin.1) {
                    desk.flash(desk.tr(crate::msg::clips::TARGET_CHANGED_IMPORT_CANCELLED));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.arena.browser_tab = ArenaBrowserTab::Files;
        assert!(ws.select_empty_pad(0, 14));
        ws
    }

    fn pad(ws: &StudioWorkspace, col: u16) -> Origin {
        (
            0,
            col,
            ws.arena.project_generation,
            ws.clip_matrix.slot(0, col).unwrap().transport.media_epoch,
        )
    }

    #[test]
    fn exact_target_does_not_follow_the_cursor_or_trigger_playback() {
        let mut ws = setup();
        ws.assign_slot_shader(0, 12, 1, "Running").unwrap();
        ws.trigger_clip_live(0, 12).unwrap();
        ws.assign_slot_shader(0, 13, 2, "Next").unwrap();
        assert!(ws.select_empty_pad(0, 14));
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let preview = ws.arena.selected_clip;
        let target = DropTarget::capture(&ws, None, pad(&ws, 18)).unwrap();
        assert!(target.current(&ws, None));
        let (layer, col, ..) = target.origin;
        assert!(MediaTarget::file(
            &mut ws,
            Path::new("loop.mov"),
            layer,
            col
        ));
        assert!(ws.vacant_pad(0, 14));
        assert_eq!(ws.edit_pad(), Some((0, 18)));
        assert_eq!(
            ws.clip_matrix.slot(0, 18).unwrap().media_path.as_deref(),
            Some("loop.mov")
        );
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.selected_clip, preview);
        assert!(!target.current(&ws, None));
        ws.clear_slot(0, 18).unwrap();
        assert!(ws.select_empty_pad(0, 14));
        assert!(!target.current(&ws, None));
    }

    #[test]
    fn async_drop_rechecks_live_layer_transition_project_selection_and_armed_rack() {
        let mut ws = setup();
        let target = DropTarget::capture(&ws, None, pad(&ws, 18)).unwrap();
        assert!(!target.current(&ws, Some(0)));
        ws.arena.take_target = Some((0, 10));
        assert!(!target.current(&ws, None));
        ws.arena.take_target = None;
        ws.arena.browser_tab = ArenaBrowserTab::Effects;
        assert!(!target.current(&ws, None));
        ws.arena.browser_tab = ArenaBrowserTab::Files;
        ws.mode = StudioMode::OnAir;
        assert!(!target.current(&ws, None));
        ws.mode = StudioMode::Authoring;
        assert!(target.current(&ws, None));
        assert!(ws.select_empty_pad(0, 15));
        assert!(!target.current(&ws, None));
        assert!(ws.select_empty_pad(0, 14));
        ws.clip_matrix
            .slot_mut(0, 18)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(0).unwrap());
        assert!(!target.current(&ws, None));
        assert!(ws.select_empty_pad(0, 18));
        let armed = DropTarget::capture(&ws, None, pad(&ws, 18)).unwrap();
        ws.clip_matrix.slot_mut(0, 18).unwrap().clip_effects[0].opacity = 0.37;
        assert!(!armed.current(&ws, None));
        let edited = DropTarget::capture(&ws, None, pad(&ws, 18)).unwrap();
        ws.arena.project_generation += 1;
        assert!(!edited.current(&ws, None));
    }
}
