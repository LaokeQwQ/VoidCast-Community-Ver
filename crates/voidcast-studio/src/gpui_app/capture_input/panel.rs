//! Input actions are only accepted from the open, unlocked F8 drawer.
use super::*;

// Mirrors Panel::switch_layer. Static slides can legitimately keep the last
// frame for minutes; only a camera or capture card has a running frame clock.
fn stalled_video(kind: Kind, age: Duration) -> bool {
    kind == Kind::Video && age >= Duration::from_secs(1)
}

impl VoidCastStudioView {
    fn may_open_input(&mut self) -> bool {
        if self.drawer != Some(Drawer::Network)
            || !self.network_panel.section.video()
            || self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.capture_path.is_some()
            || self.emergency_cut_latched
            || self.show_panel.busy()
            || self.show_guard.reviewing()
        {
            self.flash(self.tr(crate::msg::inputs::SET_UP_INPUT_UNLOCKED_STUDIO_F8));
            return false;
        }
        if self.network_panel.ndi_input.receiving() {
            self.flash(self.tr(crate::msg::shared::STOP_NDI_INPUT_FIRST));
            return false;
        }
        if self.network_panel.spout.receiving() {
            self.flash(self.tr(crate::msg::inputs::STOP_SPOUT_RECEIVE_BEFORE_PREVIEWING_LOCAL));
            return false;
        }
        true
    }

