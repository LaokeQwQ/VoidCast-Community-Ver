//! Context commands act on the pad under the pointer, not the inspector.
use super::*;
use gpui_component::menu::PopupMenu;
use pad_actions::Origin;

#[derive(Clone, Copy)]
struct Target {
    origin: Origin,
    role: TrackRole,
    active: bool,
    prearmed: bool,
    generation: u64,
}

impl Target {
    fn from_origin(ws: &StudioWorkspace, origin: Origin) -> Option<Self> {
        let (l, c) = ws.pad_address(Some(origin)).ok()?;
        let slot = ws.clip_matrix.slot(l, c)?;
        Some(Self {
            origin,
            role: ws.track_role(l)?,
            active: slot.active,
            prearmed: !slot.has_media && !slot.clip_effects.is_empty(),
            generation: slot.transport.generation,
        })
    }

    fn current(self, ws: &StudioWorkspace) -> bool {
        Self::from_origin(ws, self.origin).is_some_and(|now| {
            now.role == self.role
                && now.active == self.active
                && now.prearmed == self.prearmed
                && now.generation == self.generation
        })
    }

    fn item(
        self,
        desk: &Entity<VoidCastStudioView>,
        item: PopupMenuItem,
        action: impl Fn(&mut VoidCastStudioView, &mut Window, &mut Context<VoidCastStudioView>)
            + 'static,
    ) -> PopupMenuItem {
        let owner = desk.downgrade();
        item.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.focus_handle.focus(window);
                if !this.context_editable() || !self.current(&this.workspace) {
                    this.flash(this.tr(crate::msg::clips::PAD_CHANGED_CHOOSE_AGAIN));
                } else if this.show_action_allowed(false, cx) {
                    action(this, window, cx);
                }
                cx.notify();
            });
        })
    }
}

fn address(l: u16, c: u16) -> String {
    format!(
        "L{} · {:02}",
        track_index_for_layer(usize::from(l)).unwrap_or(0) + 1,
        c % DECK_COLUMNS + 1
    )
}

// The pointer and keyboard can address different pads. A shortcut
// legend promises the same target, not just the same kind of action.
pub(super) fn shortcut_applies(ws: &StudioWorkspace, origin: Origin) -> bool {
    ws.pad_address(None).ok() == Some((origin.0, origin.1)) && pad_actions::current(ws, origin)
}

#[derive(Clone, Copy)]
pub(super) struct ClonePlan {
    source: Origin,
    destination: Origin,
}

impl ClonePlan {
    pub(super) fn new(ws: &StudioWorkspace, source: Origin) -> Option<Self> {
        Some(Self {
            source,
            destination: ws.copy_target_in(source, source.0)?,
        })
    }

    pub(super) fn address(self) -> String {
        address(self.destination.0, self.destination.1)
    }

    // Clone resolves the nearest free pad when it runs. A previously
    // occupied neighbour may have opened since we advertised a destination.
    pub(super) fn current(self, ws: &StudioWorkspace) -> bool {
        ws.copy_target_in(self.source, self.source.0) == Some(self.destination)
    }
}

fn playback_mode(ws: &StudioWorkspace, target: Target) -> Option<ClipPlayMode> {
    let (l, c, ..) = target.origin;
    let s = ws.clip_matrix.slot(l, c)?;
    if s.active
        || !s.has_media
        || s.effect_clip.is_some()
        || s.offline_path.is_some()
        || !ws.slot_role_compatible(l, c)
        || ws.running_slot(l).is_some_and(|live| live.id == s.id)
        || !target.current(ws)
    {
        return None;
    }
    Some(ws.clip_transport((l, c))?.mode)
}

