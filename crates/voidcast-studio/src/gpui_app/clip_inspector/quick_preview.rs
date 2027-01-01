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
    page: usize,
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
        let page = ws.arena.active_deck;
        let away = usize::from(column / DECK_COLUMNS) != page;
        if !away {
            // Only pads on this page are eligible for Preview or selection.
            ws.pad_address(Some(pad)).ok()?;
        }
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
        if away && kind != Kind::Active {
            return None;
        }
        Some(Self {
            pad,
            page,
            focus: ws.arena.selected_layer,
            generation: slot.transport.generation,
            role,
            kind,
        })
    }

    fn deck(self) -> usize {
        usize::from(self.pad.1 / DECK_COLUMNS)
    }

    fn away(self) -> bool {
        self.page != self.deck()
    }

    // Normal deck navigation cancels a queued take. Here the action is
    // strictly "locate": leave the current page alone if anything is armed.
    fn can_locate(self, ws: &StudioWorkspace, booked: bool) -> bool {
        let a = &ws.arena;
        !booked
            && self.away()
            && self.kind == Kind::Active
            && !ws.hotfix.open
            && !a.take_active
            && !a.take_returning
            && a.take_target.is_none()
            && ws.waiting_preview().is_none()
            && !a.show_midi_map
            && a.midi_learn_armed.is_none()
            && !a.show_test_card
            && a.audition.draft.is_none()
            && !a.audition.next_beat
            && Self::capture(ws, self.pad.0, self.pad.1) == Some(self)
    }

    fn choose(self, ws: &mut StudioWorkspace) -> bool {
        let (layer, column, ..) = self.pad;
        if self.away() || Self::capture(ws, layer, column) != Some(self) {
            return false;
        }
        match self.kind {
            Kind::Empty => ws.select_empty_pad(layer, column),
            Kind::Active | Kind::Ready => ws.select_clip_for_preview(layer, column).is_ok(),
        }
    }
}

type Targets = [Option<Target>; STAGE_LAYERS.len()];
type Section = (Kind, Targets);

// Labels and colors follow the physical track, rows follow the visual stack.
fn in_stack(ws: &StudioWorkspace, rows: Targets) -> impl Iterator<Item = (usize, Target)> {
    ws.layer_indices()
        .into_iter()
        .rev()
        .map(usize::from)
        .filter_map(move |i| Some((i, rows[i]?)))
}

