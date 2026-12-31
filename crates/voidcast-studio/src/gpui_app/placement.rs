//! Editing cursor and explicit add actions. Pointing at an empty pad never
//! borrows the program bus, swaps the preview, or opens a file dialog.
use super::*;

const PAD_EFFECTS: [EffectClipKind; 5] = [
    EffectClipKind::Kaleidoscope,
    EffectClipKind::MirrorX,
    EffectClipKind::RgbGlitch,
    EffectClipKind::BeatStrobe,
    EffectClipKind::BloomSurge,
];

// A generator's stored label can still be its original matrix address.
// FX pads carry a generator for their poster, not for their displayed name.
pub(super) fn pad_title(slot: &crate::workspace::ClipSlot, locale: Locale) -> &str {
    if let Some(input) = &slot.audio_input {
        match (&input.source, locale) {
            (Some(source), _) => source.display_name(),
            (None, Locale::ZhCn) => "未绑定输入",
            (None, Locale::EnUs) => "Unbound input",
        }
    } else if let Some(fx) = slot.effect_clip {
        fx_clip_title(fx, strings(locale))
    } else if slot.lyrics.is_some() || slot.media_path.is_some() || slot.offline_path.is_some() {
        &slot.label
    } else {
        slot.shader_kind
            .map_or("", |id| shader_title(id, strings(locale)))
    }
}

