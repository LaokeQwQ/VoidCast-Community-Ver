use super::*;
use crate::gpui_app::routing::{network_choice, network_row};

// The same metrical pulse can be counted in two ways. Show the resulting
// BPM before a click, with no implicit change of the operator's multiplier.
// Values outside the supported transport range are never shown as clipped.
fn rate_caption(label: &str, rate: follow::Rate, detected: Option<f32>) -> String {
    match detected {
        None => label.into(),
        Some(raw) => match rate.apply(raw) {
            Some(bpm) => format!("{label}   {bpm:.1}"),
            None => format!("{label}   —"),
        },
    }
}

// An asynchronous disconnect must not turn an already-rendered Stop or
// Cancel button into permission to launch the monitor again on mouse-up.
fn preview_request(
    was_ready: bool,
    was_running: bool,
    running: bool,
    same_target: bool,
) -> Option<bool> {
    if was_running {
        return running.then_some(false);
    }
    (was_ready && !running && same_target).then_some(true)
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn metronome_leds(&self) -> Div {
        let p = self.theme.palette;
        let mut leds = h_flex().items_center().gap(px(3.));
        for beat in 1..=4 {
            let color = if beat == 1 {
                p.arena_amber()
            } else {
                p.arena_teal_bright()
            };
            leds = leds.child(led_dot(beat == self.metronome_beat(), color, p));
        }
        leds
    }

    pub(in crate::gpui_app) fn live_metronome(&self, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex()
            .items_center()
            .gap(px(5.))
            .child(self.metronome_leds());
        if self.metronome.monitoring() {
            row = row.child(
                self.keycap("stop-live-click", self.tr(crate::msg::audio::STOP_AUDIO), true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_click_monitor();
                        cx.notify();
                    })),
            );
        }
        row
    }

    pub(in crate::gpui_app) fn metronome_button(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        flat_btn(
            "open-metronome",
            if self.metronome.monitoring() {
                self.tr(crate::msg::audio::STOP_AUDIO)
            } else {
                self.tr(crate::msg::audio::CLICK)
            },
            p.arena_control(),
            if self.metronome.monitoring() {
                p.arena_amber()
            } else {
                p.arena_text()
            },
            p.arena_seam(),
        )
        .h(px(19.))
        .gap(px(6.))
        .child(self.metronome_leds())
        .hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
        .on_click(cx.listener(|this, _, window, cx| {
            if this.metronome.monitoring() {
                this.stop_click_monitor();
                cx.notify();
                return;
            }
            if this.workspace.mode == StudioMode::OnAir || this.preflight.is_some() {
                return;
            }
            this.metronome.expanded = true;
            this.open_routes_at(routing::Section::Audio, window, cx);
            cx.notify();
        }))
    }

    fn beat_pills(&self) -> Div {
        let p = self.theme.palette;
        let mut pills = h_flex().items_center().gap(px(4.));
        for n in 1..=4 {
            let active = n == self.metronome_beat();
            let accent = if n == 1 {
                p.arena_amber()
            } else {
                p.arena_teal_bright()
            };
            pills = pills.child(
                div()
                    .w(px(24.))
                    .h(px(24.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::BOLD)
                    .bg(to_gpui_rgb(if active { accent } else { p.arena_control() }))
                    .text_color(to_gpui_rgb(if active {
                        p.arena_active_clip_text()
                    } else if n == 1 {
                        accent
                    } else {
                        p.arena_muted()
                    }))
                    .child(n.to_string()),
            );
        }
        pills
    }

    fn beat_source(&self) -> String {
        if let Some(source) = self.metronome.clock.source {
            let protocol = if self.metronome.denon.is_some() {
                "StageLinQ"
            } else {
                "Pro DJ Link"
            };
            format!("{protocol} · #{}", source.player)
        } else if self.metronome.follow.locked() {
            self.tr(crate::msg::audio::AUDIO_SYNC_STABLE_TEMPO).into()
        } else if self.holding_tempo() {
            self.tr(crate::msg::audio::HOLDING_TEMPO_LISTENING)
                .into()
        } else if self.workspace.arena.pro_link.lock_to_master_bpm {
            if crate::real_net_sync::live_master(&self.net_snapshot.decks).is_some() {
                self.tr(crate::msg::audio::DJ_TEMPO_LOCAL_BEATS)
                    .into()
            } else {
                self.tr(crate::msg::audio::LOCAL_AWAITING_DJ).into()
            }
        } else if self.metronome.follow.enabled {
            self.tr(crate::msg::audio::LOCAL_LISTENING).into()
        } else {
            self.tr(crate::msg::shared::LOCAL_BROWSE).into()
        }
    }

    fn beat_calibration(&self, cx: &mut Context<Self>) -> Div {
        let mut controls = network_row().items_center().child(
            self.keycap(
                "mark-downbeat",
                self.tr(crate::msg::audio::MAKE_BEAT_1),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let now = Instant::now();
                this.metronome.clock.line.mark_downbeat(now);
                this.metronome.sampled_at = now;
                cx.notify();
            })),
        );
        if let Some((id, _, _)) = self.stage_candidate() {
            let selected = self.metronome.denon == Some(id);
            let action = if selected {
                self.tr(crate::msg::audio::UNLINK)
            } else {
                self.tr(crate::msg::audio::FOLLOW)
            };
            controls = controls.child(
                self.keycap(
                    "link-stage",
                    format!("{action} StageLinQ #{}", id.player),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this
                        .stage_candidate()
                        .is_some_and(|(candidate, _, _)| id == candidate)
                    {
                        this.metronome.denon = (this.metronome.denon != Some(id)).then_some(id);
                    }
                    cx.notify();
                })),
            );
        }
        controls.child(div().flex_1()).child(
            self.keycap("reset-grid", self.tr(crate::msg::audio::RESET), false)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.metronome.clock.line.clear();
                    this.metronome.follow.input_delay_samples = 0;
                    cx.notify();
                })),
        )
    }

    fn beat_delay(&self, cx: &mut Context<Self>) -> Div {
        let value = self.metronome.clock.line.delay_ms;
        let mut row = network_row()
            .items_center()
            .child(self.body_text(self.tr(crate::msg::audio::BEAT_OFFSET_EARLIER_LATER)))
            .child(div().flex_1());
        for step in [-25_i16, -5, -1, 1, 5, 25] {
            if step == 1 {
                row = row.child(
                    self.heading(format!("{value:+} ms"))
                        .w(px(84.))
                        .text_center(),
                );
            }
            row = row.child(
                self.keycap(format!("beat-adjust-{step}"), format!("{step:+}"), false)
                    .min_w(px(48.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.metronome.clock.line.nudge(step);
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn input_latency(&self, cx: &mut Context<Self>) -> Div {
        let follow = &self.metronome.follow;
        let mut row = network_row()
            .items_center()
            .child(self.body_text(self.tr(crate::msg::audio::INPUT_ADVANCE)));
        let Some(hz) = follow.sample_rate else {
            return row
                .child(self.body_text(self.tr(crate::msg::audio::START_AUDIO_INPUT_FIRST)));
        };
        row = row
            .child(self.body_text(format!("{hz} Hz")))
            .child(div().flex_1());
        for step in [-32_i32, -1, 1, 32] {
            if step == 1 {
                let selected = follow.input_delay_samples;
                let menu_return = self.focus_handle.clone();
                let view = cx.weak_entity();
                // Common driver periods and buffer sizes are shortcuts only.
                // A user can then trim by one sample regardless of the rate.
                row = row.child(
                    self.network_picker(
                        "click-delay",
                        format!("{selected} samples"),
                        152.,
                        false,
                        cx,
                    )
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.action_context(menu_return.clone());
                        let mut choices = vec![0, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, selected];
                        choices.retain(|&samples| samples <= hz);
                        choices.sort_unstable();
                        choices.dedup();
                        menu = menu.min_w(px(163.)).scrollable(true);
                        for frames in choices {
                            let view = view.clone();
                            menu = menu.item(
                                network_choice(format!("{frames} samples"))
                                    .checked(selected == frames)
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            let input = &mut this.metronome.follow;
                                            if input.sample_rate == Some(hz) {
                                                input.input_delay_samples = frames;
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
            }
            row = row.child(
                self.keycap(format!("input-delay-{step}"), format!("{step:+}"), false)
                    .min_w(px(42.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.metronome.follow.sample_rate == Some(hz) {
                            this.metronome.follow.adjust_samples(step);
                        }
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn beat_sync(&self, cx: &mut Context<Self>) -> Div {
        let m = &self.metronome;
        let input = &m.follow;
        let valid = input.sample_rate.is_some() && !input.unavailable();
        let target = input.target();
        let status = if input.unavailable() {
            self.tr(crate::msg::audio::ANALYZER_UNAVAILABLE_RESTART_INPUT)
            .to_string()
        } else if !valid {
            self.tr(crate::msg::audio::START_ANALYSIS_BELOW_BEFORE_ENABLING_AUDIO)
            .to_string()
        } else if let Some(bpm) = input.available_bpm() {
            if self.local_audio_target().is_some() {
                format!(
                    "{} {bpm:.1} → {} {:.1} BPM",
                    self.tr(crate::msg::audio::DETECTED),
                    self.tr(crate::msg::shared::ACTUAL),
                    self.workspace.arena.bpm,
                )
            } else if input.enabled
                && !input.locked()
                && self.workspace.arena.pro_link.lock_to_master_bpm
            {
                self.tr(crate::msg::audio::DJ_CLOCK_TAKES_PRIORITY).to_string()
            } else {
                format!("{} {bpm:.1} BPM", self.tr(crate::msg::audio::DETECTED_PANEL))
            }
        } else if input.holding() {
            self.tr(crate::msg::audio::SYNC_RESUMES_WHEN_BEAT_RETURNS)
                .into()
        } else {
            self.tr(crate::msg::audio::LISTENING_STEADY_BEAT).into()
        };
        network_row()
            .items_center()
            .flex_wrap()
            .child(
                self.keycap(
                    "audio-follow",
                    self.tr(crate::msg::audio::FOLLOW_AUDIO),
                    input.enabled,
                )
                .opacity(if valid || input.enabled { 1. } else { 0.45 })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.metronome.follow.toggle(target) {
                        this.tap_times.clear();
                    }
                    cx.notify();
                })),
            )
            .child(self.body_text(status).flex_1().min_w(px(148.)))
            .child(
                self.keycap(
                    "beat-calibration",
                    self.tr(crate::msg::audio::CALIBRATE),
                    m.calibrating,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.metronome.calibrating = !this.metronome.calibrating;
                    this.metronome.compare = Default::default();
                    cx.notify();
                })),
            )
    }

    fn beat_rate(&self, target: follow::Target, cx: &mut Context<Self>) -> Div {
        use follow::Rate;

        let input = &self.metronome.follow;
        let mut choices = h_flex().items_center().gap(px(4.)).flex_shrink_0();
        for (id, label, rate) in [
            ("beat-half", "½", Rate::Half),
            ("beat-normal", "1×", Rate::Normal),
            ("beat-double", "2×", Rate::Double),
        ] {
            let selected = input.rate == rate;
            let enabled = input.supports(rate);
            let label = rate_caption(label, rate, input.available_bpm());
            // Reserve identical widths while acquiring, running and re-locking.
            let mut button = self.keycap(id, label, selected).w(px(102.)).whitespace_nowrap();
            if enabled && !selected {
                button = button.on_click(cx.listener(move |this, _, _, cx| {
                    // A click that began on a previous source cannot change
                    // a new input, a manual tap, or an external transport.
                    if this.local_audio_target() == Some(target)
                        && this.metronome.follow.select_rate(target, rate)
                    {
                        this.tap_times.clear();
                        cx.notify();
                    }
                }));
            } else if !enabled && !selected {
                button = button.opacity(0.4);
            }
            choices = choices.child(button);
        }
        let mut row = network_row()
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::audio::BEAT_RATE_BPM)))
            .child(choices);
        if input.available_bpm().is_some() && !input.supports(input.rate) {
            row = row.child(
                self.body_text(self.tr(crate::msg::audio::OUTSIDE_40240_BPM_LOCAL_TEMPO))
                .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
            );
        }
        row
    }

    fn beat_sound(&self, cx: &mut Context<Self>) -> Div {
        use monitor::{Channel, Tone};
        let sound = self.metronome.sound;
        let mut row = network_row()
            .items_center()
            .flex_wrap()
            .child(self.body_text(self.tr(crate::msg::audio::SOUND)));
        for (tone, name) in [
            (Tone::Click, self.tr(crate::msg::shared::CLICK)),
            (Tone::Wood, self.tr(crate::msg::shared::WOOD)),
            (Tone::Bell, self.tr(crate::msg::shared::BELL)),
            (Tone::Kick, self.tr(crate::msg::shared::KICK)),
        ] {
            row = row.child(
                self.keycap(format!("click-tone-{tone:?}"), name, sound.tone == tone)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.metronome.sound.tone = tone;
                        cx.notify();
                    })),
            );
        }
        row = row.child(div().flex_1());
        for (channel, name) in [
            (Channel::Stereo, self.tr(crate::msg::audio::STEREO)),
            (Channel::Left, self.tr(crate::msg::audio::L)),
            (Channel::Right, self.tr(crate::msg::audio::R)),
        ] {
            row = row.child(
                self.keycap(
                    format!("click-channel-{channel:?}"),
                    name,
                    sound.channel == channel,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.metronome.sound.channel = channel;
                    cx.notify();
                })),
            );
        }
        let mut volume = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .child(self.body_text(self.tr(crate::msg::audio::LEVEL)));
        for step in [-5_i16, 5] {
            if step > 0 {
                volume = volume.child(
                    self.body_text(format!("{}%", sound.volume))
                        .w(px(42.))
                        .text_center(),
                );
            }
            volume = volume.child(
                self.keycap(
                    format!("beat-vol-{step}"),
                    if step > 0 { "+" } else { "−" },
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let meter = &mut this.metronome;
                    meter.sound.volume = (i16::from(meter.sound.volume) + step).clamp(0, 100) as u8;
                    if meter.sound.volume == 0 {
                        meter.preview = None;
                    }
                    cx.notify();
                })),
            );
        }
        row.child(div().flex_1()).child(volume)
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn clip_monitor(&self, cx: &mut Context<Self>) -> Div {
        let meter = &self.metronome;
        let expected = meter.selection.clone();
        let project = self.workspace.arena.project_generation;
        let session = meter.media.as_ref();
        let running = session.is_some();
        let channel = session.map_or(meter.sound.channel, |s| s.channel);
        let output = match channel {
            monitor::Channel::Stereo => self.tr(crate::msg::audio::STEREO),
            monitor::Channel::Left => self.tr(crate::msg::shared::LEFT),
            monitor::Channel::Right => self.tr(crate::msg::shared::RIGHT),
        };
        let ready = expected.is_some() && self.can_start_click() && self.capture_path.is_none();
        let confirmation = meter.confirm_media.as_ref().and_then(|(device, side, show, deadline)| {
            (ready && Some(device) == expected.as_ref() && *side == channel
                && *show == project && Instant::now() < *deadline).then_some(*deadline)
        });
        let label = if running {
            self.tr(crate::msg::audio::STOP_CLIPS)
        } else if confirmation.is_some() {
            self.tr(crate::msg::audio::HEADPHONES_CONNECTED_START)
        } else {
            self.tr(crate::msg::audio::MONITOR_CLIPS)
        };
        let detail = if session.is_some_and(|s| !s.ready()) {
            self.tr(crate::msg::audio::CONNECTING_HEADPHONES_PANEL)
        } else if running {
            self.tr(crate::msg::audio::USE_LAYER_LEVELS_MONITORING_STAYS_WHEN)
        } else if confirmation.is_some() {
            self.tr(crate::msg::audio::CHECK_THAT_SELECTED_OUTPUT_CHANNEL_FEED)
        } else {
            self.tr(crate::msg::audio::LOCAL_PROGRAM_CLIPS_ONLY_NO_LIVE)
        };
        let action = self.keycap("clip-phones", label, running || confirmation.is_some())
            .when(!running && !ready, |b| b.opacity(0.45).cursor_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                if running {
                    this.metronome.stop_media();
                } else if ready && this.can_start_click() && this.capture_path.is_none()
                    && this.workspace.arena.project_generation == project
                    && this.metronome.media.is_none() && this.metronome.selection == expected
                    && this.metronome.sound.channel == channel
                {
                    let Some(device) = expected.clone() else { return; };
                    let now = Instant::now();
                    if let Some(deadline) = confirmation {
                        if this.metronome.confirm_media.take() == Some((device.clone(), channel, project, deadline))
                            && now < deadline
                        {
                            match media::Session::start(device, channel, project) {
                                Ok(session) => this.metronome.media = Some(session),
                                Err(_) => this.flash(this.tr(crate::msg::audio::CANNOT_START_CLIP_MONITORING)),
                            }
                        }
                    } else {
                        this.metronome.confirm_media = Some((device, channel, project, now + Duration::from_secs(8)));
                    }
                }
                cx.notify();
            }));
        v_flex().gap(px(4.))
            .child(network_row().items_center().flex_wrap()
                .child(self.heading(self.tr(crate::msg::audio::CLIP_AUDIO)))
                .child(self.body_text(output))
                .child(div().flex_1()).child(action))
            .child(self.body_text(detail))
    }

    fn beat_monitor(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.metronome;
        let p = self.theme.palette;
        let mut block = v_flex().w_full().min_w_0().gap(px(8.));
        if let Some(reason) = self
            .monitor_blocked()
            .filter(|_| !self.monitoring_conflict())
        {
            return block.child(self.body_text(reason));
        }
        let scanning = state.scanning.is_some();
        let running = state.preview.is_some();
        let (status, color) = match &state.preview {
            Some(preview) if !preview.connected => {
                (self.tr(crate::msg::audio::CONNECTING), p.arena_amber_text())
            }
            Some(_) if state.hold_monitor => {
                (self.tr(crate::msg::audio::CLICK_PANEL), p.arena_teal_bright())
            }
            Some(_) => (self.tr(crate::msg::audio::PREVIEWING), p.arena_teal_bright()),
            None if state.notice != Notice::Ready => (
                self.tr(crate::msg::audio::DEVICE_UNAVAILABLE),
                p.arena_amber_text(),
            ),
            None if self.monitoring_conflict() => {
                (self.tr(crate::msg::audio::OUTPUT_CONFLICT), p.arena_amber_text())
            }
            None if state.selection.is_some() && state.sound.volume == 0 => {
                (self.tr(crate::msg::audio::MUTED), p.arena_amber_text())
            }
            None if state.selection.is_some() => (self.tr(crate::msg::audio::STOPPED), p.arena_muted()),
            None => (self.tr(crate::msg::shared::NOT_CONNECTED), p.arena_muted()),
        };
        let header = network_row()
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::audio::CLICK_MONITOR)))
            .child(self.body_text(status).text_color(to_gpui_rgb(color)))
            .child(div().flex_1())
            .child(
                self.keycap(
                    "beat-devices",
                        if state.monitoring() {
                        self.tr(crate::msg::audio::STOP_REFRESH)
                    } else if scanning {
                        self.tr(crate::msg::audio::SCANNING)
                    } else if state.devices.is_empty() {
                        self.tr(crate::msg::audio::FIND_DEVICES)
                    } else {
                        self.tr(crate::msg::shared::REFRESH)
                    },
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if (this.monitor_blocked().is_none() || this.monitoring_conflict())
                        && running == this.metronome.preview.is_some()
                        && !scanning
                    {
                        this.metronome.scan();
                    }
                    cx.notify();
                })),
            );
        block = block.child(header);
        if !state.devices.is_empty() {
            let selected = state.selection.clone();
            let name = selected
                .as_ref()
                .map(|d| d.name.clone())
                .unwrap_or_else(|| {
                    self.tr(crate::msg::audio::SELECT_DEDICATED_HEADPHONE_OUTPUT)
                        .into()
                });
            let view = cx.weak_entity();
            let options = state.devices.clone();
            let menu_return = self.focus_handle.clone();
            let menu = self
                .network_picker("beat-device", name, 330., false, cx)
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.action_context(menu_return.clone());
                    menu = menu.min_w(px(260.)).max_w(px(480.)).scrollable(true);
                    for d in &options {
                        let view = view.clone();
                        let device = d.clone();
                        menu = menu.item(
                            network_choice(d.name.clone())
                                .checked(Some(d) == selected.as_ref())
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if this.metronome.devices.contains(&device)
                                            && this.metronome.selection.as_ref() != Some(&device)
                                        {
                                            this.metronome.select(device.clone());
                                        }
                                        this.focus_handle.focus(window);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                });
            let mut row = network_row()
                .items_center()
                .flex_wrap()
                .child(menu)
                .child(div().flex_1());

            row = row.child(
                self.keycap(
                    "hold-monitor",
                    self.tr(crate::msg::audio::KEEP),
                    state.hold_monitor,
                )
                .opacity(if state.selection.is_some() { 1. } else { 0.45 })
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.metronome.selection.is_some() {
                        this.metronome.hold_monitor = !this.metronome.hold_monitor;
                    }
                    cx.notify();
                })),
            );
            let ready = running
                || (state.selection.is_some() && state.sound.volume > 0 && self.can_start_click());
            let expected = state.selection.clone();
            let keep = state.hold_monitor;
            let label = match &state.preview {
                Some(p) if p.connected => self.tr(crate::msg::audio::STOP),
                Some(_) => self.tr(crate::msg::audio::CANCEL),
                None if state.hold_monitor => self.tr(crate::msg::audio::START),
                None => self.tr(crate::msg::audio::PREVIEW),
            };
            row = row.child(
                self.keycap("beat-preview", label, state.preview.is_some())
                    .opacity(if ready { 1. } else { 0.45 })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = this.metronome.selection == expected
                            && this.metronome.hold_monitor == keep;
                        if let Some(start) = preview_request(
                            ready,
                            running,
                            this.metronome.preview.is_some(),
                            target,
                        ) {
                            let allowed = start && this.can_start_click();
                            this.metronome.toggle(allowed);
                        }
                        cx.notify();
                    })),
            );
            block = block.child(row);
        }
        block = block.child(self.beat_sound(cx));
        if let Some(reason) = self.monitor_blocked() {
            return block.child(self.body_text(reason));
        }
        let hint = match state.notice {
            Notice::NoDevices => self.tr(crate::msg::audio::NO_OUTPUTS_FOUND_CONNECT_HEADPHONES_TRY),
            Notice::ScanFailed => self.tr(crate::msg::audio::COULD_NOT_LIST_OUTPUTS_TRY_AGAIN),
            Notice::Disconnected => self.tr(crate::msg::audio::MONITOR_STOPPED_CHECK_DEVICE_CHANNEL_THEN),
            Notice::Ready if scanning => self.tr(crate::msg::audio::LOOKING_AUDIO_OUTPUTS),
            Notice::Ready if state.devices.is_empty() => self.tr(crate::msg::audio::CONNECT_HEADPHONES_CLICK_FIND_DEVICES_LIST),
            Notice::Ready if state.selection.is_none() => self.tr(crate::msg::audio::CHOOSE_DEDICATED_HEADPHONE_OUTPUT_KEEP_CLICK),
            Notice::Ready if state.sound.volume == 0 => self.tr(crate::msg::audio::RAISE_LEVEL_START_MONITORING),
            Notice::Ready if !running && !self.can_start_click() => self.tr(crate::msg::audio::RETURN_STUDIO_EXIT_MIDI_LEARN_PREVIEW),
            Notice::Ready if !running && state.hold_monitor => self.tr(crate::msg::audio::CONFIRM_DEDICATED_HEADPHONE_OUTPUT_CLICK_STAYS),
            Notice::Ready if !running => self.tr(crate::msg::audio::CHECK_HEADPHONE_OUTPUT_COLLAPSE_METRONOME_LEAVE),
            Notice::Ready if state.hold_monitor => self.tr(crate::msg::audio::CLICK_STAYS_PANEL_CLOSED_AIR_CLICK),
            Notice::Ready => self.tr(crate::msg::audio::COLLAPSING_METRONOME_LEAVING_AUDIO_STOPS_PREVIEW),
        };
        block = block.child(self.body_text(hint));
        #[cfg(any(windows, target_os = "macos"))]
        {
            block = block.child(self.clip_monitor(cx));
        }
        block
    }

    pub(in crate::gpui_app) fn render_metronome(&self, cx: &mut Context<Self>) -> Div {
        let expanded = self.metronome.expanded;
        let title = if expanded {
            self.tr(crate::msg::audio::COLLAPSE)
        } else {
            self.tr(crate::msg::shared::SETTINGS)
        };
        let tapped = self
            .tap_times
            .last()
            .is_some_and(|last| last.elapsed() < Duration::from_millis(180));
        let waiting =
            self.tap_times.len() == 1 && self.tap_times[0].elapsed() < Duration::from_millis(1650);
        let tap_label = if waiting {
            self.tr(crate::msg::audio::TAP_AGAIN)
        } else {
            self.tr(crate::msg::audio::TAP_TEMPO)
        };
        let mut header = network_row()
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::shared::METRONOME)))
            .child(self.beat_pills())
            .child(
                self.heading(format!("{:.2} BPM", self.workspace.arena.bpm))
                    .w(px(90.))
                    .text_center(),
            )
            .child(
                self.keycap("metronome-tap", tap_label, tapped)
                    .min_w(px(90.))
                    // Measure the strike, not how long the pointer was held.
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.tap_tempo();
                            cx.notify();
                        }),
                    ),
            )
            .child(self.body_text(self.beat_source()).flex_1().min_w_0());
        let delay = self.metronome.clock.line.delay_ms;
        if !expanded && self.metronome.monitoring() {
            header = header.child(
                self.keycap("beat-stop-held", self.tr(crate::msg::audio::STOP_AUDIO), true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_click_monitor();
                        cx.notify();
                    })),
            );
        } else if !expanded && delay != 0 {
            header = header.child(self.body_text(format!("{delay:+} ms")));
        }
        header = header.child(
            self.keycap("toggle-beat-card", title, false)
                .on_click(cx.listener(|this, _, _, cx| {
                    let meter = &mut this.metronome;
                    meter.expanded = !meter.expanded;
                    if !meter.expanded {
                        this.stop_click_preview();
                    }
                    cx.notify();
                })),
        );
        let mut card = self.network_card().child(header);
        // Keep the warning next to Tap, even when the controls are collapsed.
        let warning = match (self.tap_has_sync(), self.tap_has_queue()) {
            (true, true) => Some(self.tr(crate::msg::audio::TAP_TEMPO_STOPS_AUDIO_DJ_SYNC_PANEL)),
            (true, false) => Some(self.tr(crate::msg::audio::TAP_TEMPO_STOPS_AUDIO_DJ_SYNC)),
            (false, true) => Some(self.tr(crate::msg::audio::TAPPING_CANCELS_QUEUED_TAKES_FX)),
            (false, false) => None,
        };
        if let Some(warning) = warning {
            card = card.child(
                self.body_text(warning)
                    .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
            );
        }
        if expanded {
            card = card.child(self.beat_sync(cx));
            if let Some(target) = self.local_audio_target() {
                card = card.child(self.beat_rate(target, cx));
                if self.metronome.calibrating {
                    if let Some(raw) = self.metronome.follow.available_bpm() {
                        card = card.child(self.compare_rate(target, raw, cx));
                    }
                }
            }
            if self.metronome.calibrating {
                card = card
                    .child(self.beat_calibration(cx))
                    .child(self.beat_delay(cx))
                    .child(self.input_latency(cx));
            }
            card = card.child(self.beat_monitor(cx));
        }
        card
    }
}

#[cfg(test)]
mod preview_tests {
    use super::{follow::Rate, preview_request, rate_caption};

    #[test]
    fn beat_rate_previews_use_the_detected_tempo_only_and_never_clip() {
        assert_eq!(rate_caption("½", Rate::Half, Some(168.)), "½   84.0");
        assert_eq!(rate_caption("2×", Rate::Double, Some(84.)), "2×   168.0");
        assert_eq!(rate_caption("1×", Rate::Normal, Some(84.5)), "1×   84.5");
        assert_eq!(rate_caption("½", Rate::Half, Some(79.99)), "½   —");
        assert_eq!(rate_caption("2×", Rate::Double, Some(121.)), "2×   —");
        assert_eq!(rate_caption("½", Rate::Half, None), "½");
    }

    #[test]
    fn only_an_explicit_start_on_the_same_idle_device_can_open_a_click() {
        assert_eq!(preview_request(true, false, false, true), Some(true));
        assert_eq!(preview_request(true, true, true, true), Some(false));
        assert_eq!(preview_request(true, true, false, true), None);
        assert_eq!(preview_request(false, false, false, true), None);
        assert_eq!(preview_request(true, false, true, true), None);
        assert_eq!(preview_request(true, false, false, false), None);
    }
}
