//! A temporary lower dock, not a layout preset. Dismissing it restores the
//! performer's panel order, visibility, splitters and browser without a write.
use super::*;
use gpui_component::input::InputEvent;

mod framing;

type Anchor = (u16, u16, u64, u64);

pub(super) struct Editor {
    pad: Anchor,
    layout: Layout,
    framing: Option<framing::Session>,
    name: Option<Entity<InputState>>,
    _submit: Option<gpui::Subscription>,
}

fn resolve(ws: &StudioWorkspace, clicked: Option<Anchor>) -> Option<Anchor> {
    let (layer, col) = ws.pad_address(clicked).ok()?;
    ws.slot_kind(layer, col)?;
    let slot = ws.clip_matrix.slot(layer, col)?;
    Some((
        layer,
        col,
        ws.arena.project_generation,
        slot.transport.media_epoch,
    ))
}

fn current(ws: &StudioWorkspace, pad: Anchor) -> bool {
    ws.arena.selected_clip == Some((pad.0, pad.1))
        && ws.arena.edit_pad.is_none()
        && resolve(ws, None) == Some(pad)
}

// Use the existing file caption in .voidshow. Never turn a local audio
// endpoint, a translated generator title or a lyric body into a new label.
fn file_caption(ws: &StudioWorkspace, pad: Anchor) -> Option<&str> {
    let slot = ws.clip_matrix.slot(pad.0, pad.1)?;
    (slot.media_path.is_some()
        && slot.audio_input.is_none()
        && slot.lyrics.is_none()
        && slot.effect_clip.is_none()
        && slot.shader_kind.is_none())
    .then_some(slot.label.as_str())
}

fn set_caption(ws: &mut StudioWorkspace, pad: Anchor, text: &str) -> bool {
    let value = text.trim();
    if value.is_empty()
        || value.chars().count() > 320
        || value.chars().any(char::is_control)
        || !current(ws, pad)
        || file_caption(ws, pad).is_none()
    {
        return false;
    }
    let Some(slot) = ws.clip_matrix.slot_mut(pad.0, pad.1) else {
        return false;
    };
    value.clone_into(&mut slot.label);
    true
}

