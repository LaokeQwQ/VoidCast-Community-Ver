//! The strip header is the only right-click target. The two faders below it
//! still own their reset gestures, including when the operator is on air.
use super::*;
use crate::real_midi::DrumLoopMode;
use crate::workspace::LayerMove;
use gpui::WeakEntity;
use gpui_component::{Side, menu::PopupMenu};

// MIDI can launch another pad while the menu is up. Do not redirect a
// pending bypass, solo or route change to the new picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    project: u64,
    deck: usize,
    layer: u16,
    selection: usize,
    order: [u16; 4],
    role: TrackRole,
    source: Option<(u16, u64, u64)>,
    bus: CrossfaderBus,
    blend: BlendMode,
    bypassed: bool,
    solo: bool,
    group: u8,
    color: u8,
}

impl Target {
    fn current(ws: &StudioWorkspace, layer: u16) -> Option<Self> {
        let arena = &ws.arena;
        let index = usize::from(layer);
        let meta = &arena.track_metadata[track_index_for_layer(index)?];
        let strip = &arena.layer_strips[index];
        Some(Self {
            project: arena.project_generation,
            deck: arena.active_deck,
            layer,
            selection: arena.selected_layer,
            order: ws.layer_order(),
            role: meta.role,
            source: ws.running_slot(layer).map(|slot| {
                (
                    slot.column,
                    slot.transport.media_epoch,
                    slot.transport.generation,
                )
            }),
            bus: strip.bus,
            blend: strip.blend,
            bypassed: strip.bypassed,
            solo: strip.solo,
            group: meta.group,
            color: meta.color,
        })
    }

    fn blends(self) -> bool {
        matches!(
            self.role,
            TrackRole::Material | TrackRole::Overlay | TrackRole::Lyrics
        )
    }

    fn item(
        self,
        owner: &WeakEntity<VoidCastStudioView>,
        row: PopupMenuItem,
        act: impl Fn(&mut VoidCastStudioView, &mut Window, &mut Context<VoidCastStudioView>) + 'static,
    ) -> PopupMenuItem {
        let owner = owner.clone();
        row.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |view, cx| {
                if !view.header_editable() || !window.is_window_active() {
                    return;
                }
                view.focus_handle.focus(window);
                if Self::current(&view.workspace, self.layer) == Some(self) {
                    act(view, window, cx);
                } else {
                    view.flash(view.tr(crate::msg::mixer::LAYER_CHANGED_SELECT_AGAIN));
                }
                cx.notify();
            });
        })
    }
}

const COLORS: [(&str, &str); TRACK_COLOR_PALETTE.len()] = [
    crate::msg::shared::TEAL,
    crate::msg::shared::BLUE,
    crate::msg::shared::VIOLET,
    crate::msg::shared::ROSE,
    crate::msg::shared::AMBER,
    crate::msg::shared::GREEN,
    crate::msg::shared::MAGENTA,
    crate::msg::shared::SILVER,
];

// Changing depth affects every layer, not just the clicked strip. A hardware
// launch or a newly routed camera can change the subject of an open menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stack {
    serial: u64,
    live: Option<u16>,
    sources: [Option<(u16, u64, u64)>; 4],
}

impl Stack {
    fn read(ws: &StudioWorkspace, live: Option<u16>) -> Self {
        Self {
            serial: ws.take_serial(),
            live,
            sources: STAGE_LAYERS.map(|layer| {
                let slot = ws.running_slot(layer)?;
                Some((
                    slot.column,
                    slot.transport.media_epoch,
                    slot.transport.generation,
                ))
            }),
        }
    }

    fn apply(
        self,
        desk: &mut VoidCastStudioView,
        cx: &mut Context<VoidCastStudioView>,
        layer: u16,
        movement: Option<LayerMove>,
    ) {
        if let Some(reason) = desk.stack_blocker() {
            desk.flash(reason);
            return;
        }
        if self != Self::read(&desk.workspace, desk.gpu.live_input_layer()) {
            desk.flash(desk.tr(crate::msg::mixer::SOURCES_CHANGED_CHOOSE_AGAIN));
            return;
        }
        if !desk.show_action_allowed(true, cx) {
            return;
        }
        let result = match movement {
            Some(action) => desk.workspace.move_layer(layer, action),
            None => desk.workspace.undo_layer_order(),
        };
        if result.is_err() {
            desk.flash(desk.tr(crate::msg::mixer::CANNOT_REORDER_LAYERS_NOW));
            return;
        }
        desk.picture_guard.reset();
        desk.flash(format!(
            "{}  {}",
            desk.tr(crate::msg::shared::TOP_BOTTOM),
            stack_title(desk.workspace.layer_order()),
        ));
    }
}

