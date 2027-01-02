//! Sound-card pads have no media path. The shelf stores local endpoints;
//! the show retains only the position and type of an unbound pad.
use super::*;

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn render_live_audio_shelf(
        &self,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let host = &self.network_panel.audio;
        let p = self.theme.palette;
        let english = self.prefs.english;
        let all = query.is_empty() || "音频 输入 麦克风 话筒 声卡 采集 系统声音 系统输出 应用声音 软件声音 软件音频 电脑声音 扬声器 回环 音频输出 audio sound output microphone mic mixer cdj denon input live app wasapi loopback".contains(query);
        let matches = |s: &Profile| {
            all || format!("{} {}", s.display_name(), source_details(s, english))
                .to_lowercase()
                .contains(query)
        };
        let entries = self.prefs.audio_inputs.iter().enumerate();
        let entries = entries.filter(|(_, s)| audio::Panel::available(s.backend));
        let has_sources = entries.clone().next().is_some();
        if !all && !entries.clone().any(|(_, s)| matches(s)) {
            return div();
        }
        let mut top = h_flex()
            .w_full()
            .items_center()
            .gap(px(5.))
            .flex_wrap()
            .child(
                self.heading(self.tr(crate::msg::inputs::AUDIO_INPUTS))
                    .text_size(px(12.)),
            )
            .child(div().flex_1());
        if host.source().is_some() {
            top = top.child(
                self.keycap("shelf-stop", self.tr(crate::msg::shared::STOP), false)
                    .px(px(7.))
                    .h(px(24.))
                    .text_size(px(11.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_audio_input();
                        cx.notify();
                    })),
            );
        }
        #[cfg(windows)]
        let mic = Backend::Microphone;
        #[cfg(target_os = "macos")]
        let mic = Backend::CoreAudio;
        let mut picks = h_flex().w_full().gap(px(4.)).items_center().flex_wrap();
        for (index, backend) in [mic, Backend::SystemOutput, Backend::AppOutput].into_iter().enumerate() {
            picks = picks.child(
                self.keycap(format!("shelf-input-{index}"), backend.label(english),
                    host.source().is_some_and(|s| s.backend == backend))
                    .px(px(7.)).h(px(28.)).text_size(px(11.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.audio_edit_allowed() {
                            this.show_drawer(Some(Drawer::Network), window, cx);
                            this.open_audio_choices(backend);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut shelf = v_flex()
            .w_full()
            .gap(px(6.))
            .rounded(px(5.))
            .bg(to_gpui_rgb(p.arena_well()))
            .p(px(7.))
            .child(top)
            .child(picks);
        if host.checking().is_some() || host.reconnect_option().is_some() {
            shelf = shelf.child(self.audio_switch_row(true, cx));
        }
        if let Some(source) = host.source() {
            let name = source.display_name();
            shelf = shelf
                .child(
                    self.body_text(format!("{} · {name}", self.audio_badge()))
                        .truncate()
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .text_size(px(11.)),
                )
                .child(self.render_audio_levels(false))
                .child(self.render_band_picker("shelf", cx));
        } else if !has_sources {
            shelf = shelf.child(
                self.body_text(self.tr(crate::msg::inputs::CHOOSE_SOURCE_THEN_START_BEAT_ANALYSIS))
                .text_size(px(11.)),
            );
        }
        let has_lane = STAGE_LAYERS
            .into_iter()
            .any(|l| self.workspace.track_role(l) == Some(TrackRole::Audio));
        if !has_lane && has_sources {
            let selected = self.workspace.arena.selected_layer;
            if let Some(n) = track_index_for_layer(selected).filter(|_| {
                self.gpu.live_input_layer() != Some(selected as u16)
                    && (0..self.workspace.stage_columns()).all(|c| {
                        self.workspace
                            .clip_matrix
                            .slot(selected as u16, c)
                            .is_some_and(|s| {
                                !s.has_media
                                    && !s.active
                                    && !s.persistent
                                    && s.offline_path.is_none()
                            })
                    })
            }) {
                let name = crate::msg::inputs::USE_EMPTY_L_AUDIO!(english, n + 1);
                shelf = shelf.child(
                    self.keycap("shelf-empty-lane", name, false)
                        .text_size(px(11.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.audio_edit_allowed()
                                && this.workspace.arena.selected_layer == selected
                                && this.gpu.live_input_layer() != Some(selected as u16)
                                && (0..this.workspace.stage_columns()).all(|c| {
                                    this.workspace
                                        .clip_matrix
                                        .slot(selected as u16, c)
                                        .is_some_and(|s| {
                                            !s.has_media
                                                && !s.active
                                                && !s.persistent
                                                && s.offline_path.is_none()
                                        })
                                })
                            {
                                if let Err(e) =
                                    this.workspace.set_track_role(selected, TrackRole::Audio)
                                {
                                    this.flash(e);
                                }
                                cx.notify();
                            }
                        })),
                );
            } else {
                shelf = shelf.child(
                    self.body_text(self.tr(crate::msg::inputs::NO_TRACK_NEEDED_PAD_CONTROL_CHANGE))
                    .text_size(px(10.5)),
                );
            }
        }
        for (i, input) in entries.filter(|(_, s)| matches(s)) {
            let current = host.source().is_some_and(|s| s.same_endpoint(input));
            let pending_remove = host
                .confirm_remove
                .as_ref()
                .is_some_and(|(s, t)| s == input && t.elapsed() < Duration::from_secs(4));
            let mut actions = h_flex().w_full().gap(px(4.)).flex_wrap();
            let activate = input.clone();
            let button = |suffix: &str, label: &'static str, active| {
                self.keycap(format!("live-input-{suffix}-{i}"), label, active)
                    .px(px(7.))
                    .h(px(25.))
                    .text_size(px(11.))
            };
            let is_running = current && !host.warm();
            let toggle = if is_running {
                self.tr(crate::msg::shared::STOP)
            } else if current || host.source().is_none() {
                self.tr(crate::msg::shared::ENABLE)
            } else {
                self.tr(crate::msg::inputs::SWITCH)
            };
            if audio::Panel::available(input.backend) {
                actions = actions.child(button("listen", toggle, is_running).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if is_running {
                            if this
                                .network_panel
                                .audio
                                .source()
                                .is_some_and(|s| s.same_endpoint(&activate))
                            {
                                this.stop_audio_input();
                            }
                        } else {
                            this.enable_audio_source(&activate, true);
                        }
                        cx.notify();
                    }),
                ));
            } else {
                actions = actions.child(
                    self.body_text(self.tr(crate::msg::inputs::BACKEND_NOT_INCLUDED)),
                );
            }
            if has_lane {
                let bind = input.clone();
                actions = actions.child(
                    button("bind", self.tr(crate::msg::inputs::ASSIGN_PAD), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.bind_audio_pad(&bind);
                            cx.notify();
                        }),
                    ),
                );
            }
            let edit = input.clone();
            let remove = input.clone();
            actions = actions
                .child(
                    button("edit", self.tr(crate::msg::inputs::EDIT), false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if this.audio_edit_allowed() && this.prefs.audio_inputs.contains(&edit)
                            {
                                this.network_panel.audio.edit(&edit);
                                this.show_drawer(Some(Drawer::Network), window, cx);
                            }
                        },
                    )),
                )
                .child(
                    button(
                        "remove",
                        if pending_remove {
                            self.tr(crate::msg::inputs::CONFIRM_SHELF)
                        } else {
                            self.tr(crate::msg::shared::REMOVE)
                        },
                        false,
                    )
                    .when(pending_remove, |b| {
                        b.text_color(to_gpui_rgb(p.arena_amber()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.commit_audio_source(remove.clone(), true);
                        cx.notify();
                    })),
                );
            shelf = shelf.child(
                v_flex()
                    .w_full()
                    .pt(px(6.))
                    .gap(px(3.))
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(input.display_name().to_owned()),
                    )
                    .child(
                        self.body_text(self.input_details(input))
                            .text_size(px(10.5)),
                    )
                    .child(actions),
            );
        }
        shelf
    }

    pub(in crate::gpui_app) fn render_audio_bus_inspector(&self, cx: &mut Context<Self>) -> Div {
        let source = self.network_panel.audio.source();
        let mut body = v_flex()
            .w_full()
            .gap(px(7.))
            .p(px(9.))
            .child(self.heading(self.tr(crate::msg::inputs::AUDIO_ANALYSIS_BUS)))
            .child(self.body_text(self.tr(crate::msg::inputs::VISUAL_CONTROL_ONLY_ONE_INPUT_AT)));
        if let Some(source) = source {
            body = body
                .child(self.body_text(source.display_name().to_owned()))
                .child(self.body_text(self.input_details(source)))
                .child(self.body_text(self.audio_badge()))
                .child(self.render_audio_levels(false));
        }
        body.child(
            self.keycap(
                "bus-shelf",
                self.tr(crate::msg::inputs::CHOOSE_AUDIO_INPUT),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.reveal_browser(ArenaBrowserTab::Sources);
                cx.notify();
            })),
        )
        .child(self.render_band_picker("audio-bus", cx))
        .child(self.render_beat_link("audio-bus-destination", cx))
    }

    pub(in crate::gpui_app) fn render_audio_inspector(&self, cx: &mut Context<Self>) -> Div {
        let Some((layer, col)) = self.workspace.edit_pad().or(self.workspace.arena.selected_clip) else {
            return div();
        };
        let Some(slot) = self.workspace.clip_matrix.slot(layer, col) else {
            return div();
        };
        let source = slot.audio_input.as_ref().and_then(|p| p.source.as_ref());
        let host = &self.network_panel.audio;
        let mut body = v_flex()
            .w_full()
            .p(px(9.))
            .gap(px(7.))
            .child(self.heading(self.tr(crate::msg::shared::AUDIO_PAD)));
        if let Some(source) = source {
            body = body
                .child(
                    self.body_text(source.display_name().to_owned())
                        .text_color(to_gpui_rgb(self.theme.palette.arena_text())),
                )
                .child(self.body_text(self.input_details(source)));
            #[cfg(target_os = "macos")]
            let needs_start = host.needs_output_start(source);
            #[cfg(not(target_os = "macos"))]
            let needs_start = false;
            let bypassed = self.workspace.arena.layer_strips[usize::from(layer)].bypassed;
            let offer_start = needs_start && !slot.active && !bypassed && self.can_edit_audio();
            let action = if offer_start {
                if host.source().is_some() {
                    self.tr(crate::msg::inputs::SWITCH_INPUT_SHELF)
                } else {
                    self.tr(crate::msg::inputs::ENABLE_INPUT)
                }
            } else if slot.active {
                self.tr(crate::msg::inputs::EJECT_PAD)
            } else {
                self.tr(crate::msg::inputs::TRIGGER_PAD)
            };
            // Separate control identity: a release on the old trigger must
            // never turn into permission to open a different audio tap.
            let action_id = if offer_start { "inspector-audio-enable" } else { "inspector-audio-trigger" };
            #[cfg(target_os = "macos")]
            let previous = host.source().cloned();
            #[cfg(target_os = "macos")]
            let binding = source.clone();
            let mut buttons = h_flex().w_full().gap(px(5.)).flex_wrap().child(
                self.keycap(action_id, action, slot.active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        #[cfg(target_os = "macos")]
                        if offer_start {
                            if this.can_edit_audio()
                                && readiness::can_enable_bound_output(
                                    &this.workspace, &this.network_panel.audio, (layer, col),
                                    &binding, previous.as_ref(),
                                )
                            {
                                // Same explicit activation as Sources. A
                                // separate, deliberate hit takes pad control.
                                this.enable_audio_source(&binding, true);
                            }
                            cx.notify();
                            return;
                        }
                        if this.workspace.arena.selected_clip == Some((layer, col))
                            && !this
                                .maybe_arm_midi(MidiTarget::ClipTrigger(layer.into(), col.into()))
                        {
                            this.fire_live_pad(layer, col);
                        }
                        cx.notify();
                    })),
            );
            if host.source().is_some_and(|s| s.same_endpoint(source)) {
                buttons = buttons.child(
                    self.keycap(
                        "inspector-input-stop",
                        self.tr(crate::msg::shared::STOP_INPUT_CONTROLS),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_audio_input();
                        cx.notify();
                    })),
                );
                body = body
                    .child(self.body_text(self.audio_badge()))
                    .child(self.render_audio_levels(false));
            } else if needs_start {
                body = body.child(self.body_text(if bypassed {
                    self.tr(crate::msg::inputs::LAYER_BYPASSED_ENABLE_INPUT_AGAIN_AFTER)
                } else if !source.continuous {
                    self.tr(crate::msg::inputs::ENABLE_CHECK_METER_THEN_HIT_PAD_SHELF)
                } else {
                    self.tr(crate::msg::inputs::ENABLE_CHECK_METER_THEN_HIT_PAD)
                }));
            } else if slot.active {
                body = body.child(self.body_text(self.tr(crate::msg::inputs::LAYER_BYPASSED_UNBYPASS_START_ANALYSIS)));
            }
            body = body.child(buttons);
        } else if slot.audio_input.is_none() {
            body = body.child(self.body_text(self.tr(crate::msg::inputs::ADD_INPUT_F8_THEN_CHOOSE_ASSIGN)));
        } else {
            body = body.child(self.body_text(self.tr(crate::msg::inputs::SHOWS_STORE_ONLY_PAD_POSITIONS_SOURCES)));
        }
        body = body.child(
            self.keycap(
                "inspect-input-library",
                self.tr(crate::msg::inputs::AUDIO_SOURCES),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.reveal_browser(ArenaBrowserTab::Sources);
                cx.notify();
            })),
        );
        // One control surface per bus. In a compact layout the mixer may be
        // hidden, in which case the selected pad still owns the quick controls.
        let mixer_open = self.prefs.arrangement().visible
            [crate::preferences::Panel::Mixer as usize]
            && matches!(
                self.workspace.arena.inspector_tab,
                ArenaInspectorTab::Layer | ArenaInspectorTab::NodeGraph
            )
            && self
                .workspace
                .track_role(self.workspace.arena.selected_layer as u16)
                == Some(TrackRole::Audio);
        if !mixer_open {
            body = body
                .child(self.body_text(self.tr(crate::msg::inputs::BEAT_RESPONSE)))
                .child(self.render_band_picker("audio-pad", cx))
                .child(self.render_beat_link("audio-pad-destination", cx));
        }
        div().size_full().child(
            div()
                .id("audio-pad-controls")
                .size_full()
                .overflow_y_scrollbar()
                .child(body),
        )
    }
}
