//! F8 keeps discovery, preview and take as distinct, reversible operations.
use super::*;
use routing::network_row;

impl VoidCastStudioView {
    fn may_edit_ndi_input(&self) -> bool {
        self.drawer == Some(Drawer::Network)
            && self.network_panel.section.video()
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && self.capture_path.is_none()
            && !self.beginner_practice
            && !self.emergency_cut_latched
            && !self.show_panel.busy()
            && !self.show_guard.reviewing()
    }

    pub(in crate::gpui_app) fn ndi_filter_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(filter) = &self.network_panel.ndi_input.filter else {
            return false;
        };
        if !filter.field.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        // Keep typing and IME in the field, never hit a pad behind F8.
        if event.keystroke.key == "escape" {
            self.network_panel.ndi_input.filter = None;
            self.focus_handle.focus(window);
            cx.stop_propagation();
            cx.notify();
        }
        true
    }

    fn find_ndi_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_component::input::InputEvent;
        let state = &self.network_panel.ndi_input;
        if !self.may_edit_ndi_input() || state.busy() {
            return;
        }
        let Some(dir) = state.directory.as_deref().filter(|d| !d.sources.is_empty()) else {
            return;
        };
        let placeholder = self.tr(crate::msg::inputs::FILTER_BY_SOURCE_NAME);
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .validate(|s, _| s.len() <= 128)
        });
        let matches = (0..dir.sources.len()).collect();
        self.network_panel.ndi_input.filter = Some(SourceFilter {
            field: field.clone(),
            matches,
        });
        cx.subscribe_in(
            &field,
            window,
            |this, field, event: &InputEvent, window, cx| {
                if !this.may_edit_ndi_input() {
                    return;
                }
                let panel = &mut this.network_panel.ndi_input;
                let Some(dir) = panel.directory.as_deref() else {
                    return;
                };
                let Some(search) = panel.filter.as_mut().filter(|s| s.field == *field) else {
                    return;
                };
                match event {
                    InputEvent::Change => {
                        search.matches = filter_sources(dir, field.read(cx).value().as_ref());
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary: false }
                        if field.read(cx).focus_handle(cx).is_focused(window) =>
                    {
                        if let [index] = search.matches.as_slice() {
                            if let Some(source) = dir.sources.get(*index) {
                                let id = source.id.clone();
                                panel.select(&id);
                                this.focus_handle.focus(window);
                                cx.notify();
                            }
                        }
                    }
                    _ => {}
                }
            },
        )
        .detach();
        field.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn ndi_results(&self, filter: &SourceFilter, dir: &Directory, cx: &mut Context<Self>) -> Div {
        let panel = &self.network_panel.ndi_input;
        let mut rows = v_flex().w_full().min_w_0().gap(px(4.)).child(
            network_row()
                .items_center()
                .child(self.heading(self.tr(crate::msg::inputs::FIND_SOURCE)))
                .child(self.browser_filter_for(&filter.field).flex_1().min_w_0())
                .child(
                    self.body_text(format!("{} / {}", filter.matches.len(), dir.sources.len()))
                        .flex_shrink_0(),
                )
                .child(
                    self.keycap("ndi-search-close", self.tr(crate::msg::shared::BACK), false)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.network_panel.ndi_input.filter = None;
                            this.focus_handle.focus(window);
                            cx.notify();
                        })),
                ),
        );
        for &index in filter.matches.iter().take(4) {
            let source = &dir.sources[index];
            let id = source.id.clone();
            let expected = filter.field.clone();
            let label = source.name.clone();
            rows = rows.child(
                self.keycap(
                    format!("ndi-match-{index}"),
                    format!("{:02}", index + 1),
                    panel.selected == Some(index),
                )
                .w_full()
                .min_w_0()
                .justify_start()
                .gap(px(10.))
                .child(div().min_w_0().flex_1().truncate().child(label.clone()))
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.may_edit_ndi_input()
                        && this
                            .network_panel
                            .ndi_input
                            .filter
                            .as_ref()
                            .is_some_and(|s| {
                                s.field == expected && s.matches.iter().take(4).any(|&i| i == index)
                            })
                    {
                        this.network_panel.ndi_input.select(&id);
                        this.focus_handle.focus(window);
                        cx.notify();
                    }
                })),
            );
        }
        if filter.matches.is_empty() {
            rows = rows.child(self.body_text(self.tr(crate::msg::inputs::NO_MATCHES_TRY_ANOTHER_NAME)));
        } else if filter.matches.len() > 4 {
            rows = rows.child(self.body_text(self.tr(crate::msg::inputs::SHOWING_FOUR_MATCHES_ADD_ANOTHER_WORD)));
        }
        rows
    }

    fn begin_ndi_input(&mut self, receive: bool) {
        if !self.may_edit_ndi_input() || self.network_panel.ndi_input.busy() {
            return;
        }
        let ip = self.prefs.network.ndi;
        if self.network_panel.draft.ndi != ip {
            self.flash(self.tr(crate::msg::inputs::APPLY_INTERFACE_CHANGE_FIRST));
            return;
        }
        if self.network_panel.ndi_scanning() || !self.network_panel.can_start_ndi(ip) {
            self.flash(self.tr(crate::msg::inputs::REFRESH_ADAPTERS_CHECK_NDI_RUNTIME));
            return;
        }
        // Searching never claims the live layer or the F8 monitor.
        if receive {
            #[cfg(windows)]
            if self.network_panel.capture.busy() {
                self.flash(self.tr(crate::msg::inputs::STOP_LOCAL_SPOUT_INPUT_FIRST));
                return;
            }
            #[cfg(any(windows, target_os = "macos"))]
            if self.network_panel.spout.receiving() {
                self.flash(self.tr(crate::msg::inputs::STOP_LOCAL_SPOUT_INPUT_FIRST));
                return;
            }
            if self.gpu.live_input_layer().is_some() {
                self.flash(self.tr(crate::msg::inputs::STOP_CURRENT_LIVE_INPUT_FIRST));
                return;
            }
            if self.network_panel.ndi_input.source().is_none() {
                self.flash(self.tr(crate::msg::inputs::SELECT_NDI_SOURCE_FIRST));
                return;
            }
        }
        self.network_panel.meter.cancel();
        self.network_panel.ndi_input.start(ip, receive);
    }

    fn toggle_ndi_layer(&mut self, intent: TakeIntent) {
        if !self.may_edit_ndi_input() {
            return;
        }
        if self.workspace.arena.take_active
            || self.workspace.arena.freeze_hold
            || self.gpu.waiting_for_scene()
        {
            self.flash(self.tr(crate::msg::inputs::FINISH_TRANSITION_RELEASE_FREEZE_FIRST));
            return;
        }
        self.poll_ndi_input();
        let sessions = self.output_sessions();
        let panel = &mut self.network_panel.ndi_input;
        if !panel.receiving() || panel.intent(sessions) != intent {
            return;
        }
        if !panel.attached && !accepts_video(&self.workspace, panel.layer) {
            self.flash(self.tr(crate::msg::shared::CHOOSE_MATERIAL_OVERLAY_LAYER));
            return;
        }
        let ok = panel.route(&mut self.gpu, sessions);
        panel.reviewed = panel.confirm.map(|_| {
            (
                self.workspace.arena.project_generation,
                super::super::output_settings::OutputLayers::capture(&self.workspace),
            )
        });
        if !ok {
            self.flash(self.tr(crate::msg::inputs::WAIT_STABLE_PICTURE));
        }
    }

    fn ndi_runtime_action(&mut self, cx: &mut Context<Self>) {
        if self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.has_outputs()
            || self.network_panel.ndi_input.busy()
            || self.beginner_practice
            || self.emergency_cut_latched
        {
            self.flash(self.tr(crate::msg::inputs::STOP_INPUTS_OUTPUTS_STUDIO_BEFORE_INSTALLATION));
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            if self.network_panel.ndi_input.opening_runtime {
                return;
            }
            self.network_panel.ndi_input.opening_runtime = true;
            cx.spawn(async move |view, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async { runtime::launch() })
                    .await;
                let _ = view.update(cx, |this, cx| {
                    this.network_panel.ndi_input.opening_runtime = false;
                    if this.workspace.mode == StudioMode::Authoring
                        && this.preflight.is_none()
                        && !this.has_outputs()
                    {
                        match result {
                            runtime::Outcome::NotBundled => {
                                #[cfg(windows)]
                                cx.open_url("https://ndi.link/NDIRedistV6");
                                #[cfg(target_os = "macos")]
                                cx.open_url("https://ndi.link/NDIRedistV6Apple");
                            }
                            runtime::Outcome::Opened => this.flash(this.tr(crate::msg::inputs::REFRESH_AFTER_INSTALLATION_FINISHES)),
                            runtime::Outcome::Failed => this.flash(this.tr(crate::msg::inputs::SETUP_UNAVAILABLE_SELECT_NDI_MARK_GET)),
                            runtime::Outcome::Cancelled => (),
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        cx.open_url("https://ndi.video/");
    }

    pub(in crate::gpui_app) fn ndi_heading(&self, id: &'static str, label: &'static str) -> Div {
        let p = self.theme.palette;
        h_flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id(SharedString::from(format!("ndi-mark-{id}")))
                    .cursor_pointer()
                    .rounded(px(4.))
                    .px(px(5.))
                    .py(px(2.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .child("NDI®")
                    .on_click(|_, _, cx| cx.open_url("https://ndi.video/")),
            )
            .child(self.heading(label))
    }

    pub(in crate::gpui_app) fn ndi_links(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let row = h_flex();
        let needed = !self.beginner_practice
            && !self.network_panel.ndi_scanning()
            && self
                .network_panel
                .ndi_inventory()
                .is_ok_and(|inv| !inv.ndi_available);
        let label = self.tr(crate::msg::inputs::INSTALL_RUNTIME);
        #[cfg(any(windows, target_os = "macos"))]
        let label = if self.network_panel.ndi_input.opening_runtime {
            self.tr(crate::msg::inputs::CHECKING)
        } else {
            label
        };
        row.when(needed, |row| {
            row.child(
                self.keycap(format!("ndi-get-{id}"), label, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ndi_runtime_action(cx);
                        cx.notify();
                    })),
            )
        })
    }

    fn ndi_picker_row(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.network_panel.ndi_input;
        if let (Some(filter), Some(dir)) = (&state.filter, &state.directory) {
            return self.ndi_results(filter, dir, cx);
        }
        let revision = state.revision;
        let mut row = network_row().items_center().child(
            self.ndi_port_label(self.tr(crate::msg::inputs::VIDEO_INPUT)),
        );
        if let Some(run) = &state.active {
            let started = run.started;
            let title = if !state.receiving() {
                #[cfg(target_os = "macos")]
                let waiting = state
                    .active
                    .as_ref()
                    .is_some_and(Worker::waiting_for_network);
                #[cfg(not(target_os = "macos"))]
                let waiting = false;
                if waiting {
                    self.tr(crate::msg::inputs::WAITING_LOCAL_NETWORK_ACCESS)
                } else {
                    self.tr(crate::msg::inputs::LOOKING_SOURCES_UI)
                }
            } else if state.last.is_none() {
                self.tr(crate::msg::inputs::WAITING_VIDEO_UI)
            } else if state.hold_left().is_some() {
                self.tr(crate::msg::inputs::HOLDING_LAST_FRAME)
            } else if state.attached {
                self.tr(crate::msg::inputs::ROUTED)
            } else {
                self.tr(crate::msg::shared::PREVIEW_ONLY)
            };
            let p = self.theme.palette;
            let status_color = if state.hold_left().is_some() {
                p.arena_amber_text()
            } else if state.attached || state.ready() {
                p.arena_teal_bright()
            } else {
                p.arena_muted()
            };
            let label = state.source().map_or_else(String::new, |s| s.name.clone());
            return row
                .child(
                    self.body_text(title)
                        .flex_shrink_0()
                        .text_color(to_gpui_rgb(status_color)),
                )
                .child(
                    self.body_text(label.clone())
                        .id("ndi-live-name")
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                        }),
                )
                .child(
                    self.keycap(
                        "ndi-receive-stop",
                        if state.receiving() {
                            self.tr(crate::msg::shared::STOP_INPUT)
                        } else {
                            self.tr(crate::msg::shared::CANCEL)
                        },
                        false,
                    )
                    .checked_press(
                        ("stop-ndi", started),
                        cx,
                        move |this, _, _, cx| {
                            if this.workspace.mode == StudioMode::Authoring
                                && this.preflight.is_none()
                                && this
                                    .network_panel
                                    .ndi_input
                                    .active
                                    .as_ref()
                                    .is_some_and(|w| w.started == started)
                            {
                                this.network_panel.ndi_input.stop(&mut this.gpu);
                            }
                            cx.notify();
                        },
                    ),
                );
        }
        let count = state.directory.as_ref().map_or(0, |d| d.sources.len());
        let title = state.source().map(|s| s.name.clone()).unwrap_or_else(|| {
            if state.busy() {
                self.tr(crate::msg::inputs::STOPPING).into()
            } else if state.directory.is_none() {
                #[cfg(target_os = "macos")]
                if state.issue == Some(Issue::LocalNetwork) {
                    return self
                        .tr(crate::msg::inputs::LOCAL_NETWORK_ACCESS_REQUIRED)
                        .into();
                }
                self.tr(crate::msg::inputs::REFRESH_FIND_NETWORK_VIDEO)
                .into()
            } else if count == 0 {
                #[cfg(target_os = "macos")]
                let empty = self.tr(crate::msg::inputs::NO_SOURCES_FOUND);
                #[cfg(not(target_os = "macos"))]
                let empty = self.tr(crate::msg::inputs::NO_SOURCES_CHECK_SENDER_INTERFACE);
                empty.into()
            } else {
                format!("{} ({count})", self.tr(crate::msg::inputs::SELECT_SOURCE))
            }
        });
        if let Some(dir) = state
            .directory
            .as_ref()
            .filter(|_| count > 0 && !state.busy())
        {
            let view = cx.weak_entity();
            let choices = Arc::clone(dir);
            let current = state.selected;
            let menu_return = self.focus_handle.clone();
            row = row.child(
                self.network_picker("ndi-selector", title, self.route_picker_width(305.), false, cx)
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.action_context(menu_return.clone());
                        menu = menu.min_w(px(360.)).max_w(px(520.)).scrollable(true);
                        for (index, source) in choices.sources.iter().enumerate() {
                            let view = view.clone();
                            let id = source.id.clone();
                            menu = menu.item(
                                routing::network_choice(format!(
                                    "{:02}  {}",
                                    index + 1,
                                    source.name
                                ))
                                .checked(current == Some(index))
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if this.may_edit_ndi_input()
                                            && this.network_panel.ndi_input.revision == revision
                                        {
                                            this.network_panel.ndi_input.select(&id);
                                        }
                                        this.focus_handle.focus(window);
                                        cx.notify();
                                    });
                                }),
                            );
                        }
                        menu
                    }),
            );
            if count > 4 {
                row = row.child(
                    self.keycap("ndi-find", self.tr(crate::msg::shared::FIND), false)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.find_ndi_source(window, cx)),
                        ),
                );
            }
        } else {
            row = row.child(self.body_text(title).min_w_0().flex_1());
        }
        row = row.child(div().flex_1()).child(
            self.keycap("ndi-sources", self.tr(crate::msg::inputs::REFRESH_SOURCES), false)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.begin_ndi_input(false);
                    cx.notify();
                })),
        );
        if state.source().is_some() && !state.busy() {
            let label = if matches!(
                state.issue,
                Some(Issue::NoFrames | Issue::Lost | Issue::Timeout)
            ) {
                self.tr(crate::msg::inputs::RETRY_PREVIEW)
            } else {
                self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW)
            };
            row = row.child(
                self.keycap("ndi-preview", label, true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.network_panel.ndi_input.revision == revision {
                            this.begin_ndi_input(true);
                            cx.notify();
                        }
                    })),
            );
        }
        row
    }

    fn ndi_preview_row(&self, frame: &Frame, cx: &mut Context<Self>) -> Div {
        let state = &self.network_panel.ndi_input;
        let mut monitor = div()
            .flex_shrink_0()
            .w(px(192.))
            .h(px(108.))
            .bg(gpui::rgb(0x060708))
            .overflow_hidden();
        if let Some(image) = &self.gpu.input_monitor {
            monitor = monitor.child(
                self.gpu.monitors.image(image.clone(), false),
            );
        }
        let intent = state.intent(self.output_sessions());
        let confirm = intent.confirmation.is_some();
        let hold = state.hold_left();
        let ready = state.ready();
        let mut actions = h_flex().w_full().min_w_0().flex_wrap().gap(px(6.));
        for index in 0..STAGE_LAYERS.len() {
            let enabled = accepts_video(&self.workspace, index);
            let btn = self.keycap(
                format!("ndi-layer-{index}"),
                format!("L{}", index + 1),
                state.layer == index,
            );
            if state.attached && index != state.layer {
                continue;
            }
            actions = actions.child(btn.opacity(if enabled { 1. } else { 0.45 }).on_click(
                cx.listener(move |this, _, _, cx| {
                    if this.may_edit_ndi_input()
                        && !this.network_panel.ndi_input.attached
                        && this.network_panel.ndi_input.revision == intent.revision
                    {
                        if accepts_video(&this.workspace, index) {
                            this.network_panel.ndi_input.layer = index;
                            this.network_panel.ndi_input.confirm = None;
                        } else {
                            this.flash(this.tr(crate::msg::shared::CHOOSE_MATERIAL_OVERLAY_LAYER));
                        }
                        cx.notify();
                    }
                }),
            ));
        }
        let layer = state.layer;
        let routed = state.attached;
        let action = if hold.is_some() {
            self.tr(crate::msg::inputs::RESTORE_LAYER).to_owned()
        } else if routed {
            self.tr(crate::msg::inputs::BACK_PREVIEW).to_owned()
        } else if confirm {
            format!("{} L{}", self.tr(crate::msg::inputs::CONFIRM), layer + 1)
        } else {
            format!("{} L{}", self.tr(crate::msg::inputs::ROUTE), layer + 1)
        };
        actions = actions.child(
            self.keycap("ndi-route", action, routed || confirm)
                .opacity(
                    if routed || (ready && accepts_video(&self.workspace, layer)) {
                        1.
                    } else {
                        0.45
                    },
                )
                .checked_press(
                    (
                        intent,
                        ready || routed,
                        (!routed).then(|| {
                            (
                                self.workspace.arena.project_generation,
                                super::super::output_settings::OutputLayers::capture(
                                    &self.workspace,
                                ),
                            )
                        }),
                    ),
                    cx,
                    move |this, (_, actionable, picture), _, _| {
                        if *actionable
                            && picture.is_none_or(|(generation, layers)| {
                                this.workspace.arena.project_generation == generation
                                    && super::super::output_settings::OutputLayers::capture(
                                        &this.workspace,
                                    ) == layers
                            })
                        {
                            this.toggle_ndi_layer(intent);
                        }
                    },
                ),
        );
        let note = if hold.is_some() {
            if state.terminal_loss {
                self.tr(crate::msg::inputs::RECEIVER_STOPPED_LAYER_WILL_RETURN_WHEN)
            } else {
                self.tr(crate::msg::inputs::VIDEO_RESUMES_IF_RETURNS_TIME_OTHERWISE)
            }
        } else if routed {
            self.tr(crate::msg::inputs::DISCONNECT_RESTORES_LAYER_QUEUED_FRAMES_WILL)
        } else if !ready {
            self.tr(crate::msg::inputs::WAITING_CONSECUTIVE_VIDEO_FRAMES_BEFORE_ROUTING)
        } else if !accepts_video(&self.workspace, layer) {
            self.tr(crate::msg::shared::CHOOSE_MATERIAL_OVERLAY_LAYER)
        } else if confirm {
            self.tr(crate::msg::inputs::OUTPUT_LIVE_CONFIRM_WITHIN_5_SECONDS)
        } else {
            self.tr(crate::msg::inputs::SWITCHING_TABS_CLOSING_ENDS_PREVIEW_ONLY)
        };
        let [w, h] = frame.size;
        let p = self.theme.palette;
        let mut status = format!("{w} × {h}");
        if let Some(left) = hold {
            status.push_str(&format!(
                "  ·  {} {:.1} s",
                self.tr(crate::msg::inputs::RESTORE),
                left.as_secs_f32()
            ));
        } else if frame.arrived.elapsed() >= FRESH {
            status.push_str(self.tr(crate::msg::inputs::WAITING_VIDEO));
        } else if let Some((_, rate)) = state
            .measured_input()
            .filter(|(size, _)| *size == frame.size)
        {
            status.push_str(&format!("  ·  {rate:.1} fps"));
        }
        if routed && hold.is_none() {
            status.push_str(&format!(
                "  ·  {} {:.1} s",
                self.tr(crate::msg::inputs::HOLD_LOSS),
                state.hold.duration().as_secs_f32()
            ));
        }
        let mut controls = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(7.))
            .child(
                self.body_text(status)
                    .text_color(to_gpui_rgb(if hold.is_some() || confirm {
                        p.arena_amber_text()
                    } else {
                        p.arena_text()
                    })),
            )
            .child(actions);
        if !routed {
            let mut policy = h_flex().items_center().flex_wrap().gap(px(5.)).child(
                self.body_text(self.tr(crate::msg::inputs::HOLD_LOSS_UI))
                    .whitespace_nowrap()
                    .flex_shrink_0(),
            );
            for (i, mode) in [
                LossHold::Brief,
                LossHold::Normal,
                LossHold::Three,
                LossHold::Five,
            ]
            .into_iter()
            .enumerate()
            {
                policy = policy.child(
                    self.keycap(
                        format!("ndi-hold-{i}"),
                        format!("{} s", mode.duration().as_secs_f32()),
                        state.hold == mode,
                    )
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.may_edit_ndi_input() {
                            let panel = &mut this.network_panel.ndi_input;
                            if panel.revision == intent.revision
                                && panel.receiving()
                                && !panel.attached
                                && panel.hold != mode
                            {
                                panel.hold = mode;
                                panel.cancel_take();
                                cx.notify();
                            }
                        }
                    })),
                );
            }
            controls = controls.child(policy);
        }
        network_row()
            .gap(px(12.))
            .items_center()
            .child(monitor)
            .child(controls.child(self.body_text(note)))
    }

    pub(in crate::gpui_app) fn ndi_input_controls(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.network_panel.ndi_input;
        let mut rows = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(8.))
            .child(self.ndi_picker_row(cx));
        if let Some(frame) = &state.last {
            rows = rows.child(self.ndi_preview_row(frame, cx));
        } else if let Some(run) = state.active.as_ref().filter(|run| run.receive) {
            let elapsed = run.started.elapsed().min(START_TIMEOUT);
            rows = rows.child(
                network_row()
                    .items_center()
                    .child(self.body_text(self.tr(crate::msg::inputs::PREVIEW_FIRST_CHOOSE_LAYER_BEFORE_ROUTING)))
                    .child(
                        div()
                            .flex_1()
                            .h(px(4.))
                            .rounded(px(2.))
                            .overflow_hidden()
                            .bg(to_gpui_rgb(self.theme.palette.arena_control()))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(
                                        elapsed.as_secs_f32() / START_TIMEOUT.as_secs_f32(),
                                    ))
                                    .bg(to_gpui_rgb(self.theme.palette.arena_teal())),
                            ),
                    )
                    .child(self.body_text(format!(
                        "{} / {} s",
                        elapsed.as_secs(),
                        START_TIMEOUT.as_secs()
                    ))),
            );
        } else if state.missing
            && state.filter.is_none()
            && state.issue.is_none()
            && state
                .directory
                .as_ref()
                .is_some_and(|dir| !dir.sources.is_empty())
        {
            rows = rows.child(
                self.body_text(self.tr(crate::msg::inputs::PREVIOUS_SOURCE_MISSING_SELECT_ANOTHER_SOURCE))
                .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
            );
        }
        // macOS may report a ready browser while the consent prompt is
        // still pending. Don't infer a denial from an empty source list.
        #[cfg(target_os = "macos")]
        if state.issue.is_none()
            && !state.busy()
            && state
                .directory
                .as_ref()
                .is_some_and(|d| d.sources.is_empty())
        {
            rows = rows.child(
                self.body_text(self.tr(crate::msg::inputs::CHECK_SENDER_INTERFACE_SYSTEM_SETTINGS_PRIVACY))
                .w_full()
                .text_color(to_gpui_rgb(self.theme.palette.arena_muted())),
            );
        }
        if let Some(issue) = state.issue {
            let message = match issue {
                #[cfg(target_os = "macos")]
                Issue::LocalNetwork => self.tr(crate::msg::inputs::ALLOW_EDITION_VOIDCAST_SYSTEM_SETTINGS_PRIVACY),
                Issue::Start => self.tr(crate::msg::inputs::CANT_START_NDI_CHECK_RUNTIME_INTERFACE),
                Issue::Timeout => self.tr(crate::msg::inputs::CONNECTION_TIMED_OUT_REFRESH_SOURCES),
                Issue::Invalid => self.tr(crate::msg::inputs::INVALID_INPUT_CHECK_SOURCE_RESOLUTION_HELPER),
                Issue::NoFrames => self.tr(crate::msg::inputs::NO_FRAMES_CHECK_SENDER_PREVIEW_AGAIN),
                Issue::Lost => self.tr(crate::msg::inputs::SIGNAL_LOST_PREVIEW_AGAIN),
                Issue::Route => self.tr(crate::msg::inputs::LAYER_UNAVAILABLE_SELECT_MATERIAL_OVERLAY_LAYER),
                Issue::Size => self.tr(crate::msg::inputs::UNSUPPORTED_VIDEO_SIZE_LOWER_SENDER_RESOLUTION),
            };
            rows = rows.child(
                self.body_text(message)
                    .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
            );
        } else if state.directory.as_ref().is_some_and(|list| list.truncated) {
            rows = rows.child(
                self.body_text(self.tr(crate::msg::inputs::SHOWING_FIRST_128_SOURCES)),
            );
        }
        rows
    }
}
