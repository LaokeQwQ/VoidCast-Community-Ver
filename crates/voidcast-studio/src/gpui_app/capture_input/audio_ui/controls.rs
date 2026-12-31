//! F8 lists local sources without opening them. Starting analysis is an explicit action.
use super::*;

#[cfg(windows)]
const MIC: Backend = Backend::Microphone;
#[cfg(target_os = "macos")]
const MIC: Backend = Backend::CoreAudio;

pub(super) fn follows_device(backend: Backend) -> bool {
    #[cfg(windows)]
    return matches!(backend, Backend::Microphone | Backend::SystemOutput);
    #[cfg(target_os = "macos")]
    return matches!(backend, Backend::SystemOutput | Backend::AppOutput);
}

fn has_buffer_control(backend: Backend) -> bool {
    !matches!(backend, Backend::Asio | Backend::Jack) && (cfg!(windows) || !follows_device(backend))
}

// Relative to the analyzer's normalized full-mix envelope, not the
// selected instrument, post-gain route or a hardware peak / clipping meter.
fn input_db(frames: u64, envelope: f32) -> Option<i16> {
    if frames == 0 || !envelope.is_finite() || envelope < 0. {
        return None;
    }
    Some((20. * envelope.clamp(0.001, 1.).log10()).round() as i16)
}

#[derive(Clone, Copy)]
enum Choice {
    Backend(Backend),
    Device(usize),
    Rate(u32),
    Frames(u32),
    Continuous(bool),
    AutoGain(bool),
}

fn gain_caption(enabled: bool, english: bool) -> &'static str {
    match (enabled, english) {
        (true, true) => "Auto gain: On",
        (false, true) => "Auto gain: Off",
        (true, false) => "自动增益 · 开",
        (false, false) => "自动增益 · 关",
    }
}

impl VoidCastStudioView {
    /// Do not replace the saved endpoint while opening the editor from Sources.
    pub(in crate::gpui_app) fn prepare_audio_choices(&mut self) {
        let panel = &self.network_panel.audio;
        if self.drawer == Some(Drawer::Network)
            && self.can_edit_audio()
            && self.capture_path.is_none()
            && panel.draft.backend == MIC
            && panel.draft.device.is_empty()
            && panel.source().is_none()
            && !panel.scanning()
            && panel.issue.is_none()
            && panel.devices.is_none()
        {
            self.open_audio_choices(MIC);
        }
    }

    pub(in crate::gpui_app) fn open_audio_choices(&mut self, backend: Backend) {
        if self.drawer != Some(Drawer::Network) || !self.audio_edit_allowed() {
            return;
        }
        let panel = &mut self.network_panel.audio;
        if panel.draft.backend == backend && panel.scanning() {
            return;
        }
        panel.set_backend(backend);
        if panel.draft.backend == backend && !panel.scanning() && audio::Panel::available(backend) {
            panel.scan();
        }
    }

