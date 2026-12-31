//! Monitor commands never take a picture live, start a device or open an output.
//! The preview may be a different cell from both the edit cursor and Program.
use super::*;
use gpui_component::menu::PopupMenu;
use pad_actions::Origin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    project: u64,
    first: u16,
    focus: usize,
    layer: u16,
    role: Option<TrackRole>,
    clip: Option<Origin>,
    generation: Option<u64>,
    monitor: Monitor,
}

impl Target {
    fn capture(ws: &StudioWorkspace) -> Option<Self> {
        let a = &ws.arena;
        if ws.mode != StudioMode::Authoring
            || a.show_midi_map
            || a.midi_learn_armed.is_some()
            || a.take_active
            || a.take_target.is_some()
            || a.audition.draft.is_some()
            || a.audition.next_beat
        {
            return None;
        }
        let clip = match a.selected_clip {
            Some((l, c)) => {
                let slot = ws.clip_matrix.slot(l, c)?;
                Some((l, c, a.project_generation, slot.transport.media_epoch))
            }
            None => None,
        };
        let layer = clip.map_or(a.selected_layer as u16, |pad| pad.0);
        Some(Self {
            project: a.project_generation,
            first: ws.deck_start(),
            focus: a.selected_layer,
            layer,
            role: ws.track_role(layer),
            clip,
            generation: clip.and_then(|(l, c, _, _)| {
                ws.clip_matrix.slot(l, c).map(|slot| slot.transport.generation)
            }),
            monitor: monitor_for(ws),
        })
    }

    fn visual(self, ws: &StudioWorkspace, col: u16) -> Option<Origin> {
        let slot = ws.clip_matrix.slot(self.layer, col)?;
        ((self.first..self.first + DECK_COLUMNS).contains(&col)
            && slot.effect_clip.is_none()
            && ws.can_trigger_remote_clip(self.layer, col))
        .then_some((self.layer, col, self.project, slot.transport.media_epoch))
    }

    // A selected clip shares transport with its live instance. In particular
    // a mapped trigger can put it on Program while the menu is already open.
    fn own_transport(self, ws: &StudioWorkspace) -> bool {
        self.clip.is_some_and(|pad| {
            self.visual(ws, pad.1) == Some(pad)
                && ws.clip_matrix.slot(pad.0, pad.1).is_some_and(|s| !s.active)
        })
    }