    fn pick_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_open_input() || self.network_panel.capture.busy() {
            return;
        }
        let panel = &mut self.network_panel.capture;
        let op = match wgc::pick(window) {
            Ok(op) => op,
            Err(e) => {
                panel.issue = Some(e);
                return;
            }
        };
        panel.issue = None;
        panel.picking = true;
        panel.serial = panel.serial.wrapping_add(1);
        let serial = panel.serial;
        cx.spawn(async move |view, cx| {
            let chosen = op.await;
            let _ = view.update(cx, |this, cx| {
                if !this.network_panel.capture.end_pick(serial) {
                    return;
                }
                if this.may_open_input() {
                    let panel = &mut this.network_panel.capture;
                    match chosen {
                        Ok(Some(item)) => panel.start(Source::Window(item)),
                        Ok(None) => (),
                        Err(e) => panel.issue = Some(e),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(in crate::gpui_app) fn poll_capture(&mut self) {
        let visible = self.drawer == Some(Drawer::Network);
        let visible = visible && self.network_panel.section.video();
        let panel = &mut self.network_panel.capture;
        if !visible && panel.monitoring_only() {
            panel.stop(&mut self.gpu);
            return;
        }
        let attached = panel.attached;
        if let Some(issue) = panel.poll(&mut self.gpu, visible) {
            if attached {
                self.preflight = None;
            }
            self.flash(self.t(issue.0, issue.1));
        }
    }
    fn toggle_input_layer(&mut self) {
        if !self.may_open_input() {
            return;
        }
        if self.workspace.arena.take_active {
            self.flash(self.tr(crate::msg::inputs::WAIT_TAKE_COMPLETE));
            return;
        }
        self.poll_capture();
        let panel = &mut self.network_panel.capture;
        if !panel.switch_layer(&mut self.gpu) {
            self.flash(self.tr(crate::msg::inputs::WAIT_STABLE_SIGNAL));
        }
    }
    fn render_devices(&self, devices: &camera::Devices, cx: &mut Context<Self>) -> Div {
        let panel = &self.network_panel.capture;
        let mut rows = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(8.));
        if devices.skipped > 0 {
            rows = rows.child(self.body_text(format!(
                "{} {}",
                self.tr(crate::msg::inputs::IGNORED_AMBIGUOUS_DEVICES),
                devices.skipped
            )));
        }
        let Some(name) = devices.names.get(panel.selected) else {
            return rows.child(
                self.body_text(self.tr(crate::msg::inputs::NO_AVAILABLE_VIDEO_DEVICES)),
            );
        };
        let mut bar = routing::network_row();
        for (id, label, next) in [("camera-prev", "‹", false), ("camera-next", "›", true)] {
            bar = bar.child(self.keycap(id, label, false).on_click(cx.listener(
                move |this, _, _, cx| {
                    let panel = &mut this.network_panel.capture;
                    if !panel.busy() {
                        let n = panel.devices.as_ref().map_or(0, |d| d.names.len());
                        if n > 0 {
                            panel.selected = (panel.selected + if next { 1 } else { n - 1 }) % n;
                        }
                    }
                    cx.notify();
                },
            )));
        }
        let expected = name.clone();
        let profile = panel.profile;
        let tooltip = name.clone();
        bar = bar
            .items_center()
            .child(self.body_text(format!("{} / {}", panel.selected + 1, devices.names.len())))
            .child(
                div()
                    .id("camera-name")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(name.clone())
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(w, cx)
                    }),
            )
            .child(
                self.keycap(
                    "camera-preview",
                    self.tr(crate::msg::inputs::PREVIEW_DEVICE),
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.may_open_input() {
                        let panel = &mut this.network_panel.capture;
                        let selected = panel
                            .devices
                            .as_ref()
                            .and_then(|d| d.names.get(panel.selected));
                        if selected == Some(&expected) && profile == panel.profile {
                            panel.start(Source::Video(expected.clone(), profile));
                        }
                    }
                    cx.notify();
                })),
            );
        let mut profiles = routing::network_row()
            .flex_wrap()
            .items_center()
            .child(self.body_text(self.tr(crate::msg::inputs::CAPTURE_FORMAT)));
        for (i, profile) in camera::Profile::ALL.into_iter().enumerate() {
            let label = if profile == camera::Profile::Auto {
                self.tr(crate::msg::inputs::AUTO_HD_FALLBACK)
            } else {
                profile.label()
            };
            profiles = profiles.child(
                self.keycap(
                    format!("camera-profile-{i}"),
                    label,
                    profile == panel.profile,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let panel = &mut this.network_panel.capture;
                    if !panel.busy() {
                        panel.profile = profile;
                    }
                    cx.notify();
                })),
            );
        }
        rows.child(bar).child(profiles)
    }

    pub(in crate::gpui_app) fn render_capture(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let panel = &self.network_panel.capture;
        let mut card = self.network_card();
        let mut bar = routing::network_row()
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::inputs::LOCAL_VIDEO_INPUT)))
            .child(div().flex_1());
        if !panel.busy() {
            bar = bar
                .child(
                    self.keycap(
                        "window-select",
                        self.tr(crate::msg::inputs::WINDOW_SCREEN),
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_window(window, cx);
                        cx.notify();
                    })),
                )
                .child(
                    self.keycap(
                        "camera-list",
                        self.tr(crate::msg::inputs::LIST_VIDEO_DEVICES),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.may_open_input() {
                            this.network_panel.capture.start(Source::Scan);
                        }
                        cx.notify();
                    })),
                );
            card = card.child(bar);
            if let Some(devices) = &panel.devices {
                card = card.child(self.render_devices(devices, cx));
            }
            card = card.child(self.body_text(self.tr(crate::msg::inputs::PREVIEW_BROWSER_SLIDES_SCRCPY_FIRST_AVOID)));
        } else {
            let kind = panel.run.as_ref().map(|s| s.kind);
            let stalled = kind
                .zip(panel.last.as_ref())
                .is_some_and(|(kind, frame)| stalled_video(kind, frame.time.elapsed()));
            let (status, color) = match kind {
                Some(Kind::Scan) => (
                    self.tr(crate::msg::inputs::SCANNING_DEVICES),
                    p.arena_muted(),
                ),
                Some(_) if panel.last.is_none() => (
                    self.tr(crate::msg::inputs::WAITING_FIRST_FRAME),
                    p.arena_muted(),
                ),
                Some(_) if stalled => (
                    self.tr(crate::msg::inputs::VIDEO_STALLED),
                    p.arena_amber_text(),
                ),
                Some(_) if panel.attached => (self.tr(crate::msg::inputs::ROUTED), p.arena_teal_bright()),
                Some(_) => (self.tr(crate::msg::shared::PREVIEW_ONLY), p.arena_text()),
                None => (
                    self.tr(crate::msg::inputs::WAITING_SELECTION),
                    p.arena_muted(),
                ),
            };
            bar = bar
                .child(self.body_text(status).text_color(to_gpui_rgb(color)))
                .child(
                    self.keycap("capture-stop", self.tr(crate::msg::shared::STOP_INPUT_CONTROLS), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.workspace.mode == StudioMode::Authoring
                                && this.preflight.is_none()
                            {
                                this.network_panel.capture.stop(&mut this.gpu);
                            }
                            cx.notify();
                        })),
                );
            card = card.child(bar);
            if kind == Some(Kind::Video) {
                if let Some(name) = panel
                    .devices
                    .as_ref()
                    .and_then(|list| list.names.get(panel.selected))
                {
                    let tooltip = name.clone();
                    card = card.child(
                        routing::network_row()
                            .items_center()
                            .child(self.body_text("DirectShow"))
                            .child(
                                div()
                                    .id("camera-current")
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(name.clone())
                                    .tooltip(move |w, cx| {
                                        gpui_component::tooltip::Tooltip::new(tooltip.clone())
                                            .build(w, cx)
                                    }),
                            ),
                    );
                }
            }
            if panel.last.is_none()
                && panel.run.as_ref().is_some_and(|r| {
                    r.kind != Kind::Scan && r.started.elapsed() >= Duration::from_secs(3)
                })
            {
                card = card.child(self.body_text(if kind == Some(Kind::Video) {
                    self.tr(crate::msg::inputs::CHECK_WHETHER_ANOTHER_APP_USING_DEVICE)
                } else {
                    self.tr(crate::msg::inputs::RESTORE_WINDOW_CHECK_SCREEN_CAPTURE_PERMISSION)
                }));
            }
            if let Some(frame) = panel.last.as_ref() {
                let mut monitor = div()
                    .flex_shrink_0()
                    .w(px(192.))
                    .h(px(108.))
                    .overflow_hidden()
                    .bg(gpui::rgb(0x060708));
                if let Some(image) = &self.gpu.input_monitor {
                    monitor = monitor.child(
                        self.gpu.monitors.image(image.clone(), false),
                    );
                }
                let mut keys = h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.));
                for i in 0..STAGE_LAYERS.len() {
                    keys = keys.child(
                        self.keycap(
                            format!("capture-layer-{i}"),
                            format!("L{}", i + 1),
                            panel.layer == i,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.network_panel.capture.attached {
                                this.flash(this.tr(crate::msg::inputs::RETURN_PREVIEW_BEFORE_CHANGING_LAYERS));
                            } else if this.may_open_input() {
                                this.network_panel.capture.layer = i;
                            }
                            cx.notify();
                        })),
                    );
                }
                let verb = if panel.attached {
                    self.tr(crate::msg::inputs::RETURN_PREVIEW)
                } else {
                    self.tr(crate::msg::inputs::ROUTE)
                };
                let route = (panel.serial, panel.layer, panel.attached);
                keys = keys.child(
                    self.keycap(
                        "capture-route",
                        format!("{verb}  L{}", panel.layer + 1),
                        panel.attached,
                    )
                    .opacity(if stalled && !panel.attached { 0.45 } else { 1. })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let current = &this.network_panel.capture;
                        if route == (current.serial, current.layer, current.attached) {
                            this.toggle_input_layer();
                            cx.notify();
                        }
                    })),
                );
                let metrics = if kind == Some(Kind::Window) {
                    format!(
                        "{}  ·  {}×{}",
                        self.tr(crate::msg::inputs::WINDOW_DISPLAY),
                        frame.shape.width,
                        frame.shape.height
                    )
                } else {
                    format!(
                        "{}×{}  ·  {} {} ms",
                        frame.shape.width,
                        frame.shape.height,
                        self.tr(crate::msg::inputs::LAST_FRAME),
                        frame.time.elapsed().as_millis()
                    )
                };
                let note = if panel.attached {
                    self.tr(crate::msg::inputs::DISCONNECTING_RESTORES_LAYER_DELAYED_FRAMES_WILL)
                } else {
                    self.tr(crate::msg::inputs::CHOOSE_LAYER_THEN_ROUTE_REPLACE_ITS)
                };
                let details = v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(8.))
                    .child(self.body_text(metrics).text_color(to_gpui_rgb(if stalled {
                        p.arena_amber_text()
                    } else {
                        p.arena_text()
                    })))
                    .child(keys)
                    .child(self.body_text(note));
                card = card.child(
                    routing::network_row()
                        .gap(px(12.))
                        .child(monitor)
                        .child(details),
                );
            }
        }
        if let Some(issue) = panel.issue {
            card = card.child(
                self.body_text(self.t(issue.0, issue.1))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        card
    }
}

#[cfg(test)]
mod display_tests {
    use super::{Duration, Kind, stalled_video};

    #[test]
    fn only_a_video_clock_requires_fresh_frames_to_route() {
        assert!(!stalled_video(Kind::Video, Duration::from_millis(999)));
        assert!(stalled_video(Kind::Video, Duration::from_secs(1)));
        assert!(!stalled_video(Kind::Window, Duration::from_secs(600)));
        assert!(!stalled_video(Kind::Scan, Duration::from_secs(600)));
    }
}