impl VoidCastStudioView {
    pub(super) fn pad_add_label(&self, role: Option<TrackRole>) -> &'static str {
        match role {
            Some(TrackRole::Audio) => self.tr(crate::msg::placement::CHOOSE_AUDIO_INPUT),
            Some(TrackRole::Lyrics) => self.tr(crate::msg::shared::IMPORT_LRC),
            Some(TrackRole::Effect) => self.tr(crate::msg::placement::CHOOSE_FX_PAD),
            _ => self.tr(crate::msg::placement::ADD_LOCAL_MEDIA),
        }
    }

    pub(super) fn point_at_empty_pad(
        &mut self,
        layer: u16,
        col: u16,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        if self.midi_routing() != MidiRouting::Perform
            || !self.workspace.select_empty_pad(layer, col)
        {
            return;
        }
        self.beginner_tools_for = None;
        if clicks == 2 {
            match self.workspace.track_role(layer) {
                Some(TrackRole::Material | TrackRole::Overlay) => self.prompt_open_local_file(cx),
                Some(TrackRole::Lyrics) => self.import_selected_lyric_pad(cx),
                Some(TrackRole::Audio) => self.reveal_browser(ArenaBrowserTab::Sources),
                Some(TrackRole::Effect) => self.reveal_browser(ArenaBrowserTab::Effects),
                None => {}
            }
        }
    }

    pub(super) fn render_legacy_orb_options(
        &self,
        layer: u16,
        col: u16,
        bounce: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let mut modes = h_flex().w_full().flex_wrap().items_center().gap(px(5.));
        for (enabled, label) in [
            (false, self.tr(crate::msg::placement::PULSE)),
            (true, self.tr(crate::msg::shared::BOUNCE)),
        ] {
            modes = modes.child(
                self.keycap(format!("dot-bounce-{enabled}"), label, enabled == bounce)
                    .h(px(28.))
                    .px(px(9.))
                    .text_size(crate::theme::ui_px(11.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.midi_routing() == MidiRouting::Perform
                            && this.workspace.edit_pad().is_none()
                            && this.workspace.arena.selected_clip == Some((layer, col))
                        {
                            let _ = this.workspace.set_dot_bounce(layer, col, enabled);
                            cx.notify();
                        }
                    })),
            );
        }
        let panel = v_flex()
            .w_full()
            .gap(px(7.))
            .p(px(8.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                self.body_text(self.tr(crate::msg::placement::LEGACY_ORB_CAN_GO_LIVE_DOMO))
                .w_full()
                .text_size(crate::theme::ui_px(11.))
                .text_color(to_gpui_rgb(p.arena_amber_text())),
            )
            .child(modes);
        #[cfg(any(windows, target_os = "macos"))]
        let panel = panel
            .child(
                self.keycap(
                    "dot-input",
                    self.tr(crate::msg::placement::AUDIO_SOURCE_F8),
                    false,
                )
                .text_size(crate::theme::ui_px(11.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_drawer(Some(Drawer::Network), window, cx)
                })),
            )
            .child(self.render_band_picker("dot", cx));
        panel
    }

    pub(super) fn render_effect_pad_choices(
        &self,
        id: &'static str,
        layer: u16,
        col: u16,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut choices = v_flex()
            .w_full()
            .gap(px(6.))
            .p(px(9.))
            .child(self.body_text(self.tr(crate::msg::placement::ADD_FX_PAD)));
        for (idx, kind) in PAD_EFFECTS.into_iter().enumerate() {
            let target = MediaTarget::current(&self.workspace);
            choices = choices.child(
                self.keycap(
                    format!("{id}-add-fxpad-{idx}"),
                    fx_clip_title(kind, self.desk_copy()),
                    false,
                )
                .w_full()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.midi_routing() != MidiRouting::Perform
                        || target != MediaTarget::current(&this.workspace)
                    {
                        return;
                    }
                    if this.workspace.place_effect_pad(layer, col, kind).is_ok() {
                        this.gpu.clear_slot_media(layer, col);
                    } else {
                        this.flash(this.tr(crate::msg::placement::SELECT_EMPTY_FX_PAD));
                    }
                    cx.notify();
                })),
            );
        }
        choices
    }

    fn cursor_command(
        &self,
        origin: pad_actions::Origin,
        action: PadAction,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let (id, label) = match action {
            PadAction::Copy => ("cursor-copy", self.tr(crate::msg::shared::COPY)),
            PadAction::Paste => ("cursor-paste", self.tr(crate::msg::shared::PASTE)),
            PadAction::Clone => ("cursor-clone", self.tr(crate::msg::shared::CLONE)),
            PadAction::Properties => ("cursor-properties", self.tr(crate::msg::placement::EDIT)),
        };
        let primary = matches!(action, PadAction::Properties | PadAction::Paste);
        self.keycap(id, label, primary)
            .px(px(6.))
            .h(px(26.))
            .text_size(crate::theme::ui_px(11.))
            .when(
                action == PadAction::Clone && self.workspace.duplicate_target().is_err(),
                |b| b.opacity(0.58),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.workspace.edit_pad() == Some((origin.0, origin.1))
                    && this.pad_grid_ready(origin)
                {
                    this.focus_handle.focus(window);
                    this.run_pad_action(action, Some(origin), window, cx);
                }
            }))
    }

    pub(super) fn render_pad_cursor(&self, layer: u16, col: u16, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let role = self.workspace.track_role(layer);
        let Some(slot) = self.workspace.clip_matrix.slot(layer, col) else {
            return div();
        };
        let empty = self.workspace.vacant_pad(layer, col);
        let origin = (
            layer,
            col,
            self.workspace.arena.project_generation,
            slot.transport.media_epoch,
        );
        let position = format!(
            "L{}  /  {:02}",
            1 + track_index_for_layer(usize::from(layer)).unwrap_or(0),
            col - self.workspace.deck_start() + 1
        );
        let cancel = self
            .keycap("cursor-cancel", self.tr(crate::msg::placement::DESELECT), false)
            .px(px(7.))
            .h(px(20.))
            .text_size(crate::theme::ui_px(10.))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.workspace.edit_pad() == Some((layer, col)) {
                    this.workspace.arena.edit_pad = None;
                    cx.notify();
                }
            }));
        let mut controls = h_flex().items_center().flex_shrink_0().gap(px(5.));
        if empty && self.has_pad_copy() {
            controls = controls.child(self.cursor_command(origin, PadAction::Paste, cx).h(px(20.)));
        }
        let shell =
            v_flex()
                .size_full()
                .bg(to_gpui_rgb(p.arena_panel()))
                .child(arena_panel_header(
                    format!(
                        "{position}   {}",
                        if empty {
                            self.tr(crate::msg::shared::EMPTY_QUICK_PREVIEW)
                        } else {
                            self.tr(crate::msg::placement::PLACED)
                        }
                    ),
                    Some(controls.child(cancel).into_any_element()),
                    p,
                ));
        if empty && role == Some(TrackRole::Lyrics) {
            return shell.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_empty_lyric_inspector(cx)),
            );
        }
        #[cfg(any(windows, target_os = "macos"))]
        if empty && role == Some(TrackRole::Audio) {
            return shell.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_audio_inspector(cx)),
            );
        }
        let mut panel = v_flex().w_full().gap(px(7.)).p(px(8.));
        if !empty {
            let mut commands = h_flex().w_full().flex_wrap().gap(px(5.));
            for action in [PadAction::Properties, PadAction::Copy, PadAction::Clone] {
                commands = commands.child(self.cursor_command(origin, action, cx).flex_grow());
            }
            if slot.media_path.is_some()
                || (slot.shader_kind.is_some() && slot.effect_clip.is_none())
            {
                commands = commands.child(
                    self.keycap("placed-preview", self.tr(crate::msg::shared::PREVIEW_LYRIC_EDITOR), false)
                        .flex_grow()
                        .px(px(6.))
                        .h(px(26.))
                        .text_size(crate::theme::ui_px(11.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.workspace.edit_pad() == Some((layer, col))
                                && this.pad_grid_ready(origin)
                                && this.workspace.pad_address(Some(origin)).is_ok()
                            {
                                let _ = this.workspace.select_clip_for_preview(layer, col);
                                cx.notify();
                            }
                        })),
                );
            }
            panel = panel
                .child(
                    self.heading(pad_title(slot, self.locale).to_owned())
                        .w_full()
                        .truncate(),
                )
                .child(commands);
        } else if role == Some(TrackRole::Effect) {
            panel = self.render_effect_pad_choices("cursor", layer, col, cx);
        } else if matches!(role, Some(TrackRole::Material | TrackRole::Overlay)) {
            panel = panel.child(
                self.keycap("cursor-media", self.pad_add_label(role), false)
                    .w_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.workspace.edit_pad() == Some((layer, col))
                            && this.pad_grid_ready(origin)
                            && this.workspace.track_role(layer) == role
                        {
                            this.point_at_empty_pad(layer, col, 2, cx);
                        }
                    })),
            );
        }
        shell.child(
            div()
                .id("cursor-panel")
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(panel),
        )
    }
}