impl VoidCastStudioView {
    pub(super) fn open_pad_properties(
        &mut self,
        clicked: Option<Anchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drawer.is_some()
            || self.show_splash
            || self.workspace.arena.show_shortcuts
            || self.midi_routing() != MidiRouting::Perform
            || !self.show_action_allowed(false, cx)
        {
            return;
        }
        let Some(pad) = resolve(&self.workspace, clicked) else {
            let arena = &self.workspace.arena;
            self.flash(if arena.take_active || arena.take_target.is_some() {
                self.tr(crate::msg::pad_properties::WAIT_TRANSITION_FINISH)
            } else if clicked.is_some() {
                self.tr(crate::msg::pad_properties::PAD_CHANGED_SELECT_AGAIN)
            } else {
                self.tr(crate::msg::pad_properties::SELECT_CLIP_FIRST)
            });
            cx.notify();
            return;
        };
        // pad_address rejects queued TAKEs and effect auditions before this can
        // change Preview. No corresponding trigger, GO or output operation.
        if self
            .workspace
            .select_clip_for_preview(pad.0, pad.1)
            .is_err()
        {
            return;
        }
        self.launch.clear();
        self.dock.close();
        self.region.close();
        self.track_rename_index = None;
        self.domo.close();
        self.coach.pause();
        self.close_pad_editor();
        self.focus_handle.focus(window);
        let name = file_caption(&self.workspace, pad)
            .map(|text| cx.new(|cx| InputState::new(window, cx).default_value(text.to_owned())));
        let submit = name.as_ref().map(|input| {
            cx.subscribe_in(
                input,
                window,
                move |this, field, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { secondary: false })
                        && this
                            .pad_properties
                            .as_ref()
                            .and_then(|editor| editor.name.as_ref())
                            == Some(&field)
                    {
                        this.commit_pad_caption(pad, window, cx);
                    }
                },
            )
        });
        self.pad_properties = Some(Editor {
            pad,
            layout: self.prefs.layout,
            framing: framing::Session::open(&self.workspace, pad),
            name,
            _submit: submit,
        });
        cx.notify();
    }

    fn commit_pad_caption(
        &mut self,
        pad: Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.drawer.is_some()
            || self.midi_routing() != MidiRouting::Perform
            || !self.show_action_allowed(false, cx)
        {
            return false;
        }
        let Some(input) = self
            .pad_properties
            .as_ref()
            .filter(|editor| editor.pad == pad)
            .and_then(|editor| editor.name.clone())
        else {
            return false;
        };
        let text = input.read(cx).value();
        let saved = set_caption(&mut self.workspace, pad, text.as_ref());
        if saved {
            input.update(cx, |i, cx| i.set_value(text.trim().to_owned(), window, cx));
            self.focus_handle.focus(window);
        } else {
            self.flash(self.tr(crate::msg::pad_properties::USE_1320_CHARACTERS_NAME));
        }
        cx.notify();
        saved
    }

    pub(super) fn prune_pad_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.pad_properties.as_ref() else {
            return;
        };
        if editor.layout != self.prefs.layout || !current(&self.workspace, editor.pad) {
            if editor
                .name
                .as_ref()
                .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
            {
                self.focus_handle.focus(window);
            }
            self.pad_properties = None;
        }
    }

    pub(super) fn pad_properties_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.pad_properties.as_ref() else {
            return false;
        };
        if self.drawer.is_some() || self.workspace.arena.show_shortcuts {
            return false;
        }
        if let Some(field) = editor
            .name
            .as_ref()
            .filter(|input| input.read(cx).focus_handle(cx).is_focused(window))
        {
            if event.keystroke.key == "escape" {
                if let Some(saved) = file_caption(&self.workspace, editor.pad) {
                    field.update(cx, |i, cx| i.set_value(saved.to_owned(), window, cx));
                }
                self.focus_handle.focus(window);
                cx.stop_propagation();
                cx.notify();
            }
            // Return from global hotkeys without stopping the text input's own
            // copy, paste, IME or normal typing event.
            return true;
        }
        if event.keystroke.key == "escape"
            && !self.coach.active
            && self.focus_handle.is_focused(window)
        {
            if self.domo.close() {
                cx.stop_propagation();
                cx.notify();
                return true;
            }
            self.pad_properties = None;
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn pad_properties_dock(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.pad_properties.as_ref()?;
        let pad = editor.pad;
        let (layer, col, _, _) = pad;
        if !current(&self.workspace, pad) {
            return None;
        }
        let slot = self.workspace.clip_matrix.slot(layer, col)?;
        let p = self.theme.palette;
        let row = track_index_for_layer(usize::from(layer))? + 1;
        let affects_mix = slot.active
            || slot.effect_clip.is_some() && self.workspace.running_slot(layer).is_some();
        let narrow = self.window_size.0 < 1120.;
        let suffix = if affects_mix && editor.framing.is_some() {
            self.tr(crate::msg::pad_properties::AFFECTS_MIX)
        } else if slot.active {
            self.tr(crate::msg::pad_properties::USE)
        } else {
            ""
        };
        let mut bar = h_flex()
            .w_full()
            .h(px(35.))
            .px(px(8.))
            .gap(px(if narrow { 4. } else { 7. }))
            .items_center()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_header()))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                self.heading(format!(
                    "{}  L{row} · {:02}{suffix}",
                    self.tr(crate::msg::pad_properties::PROPERTIES),
                    col % DECK_COLUMNS + 1
                ))
                .text_color(to_gpui_rgb(if affects_mix {
                    p.arena_amber_text()
                } else {
                    p.arena_teal_bright()
                }))
                .flex_shrink_0()
                .text_size(crate::theme::compact_px(12.)),
            );
        if let Some(name) = &editor.name {
            bar = bar
                .child(Input::new(name).small().flex_1().min_w_0())
                .child(
                    self.keycap("pad-caption-apply", self.tr(crate::msg::pad_properties::RENAME), false)
                        .flex_shrink_0()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.commit_pad_caption(pad, window, cx);
                        })),
                );
        } else {
            bar = bar.child(div().flex_1());
        }
        let bar = bar.children(framing::button(self, editor, cx)).child(
            self.keycap("pad-properties-done", self.tr(crate::msg::shared::DONE), true)
                .flex_shrink_0()
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this
                        .pad_properties
                        .as_ref()
                        .is_some_and(|editor| editor.pad == pad)
                    {
                        let changed = this
                            .pad_properties
                            .as_ref()
                            .and_then(|e| e.name.as_ref())
                            .is_some_and(|i| {
                                file_caption(&this.workspace, pad)
                                    != Some(i.read(cx).value().as_ref())
                            });
                        if changed && !this.commit_pad_caption(pad, window, cx) {
                            return;
                        }
                        this.pad_properties = None;
                        this.focus_handle.focus(window);
                        cx.notify();
                    }
                })),
        );

        let panel = v_flex()
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(bar)
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_col3_clip_inspector(cx)),
            );
        let monitor_width = if slot.audio_input.is_some() {
            0.31
        } else {
            0.42
        };
        let dock = h_flex()
            .size_full()
            .items_start()
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(monitor_width))
                    .min_w_0()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(self.render_col1_monitors(monitor_width * self.window_size.0, cx)),
            )
            .child(panel);
        #[cfg(any(windows, target_os = "macos"))]
        let dock = dock.when(slot.audio_input.is_some(), |row| {
            row.child(
                div()
                    .id("properties-audio-sources")
                    .h_full()
                    .w(gpui::relative(0.34))
                    .flex_shrink_0()
                    .min_w_0()
                    .overflow_y_scrollbar()
                    .child(self.render_live_audio_shelf("", cx)),
            )
        });
        Some(dock.into_any_element())
    }

    pub(super) fn pad_layer_strength(
        &self,
        layer: u16,
        col: u16,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let pad = self.pad_properties.as_ref()?.pad;
        if (layer, col) != (pad.0, pad.1) || !self.workspace.slot_role_compatible(layer, col) {
            return None;
        }
        let idx = usize::from(layer);
        self.workspace.clip_matrix.layer_opacity.get(idx)?;
        let (value, held) = self
            .workspace
            .layer_fader_readout(layer, self.gpu.live_input_layer());
        let p = self.theme.palette;
        let view = cx.weak_entity();
        let change = move |value: f32, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                if this
                    .pad_properties
                    .as_ref()
                    .is_some_and(|editor| editor.pad == pad)
                    && this.inspector_editable()
                    && current(&this.workspace, pad)
                    && this.workspace.slot_role_compatible(layer, col)
                {
                    let _ = this.workspace.clip_matrix.set_layer_opacity(layer, value);
                    cx.notify();
                }
            });
        };
        let reset = change.clone();
        Some(div().w_full().child(recessed_slider(
            RecessedSliderSpec {
                elem_id: "pad-layer-strength",
                drag_id: ParamDragId::LayerOpacity(idx),
                label: self.tr(crate::msg::pad_properties::LAYER_MIX).into(),
                value_text: format!("{:.0}%", value * 100.).into(),
                norm: value,
                fill_color: if held {
                    p.arena_amber()
                } else {
                    p.arena_teal()
                },
                danger_mode: false,
                bipolar: false,
                mod_source: ModSource::None,
                mod_level: 0.,
                track_height_px: 24.,
                label_width_px: 84.,
                value_width_px: 52.,
                show_mod_badge: false,
                midi_badge: None,
                midi_armed: false,
            },
            p,
            self.desk_copy(),
            move |val, _, cx| change(val, cx),
            move |_, cx| reset(1., cx),
            None,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(ws: &mut StudioWorkspace, label: &str) {
        ws.place_slot_media(
            0,
            8,
            "stage.mp4".to_owned(),
            label.to_owned(),
            "MP4".to_owned(),
            (1920, 1080),
        )
        .unwrap();
    }
    fn anchor(ws: &StudioWorkspace, l: u16, c: u16) -> Anchor {
        (
            l,
            c,
            ws.arena.project_generation,
            ws.clip_matrix.slot(l, c).unwrap().transport.media_epoch,
        )
    }
    #[test]
    fn pad_properties_reject_stale_take_midi_and_on_air_targets() {
        let mut ws = StudioWorkspace::new();
        file(&mut ws, "Intro");
        let pad = anchor(&ws, 0, 8);
        assert_eq!(resolve(&ws, Some(pad)), Some(pad));
        ws.arena.take_target = Some((0, 1));
        assert_eq!(resolve(&ws, Some(pad)), None);
        ws.arena.take_target = None;
        ws.arena.show_midi_map = true;
        assert_eq!(resolve(&ws, Some(pad)), None);
        ws.arena.show_midi_map = false;
        ws.mode = StudioMode::OnAir;
        assert_eq!(resolve(&ws, Some(pad)), None);
        ws.mode = StudioMode::Authoring;
        ws.select_deck(1);
        assert_eq!(resolve(&ws, Some(pad)), None);
        ws.select_deck(0);
        assert_eq!(resolve(&ws, Some(pad)), Some(pad));
        file(&mut ws, "Outro");
        assert_eq!(resolve(&ws, Some(pad)), None);
        let other = anchor(&ws, 0, 8);
        ws.arena.project_generation += 1;
        assert_eq!(resolve(&ws, Some(other)), None);
    }

    #[test]
    fn edit_cursor_wins_over_preview_and_renaming_does_not_swap_output_or_decoder() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        ws.select_clip_for_preview(0, 1).unwrap();
        assert!(ws.select_empty_pad(0, 8));
        assert_eq!(resolve(&ws, None), None);
        file(&mut ws, "Intro");
        let pad = anchor(&ws, 0, 8);
        assert_eq!(resolve(&ws, None), Some(pad));
        assert!(!set_caption(&mut ws, pad, "Not previewed"));
        ws.select_clip_for_preview(0, 8).unwrap();
        for text in ["", "  ", "a\nb", &"界".repeat(321)] {
            assert!(!set_caption(&mut ws, pad, text));
        }
        assert_eq!(file_caption(&ws, pad), Some("Intro"));
        assert!(set_caption(&mut ws, pad, "  夜场 A  "));
        assert_eq!(file_caption(&ws, pad), Some("夜场 A"));
        assert_eq!(resolve(&ws, None), Some(pad));
        assert_eq!(
            ws.clip_matrix.slot(0, 8).unwrap().media_path.as_deref(),
            Some("stage.mp4")
        );
        assert_eq!(program, ws.clip_matrix.active_slot_per_layer);
        ws.select_clip_for_preview(0, 1).unwrap();
        let shader = anchor(&ws, 0, 1);
        assert!(!set_caption(&mut ws, pad, "Late edit"));
        assert!(!set_caption(&mut ws, shader, "Generator"));
        assert_eq!(file_caption(&ws, pad), Some("夜场 A"));
    }

    #[test]
    fn rename_marks_the_show_edited_but_preserves_file_and_cue_address() {
        use crate::show_file::{LoadedShow, edit_key, save};

        let folder = tempfile::tempdir().unwrap();
        let media = folder.path().join("file.mp4");
        std::fs::write(&media, b"unchanged").unwrap();
        let path = folder.path().join("caption.voidshow");
        let mut ws = StudioWorkspace::new();
        ws.place_slot_media(
            0,
            8,
            media.to_str().unwrap().into(),
            "Original".into(),
            "MP4".into(),
            (1920, 1080),
        )
        .unwrap();
        ws.select_clip_for_preview(0, 8).unwrap();
        let pad = anchor(&ws, 0, 8);
        let before = edit_key(&ws).unwrap();
        assert!(set_caption(&mut ws, pad, "落拍 01"));
        let after = edit_key(&ws).unwrap();
        assert_ne!(before, after);
        assert!(before.same_targets(&after));
        save(&ws, &path, None).unwrap();
        let mut loaded = StudioWorkspace::new();
        LoadedShow::open(&path, None)
            .unwrap()
            .apply(&mut loaded, true)
            .unwrap();
        let slot = loaded.clip_matrix.slot(0, 8).unwrap();
        assert_eq!(slot.label, "落拍 01");
        assert!(slot.media_path.as_deref().unwrap().ends_with("file.mp4"));
        assert_eq!(std::fs::read(&media).unwrap(), b"unchanged");
    }
}
