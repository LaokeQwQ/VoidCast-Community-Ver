use super::*;

mod virtual_window;

// Windowed outputs can be resized freely. Only warn for fullscreen, where
// Program is contained (never stretched) inside the physical display.
fn letterboxed([w, h]: [u32; 2], [x, y]: [u32; 2]) -> bool {
    if w == 0 || h == 0 || x == 0 || y == 0 {
        return false;
    }
    let (a, b) = (u64::from(w) * u64::from(y), u64::from(x) * u64::from(h));
    // Ignore differences from e.g. a logical 1366×768 panel.
    a.abs_diff(b) > a.max(b) / 100
}

impl VoidCastStudioView {
    fn transport_button(
        &self,
        id: impl Into<SharedString>,
        title: &'static str,
        action: Action,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let request = self.output_request(action);
        let enabled = self.accepts_output_request(&request, cx);
        let active = self
            .output_settings
            .pending
            .as_ref()
            .is_some_and(|p| p.current(&request, Instant::now()));
        self.output_button(id, title, active, enabled)
            .when(enabled, |b| {
                b.checked_press(request, cx, |this, request, window, cx| {
                    if window.is_window_active() && this.accepts_output_request(request, cx) {
                        let operator_screen = matches!(
                            &request.action,
                            Action::Fullscreen(target)
                                if window.display(cx).is_none_or(|d| d.id() == target.id)
                        );
                        this.network_panel.cancel_ndi_actions();
                        this.output_settings.pending = Some(Pending {
                            request: request.clone(),
                            issued: Instant::now(),
                            operator_screen,
                        });
                        cx.notify();
                    }
                })
            })
    }