// Copy a pad's settings, not its underlying file, active state or decoder.
// The context menu carries the original epoch: a late click can't act on a
// replacement that happens to have landed at the same address.
impl VoidCastStudioView {
    pub(super) fn duplicate_button(&self, cx: &mut Context<Self>) -> Div {
        let target = MediaTarget::current(&self.workspace);
        let can_clone = self.workspace.duplicate_target().is_ok();
        let button = self
            .keycap("clone-pad", self.tr(crate::msg::shared::CLONE), false)
            .flex_shrink_0()
            .px(px(8.))
            .h(px(24.))
            .text_size(crate::theme::ui_px(11.))
            .when(!can_clone, |b| b.opacity(0.58))
            .on_click(cx.listener(move |this, _, window, cx| {
                if target.is_some() && target == MediaTarget::current(&this.workspace) {
                    this.duplicate_pad(None, cx);
                    this.focus_handle.focus(window);
                    cx.notify();
                }
            }));
        div().flex_shrink_0().child(button)
    }

    fn pad_edit_allowed(&mut self, cx: &mut Context<Self>) -> bool {
        self.midi_routing() == MidiRouting::Perform
            && self.drawer.is_none()
            && !self.workspace.arena.show_shortcuts
            && self.show_action_allowed(false, cx)
    }

    pub(super) fn has_pad_copy(&self) -> bool {
        self.pad_clipboard.available_in(&self.workspace)
    }

    pub(super) fn copy_pad(
        &mut self,
        clicked: Option<(u16, u16, u64, u64)>,
        cx: &mut Context<Self>,
    ) {
        if !self.pad_edit_allowed(cx) {
            return;
        }
        match self.pad_clipboard.copy(&self.workspace, clicked) {
            Ok(()) => self.flash(self.tr(crate::msg::placement::COPIED_SELECT_EMPTY_PAD_PASTE)),
            Err(reason) => self.pad_edit_error(reason),
        }
        cx.notify();
    }

    pub(super) fn paste_pad(
        &mut self,
        clicked: Option<(u16, u16, u64, u64)>,
        cx: &mut Context<Self>,
    ) {
        if !self.pad_edit_allowed(cx) {
            return;
        }
        if self.pad_clipboard.is_group(&self.workspace) {
            if let Err(e) = self.paste_region(clicked) { self.pad_edit_error(e); }
            cx.notify();
            return;
        }
        match self.pad_clipboard.paste(&mut self.workspace, clicked) {
            Ok(key) => self.finish_pad_edit(key, self.tr(crate::msg::placement::PASTED)),
            Err(DuplicateError::NoSelection) => {
                self.flash(self.tr(crate::msg::placement::SELECT_EMPTY_PAD_PASTE_INTO))
            }
            Err(reason) => self.pad_edit_error(reason),
        }
        cx.notify();
    }

