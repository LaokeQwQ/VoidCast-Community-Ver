//! When no pad is selected, provide a short path to Preview, never to GO.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Active,
    Ready,
    Empty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Target {
    pad: pad_actions::Origin,
    focus: usize,
    generation: u64,
    role: TrackRole,
    kind: Kind,
}

fn idle(ws: &StudioWorkspace) -> bool {
    ws.mode == StudioMode::Authoring
        && !ws.tally.structural_locked
        && !ws.tally.on_air
        && ws.arena.selected_clip.is_none()
        && ws.arena.edit_pad.is_none()
}

impl Target {
    fn capture(ws: &StudioWorkspace, layer: u16, column: u16) -> Option<Self> {
        if !idle(ws) {
            return None;
        }
        let slot = ws.clip_matrix.slot(layer, column)?;
        let pad = (
            layer,
            column,
            ws.arena.project_generation,
            slot.transport.media_epoch,
        );
        // Also guards deck changes, queued transitions, Learn and FX audition.
        ws.pad_address(Some(pad)).ok()?;
        let role = ws.track_role(layer)?;
        if !matches!(role, TrackRole::Material | TrackRole::Overlay) {
            return None;
        }
        let kind = if ws.vacant_pad(layer, column) {
            Kind::Empty
        } else if !ws.column_picture(layer, column) {
            return None;
        } else if !slot.active {
            Kind::Ready
        } else if ws.running_slot(layer)?.id == slot.id {
            Kind::Active
        } else {
            return None;
        };
        Some(Self {
            pad,
            focus: ws.arena.selected_layer,
            generation: slot.transport.generation,
            role,
            kind,
        })
    }

    fn choose(self, ws: &mut StudioWorkspace) -> bool {
        let (layer, column, ..) = self.pad;
        if Self::capture(ws, layer, column) != Some(self) {
            return false;
        }
        match self.kind {
            Kind::Empty => ws.select_empty_pad(layer, column),
            Kind::Active | Kind::Ready => ws.select_clip_for_preview(layer, column).is_ok(),
        }
    }
}

// Preserve the visual track order. Don't silently switch decks to follow a
// playing pad. On a quiet page offer one picture per track, then free cells.
fn choices(
    ws: &StudioWorkspace,
    available: impl Fn(u16, u16) -> bool,
) -> (Kind, [Option<Target>; STAGE_LAYERS.len()]) {
    let mut rows = STAGE_LAYERS.map(|layer| {
        let slot = ws.running_slot(layer)?;
        let target = Target::capture(ws, layer, slot.column)?;
        available(layer, slot.column).then_some(target)
    });
    if rows.iter().any(Option::is_some) {
        return (Kind::Active, rows);
    }
    for kind in [Kind::Ready, Kind::Empty] {
        rows = STAGE_LAYERS.map(|layer| {
            let start = ws.deck_start();
            (start..start + DECK_COLUMNS).find_map(|column| {
                let target = Target::capture(ws, layer, column)?;
                (target.kind == kind && available(layer, column)).then_some(target)
            })
        });
        if rows.iter().any(Option::is_some) {
            return (kind, rows);
        }
    }
    (Kind::Empty, rows)
}

fn import_target(ws: &StudioWorkspace) -> Option<MediaTarget> {
    let target = MediaTarget::current(ws)?;
    let (column, _) = target.destination?;
    let pad = Target::capture(ws, target.layer as u16, column)?;
    (pad.kind == Kind::Empty).then_some(target)
}

impl VoidCastStudioView {
    fn inspector_source_ready(&self, layer: u16, column: u16) -> bool {
        self.gpu.live_input_layer() != Some(layer)
            && self.gpu.media_retry_error((layer, column)).is_none()
    }