    fn action(
        self,
        view: &Entity<VoidCastStudioView>,
        item: PopupMenuItem,
        apply: impl Fn(&mut VoidCastStudioView, &mut Window, &mut Context<VoidCastStudioView>) + 'static,
    ) -> PopupMenuItem {
        let view = view.downgrade();
        item.on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.monitor_target() != Some(self) {
                    return;
                }
                this.focus_handle.focus(window);
                apply(this, window, cx);
                cx.notify();
            });
        })
    }

    fn program_menu(
        self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<VoidCastStudioView>,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let p = desk.theme.palette;
        let current = desk.workspace.arena.program_size();
        let session = desk.stage_output.session();
        let pinned = desk.stage_output.is_topmost();
        let can_pin = session.is_some() && desk.can_pin_stage();
        let mut menu = context_ui::panel(
            menu,
            p,
            desk.tr(crate::msg::shared::PROGRAM),
            format!("{} × {}", current[0], current[1]),
        )
        .item(self.action(
            view,
            context_ui::action(
                p,
                "icons/settings.svg",
                desk.tr(crate::msg::shared::OUTPUT_SETTINGS),
                "",
            ),
            |this, window, cx| {
                if !this.beginner_practice {
                    this.open_output_settings(window, cx);
                }
            },
        ));
        // Snapshot the combinations, not an index into a live, moving reel.
        // L1 to L4 includes the gaps so layers cannot be mistaken for each other.
        let history = if desk.can_open_reprise() {
            desk.reprise_choices()
                .enumerate()
                .map(|(n, value)| {
                    let mut title = None;
                    let mut first = None;
                    let cells = std::array::from_fn::<_, 4, _>(|i| {
                        let Some(c) = value.at(i) else {
                            return "—".to_owned();
                        };
                        let l = STAGE_LAYERS[i];
                        if let Some(s) = desk.workspace.clip_matrix.slot(l, c) {
                            let name = placement::pad_title(s, desk.locale);
                            if !name.is_empty() {
                                first.get_or_insert(name);
                                if !s.active {
                                    title.get_or_insert(name);
                                }
                            }
                        }
                        format!("{}/{:02}", c / DECK_COLUMNS + 1, c % DECK_COLUMNS + 1)
                    });
                    let label = layer_strip::pad_caption(
                        title
                            .or(first)
                            .unwrap_or_else(|| desk.tr(crate::msg::outputs::PADS)),
                        96.,
                        13.,
                    );
                    (value, format!("{}  {label}", n + 1), cells.join("   "))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let recent = desk.tr(crate::msg::outputs::REPRISE_REVIEW);
        let address = desk.tr(crate::msg::outputs::L1_L4);
        let position = desk.tr(crate::msg::outputs::DECK_COLUMN);
        let revision = desk.launch.revision;
        let sizes = desk.tr(crate::msg::outputs::RESOLUTION);
        if desk.size_locked() {
            menu = menu.item(
                context_ui::action(p, "icons/lock.svg", sizes, desk.tr(crate::msg::shared::LOCKED))
                    .disabled(true),
            );
        } else {
            let choices = PROGRAM_SIZES.map(|size| {
                let supported = desk.gpu.supports_program_size(size)
                    && delay_memory(size, desk.prefs.output_delay_ms) <= MAX_DELAY_BYTES;
                (size, supported)
            });
            let weak = view.downgrade();
            menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/monitor.svg")),
                sizes,
                window,
                cx,
                move |mut menu, _, _| {
                    let Some(view) = weak.upgrade() else {
                        return menu;
                    };
                    for (size, supported) in choices {
                        let item = PopupMenuItem::new(format!("{} × {}", size[0], size[1]))
                            .checked(size == current)
                            .disabled(!supported);
                        menu = menu.item(self.action(&view, item, move |this, _, _| {
                            if supported
                                && this.workspace.arena.program_size() == current
                                && !this.size_locked()
                                && this.gpu.supports_program_size(size)
                            {
                                this.choose_program_size(size);
                            }
                        }));
                    }
                    menu
                },
            );
        }
        if !history.is_empty() {
            let weak = view.downgrade();
            menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/eye.svg")),
                recent,
                window,
                cx,
                move |menu, _, _| {
                    let Some(view) = weak.upgrade() else {
                        return menu;
                    };
                    let mut menu = context_ui::panel(menu, p, address, position).min_w(px(306.));
                    for (value, label, cells) in &history {
                        let wanted = *value;
                        menu = menu.item(self.action(
                            &view,
                            context_ui::action(p, "icons/eye.svg", label.clone(), cells.clone()),
                            move |this, window, _| {
                                if this.launch.revision == revision {
                                    // GPUI dismisses a child menu after its callback. A
                                    // review can open only when no menu covers the desk.
                                    this.close_command_surface(window);
                                    this.open_reprise(wanted);
                                }
                            },
                        ));
                    }
                    menu
                },
            );
        }
        if can_pin {
            let label = view.read(cx).tr(crate::msg::shared::ALWAYS_TOP);
            menu = menu.separator().item(self.action(
                view,
                context_ui::action(p, "icons/arrow-up.svg", label, "").checked(pinned),
                move |this, _, cx| {
                    if this.stage_output.session() == session
                        && this.stage_output.is_topmost() == pinned
                    {
                        this.toggle_stage_pin(cx);
                    }
                },
            ));
        }
        menu
    }

    fn preview_menu(
        self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<VoidCastStudioView>,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let ws = &desk.workspace;
        let p = desk.theme.palette;
        let audio = matches!(self.monitor, Monitor::Audio { .. });
        let badge = track_index_for_layer(usize::from(self.layer))
            .map(|i| match self.clip {
                Some(pad) => format!("L{} · {:02}", i + 1, pad.1 % DECK_COLUMNS + 1),
                None => format!("L{}", i + 1),
            })
            .unwrap_or_default();
        let title = if audio {
            desk.tr(crate::msg::outputs::AUDIO_ANALYSIS)
        } else {
            desk.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW)
        };
        let mut menu = context_ui::panel(menu, p, title, badge);
        if audio {
            menu = menu.item(self.action(
                view,
                context_ui::action(p, "icons/mic.svg", desk.tr(crate::msg::shared::AUDIO_INPUT), "F8"),
                |this, window, cx| this.show_drawer(Some(Drawer::Network), window, cx),
            ));
        }
        if self.own_transport(ws) {
            let playing = ws.arena.clip_playing;
            let (icon, action) = if playing {
                ("icons/pause.svg", desk.tr(crate::msg::outputs::PAUSE_PREVIEW))
            } else {
                ("icons/play.svg", desk.tr(crate::msg::outputs::PLAY_PREVIEW))
            };
            menu = menu
                .item(self.action(
                    view,
                    context_ui::action(p, icon, action, ""),
                    move |this, _, _| {
                        if self.own_transport(&this.workspace)
                            && this.workspace.arena.clip_playing == playing
                        {
                            this.workspace.play_selected(!playing);
                        }
                    },
                ))
                .item(self.action(
                    view,
                    context_ui::action(
                        p,
                        "icons/skip-back.svg",
                        desk.tr(crate::msg::outputs::RETURN_START),
                        "",
                    ),
                    move |this, _, _| {
                        if self.own_transport(&this.workspace) {
                            let a = &this.workspace.arena;
                            let (lo, hi) = a.clip_range();
                            let start = if a.clip_reverse { hi } else { lo };
                            this.workspace.seek_selected_clip(start);
                        }
                    },
                ));
        }
        let pads: Vec<_> = (self.first..self.first + DECK_COLUMNS)
            .filter_map(|col| {
                let pad = self.visual(ws, col)?;
                let slot = ws.clip_matrix.slot(self.layer, col)?;
                let title = placement::pad_title(slot, desk.locale);
                Some((
                    pad,
                    format!(
                        "{:02}    {}",
                        col % DECK_COLUMNS + 1,
                        layer_strip::pad_caption(title, 151., 13.)
                    ),
                ))
            })
            .collect();
        let posters = !audio && desk.offer_page_posters();
        let empty = !audio && self.clip.is_none() && pads.is_empty() && !posters;
        if empty {
            return menu.item(
                context_ui::action(
                    p,
                    "icons/eye.svg",
                    desk.tr(crate::msg::outputs::NO_CLIPS_PREVIEW_LAYER),
                    "",
                )
                .disabled(true),
            );
        }
        if !pads.is_empty() {
            let weak = view.downgrade();
            menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/eye.svg")),
                desk.tr(crate::msg::outputs::PREVIEW_LAYER),
                window,
                cx,
                move |mut menu, _, _| {
                    let Some(view) = weak.upgrade() else {
                        return menu;
                    };
                    for (pad, name) in &pads {
                        let pad = *pad;
                        let item = PopupMenuItem::new(name.clone()).checked(Some(pad) == self.clip);
                        menu = menu.item(self.action(&view, item, move |this, _, _| {
                            if self.visual(&this.workspace, pad.1) == Some(pad)
                                && Some(pad) != self.clip
                            {
                                this.operator_preview(pad.0, pad.1);
                            }
                        }));
                    }
                    menu
                },
            );
        }
        let desk = view.read(cx);
        if let Some(pad) = self.clip {
            if desk.workspace.pad_address(Some(pad)).is_ok()
                && desk.workspace.slot_kind(pad.0, pad.1).is_some()
                && desk
                    .workspace
                    .clip_matrix
                    .slot(pad.0, pad.1)
                    .is_some_and(|s| s.has_media && s.offline_path.is_none())
            {
                let modifier = if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Ctrl+"
                };
                menu = menu.separator();
                for (command, icon, label, key) in [
                    (
                        PadAction::Properties,
                        "icons/sliders.svg",
                        desk.tr(crate::msg::shared::PROPERTIES),
                        "I",
                    ),
                    (
                        PadAction::Copy,
                        "icons/copy.svg",
                        desk.tr(crate::msg::shared::COPY),
                        "C",
                    ),
                ] {
                    // Shortcuts act on the edit cursor first, not always this preview.
                    let hint = if desk.workspace.pad_address(None).ok() == Some((pad.0, pad.1)) {
                        format!("{modifier}{key}")
                    } else {
                        String::new()
                    };
                    menu = menu.item(self.action(
                        view,
                        context_ui::action(p, icon, label, hint),
                        move |this, window, cx| {
                            this.run_pad_action(command, Some(pad), window, cx);
                        },
                    ));
                }
            }
        }
        if posters {
            menu = menu.item(self.action(
                view,
                context_ui::action(
                    p,
                    "icons/image.svg",
                    desk.tr(crate::msg::shared::FILL_MISSING_THUMBNAILS),
                    "",
                ),
                |this, window, cx| {
                    if this.offer_page_posters() {
                        this.page_posters(false, window, cx);
                    }
                },
            ));
        }
        if !audio && self.clip.is_some() {
            menu = menu.separator().item(self.action(
                view,
                context_ui::action(p, "icons/stop.svg", desk.tr(crate::msg::outputs::STOP_PREVIEW), ""),
                |this, _, _| {
                    this.launch.clear();
                    this.workspace.close_clip_preview();
                },
            ));
        }
        menu
    }
}

