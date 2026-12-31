//! A layer name selects the strip without touching Program or Preview. Editing is
//! explicit. Old controls may outlive a render, never the field they were drawn for.
use super::*;
use gpui_component::input::InputEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Label {
    project: u64,
    deck: usize,
    layer: usize,
    role: TrackRole,
}

impl Label {
    pub(super) fn at(ws: &StudioWorkspace, layer: usize) -> Option<Self> {
        let i = track_index_for_layer(layer)?;
        (ws.mode == StudioMode::Authoring
            && !ws.tally.on_air
            && !ws.tally.structural_locked
            && !ws.arena.show_midi_map)
            .then_some(Self {
                project: ws.arena.project_generation,
                deck: ws.arena.active_deck,
                layer,
                role: ws.arena.track_metadata[i].role,
            })
    }

    fn select(self, ws: &mut StudioWorkspace) -> bool {
        if Self::at(ws, self.layer) != Some(self) {
            return false;
        }
        let arena = &mut ws.arena;
        if arena
            .edit_pad
            .is_some_and(|(row, _)| usize::from(row) != self.layer)
        {
            arena.edit_pad = None;
        }
        arena.selected_layer = self.layer;
        arena.inspector_tab = ArenaInspectorTab::Layer;
        true
    }

    fn current(self, ws: &StudioWorkspace, original: Option<&str>) -> bool {
        Self::at(ws, self.layer) == Some(self)
            && ws.arena.selected_layer == self.layer
            && track_index_for_layer(self.layer)
                .is_some_and(|i| ws.arena.track_metadata[i].name.as_deref() == original)
    }

    fn inherited(self, ws: &StudioWorkspace) -> Option<String> {
        ws.arena
            .imported_layers
            .get(self.deck)?
            .get(self.layer)?
            .clone()
    }
}

pub(in crate::gpui_app) struct Rename {
    target: Label,
    layout: Layout,
    original: Option<String>,
    field: Entity<InputState>,
    _events: gpui::Subscription,
}

impl VoidCastStudioView {
    // Navigating from an input must not create, move or disable an effect.
    // The picture inspector is the single place that can change its target.
    #[cfg(any(windows, target_os = "macos"))]
    pub(in crate::gpui_app) fn render_beat_link(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        use crate::preferences::Panel;
        let ws = &self.workspace;
        let hint = || self.body_text(self.tr(crate::msg::inputs::SELECT_PICTURE_LAYER_THEN_OPEN_LAYER));
        if !STAGE_LAYERS.iter().any(|&l| reaction::picture_layer(ws, l)) {
            return self.body_text(self.tr(crate::msg::reaction::BEAT_EFFECTS_NEED_MEDIA_OVERLAY_LYRICS));
        }
        let Some(active) = ws.arena.audio_reaction.filter(|r| reaction::picture_layer(ws, r.layer)) else {
            return hint();
        };
        let Some(index) = STAGE_LAYERS.iter().position(|&l| l == active.layer) else {
            return hint();
        };
        let title = format!("{} · L{}", self.tr(crate::msg::reaction::TARGET), index + 1);
        let target = Label::at(ws, usize::from(active.layer))
            .filter(|_| self.prefs.arrangement().visible[Panel::Mixer as usize] && self.context_editable());
        let Some(target) = target else {
            return v_flex().gap(px(4.)).child(self.body_text(title)).child(hint());
        };
        h_flex().w_full().child(
            self.keycap(id, title, false)
                .on_click(cx.listener(move |view, _, window, cx| {
                    let ws = &view.workspace;
                    if ws.arena.audio_reaction.is_some_and(|r| r.layer == active.layer)
                        && reaction::picture_layer(ws, active.layer)
                        && view.prefs.arrangement().visible[Panel::Mixer as usize]
                    {
                        view.choose_layer_header(target, false, window, cx);
                    }
                })),
        )
    }