    pub(super) fn duplicate_pad(
        &mut self,
        clicked: Option<(u16, u16, u64, u64)>,
        cx: &mut Context<Self>,
    ) {
        if !self.pad_edit_allowed(cx) {
            return;
        }
        match self.workspace.duplicate_at(clicked) {
            Ok(key) => self.finish_pad_edit(key, self.tr(crate::msg::placement::CLONED)),
            Err(reason) => self.pad_edit_error(reason),
        }
        cx.notify();
    }

    pub(super) fn finish_pad_edit(&mut self, (layer, col): (u16, u16), action: &'static str) {
        self.gpu.clear_slot_media(layer, col);
        self.gpu.queue_poster(&self.workspace, (layer, col));
        self.last_media_error = None;
        let row = 1 + track_index_for_layer(usize::from(layer)).unwrap_or(0);
        let note = if self
            .workspace
            .clip_matrix
            .slot(layer, col)
            .is_some_and(|s| s.audio_input.is_some())
        {
            self.tr(crate::msg::placement::CHOOSE_AUDIO_DEVICE)
        } else {
            ""
        };
        self.flash(format!(
            "{action}  L{row} · {:02}{note}",
            col % DECK_COLUMNS + 1
        ));
    }

    pub(super) fn pad_edit_error(&mut self, reason: DuplicateError) {
        use crate::smart_assist::AssetKind;
        use DuplicateError::*;
        self.flash(match reason {
            Locked => self.tr(crate::msg::placement::RETURN_STUDIO_FIRST),
            Busy => self.tr(crate::msg::placement::FINISH_TRANSITION_MAPPING_FX_PREVIEW_FIRST),
            NoSelection => self.tr(crate::msg::placement::SELECT_PAD_COPY),
            Stale => self.tr(crate::msg::placement::PAD_CHANGED_SELECT_AGAIN),
            Offline => self.tr(crate::msg::placement::RELINK_FILE_FIRST),
            Incompatible => self.tr(crate::msg::placement::RESTORE_COMPATIBLE_TRACK_TYPE_FIRST),
            NeedsTrack(AssetKind::Effect) => self.tr(crate::msg::placement::CHOOSE_EMPTY_FX_PAD),
            NeedsTrack(AssetKind::Lyrics) => self.tr(crate::msg::placement::CHOOSE_EMPTY_LYRICS_OVERLAY_PAD),
            NeedsTrack(AssetKind::Audio) => {
                self.tr(crate::msg::placement::CHOOSE_EMPTY_AUDIO_PAD)
            }
            NeedsTrack(_) => self.tr(crate::msg::placement::CHOOSE_EMPTY_MATERIAL_OVERLAY_PAD),
            Occupied => self.tr(crate::msg::placement::PAD_OCCUPIED_LOCKED_CHOOSE_EMPTY_PAD),
            EmptyClipboard => self.tr(crate::msg::placement::FIRST_COPY_PAD_SHOW),
            Full => self.tr(crate::msg::placement::NO_EMPTY_PAD_LAYER_DECK),
            LyricsTooLarge => self.tr(crate::msg::placement::NOT_ENOUGH_SPACE_THESE_LYRICS_SHOW),
        });
    }
}