fn set_mode(
    ws: &mut StudioWorkspace,
    target: Target,
    before: ClipPlayMode,
    mode: ClipPlayMode,
) -> bool {
    let (l, c, ..) = target.origin;
    if playback_mode(ws, target) != Some(before) || mode == ClipPlayMode::Pause {
        return false;
    }
    if ws.arena.selected_clip == Some((l, c)) {
        return ws.set_clip_play_mode(mode);
    }
    let Some(slot) = ws.clip_matrix.slot_mut(l, c) else {
        return false;
    };
    if slot.media_path.is_some() && mode == ClipPlayMode::Bounce {
        return false;
    }
    if before == ClipPlayMode::Bounce && mode != before {
        slot.transport.reverse = slot.transport.start_reverse;
    }
    slot.transport.mode = mode;
    true
}

impl VoidCastStudioView {
    fn direct_fill_ready(&self, l: u16, c: u16) -> bool {
        self.media_grid_ready()
            && self.gpu.live_input_layer() != Some(l)
            && self.workspace.visual_pad_epoch(l, c).is_some()
    }

    pub(super) fn generator_menu(
        menu: PopupMenu,
        desk: &Entity<Self>,
        id: u8,
        label: &'static str,
        cx: &App,
    ) -> PopupMenu {
        let ui = desk.read(cx);
        let ws = &ui.workspace;
        let p = ui.theme.palette;
        let mut menu = context_ui::panel(menu, p, label, ui.tr(crate::msg::clips::GENERATOR));
        if !ui.media_grid_ready() {
            return menu.label(ui.tr(crate::msg::clips::EDITING_UNAVAILABLE));
        }
        let mut offered = false;
        for l in STAGE_LAYERS {
            let Some(role @ (TrackRole::Material | TrackRole::Overlay)) = ws.track_role(l) else {
                continue;
            };
            let Some(dest) = MediaDestination::new(ws, ui.gpu.live_input_layer(), l, false) else {
                continue;
            };
            let (c, epoch) = dest.slots[0];
            let Some(t) = Target::from_origin(ws, (l, c, ws.arena.project_generation, epoch)) else {
                continue;
            };
            let layer = track_index_for_layer(usize::from(l)).unwrap_or(0);
            let name = ws.arena.track_metadata[layer]
                .name
                .as_deref()
                .unwrap_or_else(|| role.label(ui.prefs.english));
            let text = format!(
                "{} {}",
                ui.tr(crate::msg::clips::ADD),
                layer_strip::pad_caption(name, 110., 12.)
            );
            menu = menu.item(t.item(
                desk,
                context_ui::action(p, "icons/plus.svg", text, address(l, c)),
                move |v, _, _| {
                    if v.media_grid_ready()
                        && dest.current(&v.workspace, v.gpu.live_input_layer())
                        && v.workspace.place_slot_shader(l, c, id, label).is_ok()
                    {
                        v.added_visual(l, c);
                    } else {
                        v.flash(v.tr(crate::msg::clips::DESTINATION_CHANGED_CHOOSE_AGAIN));
                    }
                },
            ));
            offered = true;
        }
        if !offered {
            menu = menu.label(ui.tr(crate::msg::clips::NO_COMPATIBLE_FREE_PADS_PAGE));
        }
        menu
    }