    pub(super) fn idle_clip_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let ws = &self.workspace;
        let (kind, rows) = choices(ws, |l, c| self.inspector_source_ready(l, c));
        let title = match kind {
            Kind::Active => self.tr(crate::msg::clips::ACTIVE_CLIPS),
            Kind::Ready => self.tr(crate::msg::clips::CLIPS_DECK),
            Kind::Empty => self.tr(crate::msg::shared::CLIP),
        };
        let import = import_target(ws).map(|target| {
            clip_key(
                "clip-open-local-file",
                self.tr(crate::msg::clips::IMPORT),
                false,
                p,
            )
            .flex_shrink_0()
            .h(px(18.))
            .px(px(6.))
            .on_click(cx.listener(move |v, _, _, cx| {
                if v.context_editable()
                    && v.command_surface.is_none()
                    && import_target(&v.workspace) == Some(target)
                    && v.show_action_allowed(false, cx)
                {
                    v.prompt_open_local_file(cx);
                }
            }))
            .into_any_element()
        });
        let mut list = v_flex()
            .id("clip-inspector-sources")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .gap(px(5.))
            .p(px(7.));
        if rows.iter().all(Option::is_none) {
            list = list.child(
                self.body_text(self.tr(crate::msg::clips::NO_CLIPS_PREVIEW))
                    .text_color(to_gpui_rgb(p.arena_muted())),
            );
        }
        for (index, row) in rows.into_iter().enumerate().rev() {
            let Some(target) = row else { continue };
            let (l, c, ..) = target.pad;
            let Some(slot) = ws.clip_matrix.slot(l, c) else {
                continue;
            };
            let track = &ws.arena.track_metadata[index];
            let color =
                Color::hex(TRACK_COLOR_PALETTE[track.color as usize % TRACK_COLOR_PALETTE.len()]);
            let (name, icon, action) = if kind == Kind::Empty {
                (
                    format!("{} {:02}", self.tr(crate::msg::shared::EMPTY_QUICK_PREVIEW), c % DECK_COLUMNS + 1),
                    "icons/grid.svg",
                    self.tr(crate::msg::clips::SELECT),
                )
            } else {
                (
                    layer_strip::pad_caption(placement::pad_title(slot, self.locale), 220., 12.),
                    "icons/eye.svg",
                    self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW),
                )
            };
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("inspect-pad-{l}-{c}")))
                    .w_full()
                    .h(px(34.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(7.))
                    .pl(px(8.))
                    .pr(px(6.))
                    .rounded(px(6.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .cursor_pointer()
                    .hover(move |b| b.bg(to_gpui_rgb(p.arena_control_hover())))
                    .child(
                        div()
                            .w(px(3.))
                            .h(px(16.))
                            .rounded(px(2.))
                            .bg(to_gpui_rgb(color))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(crate::theme::compact_px(11.))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(format!("L{}", index + 1)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(crate::theme::ui_px(12.))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(name),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .rounded(px(4.))
                            .px(px(6.))
                            .h(px(23.))
                            .gap(px(4.))
                            .bg(to_gpui_rgb(p.arena_control()))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .text_size(crate::theme::compact_px(11.))
                            .child(icon_svg(icon, px(13.), p.arena_teal_bright()))
                            .child(action),
                    )
                    .on_click(cx.listener(move |v, _, window, cx| {
                        if !v.pad_grid_ready(target.pad)
                            || v.command_surface.is_some()
                            || !v.inspector_source_ready(l, c)
                            || !v.show_action_allowed(false, cx)
                            || !target.choose(&mut v.workspace)
                        {
                            return;
                        }
                        if target.kind == Kind::Empty {
                            v.beginner_tools_for = None;
                        } else {
                            v.guide_action(Spot::Name(l, c));
                        }
                        v.focus_handle.focus(window);
                        cx.notify();
                    })),
            );
        }
        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(arena_panel_header(title, import, p))
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deselect(ws: &mut StudioWorkspace) {
        ws.select_deck(1);
        ws.select_deck(0);
    }

    #[test]
    fn running_rows_ignore_fx_and_preview_without_restarting_program() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(4, 0).unwrap();
        ws.trigger_clip_live(3, 1).unwrap();
        ws.seek_selected_clip(0.6);
        deselect(&mut ws);
        let bus = ws.clip_matrix.active_slot_per_layer.clone();
        let before = ws.clip_transport((3, 1)).unwrap();
        let (kind, rows) = choices(&ws, |_, _| true);
        assert_eq!(kind, Kind::Active);
        assert!(rows[0].is_some() && rows[1].is_none() && rows[3].is_none());
        assert!(rows[2].unwrap().choose(&mut ws));
        assert_eq!(ws.arena.selected_clip, Some((3, 1)));
        assert_eq!(ws.arena.selected_layer, 3);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, bus);
        let after = ws.clip_transport((3, 1)).unwrap();
        assert_eq!(after.head, before.head);
        assert_eq!(after.generation, before.generation);
        assert!(!rows[0].unwrap().choose(&mut ws));
    }

    #[test]
    fn stale_choices_never_steal_preview_or_cancel_a_transition() {
        let mut ws = StudioWorkspace::new();
        assert!(!idle(&ws));
        deselect(&mut ws);
        assert!(idle(&ws));
        let target = Target::capture(&ws, 0, 0).unwrap();
        ws.arena.take_target = Some((0, 2));
        assert!(!target.choose(&mut ws));
        assert_eq!(ws.arena.take_target, Some((0, 2)));
        ws.arena.take_target = None;
        ws.arena.show_midi_map = true;
        assert!(!target.choose(&mut ws));
        ws.arena.show_midi_map = false;
        ws.mode = StudioMode::OnAir;
        assert!(!target.choose(&mut ws));
        ws.mode = StudioMode::Authoring;
        ws.select_deck(1);
        assert!(!target.choose(&mut ws));
        ws.select_deck(0);
        ws.arena.project_generation += 1;
        assert!(!target.choose(&mut ws));
        let fresh = Target::capture(&ws, 0, 0).unwrap();
        ws.assign_slot_shader(0, 0, 1, "Replacement").unwrap();
        deselect(&mut ws);
        assert!(!fresh.choose(&mut ws));
        assert!(ws.arena.selected_clip.is_none());
    }

    #[test]
    fn quiet_page_skips_offline_manual_and_failed_sources_then_selects_only_a_vacancy() {
        let mut ws = StudioWorkspace::new();
        assert!(!idle(&ws));
        deselect(&mut ws);
        assert!(idle(&ws));
        ws.set_track_role(1, TrackRole::Audio).unwrap();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        ws.clip_matrix.slot_mut(0, 0).unwrap().offline_path = Some("offline.mov".into());
        let (kind, rows) = choices(&ws, |_, c| c != 1);
        assert_eq!(kind, Kind::Ready);
        assert_eq!(rows[0].unwrap().pad.1, 2);
        assert!(rows[1..].iter().all(Option::is_none));
        ws.select_deck(1);
        let (kind, rows) = choices(&ws, |_, _| true);
        assert_eq!(kind, Kind::Empty);
        let target = rows[0].unwrap();
        assert!(target.choose(&mut ws));
        assert_eq!(ws.edit_pad(), Some((0, target.pad.1)));
        assert!(ws.arena.selected_clip.is_none());
        assert!(ws
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
    }
}