use crate::workspace::duplicate::DuplicateError;
pub(super) use crate::workspace::duplicate::PadClipboard;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_generator_has_the_same_localized_name_as_the_source_without_launching_it() {
        let mut ws = StudioWorkspace::new();
        let mut copy = PadClipboard::default();
        ws.select_clip_for_preview(1, 2).unwrap();
        copy.copy(&ws, None).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        assert!(ws.select_empty_pad(1, 7));
        assert_eq!(copy.paste(&mut ws, None), Ok((1, 7)));
        assert_eq!(ws.edit_pad(), Some((1, 7)));
        let source = ws.clip_matrix.slot(1, 2).unwrap();
        let pasted = ws.clip_matrix.slot(1, 7).unwrap();
        for locale in [Locale::ZhCn, Locale::EnUs] {
            let name = shader_title(source.shader_kind.unwrap(), strings(locale));
            assert_eq!(pad_title(source, locale), name);
            assert_eq!(pad_title(pasted, locale), name);
        }
        assert_eq!(ws.arena.selected_clip, Some((1, 2)));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
    }

    #[test]
    fn captions_preserve_authored_labels_and_never_substitute_a_poster_or_address() {
        use crate::lyrics::{parse_lrc, LyricVisual};
        let mut ws = StudioWorkspace::new();
        assert!(ws.select_empty_pad(4, 9));
        let fx = EffectClipKind::Rack(0);
        ws.place_effect_pad(4, 9, fx).unwrap();
        let effect = ws.clip_matrix.slot(4, 9).unwrap();
        assert!(effect.shader_kind.is_some());
        assert_eq!(
            pad_title(effect, Locale::ZhCn),
            fx_clip_title(fx, strings(Locale::ZhCn))
        );

        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let lyrics = LyricVisual::new(parse_lrc("[00:01]One\n[00:02]Two").unwrap());
        ws.assign_slot_lyrics(3, 6, lyrics, "Lead").unwrap();
        assert_eq!(
            pad_title(ws.clip_matrix.slot(3, 6).unwrap(), Locale::EnUs),
            "Lead"
        );

        let slot = ws.clip_matrix.slot_mut(0, 9).unwrap();
        assert_eq!(pad_title(slot, Locale::ZhCn), "");
        slot.label = "Warmup".into();
        slot.media_path = Some("on-disk.mov".into());
        assert_eq!(pad_title(slot, Locale::ZhCn), "Warmup");
        slot.offline_path = slot.media_path.take();
        assert_eq!(pad_title(slot, Locale::EnUs), "Warmup");
        slot.offline_path = None;
        slot.audio_input = Some(crate::workspace::AudioPad::default());
        assert_eq!(pad_title(slot, Locale::ZhCn), "未绑定输入");
        assert_eq!(pad_title(slot, Locale::EnUs), "Unbound input");
    }

    #[test]
    fn edit_cursor_preserves_transport_preview_program_and_queued_take() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        let preview = ws.arena.selected_clip;
        let shader = ws.arena.preview_shader;
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let tab = ws.arena.browser_tab;
        ws.arena.take_active = true;
        ws.arena.take_target = preview;
        assert!(ws.select_empty_pad(1, 8));
        assert_eq!(ws.edit_pad(), Some((1, 8)));
        assert_eq!(ws.arena.selected_clip, preview);
        assert_eq!(ws.arena.preview_shader, shader);
        assert_eq!(ws.arena.browser_tab, tab);
        assert!(ws.arena.take_active && ws.arena.take_target == preview);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert!(FxScope::Clip.resolve(&ws).is_none());
        ws.select_clip_for_preview(0, 1).unwrap();
        assert!(ws.edit_pad().is_none());
    }

    #[test]
    fn batch_starts_at_cursor_skips_locked_and_offline_and_stays_in_deck() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.clip_matrix.slot_mut(0, 15).unwrap().persistent = true;
        ws.clip_matrix.slot_mut(0, 17).unwrap().offline_path = Some("lost".to_owned());
        assert!(ws.select_empty_pad(0, 14));
        assert!(!ws.select_empty_pad(0, 15));
        assert!(!ws.select_empty_pad(0, 17));
        assert!(!ws.select_empty_pad(0, 4));
        assert!(!ws.select_empty_pad(2, 14));
        assert_eq!(
            MediaTarget::import_slots(&ws),
            [(0, 14), (0, 16), (0, 18), (0, 19)]
        );
        let held = MediaTarget::current(&ws);
        ws.place_slot_media(
            0,
            14,
            "fresh.mp4".into(),
            "fresh".into(),
            "MP4".into(),
            (0, 0),
        )
        .unwrap();
        assert!(held != MediaTarget::current(&ws));
        ws.clear_slot(0, 14).unwrap();
        assert!(held != MediaTarget::current(&ws));
        ws.select_deck(0);
        assert!(ws.edit_pad().is_none());
        ws.arena.show_midi_map = true;
        assert!(!ws.select_empty_pad(0, 8));
        ws.mode = StudioMode::OnAir;
        assert!(!ws.select_empty_pad(0, 8));
    }

    #[test]
    fn effect_placement_never_launches_an_effect_or_changes_the_master_rack() {
        for kind in PAD_EFFECTS {
            let mut ws = StudioWorkspace::new();
            let rack = ws.arena.effects_stack.clone();
            let preview = ws.arena.selected_clip;
            let program = ws.clip_matrix.active_slot_per_layer.clone();
            assert!(ws.select_empty_pad(4, 9));
            ws.place_effect_pad(4, 9, kind).unwrap();
            assert_eq!(ws.clip_matrix.slot(4, 9).unwrap().effect_clip, Some(kind));
            assert!(!ws.clip_matrix.slot(4, 9).unwrap().active);
            assert!(ws.place_effect_pad(4, 9, kind).is_err());
            assert_eq!(ws.arena.selected_clip, preview);
            assert_eq!(ws.arena.effects_stack, rack);
            assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        }
    }
}