    pub(super) fn clip_menu(
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        desk: &Entity<Self>,
        origin: Origin,
    ) -> PopupMenu {
        let ui = desk.read(cx);
        let p = ui.theme.palette;
        let ws = &ui.workspace;
        let (l, c, ..) = origin;
        let Some(target) = Target::from_origin(ws, origin) else {
            return menu.label(ui.tr(crate::msg::clips::FINISH_TRANSITION_FX_PREVIEW_FIRST));
        };
        let Some(slot) = ws.clip_matrix.slot(l, c) else {
            return menu;
        };
        let empty = ws.vacant_pad(l, c);
        let offline = slot.offline_path.is_some();
        let title = if empty {
            format!(
                "{} · {}",
                target.role.label(ui.prefs.english),
                ui.tr(crate::msg::shared::EMPTY_QUICK_PREVIEW)
            )
        } else {
            let name = placement::pad_title(slot, ui.locale);
            if name.is_empty() {
                slot.label.clone()
            } else {
                name.to_owned()
            }
        };
        let mut menu = context_ui::panel(menu, p, title, address(l, c));
        let select = target.item(
            desk,
            context_ui::action(p, "icons/grid.svg", if ui.selecting() {
                ui.tr(crate::msg::clips::PICK_PAD)
            } else { ui.tr(crate::msg::clips::START_RANGE_HERE) }, "Shift"),
            move |v, w, cx| v.mark_region(origin, false, w, cx),
        );
        if ui.selecting() {
            return menu.item(select).item(target.item(
                desk,
                context_ui::action(p, "icons/x.svg", ui.tr(crate::msg::clips::EXIT_RANGE), "Esc"),
                |v, w, cx| {
                    v.region.close();
                    v.focus_handle.focus(w);
                    cx.notify();
                },
            ));
        }
        if empty {
            menu = menu.item(select);
            let visual = matches!(target.role, TrackRole::Material | TrackRole::Overlay);
            if visual && !ui.direct_fill_ready(l, c) {
                let reason = if ui.gpu.live_input_layer() == Some(l) {
                    ui.tr(crate::msg::clips::LIVE_INPUT)
                } else {
                    ui.tr(crate::msg::shared::UNAVAILABLE)
                };
                return menu.item(context_ui::unavailable(p, ui.pad_add_label(Some(target.role)), reason));
            }
            let path = match target.role {
                TrackRole::Lyrics => "icons/paperclip.svg",
                TrackRole::Audio => "icons/mic.svg",
                TrackRole::Effect => "icons/sparkles.svg",
                _ => "icons/folder.svg",
            };
            menu = menu.item(target.item(
                desk,
                context_ui::action(
                    p,
                    path,
                    ui.pad_add_label(Some(target.role)),
                    ui.tr(crate::msg::clips::DOUBLE_CLICK),
                ),
                move |v, _, cx| {
                    if v.workspace.vacant_pad(l, c) && (!visual || v.direct_fill_ready(l, c)) {
                        v.point_at_empty_pad(l, c, 2, cx);
                    }
                },
            ));
            if visual {
                let owner = desk.downgrade();
                let names = ui.desk_copy().browser_sources;
                let sub = ui.tr(crate::msg::clips::BUILT_VISUALS);
                let shelf = ui.tr(crate::msg::clips::BROWSE_LIBRARY);
                menu = menu
                    .item(target.item(
                        desk,
                        context_ui::action(p, "icons/grid.svg", shelf, ""),
                        move |v, _, cx| {
                            if v.direct_fill_ready(l, c) {
                                v.point_at_empty_pad(l, c, 1, cx);
                                v.reveal_browser(ArenaBrowserTab::Files);
                            }
                        },
                    ))
                    .submenu_with_icon(
                        Some(context_ui::icon("icons/image.svg")),
                        sub,
                        window,
                        cx,
                        move |mut menu, _, _| {
                            let Some(desk) = owner.upgrade() else {
                                return menu;
                            };
                            for (id, (name, ..)) in names.iter().copied().enumerate() {
                                menu = menu.item(target.item(
                                    &desk,
                                    PopupMenuItem::new(name),
                                    move |v, _, cx| {
                                        if v.direct_fill_ready(l, c)
                                            && v.workspace
                                                .place_slot_shader(l, c, id as u8, name)
                                                .is_ok()
                                        {
                                            v.added_visual(l, c);
                                            cx.notify();
                                        }
                                    },
                                ));
                            }
                            menu
                        },
                    );
            }
            let ui = desk.read(cx);
            return menu.separator().item(PadAction::Paste.item(
                desk,
                Some(origin),
                ui.pad_clipboard.can_paste_at(&ui.workspace, origin),
                cx,
            ));
        }
        let s = ui.desk_copy();
        let usable = slot.has_media && !offline && ws.slot_role_compatible(l, c);
        let visual = usable && !slot.manual_only() && slot.effect_clip.is_none();
        let file = slot.media_path.is_some();
        let can_play = usable && ws.can_trigger_clip(l, c);
        let can_clear = !slot.persistent && (!slot.active || !ui.has_outputs());
        let clear_hint = if slot.persistent {
            ui.tr(crate::msg::clips::PINNED)
        } else if !can_clear {
            ui.tr(crate::msg::clips::AIR)
        } else if file {
            ui.tr(crate::msg::clips::KEEP_FILE)
        } else {
            ""
        };
        let retry = file && ui.gpu.media_retry_error((l, c)).is_some();
        let fire = if retry && !target.active {
            ui.tr(crate::msg::clips::RETRY_PREVIEW)
        } else if retry {
            ui.tr(crate::msg::clips::RETRY_LIVE_CLIP)
        } else if slot.lyrics.is_some() {
            ui.tr(crate::msg::clips::SHOW_ADVANCE_LYRICS)
        } else if slot.effect_clip.is_some() {
            ui.tr(crate::msg::clips::TRIGGER_EFFECT)
        } else if slot.audio_input.is_some() {
            if target.active {
                ui.tr(crate::msg::clips::STOP_INPUT)
            } else {
                ui.tr(crate::msg::clips::ACTIVATE_INPUT)
            }
        } else if target.active {
            ui.tr(crate::msg::clips::RETRIGGER)
        } else {
            s.ctx_trigger_live
        };
        let chosen = ws.arena.selected_clip == Some((l, c)) && ws.edit_pad().is_none();
        let mode = playback_mode(ws, target);
        let destinations: Vec<_> = STAGE_LAYERS
            .into_iter()
            .filter(|&other| other != l)
            .filter_map(|other| {
                let dest = ws.copy_target_in(origin, other)?;
                let role = ws.track_role(other)?;
                let idx = track_index_for_layer(usize::from(other))?;
                let text = ws.arena.track_metadata[idx]
                    .name
                    .as_deref()
                    .unwrap_or_else(|| role.label(ui.prefs.english));
                Some((dest, role, layer_strip::pad_caption(text, 140., 12.)))
            })
            .collect();
        let copy_to = ui.tr(crate::msg::clips::COPY_LAYER);
        if offline {
            menu = menu.label(ui.tr(crate::msg::clips::FILE_OFFLINE));
        } else if !usable {
            menu = menu.label(ui.tr(crate::msg::clips::INCOMPATIBLE_LAYER));
        }
        if visual {
            menu = menu.item(target.item(
                desk,
                context_ui::action(p, "icons/eye.svg", s.ctx_preview_only, "").checked(chosen),
                move |v, _, _| {
                    let _ = v.operator_preview(l, c);
                },
            ));
        }
        if usable {
            menu = menu.item(PadAction::Properties.item(desk, Some(origin), true, cx));
            if visual { menu = menu.item(select); }
        }
        if let Some(mode) = mode {
            let owner = desk.downgrade();
            let label = ui.tr(crate::msg::clips::PLAYBACK_MODE);
            let modes = [
                (ClipPlayMode::Loop, s.play_mode_loop),
                (ClipPlayMode::OneShot, s.play_mode_oneshot),
                (ClipPlayMode::Bounce, s.play_mode_bounce),
            ];
            menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/repeat.svg")),
                label,
                window,
                cx,
                move |mut menu, _, _| {
                    let Some(desk) = owner.upgrade() else {
                        return menu;
                    };
                    for (next, text) in modes {
                        if file && next == ClipPlayMode::Bounce {
                            continue;
                        }
                        menu = menu.item(target.item(
                            &desk,
                            PopupMenuItem::new(text).checked(mode == next),
                            move |v, _, _| {
                                if !set_mode(&mut v.workspace, target, mode, next) {
                                    v.flash(v.tr(crate::msg::clips::PLAYBACK_CHANGED_CHOOSE_PAD_AGAIN));
                                }
                            },
                        ));
                    }
                    menu
                },
            );
        }
        if usable {
            menu = menu
                .separator()
                .item(PadAction::Copy.item(desk, Some(origin), true, cx))
                .item(PadAction::Clone.item(desk, Some(origin), true, cx));
            if !destinations.is_empty() {
                let owner = desk.downgrade();
                menu = menu.submenu_with_icon(
                    Some(context_ui::icon("icons/layers.svg")),
                    copy_to,
                    window,
                    cx,
                    move |mut menu, _, _| {
                        let Some(desk) = owner.upgrade() else {
                            return menu;
                        };
                        for (dest, role, name) in &destinations {
                            let (dest, role) = (*dest, *role);
                            menu = menu.item(target.item(
                                &desk,
                                context_ui::action(
                                    p,
                                    "icons/copy.svg",
                                    name.clone(),
                                    address(dest.0, dest.1),
                                ),
                                move |v, _, _| {
                                    if v.workspace.track_role(dest.0) != Some(role) {
                                        return;
                                    }
                                    match v.workspace.copy_to_exact(origin, dest) {
                                        Ok(key) => v.finish_pad_edit(key, v.tr(crate::msg::shared::COPIED)),
                                        Err(reason) => v.pad_edit_error(reason),
                                    }
                                },
                            ));
                        }
                        menu.min_w(px(192.))
                    },
                );
            }
        }
        if can_play {
            let ui = desk.read(cx);
            let status = if retry {
                ui.tr(crate::msg::shared::FAILED_CLIP_MENU)
            } else if target.active {
                ui.tr(crate::msg::shared::LAYER)
            } else {
                ""
            };
            let entry = if retry && !target.active {
                context_ui::action(p, "icons/refresh.svg", fire, status)
            } else {
                context_ui::trigger(p, fire, status)
            };
            menu = menu.separator().item(target.item(
                desk, entry,
                move |v, _, _| {
                    if !v.workspace.can_trigger_clip(l, c) {
                        return;
                    }
                    if retry {
                        // This action was offered as a retry. Never upgrade it
                        // to a live hit just because a warm frame arrived.
                        if v.gpu.media_retry_error((l, c)).is_some() {
                            v.retry_live_media((l, c));
                        } else if !target.active {
                            let _ = v.operator_preview(l, c);
                        }
                    } else {
                        v.fire_live_pad(l, c);
                    }
                },
            ));
        }
        if !can_clear {
            return menu
                .separator()
                .item(context_ui::unavailable(p, s.ctx_clear_slot, clear_hint));
        }
        menu.separator().item(target.item(
            desk,
            context_ui::danger(p, "icons/trash.svg", s.ctx_clear_slot, clear_hint),
            move |v, _, _| {
                if (!target.active || !v.has_outputs())
                    && v.workspace
                        .clip_matrix
                        .slot(l, c)
                        .is_some_and(|s| !s.persistent)
                {
                    v.clear_pad(l, c);
                }
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(ws: &StudioWorkspace, l: u16, c: u16) -> Target {
        Target::from_origin(
            ws,
            (
                l,
                c,
                ws.arena.project_generation,
                ws.clip_matrix.slot(l, c).unwrap().transport.media_epoch,
            ),
        )
        .unwrap()
    }
    #[test]
    fn shortcut_hints_follow_the_edit_cursor_not_the_preview_or_pointer() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 8, 1, "A").unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        let a = target(&ws, 0, 8).origin;
        assert!(shortcut_applies(&ws, a));
        assert!(ws.select_empty_pad(1, 9));
        let empty = target(&ws, 1, 9).origin;
        assert!(!shortcut_applies(&ws, a));
        assert!(shortcut_applies(&ws, empty));
        ws.assign_slot_shader(1, 9, 2, "B").unwrap();
        assert!(!shortcut_applies(&ws, empty));
    }

    #[test]
    fn clone_shows_the_deck_relative_target_and_rejects_a_silent_retarget() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        let start = ws.deck_start();
        ws.assign_slot_shader(0, start + 2, 1, "A").unwrap();
        let source = target(&ws, 0, start + 2).origin;
        let plan = ClonePlan::new(&ws, source).unwrap();
        assert_eq!(plan.address(), "L1 · 04");
        assert!(plan.current(&ws));
        ws.assign_slot_shader(0, start + 3, 2, "B").unwrap();
        assert!(!plan.current(&ws));
        let next = ClonePlan::new(&ws, source).unwrap();
        assert_eq!(next.address(), "L1 · 02");
        assert_eq!(ws.duplicate_at(Some(source)).unwrap(), (0, start + 1));
        assert!(!next.current(&ws));
    }