    fn confirmation(&self, channel: Channel, cx: &mut Context<Self>) -> Option<Div> {
        let ticket = self.output_settings.pending.clone()?;
        let request = &ticket.request;
        if request.action.channel() != channel
            || !ticket.current(request, Instant::now())
            || !self.accepts_output_request(request, cx)
        {
            return None;
        }
        let starts = request.action.starts();
        let destination = match &request.action {
            Action::Window(d) => format!(
                "{} {} · {}",
                self.tr(crate::msg::output_settings::DISPLAY),
                d.index + 1,
                self.tr(crate::msg::output_settings::WINDOW)
            ),
            Action::Fullscreen(d) => format!(
                "{} {} · {}",
                self.tr(crate::msg::output_settings::DISPLAY),
                d.index + 1,
                self.tr(crate::msg::shared::FULLSCREEN)
            ),
            Action::CloseStage => self
                .tr(crate::msg::output_settings::CLOSE_STAGE_OUTPUT)
                .to_owned(),
            Action::Spout { start: false } => self.tr(crate::msg::output_settings::STOP_SPOUT).to_owned(),
            Action::Spout { start: true } => spout::BRAND.to_owned(),
            Action::Ndi { start: false, .. } => self.tr(crate::msg::output_settings::STOP_NDI).to_owned(),
            Action::Ndi { start: true, ip } => format!(
                "NDI · {}",
                if ip.is_unspecified() {
                    self.tr(crate::msg::output_settings::AUTOMATIC_ADAPTER).to_owned()
                } else {
                    ip.to_string()
                }
            ),
        };
        let [w, h] = request.size;
        let target = if starts {
            format!("{destination}   ·   {w}×{h}   ·   {} ms", request.delay)
        } else {
            destination
        };
        let picture = if starts {
            self.output_picture_note()
        } else {
            None
        };
        let scaling = match &request.action {
            Action::Fullscreen(d) if letterboxed(request.size, [d.width, d.height]) => {
                Some(self.tr(crate::msg::output_settings::FULLSCREEN_WILL_HAVE_BLACK_BARS_PRESERVE))
            }
            Action::Fullscreen(d) if d.pixel_size().is_none() => Some(self.tr(crate::msg::output_settings::ONLY_LOGICAL_DIMENSIONS_ARE_AVAILABLE_CHECK)),
            Action::Fullscreen(d) if d.pixel_size() != Some(request.size) => Some(self.tr(crate::msg::output_settings::PROGRAM_WILL_SCALE_FIT_DISPLAY)),
            _ => None,
        };
        let caption = if starts {
            self.tr(crate::msg::output_settings::START_OUTPUT)
        } else {
            self.tr(crate::msg::output_settings::STOP_OUTPUT)
        };
        let warning = if ticket.operator_screen {
            Some(self.tr(crate::msg::output_settings::FULLSCREEN_MAY_COVER_CONSOLE_PRESS_ESC))
        } else if matches!(request.action, Action::Ndi { start: true, .. }) {
            Some(self.tr(crate::msg::output_settings::RECEIVERS_NETWORK_CAN_SEE_PROGRAM))
        } else {
            None
        };
        Some(
            v_flex()
                .gap(px(6.))
                .w_full()
                .p(px(10.))
                .rounded(px(8.))
                .bg(to_gpui_rgb(self.theme.palette.arena_well()))
                .child(self.heading(target))
                .when_some(warning, |row, text| row.child(self.output_note(text, true)))
                .when_some(picture, |row, text| row.child(self.output_note(text, true)))
                .when_some(scaling, |row, text| row.child(self.output_note(text, true)))
                .child(
                    h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            self.output_button("output-confirm", caption, true, true)
                                .checked_press(ticket, cx, |this, ticket, window, cx| {
                                    this.confirm_output(ticket, window, cx);
                                }),
                        )
                        .child(
                            self.output_button(
                                "output-cancel",
                                self.tr(crate::msg::shared::CANCEL),
                                false,
                                true,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.output_settings.cancel();
                                cx.notify();
                            })),
                        ),
                ),
        )
    }

    fn display_name(&self, display: &DisplayTarget) -> String {
        let role = if display.primary() {
            self.tr(crate::msg::output_settings::PRIMARY)
        } else {
            self.tr(crate::msg::output_settings::DISPLAY)
        };
        let unit = if display.pixel_size().is_some() {
            "px"
        } else {
            self.tr(crate::msg::output_settings::LOGICAL)
        };
        format!(
            "{role} {}    {}×{} {unit}",
            display.index + 1,
            display.width,
            display.height
        )
    }

    pub(super) fn stage_card(&self, cx: &mut Context<Self>) -> Div {
        let stage = &self.stage_output;
        let open = stage.is_open();
        let pinned = stage.is_topmost();
        let mut displays = enumerate_displays(cx);
        let virtual_controls = !self.beginner_practice
            && !stage.is_fullscreen()
            && (open || !displays.is_empty());
        let mut header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(6.))
            .child(self.heading(self.tr(crate::msg::output_settings::STAGE_OUTPUT)));
        if self.can_pin_stage() {
            let pin = self.tr(crate::msg::shared::ALWAYS_TOP);
            header = header.child(
                self.output_button("output-pin", pin, pinned, true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.editing_outputs() {
                            this.output_settings.cancel();
                            this.toggle_stage_pin(cx);
                        }
                    })),
            );
        }
        let mut card = self.output_card().child(header);
        let mut confirm = self.confirmation(Channel::Stage, cx);
        if open {
            let mode = if stage.is_fullscreen() {
                self.tr(crate::msg::shared::FULLSCREEN)
            } else {
                self.tr(crate::msg::output_settings::VIRTUAL_SCREEN_WINDOW)
            };
            let name = displays
                .iter()
                .find(|d| stage.is_active_display(d))
                .map(|d| self.display_name(d));
            // Let the current host wrap independently on narrow drawers.
            let status = v_flex()
                .max_w_full()
                .min_w_0()
                .flex_shrink_0()
                .child(self.output_label(mode, false))
                .when_some(name, |col, text| col.child(self.output_note(text, false)));
            card = card
                .child(
                    h_flex()
                        .items_center()
                        .w_full()
                        .flex_wrap()
                        .gap(px(8.))
                        .justify_between()
                        .child(status)
                        .child(self.transport_button(
                            "output-stage-off",
                            self.tr(crate::msg::shared::CLOSE),
                            Action::CloseStage,
                            cx,
                        )),
                )
                .children(confirm.take());
        } else if displays.is_empty() {
            card = card
                .child(self.output_note(self.tr(crate::msg::output_settings::NO_DISPLAYS_DETECTED), true));
        } else {
            card = card.child(self.output_note(
                self.tr(crate::msg::output_settings::CHECK_PROGRAM_MOVABLE_WINDOW_USE_FULLSCREEN),
                false,
            ));
            let preferred = match self.output_settings.preferred_stage.as_ref() {
                Some(Action::Window(d)) => Some((d, self.tr(crate::msg::output_settings::SELECTED_WINDOW))),
                Some(Action::Fullscreen(d)) => {
                    Some((d, self.tr(crate::msg::output_settings::SELECTED_FULLSCREEN)))
                }
                _ => None,
            };
            if let Some((target, _)) = preferred {
                if let Some(i) = displays.iter().position(|d| d == target) {
                    displays[..=i].rotate_right(1);
                } else {
                    card = card.child(self.output_note(
                        self.tr(crate::msg::output_settings::DISPLAY_CHANGED_CHOOSE_ANOTHER_DESTINATION),
                        true,
                    ));
                }
            }
            for d in displays {
                let selected = preferred.filter(|(target, _)| {
                    *target == &d
                        && self.output_settings.pending.as_ref().is_none_or(|p| {
                            Some(&p.request.action) == self.output_settings.preferred_stage.as_ref()
                        })
                });
                let mut choices = h_flex()
                    .flex_shrink_0()
                    .max_w_full()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .children(self.match_display_button(&d, cx))
                    .child(self.transport_button(
                        format!("output-window-{}", d.index),
                        self.tr(crate::msg::output_settings::WINDOW_DESTINATIONS),
                        Action::Window(d.clone()),
                        cx,
                    ));
                if d.can_project() {
                    choices = choices.child(self.transport_button(
                        format!("output-fullscreen-{}", d.index),
                        self.tr(crate::msg::output_settings::FULLSCREEN),
                        Action::Fullscreen(d.clone()),
                        cx,
                    ));
                }
                card = card.child(
                    h_flex()
                        .items_center()
                        .w_full()
                        .min_w_0()
                        .p(px(10.))
                        .rounded(px(9.))
                        .bg(to_gpui_rgb(self.theme.palette.arena_well()))
                        .justify_between()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            v_flex()
                                .flex_shrink_0()
                                .child(self.heading(self.display_name(&d)).whitespace_nowrap())
                                .when_some(selected, |col, (_, label)| {
                                    col.child(self.output_label(label, false).text_color(
                                        to_gpui_rgb(self.theme.palette.arena_teal_bright()),
                                    ))
                                })
                                .when(!d.can_project(), |col| {
                                    col.child(self.output_label(
                                        self.tr(crate::msg::output_settings::DISPLAY_IDENTITY_UNAVAILABLE_WINDOW_ONLY),
                                        true,
                                    ))
                                })
                                .when(
                                    d.can_project()
                                        && letterboxed(
                                            self.workspace.arena.program_size(),
                                            [d.width, d.height],
                                        ),
                                    |col| {
                                        col.child(self.output_label(
                                            self.tr(crate::msg::output_settings::BLACK_BARS_FULLSCREEN),
                                            true,
                                        ))
                                    },
                                ),
                        )
                        .child(choices),
                );
                if self.output_settings.pending.as_ref().is_some_and(|p| matches!(
                    &p.request.action, Action::Window(selected) | Action::Fullscreen(selected) if selected == &d
                )) {
                    card = card.children(confirm.take());
                }
            }
        }
        card.when(virtual_controls, |card| card.child(self.virtual_controls(cx)))
    }

    // F8 starts use precisely the same request, checked mouse-down, explicit
    // confirmation and final scene/session validation as Output settings.
    // Preserve the existing one-click stop, bound to the painted sender.
    pub(in crate::gpui_app) fn quick_spout_button(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        if self.network_panel.spout.output_session().is_none() {
            return self.transport_button(
                "spout-output",
                self.tr(crate::msg::output_settings::SEND_PROGRAM),
                Action::Spout { start: true },
                cx,
            );
        }
        let request = self.output_request(Action::Spout { start: false });
        self.spout_control(
            self.keycap("spout-output", self.tr(crate::msg::shared::STOP_SENDING), true),
            spout::Port::Output,
            cx,
            move |this, _| {
                if this.network_panel.spout.output_session().is_some()
                    && this.output_request(Action::Spout { start: false }) == request
                {
                    this.output_settings.cancel();
                    this.toggle_spout_sender();
                }
            },
        )
    }

    pub(in crate::gpui_app) fn quick_spout_feedback(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.network_panel.spout.output_session().is_none() {
            if let Some(reason) = self.output_blocker(cx) {
                return Some(self.output_note(reason, true));
            }
            if !valid_spout_size(self.workspace.arena.program_size()) {
                return Some(self.output_note(
                    self.tr(crate::msg::shared::SPOUT_REQUIRES_BOTH_DIMENSIONS_BE_AT),
                    true,
                ));
            }
            if let Some(review) = self.confirmation(Channel::Spout, cx) {
                return Some(review);
            }
        }
        self.output_picture_note()
            .map(|note| self.output_note(note, true))
    }

    pub(super) fn spout_card(&self, cx: &mut Context<Self>) -> Div {
        let spout = &self.network_panel.spout;
        let start = spout.output_session().is_none();
        let header = h_flex()
            .items_center()
            .w_full()
            .justify_between()
            .flex_wrap()
            .gap(px(8.))
            .child(self.heading(self.tr(crate::msg::output_settings::SPOUT_LOCAL_SHARING)));
        if !spout::SUPPORTED {
            return self.output_card().child(
                header.child(self.output_note(self.tr(crate::msg::output_settings::WINDOWS_ONLY), false)),
            );
        }
        let (caption, text, warning) = if !start {
            (
                self.tr(crate::msg::shared::STOP),
                spout.output_name().map_or_else(
                    || self.tr(crate::msg::output_settings::WAITING_FIRST_FRAME).to_owned(),
                    |name| format!("{}  ·  {name}", self.tr(crate::msg::output_settings::LOCAL_SENDER_NAME)),
                ),
                false,
            )
        } else if !valid_spout_size(self.workspace.arena.program_size()) {
            (
                self.tr(crate::msg::shared::SEND),
                self.tr(crate::msg::output_settings::SPOUT_SUPPORTS_UP_4096_PIXELS_PER)
                .to_owned(),
                true,
            )
        } else {
            (
                self.tr(crate::msg::shared::SEND),
                self.tr(crate::msg::output_settings::SEND_PROGRAM_ANOTHER_APP_COMPUTER)
                .to_owned(),
                false,
            )
        };
        self.output_card()
            .child(header.child(self.transport_button(
                "output-spout",
                caption,
                Action::Spout { start },
                cx,
            )))
            .child(self.output_note(text, warning))
            .when_some(spout.error_summary(), |card, error| {
                card.child(self.output_note(error.to_owned(), true))
            })
            .children(self.confirmation(Channel::Spout, cx))
    }

    fn select_ndi_adapter(&mut self, ip: Ipv4Addr, cx: &mut Context<Self>) {
        let net = &self.network_panel;
        if !self.editing_outputs()
            || self.output_settings.section != Channel::Ndi
            || self.beginner_practice
            || net.ndi_session().is_some()
            || net.ndi_input.busy()
            || net.ndi_scanning()
            || !net
                .ndi_inventory()
                .is_ok_and(|inv| ip.is_unspecified() || inv.adapters.iter().any(|a| a.ip == ip))
        {
            return;
        }
        self.output_settings.cancel();
        let previous = self.prefs.network.ndi;
        if ip == previous {
            return;
        }
        // Do not apply other draft routes or restart DJ, control or transfer services.
        self.prefs.network.ndi = ip;
        if !self.prefs.network.valid() || !self.try_save_preferences() {
            self.prefs.network.ndi = previous;
            return;
        }
        self.network_panel.draft.ndi = ip;
        self.network_panel.ndi_input.forget_sources();
        self.apply_ndi(false, cx);
    }

    fn ndi_picker(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let net = &self.network_panel;
        let current = self.prefs.network.ndi;
        let selected = self.route_label(Route::Ndi, current);
        // Long VPN / driver names must not hide the address or cover Refresh.
        let selected = if !current.is_unspecified() && selected.chars().count() > 24 {
            current.to_string()
        } else {
            selected
        };
        let row = h_flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(self.output_label(self.tr(crate::msg::output_settings::INTERFACE), false));
        if self.beginner_practice
            || net.ndi_session().is_some()
            || net.ndi_input.busy()
            || net.ndi_scanning()
        {
            return row.child(self.output_label(selected, false));
        }
        let mut choices = vec![(
            Ipv4Addr::UNSPECIFIED,
            self.route_label(Route::Ndi, Ipv4Addr::UNSPECIFIED),
        )];
        if let Ok(inv) = net.ndi_inventory() {
            choices.extend(
                inv.adapters
                    .iter()
                    .map(|a| (a.ip, format!("{} · {}", a.ip, a.name))),
            );
        }
        let view = cx.weak_entity();
        row.child(
            Button::new("output-ndi-ip")
                .label(SharedString::from(format!("{selected}  ▾")))
                .custom(Self::button_variant(
                    cx,
                    p.arena_control(),
                    p.arena_text(),
                    Some(p.arena_seam()),
                ))
                .w(px(292.))
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.min_w(px(292.)).max_w(px(520.)).scrollable(true);
                    for (ip, text) in &choices {
                        let view = view.clone();
                        let ip = *ip;
                        menu = menu.item(
                            routing::network_choice(text.clone())
                                .checked(ip == current)
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if this.prefs.network.ndi == current {
                                            this.select_ndi_adapter(ip, cx);
                                        }
                                        this.focus_handle.focus(window);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
        .child(
            self.output_button("output-ndi-refresh", self.tr(crate::msg::shared::REFRESH), false, true)
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.editing_outputs()
                        && this.output_settings.section == Channel::Ndi
                        && !this.beginner_practice
                        && !this.network_panel.ndi_scanning()
                    {
                        this.output_settings.cancel();
                        this.refresh_adapters(cx);
                        cx.notify();
                    }
                })),
        )
    }

    pub(super) fn ndi_card(&self, cx: &mut Context<Self>) -> Div {
        let net = &self.network_panel;
        let ip = self.prefs.network.ndi;
        let start = net.ndi_session().is_none();
        let caption = if start {
            self.tr(crate::msg::shared::SEND)
        } else {
            self.tr(crate::msg::shared::STOP)
        };
        let (status, warning) = if !start && net.ndi_status().is_some() {
            (
                self.tr(crate::msg::output_settings::LOCAL_SENDER_VOIDCAST_PROGRAM),
                false,
            )
        } else if !start {
            (self.tr(crate::msg::output_settings::STARTING_NDI), false)
        } else if self.beginner_practice {
            (self.tr(crate::msg::shared::NOT_CONNECTED), false)
        } else if !valid_ndi_size(self.workspace.arena.program_size()) {
            (
                self.tr(crate::msg::shared::NDI_REQUIRES_EVEN_WIDTH),
                true,
            )
        } else if net.ndi_scanning() {
            (self.tr(crate::msg::output_settings::CHECKING_ADAPTERS), false)
        } else if let Err(error) = net.ndi_inventory() {
            (self.adapter_error(error), true)
        } else if net.ndi_inventory().is_ok_and(|inv| !inv.ndi_available) {
            (
                self.tr(crate::msg::output_settings::INSTALL_NDI_RUNTIME_THEN_REFRESH),
                true,
            )
        } else if !net.can_start_ndi(ip) {
            (
                self.tr(crate::msg::output_settings::ADAPTER_DISCONNECTED_SELECT_ANOTHER_INTERFACE),
                true,
            )
        } else {
            (
                self.tr(crate::msg::output_settings::AFTER_STARTING_CHOOSE_VOIDCAST_PROGRAM_RECEIVER),
                false,
            )
        };
        self.output_card()
            .child(
                h_flex()
                    .items_center()
                    .w_full()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(self.ndi_heading("outputs", self.tr(crate::msg::shared::NETWORK_VIDEO)))
                    .child(self.transport_button(
                        "output-ndi",
                        caption,
                        Action::Ndi { start, ip },
                        cx,
                    )),
            )
            .child(self.ndi_picker(cx))
            .when(net.ndi_input.busy() && start, |card| {
                card.child(self.output_note(
                    self.tr(crate::msg::output_settings::NDI_SHARES_ONE_INTERFACE_STOP_INPUT),
                    false,
                ))
            })
            .child(self.output_note(status.to_owned(), warning))
            .children(self.ndi_delivery_note())
            .children(self.confirmation(Channel::Ndi, cx))
            .child(
                h_flex()
                    .items_center()
                    .w_full()
                    .flex_wrap()
                    .gap(px(8.))
                    .when(!self.beginner_practice, |row| {
                        row.child(
                            self.keycap(
                                "outputs-ndi-input",
                                self.tr(crate::msg::output_settings::VIDEO_INPUTS),
                                false,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    if this.editing_outputs()
                                        && !this.beginner_practice
                                        && this.output_settings.section == Channel::Ndi
                                    {
                                        this.open_routes_at(routing::Section::Video, window, cx);
                                    }
                                },
                            )),
                        )
                    })
                    .child(self.ndi_links("outputs", cx)),
            )
            .when(!self.beginner_practice, |card| card.child(self.ndi_measurements(cx)))
            .child(self.output_note("NDI® is a registered trademark of Vizrt NDI AB.", false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warn_before_fullscreen_only_for_a_visible_aspect_mismatch() {
        let hd = [1920, 1080];
        assert!(!letterboxed(hd, [3840, 2160]));
        assert!(!letterboxed(hd, [1366, 768]));
        assert!(letterboxed(hd, [1080, 1920]));
        assert!(letterboxed(hd, [4096, 2160]));
        assert!(letterboxed([5760, 1080], hd));
        assert!(!letterboxed(hd, [0, 0]));
    }
}