    fn pick_audio(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        selected: bool,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let panel = &self.network_panel.audio;
        let backend = panel.draft.backend;
        let profile = (!matches!(choice, Choice::Device(_) | Choice::Backend(_)))
            .then(|| panel.draft.clone());
        let expected = match choice {
            Choice::Device(i) => panel
                .devices
                .as_ref()
                .and_then(|list| list.entries.get(i))
                .map(|d| d.name.clone()),
            _ => None,
        };
        self.keycap(id, label, selected)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Choice::Backend(b) = choice {
                    this.open_audio_choices(b);
                    cx.notify();
                    return;
                }
                if this.drawer != Some(Drawer::Network) || !this.audio_edit_allowed() {
                    return;
                }
                let panel = &mut this.network_panel.audio;
                if panel.draft.backend != backend
                    || profile.as_ref().is_some_and(|source| panel.profile() != Some(source))
                {
                    return;
                }
                match choice {
                    Choice::Device(i) => {
                        // A scan may have replaced this row between mouse-down and release.
                        let Some(d) = panel.devices.as_ref().and_then(|list| list.entries.get(i))
                        else {
                            return;
                        };
                        if panel.scanning()
                            || d.backend != backend
                            || expected.as_ref() != Some(&d.name)
                        {
                            return;
                        }
                        let changed = panel.draft.device != d.name;
                        panel.select(i);
                        if changed {
                            panel.restore_gain(&this.prefs.audio_inputs);
                        }
                    }
                    Choice::Rate(n) if backend != Backend::Jack && !follows_device(backend) => {
                        panel.draft.set_input_rate(n);
                        // DirectShow requires a duration before it reveals the
                        // native clock. Native mode follows both parameters.
                        if backend == Backend::DirectShow && n == 0 {
                            panel.draft.set_buffer_samples(0);
                        }
                    }
                    Choice::Frames(n)
                        if has_buffer_control(backend) =>
                    {
                        panel.draft.set_buffer_samples(n);
                    }
                    Choice::Continuous(on) => panel.draft.continuous = on,
                    Choice::AutoGain(on) => panel.draft.auto_gain = on,
                    _ => return,
                }
                cx.notify();
            }))
    }

    fn audio_backends(&self, cx: &mut Context<Self>) -> Div {
        let backend = self.network_panel.audio.draft.backend;
        let mut row = h_flex().w_full().gap(px(5.)).flex_wrap().items_center();
        for (i, (b, label)) in [
            (MIC, self.tr(crate::msg::shared::MICROPHONE)),
            (Backend::SystemOutput, self.tr(crate::msg::shared::SYSTEM_AUDIO)),
            (Backend::AppOutput, self.tr(crate::msg::shared::APP_AUDIO)),
        ]
        .into_iter()
        .enumerate()
        {
            if audio::Panel::available(b) {
                row = row.child(
                    self.pick_audio(
                        format!("in-host-{i}"),
                        label,
                        backend == b,
                        Choice::Backend(b),
                        cx,
                    )
                    .h(px(32.))
                    .px(px(14.)),
                );
            }
        }
        #[cfg(windows)]
        {
            row = row
                .child(div().flex_1())
                .child(self.body_text(self.tr(crate::msg::inputs::ADVANCED)));
            for (b, label) in [
                (Backend::DirectShow, "DirectShow"),
            ] {
                if audio::Panel::available(b) {
                    row = row.child(
                        self.pick_audio(
                            format!("in-driver-{label}"),
                            label,
                            backend == b,
                            Choice::Backend(b),
                            cx,
                        )
                        .px(px(8.))
                        .text_size(px(11.)),
                    );
                }
            }
        }
        row
    }

    fn audio_hint(&self, backend: Backend, empty: bool) -> &'static str {
        match backend {
            Backend::SystemOutput | Backend::AppOutput if cfg!(target_os = "macos") && empty => self.tr(crate::msg::inputs::NO_SOURCES_CHECK_RECORDING_ACCESS_PRIVACY),
            Backend::AppOutput if empty => self.tr(crate::msg::inputs::NO_APPS_FOUND_START_PLAYBACK_APP),
            Backend::AppOutput => self.tr(crate::msg::inputs::ONLY_SELECTED_APP_ANALYZED_IF_MISSING),
            Backend::SystemOutput if empty => self.tr(crate::msg::inputs::NO_PLAYBACK_DEVICE_SELECT_SPEAKERS_HEADPHONES),
            Backend::SystemOutput => self.tr(crate::msg::inputs::CHOOSE_OUTPUT_YOU_HEAR_SIGNAL_NOT),
            MIC if empty && cfg!(windows) => self.tr(crate::msg::inputs::NO_MIC_FOUND_CHECK_SOUND_INPUTS),
            MIC if empty => self.tr(crate::msg::inputs::NO_MIC_FOUND_CHECK_SOUND_INPUTS_CONTROLS),
            MIC => self.tr(crate::msg::inputs::CHOOSE_MIC_INTERFACE_SCANNING_DOES_NOT),
            _ => self.tr(crate::msg::inputs::DIRECTSHOW_INPUT_CONNECT_ENABLE_RECORDING_DEVICE),
        }
    }

    fn audio_device_rows(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.network_panel.audio;
        let backend = panel.draft.backend;
        let devices = panel
            .devices
            .as_ref()
            .map(|d| d.entries.as_slice())
            .unwrap_or_default();
        let count = devices.len();
        let index = panel.selected.min(count.saturating_sub(1));
        let mut rows = v_flex().w_full().gap(px(4.));
        if panel.scanning() {
            return rows.child(
                self.body_text(self.tr(crate::msg::inputs::LOOKING_SOURCES))
                    .py(px(6.)),
            );
        }

        let empty = count == 0 && panel.devices.is_some();
        let hint = if count == 0 && !empty && !panel.draft.device.is_empty() {
            format!(
                "{}  ·  {}",
                self.tr(crate::msg::inputs::EDITING_SOURCE),
                panel.draft.display_name()
            )
        } else {
            self.audio_hint(backend, empty).to_owned()
        };
        let mut line = h_flex()
            .w_full()
            .items_center()
            .gap(px(6.))
            .child(self.body_text(hint).flex_1().min_w_0());
        let start = index / 3 * 3;
        if count > 3 {
            let prev = if start > 0 {
                start - 3
            } else {
                (count - 1) / 3 * 3
            };
            let next = if start + 3 < count { start + 3 } else { 0 };
            line = line
                .child(self.pick_audio("in-prev", "‹", false, Choice::Device(prev), cx))
                .child(self.body_text(format!(
                    "{}–{} / {count}",
                    start + 1,
                    (start + 3).min(count)
                )))
                .child(self.pick_audio("in-next", "›", false, Choice::Device(next), cx));
        }
        let refresh = if backend == Backend::AppOutput {
            self.tr(crate::msg::inputs::SCAN_APPS)
        } else if backend == Backend::SystemOutput {
            self.tr(crate::msg::inputs::SCAN_OUTPUTS)
        } else {
            self.tr(crate::msg::inputs::SCAN_INPUTS)
        };
        rows = rows.child(line.child(self.pick_audio(
            "in-scan",
            refresh,
            false,
            Choice::Backend(backend),
            cx,
        )));
        // Keep three direct choices on screen at 960 × 600. Arrows select the next or previous page.
        for (i, device) in devices.iter().enumerate().skip(start).take(3) {
            let selected = i == index && panel.draft.device == device.name;
            let current = panel
                .source()
                .is_some_and(|s| s.backend == device.backend && s.device == device.name);
            let label = device.label.clone();
            rows = rows.child(
                self.pick_audio(
                    format!("in-device-{i}"),
                    format!("{:02}", i + 1),
                    selected,
                    Choice::Device(i),
                    cx,
                )
                .w_full()
                .h(px(30.))
                .justify_start()
                .gap(px(10.))
                .px(px(12.))
                .child(div().min_w_0().flex_1().truncate().child(label.clone()))
                .when(current, |row| {
                    row.child(self.tr(crate::msg::inputs::CURRENT_INPUT))
                })
                .when(selected && !current, |row| {
                    row.child(self.tr(crate::msg::inputs::SELECTED))
                })
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                }),
            );
        }
        rows
    }

    fn audio_format_rows(&self, cx: &mut Context<Self>) -> Div {
        let draft = &self.network_panel.audio.draft;
        let mut rows = v_flex().w_full().gap(px(6.));
        if follows_device(draft.backend) && !has_buffer_control(draft.backend) {
            return rows.child(self.body_text(self.tr(crate::msg::inputs::RATE_BUFFER_FOLLOW_SYSTEM_START_ANALYSIS)));
        }
        let mut format = h_flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(5.))
            .child(
                self.body_text(self.tr(crate::msg::inputs::ANALYSIS_RATE))
                .min_w(px(100.)),
            );
        for rate in [0, 44_100, 48_000, 96_000] {
            let caption = if rate == 0 {
                if draft.backend == Backend::DirectShow {
                    self.tr(crate::msg::inputs::AUTO_BUFFER)
                } else {
                    self.tr(crate::msg::shared::AUTO)
                }
                .to_owned()
            } else {
                format!("{} kHz", rate as f32 / 1000.)
            };
            format = format.child(self.pick_audio(
                format!("in-rate-{rate}"),
                caption,
                draft.sample_rate_hz == rate,
                Choice::Rate(rate),
                cx,
            ));
        }
        if !follows_device(draft.backend) {
            rows = rows.child(format);
        }
        if draft.backend == Backend::DirectShow && draft.sample_rate_hz == 0 {
            return rows.child(self.body_text(self.tr(crate::msg::inputs::RATE_BUFFER_FOLLOW_INPUT_CHOOSE_ANALYSIS)));
        }
        let host = &self.network_panel.audio;
        let clock = host
            .source()
            .filter(|s| s.same_endpoint(draft))
            .and_then(|_| host.driver_format())
            .map(|(rate, _)| rate);
        let selected = requested_samples(draft, clock);
        let mut buffer = h_flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(5.))
            .child(
                self.body_text(self.tr(crate::msg::inputs::BUFFER_SAMPLES))
                .min_w(px(100.)),
            );
        let presets = [0, 64, 128, 256, 512, 1024, 2048, 4096, 8192];
        for n in presets.into_iter().take(9) {
            let caption = if n == 0 {
                self.tr(crate::msg::shared::AUTO).to_owned()
            } else {
                n.to_string()
            };
            buffer = buffer.child(
                self.pick_audio(
                    format!("in-frame-{n}"),
                    caption,
                    selected == Some(n),
                    Choice::Frames(n),
                    cx,
                )
                .px(px(8.)),
            );
        }
        if let Some(n) = selected.filter(|&n| n > 0) {
            let mut fine = h_flex().flex_shrink_0().items_center().gap(px(4.));
            if (65..=48_000).contains(&n) {
                fine = fine.child(self.pick_audio(
                    "in-samples-minus",
                    "−",
                    false,
                    Choice::Frames(n - 1),
                    cx,
                ));
            }
            fine = fine.child(
                self.body_text(format!("{n} samples"))
                    .w(px(106.))
                    .text_center()
                    .font_family(crate::theme::mono_family()),
            );
            if (64..48_000).contains(&n) {
                fine = fine.child(self.pick_audio(
                    "in-samples-plus",
                    "+",
                    false,
                    Choice::Frames(n + 1),
                    cx,
                ));
            }
            buffer = buffer.child(fine);
        }
        let note = if selected.is_none() {
            self.tr(crate::msg::inputs::SAVED_BUFFER_RETAINED_START_INPUT_READ)
        } else if follows_device(draft.backend) {
            self.tr(crate::msg::inputs::DEVICE_OWNS_RATE_START_ANALYSIS_SEE)
        } else if draft.backend == Backend::DirectShow {
            self.tr(crate::msg::inputs::ANALYSIS_RATE_ONLY_DIRECTSHOW_ROUNDS_REQUEST)
        } else {
            self.tr(crate::msg::inputs::AUTO_PREFERS_INPUT_FORMAT_OVERRIDES_AFFECT)
        };
        rows.child(buffer).child(self.body_text(note))
    }

    /// Same linear energy and accent as the renderer. Keep a fixed cell:
    /// the ball reacts to the sound, the buttons next to it never move.
    pub(in crate::gpui_app) fn audio_pulse_indicator(&self) -> Div {
        let p = self.theme.palette;
        let host = &self.network_panel.audio;
        let strength = self.audio_meter.pulse;
        let diameter = 7. + 14. * strength;
        let color = if host.dropouts() > 0 {
            p.arena_amber()
        } else if strength > 0.015 {
            p.arena_teal_bright()
        } else {
            p.arena_muted()
        };
        h_flex()
            .w(px(26.))
            .h(px(26.))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(diameter))
                    .rounded(px(12.))
                    .bg(to_gpui_rgb(color)),
            )
    }

    fn input_level_strip(&self, current: &Profile, db: Option<i16>) -> Div {
        let p = self.theme.palette;
        let host = &self.network_panel.audio;
        let level = db.map_or(0., |d| f32::from(d + 60) / 60.);
        let value = match db {
            None => "—".to_owned(),
            Some(-60) => "≤ −60 dB".to_owned(),
            Some(d) => format!("{d} dB"),
        };
        let hint = if host.releasing() || host.waiting_on_driver() {
            self.tr(crate::msg::inputs::WAITING_DRIVER)
        } else if db.is_none() {
            self.tr(crate::msg::inputs::WAITING_AUDIO_FRAMES)
        } else if host.warm() {
            self.tr(crate::msg::inputs::METER_ONLY_VISUAL_RESPONSE_PAUSED)
        } else if db == Some(-60) {
            match current.backend {
                Backend::AppOutput => {
                    self.tr(crate::msg::inputs::PLAY_AUDIO_SELECTED_APP)
                }
                Backend::SystemOutput => {
                    self.tr(crate::msg::inputs::CHECK_ACTIVE_PLAYBACK_DEVICE)
                }
                _ => self.tr(crate::msg::inputs::CHECK_MUTE_INPUT_GAIN),
            }
        } else if self.workspace.arena.beat_response.sensitivity == 0 {
            self.tr(crate::msg::inputs::RESPONSE_SENSITIVITY_AT_0)
        } else {
            self.tr(crate::msg::inputs::DOTS_MARK_DETECTED_HITS)
        };
        let color = if level == 0. {
            p.arena_amber_text()
        } else if host.warm() {
            p.arena_muted()
        } else {
            p.arena_teal_bright()
        };
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .child(self.body_text(if current.auto_gain {
                self.tr(crate::msg::inputs::AFTER_GAIN)
            } else {
                self.tr(crate::msg::inputs::INPUT_LEVEL)
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(7.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(to_gpui_rgb(p.arena_control()))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(level))
                            .rounded(px(4.))
                            .bg(to_gpui_rgb(color)),
                    ),
            )
            .child(
                self.body_text(value)
                    .w(px(78.))
                    .text_right()
                    .font_family(crate::theme::mono_family())
                    .text_color(to_gpui_rgb(color)),
            )
            .child(
                self.body_text(hint)
                    .w(px(264.))
                    .text_right()
                    .text_size(px(12.)),
            )
    }

    pub(in crate::gpui_app) fn render_audio_input(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let host = &self.network_panel.audio;
        let db = host
            .features()
            .and_then(|raw| input_db(raw.frames_processed, raw.envelope));
        let (status, color) = if host.releasing() || host.waiting_on_driver() {
            (self.audio_badge(), p.arena_amber_text())
        } else if host.source().is_none() {
            (self.audio_badge(), p.arena_muted())
        } else if db.is_none() {
            (
                self.tr(crate::msg::shared::WAITING_SIGNAL),
                p.arena_amber_text(),
            )
        } else if host.warm() {
            (self.audio_badge(), p.arena_muted())
        } else if db == Some(-60) {
            (self.tr(crate::msg::inputs::VERY_LOW_INPUT), p.arena_amber_text())
        } else {
            (self.audio_badge(), p.arena_teal_bright())
        };
        let mut top = h_flex()
            .w_full()
            .items_center()
            .gap(px(6.))
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::inputs::LIVE_AUDIO)))
            .child(self.body_text(status).text_color(to_gpui_rgb(color)))
            .child(div().flex_1());
        if host.source().is_some() {
            top = top.child(
                self.keycap("f8-stop", self.tr(crate::msg::shared::STOP_INPUT_CONTROLS), false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_audio_input();
                        cx.notify();
                    })),
            );
        }
        let mut rows = v_flex()
            .w_full()
            .gap(px(8.))
            .rounded(px(6.))
            .p(px(12.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(top);
        if let Some(current) = host.source() {
            let name = current.display_name().to_owned();
            let mut text = source_details(current, self.prefs.english);
            if let Some((rate, frames)) = host.driver_format().filter(|(rate, _)| *rate > 0) {
                let label = if matches!(current.backend, Backend::AppOutput | Backend::DirectShow)
                    || cfg!(target_os = "macos")
                {
                    self.tr(crate::msg::inputs::ANALYSIS)
                } else {
                    self.tr(crate::msg::shared::ACTUAL)
                };
                text.push_str(&format!("   /   {label} {rate} Hz"));
                if frames > 0 {
                    text.push_str(&format!(" · {frames} samples"));
                }
            }
            rows = rows
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            self.body_text(self.tr(crate::msg::inputs::CURRENT_INPUT))
                                .flex_shrink_0(),
                        )
                        .child(
                            self.body_text(name.clone())
                                .id("in-current-name")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                                }),
                        ),
                )
                .child(self.body_text(text))
                .child(self.input_level_strip(current, db))
                .child(self.render_audio_levels(true));
            let gaps = host.dropouts();
            if gaps > 0 {
                let tip = self.tr(crate::msg::inputs::IF_RISING_STOP_INPUT_CHECK_DRIVER);
                rows = rows.child(
                    self.body_text(format!(
                        "{} {gaps} · {tip}",
                        self.tr(crate::msg::inputs::INPUT_GAPS_BATCHES)
                    ))
                    .text_color(to_gpui_rgb(p.arena_amber())),
                );
            }
        }
        if !self.can_edit_audio() {
            return rows.child(
                self.body_text(if self.midi_routing() == MidiRouting::LearnOnly {
                    self.tr(crate::msg::inputs::PRESS_M_LEAVE_MIDI_LEARN_BEFORE)
                } else {
                    self.tr(crate::msg::inputs::RETURN_UNLOCKED_STUDIO_SET_UP_AUDIO)
                }),
            );
        }
        // Put the first actionable control above the fold. Once connected,
        // keep the live meters and band controls together when browsing devices.
        let setup = self.audio_setup(cx);
        let response = v_flex().w_full().min_w_0().gap(px(7.))
            .child(self.render_band_picker("f8", cx))
            .child(self.body_text(self.tr(crate::msg::inputs::SELECT_PICTURE_LAYER_THEN_OPEN_LAYER)))
            .child(self.body_text(self.tr(crate::msg::inputs::DRUM_INCLUDES_KICKS_SNARES_CYMBALS_AUTO)));
        let rule = div().h(px(1.)).w_full().bg(to_gpui_rgb(p.arena_control()));
        if host.source().is_some() {
            rows = rows.child(response).child(rule).child(setup);
        } else {
            rows = rows.child(setup).child(rule).child(response);
        }
        rows.child(self.body_text(self.tr(crate::msg::inputs::VOCAL_INST_ARE_ESTIMATES_FOLLOW_AUDIO)))
    }

    fn audio_setup(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let host = &self.network_panel.audio;
        let draft = &host.draft;
        let mut rows = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(7.))
            .child(self.audio_backends(cx))
            .child(self.audio_device_rows(cx));
        if let Some(list) = host.devices.as_ref().filter(|d| d.skipped > 0) {
            rows = rows.child(self.body_text(format!(
                "{} {}",
                self.tr(crate::msg::inputs::SKIPPED_AMBIGUOUS_UNSUPPORTED_SOURCES),
                list.skipped
            )));
        }
        if let Some(issue) = host.issue {
            rows = rows.child(
                self.body_text(self.t(issue.0, issue.1))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        let gain_hint = self.tr(crate::msg::inputs::BALANCES_ANALYSIS_SIGNAL_ONLY_START_APPLY);
        let mut action = h_flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(self.pick_audio(
                "in-hold",
                self.tr(crate::msg::inputs::CONTINUOUS),
                draft.continuous,
                Choice::Continuous(true),
                cx,
            ))
            .child(self.pick_audio(
                "in-demand",
                self.tr(crate::msg::inputs::DEMAND),
                !draft.continuous,
                Choice::Continuous(false),
                cx,
            ))
            .child(
                self.pick_audio(
                    "in-auto-gain",
                    gain_caption(draft.auto_gain, self.prefs.english),
                    draft.auto_gain,
                    Choice::AutoGain(!draft.auto_gain),
                    cx,
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(gain_hint).build(window, cx)
                }),
            )
            .child(div().flex_1());
        if let Some(profile) = host.profile() {
            let saved = self
                .prefs
                .audio_inputs
                .iter()
                .any(|s| s.same_endpoint(profile));
            if host.source() != Some(profile) || host.warm() {
                let label = match host.source() {
                    None => self.tr(crate::msg::inputs::START_ANALYSIS),
                    Some(current) if current == profile => self.tr(crate::msg::inputs::RESUME_ANALYSIS),
                    Some(current) if current.same_endpoint(profile) => {
                        self.tr(crate::msg::inputs::APPLY_CHANGES)
                    }
                    Some(_) => self.tr(crate::msg::inputs::SWITCH_INPUT),
                };
                let selected = profile.clone();
                let section = self.network_panel.section;
                action = action.child(self.keycap("in-start", label, true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if this.drawer == Some(Drawer::Network)
                            && this.network_panel.section == section
                            && this.network_panel.audio.profile() == Some(&selected)
                        {
                            this.enable_audio_source(&selected, false);
                            cx.notify();
                        }
                    },
                )));
            }
            let selected = profile.clone();
            action = action.child(
                self.keycap(
                    "in-save",
                    if saved {
                        self.tr(crate::msg::inputs::UPDATE_SOURCE)
                    } else {
                        self.tr(crate::msg::inputs::ADD_SOURCES)
                    },
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.drawer == Some(Drawer::Network)
                        && this.network_panel.audio.profile() == Some(&selected)
                    {
                        this.commit_audio_source(selected.clone(), false);
                        cx.notify();
                    }
                })),
            );
        }
        if host.profile().is_some() {
            rows = rows.child(action)
                .child(self.audio_format_rows(cx))
                .child(self.body_text(if cfg!(target_os = "macos")
                    && matches!(draft.backend, Backend::SystemOutput | Backend::AppOutput)
                {
                    if draft.continuous {
                        self.tr(crate::msg::inputs::ENABLE_ANALYSIS_THEN_TAP_PAD_EJECT)
                    } else {
                        self.tr(crate::msg::inputs::CLOSING_F8_ENDS_TEST_ENABLE_SOURCES)
                    }
                } else if draft.continuous {
                self.tr(crate::msg::inputs::OPENS_FIRST_USE_EJECT_KEEPS_INPUT)
            } else {
                self.tr(crate::msg::inputs::F8_TEST_ENDS_CLOSE_SOURCES_STAY)
            }));
        }
        rows.child(self.body_text(self.tr(crate::msg::inputs::LOCAL_ANALYSIS_ONLY_NO_RECORDING_PLAYBACK)))
    }
}

#[cfg(test)]
mod meter_tests {
    use super::{gain_caption, input_db};

    #[test]
    fn auto_gain_switch_names_both_states_in_each_language() {
        assert_eq!(gain_caption(false, false), "自动增益 · 关");
        assert_eq!(gain_caption(true, false), "自动增益 · 开");
        assert_eq!(gain_caption(false, true), "Auto gain: Off");
        assert_eq!(gain_caption(true, true), "Auto gain: On");
    }

    #[test]
    fn input_meter_distinguishes_silent_frames_from_no_stream() {
        assert_eq!(input_db(0, 0.), None);
        assert_eq!(input_db(0, 1.), None);
        for bad in [f32::NAN, f32::INFINITY, -0.01] {
            assert_eq!(input_db(1, bad), None);
        }
        assert_eq!(input_db(1, 0.), Some(-60));
        assert_eq!(input_db(1, 0.0002), Some(-60));
        assert_eq!(input_db(1, 0.01), Some(-40));
        assert_eq!(input_db(1, 0.5), Some(-6));
        assert_eq!(input_db(1, 1.2), Some(0));
    }
}