// Playing clips span the whole show. On a quiet *page*, retain local
// suggestions underneath, even when another Deck is feeding Program.
fn choices(ws: &StudioWorkspace, available: impl Fn(u16, u16) -> bool) -> [Section; 2] {
    let blank = (Kind::Empty, [None; STAGE_LAYERS.len()]);
    let playing = STAGE_LAYERS.map(|layer| {
        let slot = ws.running_slot(layer)?;
        let target = Target::capture(ws, layer, slot.column)?;
        available(layer, slot.column).then_some(target)
    });
    let live = (Kind::Active, playing);
    let any_active = playing.iter().any(Option::is_some);
    if playing.iter().flatten().any(|t| !t.away()) {
        return [live, blank];
    }
    for kind in [Kind::Ready, Kind::Empty] {
        let rows = STAGE_LAYERS.map(|layer| {
            let start = ws.deck_start();
            (start..start + DECK_COLUMNS).find_map(|column| {
                let target = Target::capture(ws, layer, column)?;
                (target.kind == kind && available(layer, column)).then_some(target)
            })
        });
        if rows.iter().any(Option::is_some) {
            return if any_active {
                [live, (kind, rows)]
            } else {
                [(kind, rows), blank]
            };
        }
    }
    if any_active {
        [live, blank]
    } else {
        [blank; 2]
    }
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

    fn inspector_can_locate(&self, target: Target) -> bool {
        self.context_editable()
            && self.command_surface.is_none()
            && !self.selecting()
            && !self.beginner_practice
            && !self.coach.active
            && !self.editing_phrases()
            && !self.gpu.phrase_auditioning()
            && self.track_rename_index.is_none()
            && !self.conversions.pending_trim_update()
            && self.waiting_spout_layer() != Some(target.pad.0)
            && self.inspector_source_ready(target.pad.0, target.pad.1)
            && target.can_locate(&self.workspace, self.launch.pending())
    }

    pub(super) fn idle_clip_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let ws = &self.workspace;
        let sections = choices(ws, |l, c| self.inspector_source_ready(l, c));
        let title = match sections[0].0 {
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
        if sections[0].1.iter().all(Option::is_none) {
            list = list.child(
                self.body_text(self.tr(crate::msg::clips::NO_CLIPS_PREVIEW))
                    .text_color(to_gpui_rgb(p.arena_muted())),
            );
        }
        for (i, (kind, rows)) in sections.into_iter().enumerate() {
            if i > 0 && rows.iter().any(Option::is_some) {
                let subtitle = if kind == Kind::Empty {
                    crate::msg::shared::EMPTY_QUICK_PREVIEW
                } else {
                    crate::msg::clips::CLIPS_DECK
                };
                list = list.child(
                    self.body_text(self.tr(subtitle))
                        .text_color(to_gpui_rgb(p.arena_muted())),
                );
            }
            for (index, target) in in_stack(ws, rows) {
                let (l, c, ..) = target.pad;
                let Some(slot) = ws.clip_matrix.slot(l, c) else {
                    continue;
                };
                let track = &ws.arena.track_metadata[index];
                let color = Color::hex(
                    TRACK_COLOR_PALETTE[track.color as usize % TRACK_COLOR_PALETTE.len()],
                );
                let away = target.away();
                let enabled = !away || self.inspector_can_locate(target);
                let label = placement::pad_title(slot, self.locale);
                let (name, icon, action): (_, _, SharedString) = if away {
                    (
                        layer_strip::pad_caption(label, 220., 12.),
                        "icons/layers.svg",
                        format!(
                            "{} {}/{:02}",
                            self.tr(crate::msg::shared::DECK),
                            target.deck() + 1,
                            c % DECK_COLUMNS + 1
                        )
                        .into(),
                    )
                } else if kind == Kind::Empty {
                    (
                        format!(
                            "{} {:02}",
                            self.tr(crate::msg::shared::EMPTY_QUICK_PREVIEW),
                            c % DECK_COLUMNS + 1
                        ),
                        "icons/grid.svg",
                        self.tr(crate::msg::clips::SELECT).into(),
                    )
                } else {
                    (
                        layer_strip::pad_caption(label, 220., 12.),
                        "icons/eye.svg",
                        self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW).into(),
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
                        .when(enabled, |row| {
                            row.cursor_pointer()
                                .hover(move |b| b.bg(to_gpui_rgb(p.arena_control_hover())))
                        })
                        .when(away, |row| {
                            let mut tip = format!(
                                "L{} · {label}\n{}  {}/{:02}",
                                index + 1,
                                self.tr(crate::msg::outputs::DECK_COLUMN),
                                target.deck() + 1,
                                c % DECK_COLUMNS + 1
                            );
                            if let Some(name) = ws.deck_name(target.deck()) {
                                tip.push_str(" · ");
                                tip.push_str(name);
                            }
                            if enabled {
                                tip.push('\n');
                                tip.push_str(self.tr(crate::msg::desk::GO_DECK));
                            }
                            row.tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                        })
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
                                .text_color(to_gpui_rgb(if enabled {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_muted()
                                }))
                                .text_size(crate::theme::compact_px(11.))
                                .child(icon_svg(
                                    icon,
                                    px(13.),
                                    if enabled {
                                        p.arena_teal_bright()
                                    } else {
                                        p.arena_muted()
                                    },
                                ))
                                .child(action),
                        )
                        .when(enabled, |row| {
                            row.on_click(cx.listener(move |v, _, window, cx| {
                                if away {
                                    if v.inspector_can_locate(target)
                                        && v.show_action_allowed(false, cx)
                                    {
                                        v.select_desk_deck(target.deck());
                                        v.focus_handle.focus(window);
                                        cx.notify();
                                    }
                                    return;
                                }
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
                            }))
                        }),
                );
            }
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
        let [(kind, rows), _] = choices(&ws, |_, _| true);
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
    fn playing_across_six_decks_uses_the_visual_stack_without_renumbering_tracks() {
        use crate::workspace::{LayerMove, MAX_DECKS, MAX_STAGE_COLUMNS};

        let mut ws = StudioWorkspace::new();
        for _ in ws.deck_count()..MAX_DECKS {
            ws.add_deck().unwrap();
        }
        let last = MAX_STAGE_COLUMNS - 1;
        ws.assign_slot_shader(0, last, 7, "Last visual").unwrap();
        ws.trigger_clip_live(3, 1).unwrap();
        ws.trigger_clip_live(0, last).unwrap();
        ws.seek_selected_clip(0.61);
        deselect(&mut ws);
        ws.move_layer(0, LayerMove::Top).unwrap();
        let bus = ws.clip_matrix.active_slot_per_layer.clone();
        let before = ws.clip_transport((0, last)).unwrap();
        let [(kind, rows), (_, secondary)] = choices(&ws, |_, _| true);
        assert_eq!(kind, Kind::Active);
        assert!(secondary.iter().all(Option::is_none));
        assert_eq!(
            in_stack(&ws, rows)
                .map(|(i, target)| (i, target.deck(), target.pad.1 % DECK_COLUMNS))
                .collect::<Vec<_>>(),
            [(0, 5, 9), (2, 0, 1)]
        );
        let target = rows[0].unwrap();
        assert!(target.away());
        assert!(!target.choose(&mut ws));
        assert!(!rows[2].unwrap().can_locate(&ws, false));
        assert_eq!(ws.arena.active_deck, 0);
        assert!(target.can_locate(&ws, false));
        ws.select_deck(target.deck());
        assert!(!target.can_locate(&ws, false));
        assert!(ws.arena.selected_clip.is_none());
        assert_eq!(ws.clip_matrix.active_slot_per_layer, bus);
        let after = ws.clip_transport((0, last)).unwrap();
        assert_eq!(
            (after.head, after.generation),
            (before.head, before.generation)
        );
    }

    #[test]
    fn off_page_live_rows_keep_local_choices_and_recheck_busy_or_stale_clicks() {
        let mut ws = StudioWorkspace::new();
        ws.add_deck().unwrap();
        ws.assign_slot_shader(0, 20, 3, "Other page").unwrap();
        ws.trigger_clip_live(0, 20).unwrap();
        deselect(&mut ws);
        let [(Kind::Active, playing), (Kind::Ready, here)] = choices(&ws, |_, _| true) else {
            panic!("missing local suggestions");
        };
        assert!(here[0].is_some());
        let target = playing[0].unwrap();
        assert!(!target.can_locate(&ws, true));
        ws.arena.take_target = Some((0, 2));
        assert!(!target.can_locate(&ws, false));
        assert_eq!(ws.arena.take_target, Some((0, 2)));
        ws.arena.take_target = None;
        ws.arena.show_midi_map = true;
        assert!(!target.can_locate(&ws, false));
        ws.arena.show_midi_map = false;
        ws.arena.audition.next_beat = true;
        assert!(!target.can_locate(&ws, false));
        ws.arena.audition.next_beat = false;
        ws.mode = StudioMode::OnAir;
        assert!(!target.can_locate(&ws, false));
        ws.mode = StudioMode::Authoring;
        assert!(target.can_locate(&ws, false));
        let [(Kind::Ready, _), _] = choices(&ws, |_, col| col != 20) else {
            panic!("failed or captured source should not be shown");
        };
        ws.select_deck(1);
        assert!(!target.can_locate(&ws, false));
        let [(Kind::Active, playing), (Kind::Empty, here)] = choices(&ws, |_, _| true) else {
            panic!("missing local vacancies");
        };
        assert!(here[0].unwrap().choose(&mut ws));
        assert!(!playing[0].unwrap().can_locate(&ws, false));
        assert_eq!(ws.edit_pad(), Some((0, here[0].unwrap().pad.1)));
        ws.select_deck(0);
        let previous_show = choices(&ws, |_, _| true)[0].1[0].unwrap();
        ws.arena.project_generation += 1;
        assert!(!previous_show.can_locate(&ws, false));
        let last = choices(&ws, |_, _| true)[0].1[0].unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        deselect(&mut ws);
        assert!(!last.can_locate(&ws, false));
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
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
        let [(kind, rows), _] = choices(&ws, |_, c| c != 1);
        assert_eq!(kind, Kind::Ready);
        assert_eq!(rows[0].unwrap().pad.1, 2);
        assert!(rows[1..].iter().all(Option::is_none));
        ws.select_deck(1);
        let [(kind, rows), _] = choices(&ws, |_, _| true);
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