impl VoidCastStudioView {
    fn monitor_target(&self) -> Option<Target> {
        if !self.context_editable() || self.coach.active {
            return None;
        }
        Target::capture(&self.workspace)
    }

    pub(super) fn monitor_body(
        &self,
        body: Div,
        program: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let body = body.id(if program {
            "monitor-pgm-body"
        } else {
            "monitor-preview-body"
        });
        let Some(target) = self.monitor_target() else {
            return body;
        };
        if program && self.beginner_practice {
            return body;
        }
        let view = cx.weak_entity();
        body.studio_menu(cx, move |menu, window, cx| {
            let Some(view) = view.upgrade() else {
                return menu;
            };
            let desk = view.read(cx);
            if desk.monitor_target() != Some(target) || (program && desk.beginner_practice) {
                return menu;
            }
            if program {
                target.program_menu(menu, window, cx, &view)
            } else {
                target.preview_menu(menu, window, cx, &view)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_another_preview_does_not_trigger_and_playback_never_borrows_program() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 8, 1, "First").unwrap();
        ws.assign_slot_shader(0, 9, 2, "Second").unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let first = Target::capture(&ws).unwrap();
        assert!(!first.own_transport(&ws));
        let next = first.visual(&ws, 9).unwrap();
        assert!(first.visual(&ws, DECK_COLUMNS).is_none());
        ws.select_clip_for_preview(next.0, next.1).unwrap();
        let second = Target::capture(&ws).unwrap();
        assert_ne!(first, second);
        assert!(second.own_transport(&ws));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        ws.trigger_clip_live(0, 9).unwrap();
        assert!(!second.own_transport(&ws));
    }

    #[test]
    fn replacements_and_queued_transitions_invalidate_monitor_commands() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 8, 1, "First").unwrap();
        ws.select_clip_for_preview(0, 8).unwrap();
        let initial = Target::capture(&ws).unwrap();
        ws.clip_matrix.slot_mut(0, 8).unwrap().transport.generation += 1;
        let before = Target::capture(&ws).unwrap();
        assert_ne!(initial, before);
        ws.assign_slot_shader(0, 8, 2, "New").unwrap();
        assert_ne!(Target::capture(&ws), Some(before));
        assert!(!before.own_transport(&ws));
        ws.arena.take_target = Some((0, 8));
        assert!(Target::capture(&ws).is_none());
        ws.arena.take_target = None;
        ws.arena.audition.next_beat = true;
        assert!(Target::capture(&ws).is_none());
        ws.arena.audition.next_beat = false;
        ws.mode = StudioMode::OnAir;
        assert!(Target::capture(&ws).is_none());
    }
}