    #[test]
    fn right_click_playback_edits_only_the_addressed_idle_pad() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 8, 1, "A").unwrap();
        ws.assign_slot_shader(1, 9, 2, "B").unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        let running = target(&ws, 0, 8);
        let idle = target(&ws, 1, 9);
        let bus = ws.clip_matrix.active_slot_per_layer.clone();
        assert!(playback_mode(&ws, running).is_none());
        assert!(set_mode(
            &mut ws,
            idle,
            ClipPlayMode::Loop,
            ClipPlayMode::Bounce
        ));
        assert_eq!(
            ws.clip_transport((1, 9)).unwrap().mode,
            ClipPlayMode::Bounce
        );
        assert_eq!(ws.arena.selected_clip, Some((0, 8)));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, bus);
        assert!(!set_mode(
            &mut ws,
            idle,
            ClipPlayMode::Loop,
            ClipPlayMode::OneShot
        ));
        ws.trigger_clip_live(1, 9).unwrap();
        assert!(!set_mode(
            &mut ws,
            idle,
            ClipPlayMode::Bounce,
            ClipPlayMode::Loop
        ));
    }

    #[test]
    fn generator_placement_preserves_the_editors_rack_and_both_buses() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 8, 1, "Running").unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        ws.assign_slot_shader(0, 9, 2, "Next").unwrap();
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let preview = ws.arena.selected_clip;
        let shader = ws.arena.preview_shader;
        let before = target(&ws, 1, 8);
        let rack = vec![crate::fx::new_slot(0).unwrap()];
        ws.clip_matrix.slot_mut(1, 8).unwrap().clip_effects = rack.clone();
        assert!(!before.current(&ws));
        assert!(ws.select_empty_pad(1, 8));
        let plan = MediaDestination::new(&ws, None, 1, false).unwrap();
        assert_eq!(plan.slots[0].0, 8);
        assert!(!plan.current(&ws, Some(1)));
        ws.place_slot_shader(1, 8, 4, "Visual").unwrap();
        assert_eq!(ws.edit_pad(), Some((1, 8)));
        assert_eq!(ws.clip_matrix.slot(1, 8).unwrap().clip_effects, rack);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.selected_clip, preview);
        assert_eq!(ws.arena.preview_shader, shader);
        assert!(
            ws.place_slot_shader(1, 8, 5, "Accidental replacement")
                .is_err()
        );
        assert_eq!(ws.clip_matrix.slot(1, 8).unwrap().shader_kind, Some(4));
        ws.select_clip_for_preview(1, 8).unwrap();
        assert_eq!(ws.arena.selected_clip, Some((1, 8)));
        assert_eq!(ws.arena.preview_shader, Some(4));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        ws.trigger_clip_live(1, 8).unwrap();
        assert!(ws.clip_matrix.slot(1, 8).unwrap().active);
    }

    #[test]
    fn generator_menu_does_not_retarget_behind_the_operators_back() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.clip_matrix.slot_mut(0, 10).unwrap().persistent = true;
        let plan = MediaDestination::new(&ws, None, 0, false).unwrap();
        assert_eq!(plan.slots[0].0, 11);
        ws.clip_matrix.slot_mut(0, 10).unwrap().persistent = false;
        assert!(!plan.current(&ws, None));
        assert!(ws.place_slot_shader(0, 9, 1, "Hidden").is_err());
        assert!(ws.place_slot_shader(4, 11, 1, "Wrong role").is_err());
        ws.arena.take_target = Some((0, 1));
        assert!(ws.place_slot_shader(0, 11, 1, "During TAKE").is_err());
        ws.arena.take_target = None;
        ws.mode = StudioMode::OnAir;
        assert!(ws.place_slot_shader(0, 11, 1, "While locked").is_err());
        assert!(!ws.clip_matrix.slot(0, 11).unwrap().has_media);
    }
}