    pub(super) fn choose_layer_header(
        &mut self,
        target: Label,
        rename: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.context_editable()
            || !window.is_window_active()
            || self.editing_phrases()
            || !target.select(&mut self.workspace)
        {
            return;
        }
        self.track_rename_index = None;
        self.perform_inspector = true;
        self.beginner_tools_for = MediaTarget::current(&self.workspace);
        self.focus_handle.focus(window);
        cx.notify();
        if !rename || !self.show_action_allowed(false, cx) {
            return;
        }

        let Some(i) = track_index_for_layer(target.layer) else {
            return;
        };
        let arena = &self.workspace.arena;
        let original = arena.track_metadata[i].name.clone();
        // An inherited/default name is a placeholder, not an override. Pressing
        // Enter with no text should never pin a localized label to every deck.
        let hint = target
            .inherited(&self.workspace)
            .unwrap_or_else(|| ui_layer_name(target.layer, self.desk_copy()).to_owned());
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(original.clone().unwrap_or_default())
        });
        let events = cx.subscribe_in(
            &field,
            window,
            |this, field, event: &InputEvent, window, cx| {
                if this
                    .track_rename_index
                    .as_ref()
                    .is_none_or(|e| &e.field != field)
                {
                    return;
                }
                match event {
                    InputEvent::PressEnter { secondary: false } => {
                        this.save_layer_name(field, window, cx)
                    }
                    InputEvent::Blur => {
                        this.track_rename_index = None;
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        self.track_rename_index = Some(Rename {
            target,
            layout: self.prefs.layout,
            original: original.clone(),
            field: field.clone(),
            _events: events,
        });
        field.update(cx, |input, cx| input.focus(window, cx));
        if let Some(name) = original {
            window.on_next_frame(move |window, cx| {
                let input = field.read(cx);
                if input.focus_handle(cx).is_focused(window)
                    && input.value().as_ref() == name.as_str()
                {
                    window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
                }
            });
        }
    }

    fn valid_layer_edit(&self, e: &Rename, window: &Window) -> bool {
        self.context_editable()
            && window.is_window_active()
            && !self.editing_phrases()
            && e.layout == self.prefs.layout
            && e.target.current(&self.workspace, e.original.as_deref())
    }

    pub(in crate::gpui_app) fn prune_track_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.track_rename_index.as_ref() else {
            return;
        };
        if self.valid_layer_edit(e, window) {
            return;
        }
        if e.field.read(cx).focus_handle(cx).is_focused(window) {
            self.focus_handle.focus(window);
        }
        self.track_rename_index = None;
    }

    pub(in crate::gpui_app) fn track_rename_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(e) = self.track_rename_index.as_ref() else {
            return false;
        };
        if !e.field.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        if ev.keystroke.key == "escape" {
            self.track_rename_index = None;
            self.focus_handle.focus(window);
            cx.stop_propagation();
            cx.notify();
        }
        // Let the input handle typing, IME, clipboard actions and PressEnter.
        true
    }

    fn save_layer_name(
        &mut self,
        field: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self
            .track_rename_index
            .as_ref()
            .filter(|e| &e.field == field)
        else {
            return;
        };
        let layer = e.target.layer;
        if !self.valid_layer_edit(e, window) || !field.read(cx).focus_handle(cx).is_focused(window)
        {
            return;
        }
        if !self.show_action_allowed(false, cx) {
            return;
        }
        let name = field.read(cx).value();
        if self.workspace.rename_track(layer, name.as_ref()).is_ok() {
            self.track_rename_index = None;
            self.focus_handle.focus(window);
        } else {
            self.flash(self.tr(crate::msg::mixer::USE_UP_32_CHARACTERS_WITHOUT_LINE));
        }
        cx.notify();
    }

    pub(super) fn layer_name_editor(
        &self,
        layer: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let e = self
            .track_rename_index
            .as_ref()
            .filter(|e| e.target.layer == layer)?;
        let field = e.field.clone();
        let outside = field.clone();
        Some(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                    if this
                        .track_rename_index
                        .as_ref()
                        .is_some_and(|e| e.field == outside)
                    {
                        this.track_rename_index = None;
                        if outside.read(cx).focus_handle(cx).is_focused(window) {
                            this.focus_handle.focus(window);
                        }
                        cx.notify();
                    }
                }))
                .child(Input::new(&field).xsmall().flex_1().min_w_0())
                .child(
                    self.keycap(format!("track-save-{layer}"), self.tr(crate::msg::shared::SAVE), true)
                        .h(px(18.))
                        .px(px(5.))
                        .text_size(crate::theme::compact_px(10.))
                        .line_height(px(13.))
                        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                            window.prevent_default()
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.save_layer_name(&field, window, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_a_layer_never_launches_cancels_take_or_retargets_a_vacancy() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.take_target = Some((0, 1));
        let active = ws.clip_matrix.active_slot_per_layer.clone();
        let target = Label::at(&ws, 1).unwrap();
        assert!(target.select(&mut ws));
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, active);
        assert_eq!(ws.arena.take_target, Some((0, 1)));
        assert_eq!(ws.arena.selected_layer, 1);
        assert_eq!(ws.arena.inspector_tab, ArenaInspectorTab::Layer);
        ws.arena.edit_pad = Some((1, 8));
        assert!(target.select(&mut ws));
        assert_eq!(ws.arena.edit_pad, Some((1, 8)));
        assert!(Label::at(&ws, 3).unwrap().select(&mut ws));
        assert_eq!(ws.arena.edit_pad, None);
    }

    #[test]
    fn inherited_hint_uses_the_current_deck_not_the_second_page() {
        let mut ws = StudioWorkspace::new();
        for _ in 2..6 {
            ws.add_deck().unwrap();
        }
        ws.arena.imported_layers[1][3] = Some("Second".into());
        ws.arena.imported_layers[5][3] = Some("Sixth".into());
        ws.select_deck(5);
        let label = Label::at(&ws, 3).unwrap();
        assert_eq!(label.inherited(&ws).as_deref(), Some("Sixth"));
        ws.select_deck(1);
        assert!(!label.select(&mut ws));
    }

    #[test]
    fn stale_labels_cannot_follow_decks_projects_selection_renames_or_locks() {
        let mut ws = StudioWorkspace::new();
        let target = Label::at(&ws, 0).unwrap();
        assert!(target.select(&mut ws));
        assert!(target.current(&ws, None));
        for bad in [2, usize::MAX] {
            assert!(Label::at(&ws, bad).is_none());
        }
        ws.rename_track(0, "舞台").unwrap();
        assert!(!target.current(&ws, None));
        assert!(target.current(&ws, Some("舞台")));
        ws.arena.selected_layer = 3;
        assert!(!target.current(&ws, Some("舞台")));
        ws.arena.show_midi_map = true;
        assert!(!target.select(&mut ws));
        assert_eq!(ws.arena.selected_layer, 3);
        ws.arena.show_midi_map = false;
        ws.select_deck(1);
        assert!(!target.select(&mut ws));
        ws.select_deck(0);
        ws.tally.structural_locked = true;
        assert!(!target.select(&mut ws));
        ws.tally.structural_locked = false;
        ws.mode = StudioMode::OnAir;
        assert!(!target.select(&mut ws));
        ws.mode = StudioMode::Authoring;
        ws.arena.project_generation += 1;
        assert!(!target.select(&mut ws));
    }
}