fn stack_title(order: [u16; 4]) -> String {
    order
        .iter()
        .rev()
        .filter_map(|&layer| track_index_for_layer(usize::from(layer)))
        .map(|n| format!("L{}", n + 1))
        .collect::<Vec<_>>()
        .join(" · ")
}

impl VoidCastStudioView {
    fn header_editable(&self) -> bool {
        self.context_editable() && self.track_rename_index.is_none()
    }

    fn stack_blocker(&self) -> Option<&'static str> {
        let a = &self.workspace.arena;
        if self.has_outputs() {
            Some(self.tr(crate::msg::mixer::STOP_OUTPUTS))
        } else if self.capture_path.is_some()
            || matches!(
                a.drum.loop_mode(),
                DrumLoopMode::Armed | DrumLoopMode::Recording
            )
        {
            Some(self.tr(crate::msg::mixer::STOP_RECORDING))
        } else if self.launch.pending()
            || a.take_active
            || a.take_target.is_some()
            || a.take_returning
            || self.workspace.waiting_preview().is_some()
        {
            Some(self.tr(crate::msg::mixer::PENDING_TAKE))
        } else if self.gpu.waiting_for_scene()
            || self.gpu.holding_for_media_failure()
            || self.gpu.program_fault()
        {
            Some(self.tr(crate::msg::mixer::WAIT_VIDEO))
        } else if a.show_test_card || a.freeze_hold {
            Some(self.tr(crate::msg::mixer::RESUME_VIDEO))
        } else if self.gpu.phrase_auditioning()
            || self.editing_phrases()
            || a.audition.draft.is_some()
            || a.audition.next_beat
        {
            Some(self.tr(crate::msg::mixer::END_PREVIEW))
        } else if self.selecting() {
            Some(self.tr(crate::msg::mixer::EXIT_MULTI_SELECT))
        } else if self.beginner_practice {
            Some(self.tr(crate::msg::mixer::EXIT_PRACTICE))
        } else if !self.header_editable()
            || self.on_air_hold.armed()
            || self.on_air_hold.remaining(Instant::now()).is_some()
            || self.show_panel.busy()
            || self.workspace.hotfix.open
            || self.workspace.tally.on_air
            || self.workspace.tally.structural_locked
        {
            Some(self.tr(crate::msg::mixer::ARRANGE_ONLY))
        } else {
            None
        }
    }

    fn stack_menu(
        menu: PopupMenu,
        target: Target,
        owner: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(view) = owner.upgrade() else {
            return menu;
        };
        let desk = view.read(cx);
        let p = desk.theme.palette;
        let label = desk.tr(crate::msg::mixer::LAYER_ORDER);
        if let Some(reason) = desk.stack_blocker() {
            return menu.item(context_ui::unavailable(p, label, reason));
        }
        let owner = owner.clone();
        let stack = Stack::read(&desk.workspace, desk.gpu.live_input_layer());
        let layer = target.layer;
        let Some(location) = target.order.iter().position(|&id| id == layer) else {
            return menu;
        };
        let directions = [
            (
                LayerMove::Up,
                "icons/arrow-up.svg",
                desk.tr(crate::msg::mixer::MOVE_UP),
            ),
            (
                LayerMove::Down,
                "icons/arrow-down.svg",
                desk.tr(crate::msg::mixer::MOVE_DOWN),
            ),
            (
                LayerMove::Top,
                "icons/chevron-up.svg",
                desk.tr(crate::msg::mixer::BRING_FRONT),
            ),
            (
                LayerMove::Bottom,
                "icons/chevron-down.svg",
                desk.tr(crate::msg::mixer::SEND_BACK),
            ),
        ];
        let actions = directions.map(|(movement, icon, name)| {
            let hint = match movement {
                LayerMove::Up if location + 1 < target.order.len() => Some(location + 1),
                LayerMove::Down if location > 0 => Some(location - 1),
                _ => None,
            }
            .and_then(|i| track_index_for_layer(usize::from(target.order[i])))
            .map(|row| match (desk.locale, movement) {
                (Locale::EnUs, LayerMove::Up) => format!("Above L{}", row + 1),
                (Locale::EnUs, _) => format!("Below L{}", row + 1),
                (_, LayerMove::Up) => format!("到 L{} 上方", row + 1),
                _ => format!("到 L{} 下方", row + 1),
            })
            .unwrap_or_default();
            let enabled = desk.workspace.can_move_layer(layer, movement);
            (movement, icon, name, hint, enabled)
        });
        let undo = desk.tr(crate::msg::mixer::UNDO_LAST_REORDER);
        let can_undo = desk.workspace.can_undo_layer_order();
        let top = desk.tr(crate::msg::mixer::TOP_FIRST);
        let note = match target.role {
            TrackRole::Audio => Some(desk.tr(crate::msg::mixer::AUDIO_DISPLAY_ORDER_ONLY)),
            TrackRole::Effect => {
                Some(desk.tr(crate::msg::mixer::FX_STILL_AFFECT_FULL_MIX))
            }
            _ => None,
        };
        menu.submenu_with_icon(
            Some(context_ui::icon("icons/move.svg")),
            label,
            window,
            cx,
            move |sub, _, _| {
                let mut sub =
                    context_ui::panel(sub, p, stack_title(target.order), top).min_w(px(266.));
                for (movement, icon, name, hint, enabled) in &actions {
                    let movement = *movement;
                    let item = context_ui::action(p, icon, *name, hint.clone());
                    sub = sub.item(if *enabled {
                        target.item(&owner, item, move |v, _, cx| {
                            stack.apply(v, cx, layer, Some(movement))
                        })
                    } else {
                        item.disabled(true)
                    });
                }
                let undo = context_ui::action(p, "icons/history.svg", undo, "");
                sub = sub.separator().item(if can_undo {
                    target.item(&owner, undo, move |v, _, cx| {
                        stack.apply(v, cx, layer, None)
                    })
                } else {
                    undo.disabled(true)
                });
                if let Some(note) = note {
                    sub = sub.label(note);
                }
                sub
            },
        )
    }

    /// Top menu addresses the selected strip; a right click addresses only
    /// its own strip. Neither opening gesture changes selection or playback.
    pub(in crate::gpui_app) fn layer_actions(
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<Self>,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let a = &desk.workspace.arena;
        let layer = a.selected_layer;
        let Some(i) = track_index_for_layer(layer) else {
            return menu.label(desk.tr(crate::msg::mixer::SELECT_LAYER_FIRST));
        };
        let page = a
            .active_deck
            .min(desk.workspace.deck_count().saturating_sub(1));
        let name = a.track_metadata[i]
            .name
            .as_deref()
            .or_else(|| a.imported_layers.get(page)?.get(layer)?.as_deref())
            .unwrap_or_else(|| ui_layer_name(layer, desk.desk_copy()));
        let id = format!("L{}", i + 1);
        let title: SharedString = if name
            .strip_prefix(&id)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '·', ':', '：', '-']))
        {
            name.to_owned().into()
        } else {
            format!("{id} · {name}").into()
        };
        Self::layer_commands(view.downgrade(), layer as u16, title)(menu, window, cx)
    }

    pub(super) fn layer_header(
        &self,
        bar: Div,
        layer: u16,
        title: SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.header_editable() {
            return bar;
        }
        bar.studio_menu(cx, Self::layer_commands(cx.weak_entity(), layer, title))
    }

    fn layer_commands(
        owner: WeakEntity<Self>,
        layer: u16,
        title: SharedString,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
        move |menu, window, cx| {
            let Some(view) = owner.upgrade() else {
                return menu;
            };
            let desk = view.read(cx);
            if !desk.header_editable() {
                return menu.label(desk.tr(crate::msg::mixer::RETURN_ARRANGE_FIRST));
            }
            let Some(target) = Target::current(&desk.workspace, layer) else {
                return menu;
            };
            let index = usize::from(layer);
            let p = desk.theme.palette;
            let english = desk.locale == Locale::EnUs;
            let strings = desk.desk_copy();
            let label = if !desk.prefs.arrangement().visible[Panel::Mixer as usize] {
                desk.tr(crate::msg::mixer::SELECT_LAYER)
            } else if target.role == TrackRole::Audio {
                desk.tr(crate::msg::mixer::AUDIO_CONTROLS)
            } else {
                desk.tr(crate::msg::mixer::LAYER_CONTROLS)
            };
            let groups = desk
                .workspace
                .arena
                .track_groups
                .each_ref()
                .map(|g| pad_caption(group_label(desk.locale, &g.name), 168., 13.));
            let group_label = desk.tr(crate::msg::mixer::TRACK_GROUP);
            let color_label = desk.tr(crate::msg::mixer::TRACK_COLOR);
            let blend_label = desk.tr(crate::msg::mixer::BLEND_MODE);
            let route_label = desk.tr(crate::msg::mixer::CROSSFADER);
            let direct = desk.tr(crate::msg::mixer::UNASSIGNED);
            let bypass = desk.tr(crate::msg::shared::BYPASS);
            let solo = desk.tr(crate::msg::shared::SOLO);
            let rename = desk.tr(crate::msg::mixer::RENAME);
            let reset = if target.role == TrackRole::Effect {
                desk.tr(crate::msg::mixer::RESET_FX_MIX)
            } else {
                desk.tr(crate::msg::mixer::RESET_TRANSFORM_OPACITY)
            };
            let stop = desk.tr(crate::msg::mixer::STOP_LAYER);
            let Some(label_target) = rename::Label::at(&desk.workspace, index) else {
                return menu;
            };
            let menu = context_ui::panel(menu, p, title.clone(), target.role.label(english))
                .min_w(px(266.))
                .item(target.item(
                    &owner,
                    context_ui::action(p, "icons/sliders.svg", label, ""),
                    move |this, window, cx| {
                        this.choose_layer_header(label_target, false, window, cx)
                    },
                ))
                .item(target.item(
                    &owner,
                    context_ui::action(p, "icons/settings.svg", rename, ""),
                    move |this, window, cx| {
                        this.choose_layer_header(label_target, true, window, cx)
                    },
                ));
            let menu = Self::stack_menu(menu, target, &owner, window, cx);
            let view = owner.clone();
            let menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/layers.svg")),
                group_label,
                window,
                cx,
                move |mut sub, _, _| {
                    sub = sub.check_side(Side::Right);
                    for (group, name) in groups.iter().enumerate() {
                        let item = PopupMenuItem::new(name.clone())
                            .checked(usize::from(target.group) == group);
                        sub = sub.item(target.item(&view, item, move |this, _, _| {
                            if let Err(error) = this.workspace.set_track_group(index, group) {
                                this.flash(error);
                            }
                        }));
                    }
                    sub
                },
            );
            let view = owner.clone();
            let mut menu =
                menu.submenu_with_icon(
                    Some(context_ui::icon("icons/image.svg")),
                    color_label,
                    window,
                    cx,
                    move |mut sub, _, _| {
                        sub = sub.min_w(px(152.)).check_side(Side::Right);
                        for (color, &(zh, en)) in COLORS.iter().enumerate() {
                            let item =
                                PopupMenuItem::element(move |_, _| {
                                    h_flex()
                                        .flex_1()
                                        .gap(px(8.))
                                        .items_center()
                                        .child(div().size(px(12.)).rounded(px(4.)).bg(to_gpui_rgb(
                                            Color::hex(TRACK_COLOR_PALETTE[color]),
                                        )))
                                        .child(if english { en } else { zh })
                                })
                                .checked(usize::from(target.color) == color);
                            sub = sub.item(target.item(&view, item, move |this, _, _| {
                                if let Some(track) = track_index_for_layer(index) {
                                    this.workspace.arena.track_metadata[track].color = color as u8;
                                }
                            }));
                        }
                        sub
                    },
                );
            if target.role != TrackRole::Audio {
                menu = menu.separator();
                if target.blends() {
                    let view = owner.clone();
                    menu = menu.submenu_with_icon(
                        Some(context_ui::icon("icons/sparkles.svg")),
                        blend_label,
                        window,
                        cx,
                        move |mut sub, _, _| {
                            sub = sub.check_side(Side::Right);
                            for blend in BlendMode::ALL {
                                let item =
                                    PopupMenuItem::new(localized_blend_label(blend, strings))
                                        .checked(blend == target.blend);
                                sub = sub.item(target.item(&view, item, move |this, _, _| {
                                    this.workspace.arena.layer_strips[index].blend = blend;
                                }));
                            }
                            sub
                        },
                    );
                }
                let view = owner.clone();
                menu = menu.submenu_with_icon(
                    Some(context_ui::icon("icons/link.svg")),
                    route_label,
                    window,
                    cx,
                    move |mut sub, _, _| {
                        sub = sub.check_side(Side::Right);
                        for (bus, label) in [
                            (CrossfaderBus::None, direct),
                            (CrossfaderBus::A, "A"),
                            (CrossfaderBus::B, "B"),
                        ] {
                            let item = PopupMenuItem::new(label).checked(bus == target.bus);
                            sub = sub.item(target.item(&view, item, move |this, _, _| {
                                // Strip buttons toggle; choosing an already checked menu
                                // item should leave the current assignment alone.
                                if bus != target.bus
                                    && this.check_picture(last_picture::Action::Bus(layer, bus))
                                {
                                    this.workspace.set_layer_bus(index, bus);
                                }
                            }));
                        }
                        sub
                    },
                );
            }
            menu = menu.separator().item(target.item(
                &owner,
                context_ui::action(p, "icons/power.svg", bypass, "").checked(target.bypassed),
                move |this, _, _| this.toggle_layer_bypass(index, false),
            ));
            if target.role != TrackRole::Audio {
                menu = menu.item(target.item(
                    &owner,
                    context_ui::action(p, "icons/eye.svg", solo, "").checked(target.solo),
                    move |this, _, _| this.strip_solo(layer),
                ));
            }
            menu = menu.separator();
            if target.role != TrackRole::Audio {
                menu = menu.item(target.item(
                    &owner,
                    context_ui::action(p, "icons/refresh.svg", reset, ""),
                    move |this, _, _| this.workspace.reset_layer_transform(index),
                ));
            }
            let stop = context_ui::danger(p, "icons/stop.svg", stop, "");
            menu.item(if target.source.is_some() {
                target.item(&owner, stop, move |this, _, _| this.stop_layer(layer))
            } else {
                stop.disabled(true)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_rechecks_the_whole_stack_but_keeps_physical_layer_numbers() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        let snapshot = Stack::read(&ws, None);
        assert_ne!(Stack::read(&ws, Some(3)), snapshot);
        ws.trigger_clip_live(1, 0).unwrap();
        assert_ne!(Stack::read(&ws, None), snapshot);
        let before = Target::current(&ws, 0).unwrap();
        ws.move_layer(0, LayerMove::Top).unwrap();
        assert_ne!(Target::current(&ws, 0), Some(before));
        assert_eq!(stack_title(ws.layer_order()), "L1 · L4 · L3 · L2");
        ws.undo_layer_order().unwrap();
        assert_eq!(stack_title(ws.layer_order()), "L4 · L3 · L2 · L1");
        assert_eq!(Target::current(&ws, 0), Some(before));
        ws.arena.selected_layer = 3;
        assert_ne!(Target::current(&ws, 0), Some(before));
    }

    #[test]
    fn layer_menu_cannot_address_scratch_or_follow_a_retrigger_or_role_change() {
        let mut ws = StudioWorkspace::new();
        assert!(Target::current(&ws, 2).is_none());
        assert!(Target::current(&ws, u16::MAX).is_none());
        ws.trigger_clip_live(0, 0).unwrap();
        let base = Target::current(&ws, 0).unwrap();
        assert!(base.blends());
        ws.trigger_clip_live(0, 1).unwrap();
        assert_ne!(Target::current(&ws, 0), Some(base));
        let new_pad = Target::current(&ws, 0).unwrap();
        ws.arena.project_generation += 1;
        assert_ne!(Target::current(&ws, 0), Some(new_pad));
        ws.eject_all_arena_layers();
        let fx = Target::current(&ws, 4).unwrap();
        assert!(!fx.blends());
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        let audio = Target::current(&ws, 4).unwrap();
        assert_ne!(audio, fx);
        assert!(!audio.blends());
    }
}
