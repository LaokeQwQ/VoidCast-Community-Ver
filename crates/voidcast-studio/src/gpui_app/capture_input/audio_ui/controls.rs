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
    audio::Panel::available(backend) && (cfg!(windows) || !follows_device(backend))
}

// Only the readout uses decibels. Inputs are true PCM amplitudes before
// trim, not musical feature levels or a normalized speaker volume.
fn input_db(value: f32) -> Option<i16> {
    (value.is_finite() && value >= 0.)
        .then(|| (20. * value.clamp(0.001, 1.).log10()).round() as i16)
}

fn meter_values(levels: Option<(f32, f32)>) -> Option<(i16, i16)> {
    let (rms, peak) = levels?;
    Some((input_db(rms)?, input_db(peak)?))
}

fn db_text(value: Option<i16>) -> String {
    match value {
        None => "—".to_owned(),
        Some(-60) => "≤−60".to_owned(),
        Some(db) => db.to_string(),
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Backend(Backend),
    Device(usize),
    Page(usize),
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
        let profile = (!matches!(
            choice,
            Choice::Device(_) | Choice::Page(_) | Choice::Backend(_)
        ))
        .then(|| panel.draft.clone());
        let expected = match choice {
            Choice::Device(i) | Choice::Page(i) => panel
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
                if this.drawer != Some(Drawer::Network)
                    || !this.network_panel.section.audio()
                    || !this.audio_edit_allowed()
                {
                    return;
                }
                let panel = &mut this.network_panel.audio;
                if panel.draft.backend != backend
                    || profile
                        .as_ref()
                        .is_some_and(|source| panel.profile() != Some(source))
                {
                    return;
                }
                match choice {
                    Choice::Device(i) | Choice::Page(i) => {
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
                        if matches!(choice, Choice::Page(_)) {
                            panel.browse(i);
                            cx.notify();
                            return;
                        }
                        let changed = panel.draft.device != d.name;
                        panel.select(i);
                        if changed {
                            panel.restore_profile(&this.prefs.audio_inputs, false);
                        }
                    }
                    Choice::Rate(n) if audio::Panel::available(backend) && !follows_device(backend) => {
                        panel.draft.set_input_rate(n);
                        // DirectShow requires a duration before it reveals the
                        // native clock. Native mode follows both parameters.
                        if backend == Backend::DirectShow && n == 0 {
                            panel.draft.set_buffer_samples(0);
                        }
                    }
                    Choice::Frames(n) if has_buffer_control(backend) => {
                        panel.draft.set_buffer_samples(n);
                    }
                    Choice::Continuous(on) => panel.draft.continuous = on,
                    Choice::AutoGain(on) => panel.draft.auto_gain = on,
                    _ => return,
                }
                panel.cancel_switch();
                cx.notify();
            }))
    }

    fn audio_backends(&self, cx: &mut Context<Self>) -> Div {
        let backend = self.network_panel.audio.draft.backend;
        let mut row = h_flex().w_full().gap(px(5.)).flex_wrap().items_center();
        let p = self.theme.palette;
        for (i, (b, icon, label)) in [
            (
                MIC,
                "icons/mic.svg",
                self.tr(crate::msg::shared::MICROPHONE),
            ),
            (
                Backend::SystemOutput,
                "icons/monitor.svg",
                self.tr(crate::msg::shared::SYSTEM_AUDIO),
            ),
            (
                Backend::AppOutput,
                "icons/layers.svg",
                self.tr(crate::msg::shared::APP_AUDIO),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if audio::Panel::available(b) {
                row = row.child(
                    self.pick_audio(
                        format!("in-host-{i}"),
                        "",
                        backend == b,
                        Choice::Backend(b),
                        cx,
                    )
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(5.))
                    .child(icon_svg(
                        icon,
                        px(14.),
                        if backend == b {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                    ))
                    .child(label),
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
            Backend::SystemOutput | Backend::AppOutput if cfg!(target_os = "macos") && empty => {
                self.tr(crate::msg::inputs::NO_SOURCES_CHECK_RECORDING_ACCESS_PRIVACY)
            }
            Backend::AppOutput if empty => {
                self.tr(crate::msg::inputs::NO_APPS_FOUND_START_PLAYBACK_APP)
            }
            Backend::AppOutput => {
                self.tr(crate::msg::inputs::ONLY_SELECTED_APP_ANALYZED_IF_MISSING)
            }
            Backend::SystemOutput if empty => {
                self.tr(crate::msg::inputs::NO_PLAYBACK_DEVICE_SELECT_SPEAKERS_HEADPHONES)
            }
            Backend::SystemOutput => self.tr(crate::msg::inputs::CHOOSE_OUTPUT_YOU_HEAR_SIGNAL_NOT),
            MIC if empty && cfg!(windows) => {
                self.tr(crate::msg::inputs::NO_MIC_FOUND_CHECK_SOUND_INPUTS)
            }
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

        let page_size = audio::Panel::PAGE_SIZE;
        let start = panel.page_start();
        let p = self.theme.palette;
        let empty = count == 0 && panel.devices.is_some();
        let mut line = h_flex().w_full().items_center().gap(px(6.));
        if count == 0 && panel.issue.is_none() {
            let hint = if !empty && !panel.draft.device.is_empty() {
                format!(
                    "{} · {}",
                    self.tr(crate::msg::inputs::EDITING_SOURCE),
                    panel.draft.display_name()
                )
            } else {
                self.audio_hint(backend, empty).to_owned()
            };
            line = line.child(self.body_text(hint).flex_1().min_w_0());
        } else {
            line = line.child(self.body_text(self.tr(crate::msg::audio::CONFIGURE)));
            if count > 0 {
                let hint = self.audio_hint(backend, false);
                line = line.child(
                    div()
                        .id("audio-source-help")
                        .child(icon_svg("icons/help.svg", px(14.), p.arena_muted()))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(hint).build(w, cx)
                        }),
                );
            }
            line = line.child(div().flex_1());
        }
        if count > page_size {
            let prev = if start > 0 {
                start - page_size
            } else {
                (count - 1) / page_size * page_size
            };
            let next = if start + page_size < count {
                start + page_size
            } else {
                0
            };
            let button =
                |id: &'static str, icon, page, hint: &'static str, cx: &mut Context<Self>| {
                    self.pick_audio(id, "", false, Choice::Page(page), cx)
                        .w(px(30.))
                        .px(px(0.))
                        .gap(px(0.))
                        .child(icon_svg(icon, px(15.), p.arena_text()))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(hint).build(w, cx)
                        })
                };
            line = line
                .child(button(
                    "in-prev",
                    "icons/chevron-left.svg",
                    prev,
                    self.tr(crate::msg::audio::PREV_PAGE),
                    cx,
                ))
                .child(
                    self.body_text(format!(
                        "{}–{} / {count}",
                        start + 1,
                        (start + page_size).min(count)
                    ))
                    .text_center()
                    .font_family(crate::theme::mono_family()),
                )
                .child(button(
                    "in-next",
                    "icons/chevron-right.svg",
                    next,
                    self.tr(crate::msg::audio::NEXT_PAGE),
                    cx,
                ));
        }
        let refresh = if backend == Backend::AppOutput {
            self.tr(crate::msg::inputs::SCAN_APPS)
        } else if backend == Backend::SystemOutput {
            self.tr(crate::msg::inputs::SCAN_OUTPUTS)
        } else {
            self.tr(crate::msg::inputs::SCAN_INPUTS)
        };
        rows = rows.child(
            line.child(
                self.pick_audio("in-scan", refresh, false, Choice::Backend(backend), cx)
                    .child(icon_svg("icons/refresh.svg", px(13.), p.arena_text())),
            ),
        );
        // Browsing is never a selection. The action row names the selected
        // source and links back when it is on another page.
        for (i, device) in devices.iter().enumerate().skip(start).take(page_size) {
            let selected = i == index && panel.draft.device == device.name;
            let current = panel.source().is_some_and(|s| {
                s.backend == device.backend
                    && s.device == device.name
            });
            let label = device.label.clone();
            let text = if selected {
                p.arena_active_clip_text()
            } else {
                p.arena_text()
            };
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
                    row.child(icon_svg("icons/radio.svg", px(14.), text))
                        .child(self.tr(crate::msg::inputs::CURRENT_INPUT))
                })
                .when(selected && !current, |row| {
                    row.child(icon_svg("icons/check.svg", px(14.), text))
                        .child(self.tr(crate::msg::inputs::SELECTED))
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
            return rows.child(
                self.body_text(
                    self.tr(crate::msg::inputs::RATE_BUFFER_FOLLOW_SYSTEM_START_ANALYSIS),
                ),
            );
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
                self.tr(crate::msg::shared::AUTO).to_owned()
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
        } else {
            rows = rows.child(
                h_flex()
                    .gap(px(9.))
                    .items_center()
                    .child(
                        self.body_text(self.tr(crate::msg::inputs::SAMPLE_RATE))
                            .min_w(px(100.)),
                    )
                    .child(
                        self.body_text(self.tr(crate::msg::audio::CLOCK_DEVICE))
                            .text_color(to_gpui_rgb(self.theme.palette.arena_text())),
                    ),
            );
        }
        if draft.backend == Backend::DirectShow && draft.sample_rate_hz == 0 {
            return rows.child(
                self.body_text(
                    self.tr(crate::msg::inputs::RATE_BUFFER_FOLLOW_INPUT_CHOOSE_ANALYSIS),
                ),
            );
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
                    .min_w(px(100.))
                    .id("buffer-help")
                    .tooltip({
                        let tip = self.tr(crate::msg::audio::TIP_SAMPLES);
                        move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                        }
                    }),
            );
        let presets = [0, 64, 128, 256, 512, 1024, 2048, 4096, 8192];
        for n in presets {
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

    pub(super) fn audio_switch_row(&self, from_shelf: bool, cx: &mut Context<Self>) -> Div {
        let id = if from_shelf {
            "shelf-switch"
        } else {
            "f8-switch"
        };
        let host = &self.network_panel.audio;
        let cancel = host.checking().is_some();
        let Some(source) = host.checking().or_else(|| host.reconnect_option()) else {
            return div();
        };
        let expected = source.clone();
        if from_shelf && !cancel && !self.prefs.audio_inputs.contains(&expected) {
            return div();
        }
        let label = if cancel {
            format!(
                "{} · {}",
                self.tr(crate::msg::audio::CHECK_SWITCH),
                source.display_name()
            )
        } else {
            source.display_name().to_owned()
        };
        let action = self.tr(if cancel {
            crate::msg::shared::CANCEL
        } else {
            crate::msg::audio::RESUME_INPUT
        });
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .child(
                self.body_text(label)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
            )
            .child(
                self.keycap(id, action, false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if cancel {
                            if this.network_panel.audio.checking() == Some(&expected) {
                                this.network_panel.audio.cancel_switch();
                            }
                        } else if this.network_panel.audio.reconnect_option() == Some(&expected)
                            && this.audio_edit_allowed()
                        {
                            if !from_shelf {
                                this.network_panel.audio.edit(&expected);
                            }
                            this.enable_audio_source(&expected, from_shelf);
                        }
                        cx.notify();
                    })),
            )
    }

    fn input_level_strip(&self, current: &Profile, levels: Option<(i16, i16)>) -> Div {
        let p = self.theme.palette;
        let host = &self.network_panel.audio;
        let (rms, peak) = levels.unzip();
        let width = |db: i16| gpui::relative(f32::from(db + 60) / 60.);
        let hot = peak.is_some_and(|db| db >= -1);
        let color = if hot {
            p.arena_amber_text()
        } else {
            p.arena_teal_bright()
        };
        let hint = if host.releasing() || host.waiting_on_driver() {
            Some(crate::msg::inputs::WAITING_DRIVER)
        } else if host.warm() {
            Some(crate::msg::inputs::METER_ONLY_VISUAL_RESPONSE_PAUSED)
        } else if hot {
            Some(crate::msg::audio::NEAR_CLIP)
        } else if peak == Some(-60) || levels.is_none() {
            Some(match current.backend {
                Backend::AppOutput => crate::msg::inputs::PLAY_AUDIO_SELECTED_APP,
                Backend::SystemOutput => crate::msg::inputs::CHECK_ACTIVE_PLAYBACK_DEVICE,
                _ if levels.is_none() => crate::msg::inputs::WAITING_AUDIO_FRAMES,
                _ => crate::msg::inputs::CHECK_MUTE_INPUT_GAIN,
            })
        } else if self.workspace.arena.beat_response.sensitivity == 0 {
            Some(crate::msg::inputs::RESPONSE_SENSITIVITY_AT_0)
        } else {
            None
        };
        let tip = self.tr(crate::msg::audio::LEVELS_TIP);
        let meter = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(9.))
            .rounded(px(3.))
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_control()))
            .child(
                div()
                    .h_full()
                    .w(width(rms.unwrap_or(-60)))
                    .bg(to_gpui_rgb(p.arena_teal())),
            )
            .when_some(peak.filter(|db| *db > -60), |bar, db| {
                bar.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(width(db))
                        .border_r_2()
                        .border_color(to_gpui_rgb(color)),
                )
            });
        let reading = format!(
            "RMS {:>4}   {} {:>4} dBFS",
            db_text(rms),
            self.tr(crate::msg::audio::PEAK),
            db_text(peak)
        );
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(3.))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(9.))
                    .items_center()
                    .id("audio-input-level")
                    .child(self.body_text(self.tr(crate::msg::inputs::INPUT_LEVEL)))
                    .child(meter)
                    .child(
                        self.body_text(reading)
                            .font_family(crate::theme::mono_family())
                            .w(px(208.))
                            .text_size(px(12.))
                            .text_right()
                            .text_color(to_gpui_rgb(if levels.is_some() {
                                color
                            } else {
                                p.arena_muted()
                            })),
                    )
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                    }),
            )
            // Keep the clickable rows still when a brief transient reaches full scale.
            .child(
                self.body_text(hint.map_or("", |key| self.tr(key)))
                    .h(px(17.))
                    .w_full()
                    .truncate()
                    .text_size(px(11.)),
            )
    }

    pub(in crate::gpui_app) fn render_audio_input(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let host = &self.network_panel.audio;
        let levels = meter_values(host.input_levels());
        let (status, color) = if host.releasing() || host.waiting_on_driver() {
            (self.audio_badge(), p.arena_amber_text())
        } else if host.source().is_none() || host.warm() {
            (self.audio_badge(), p.arena_muted())
        } else if let Some((_, peak)) = levels {
            if peak >= -1 {
                (self.tr(crate::msg::audio::HOT_INPUT), p.arena_amber_text())
            } else if peak <= -60 {
                (
                    self.tr(crate::msg::inputs::VERY_LOW_INPUT),
                    p.arena_amber_text(),
                )
            } else {
                (self.audio_badge(), p.arena_teal_bright())
            }
        } else {
            (self.audio_badge(), p.arena_amber_text())
        };
        let local = self.tr(crate::msg::inputs::LOCAL_ANALYSIS_ONLY_NO_RECORDING_PLAYBACK);
        let mut top = h_flex()
            .w_full()
            .items_center()
            .gap(px(6.))
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::inputs::LIVE_AUDIO)))
            .child(div().size(px(7.)).rounded(px(4.)).bg(to_gpui_rgb(color)))
            .child(self.body_text(status).text_color(to_gpui_rgb(color)))
            .child(div().flex_1())
            .child(
                self.body_text(self.tr(if host.testing() {
                    crate::msg::audio::TEST_CLOSE
                } else {
                    crate::msg::audio::INPUT_ONLY
                }))
                .id("audio-source-local")
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(local).build(w, cx)),
            );
        if host.source().is_some() {
            top = top.child(
                self.keycap(
                    "f8-stop",
                    self.tr(crate::msg::shared::STOP_INPUT_CONTROLS),
                    false,
                )
                .child(icon_svg("icons/stop.svg", px(12.), p.arena_text()))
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
            let text = self.input_details(current);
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
                .child(self.input_level_strip(current, levels))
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
        if host.checking().is_some() || host.reconnect_option().is_some() {
            rows = rows.child(self.audio_switch_row(false, cx));
        }
        let band_hint = format!(
            "{} {} {}",
            self.tr(crate::msg::inputs::SELECT_PICTURE_LAYER_THEN_OPEN_LAYER),
            self.tr(crate::msg::inputs::DRUM_INCLUDES_KICKS_SNARES_CYMBALS_AUTO),
            self.tr(crate::msg::inputs::VOCAL_INST_ARE_ESTIMATES_FOLLOW_AUDIO)
        );
        rows.child(self.audio_setup(cx))
            .child(div().h(px(1.)).w_full().bg(to_gpui_rgb(p.arena_control())))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .id("input-band-help")
                    .child(self.heading(self.tr(crate::msg::audio::RESPONSE_GROUP)))
                    .child(icon_svg("icons/help.svg", px(14.), p.arena_muted()))
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(band_hint.clone()).build(w, cx)
                    }),
            )
            .child(self.render_band_picker("f8", cx))
    }

    fn audio_format_toggle(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.network_panel.audio;
        let draft = &panel.draft;
        if follows_device(draft.backend) && !has_buffer_control(draft.backend) {
            return self.audio_format_rows(cx);
        }
        let p = self.theme.palette;
        let expanded = panel.format_open;
        let tip = self.tr(crate::msg::audio::TIP_SAMPLES);
        let clock = panel
            .source()
            .filter(|s| s.same_endpoint(draft))
            .and_then(|_| panel.driver_format())
            .map(|(rate, _)| rate);
        let summary = draft_format(draft, self.prefs.english, clock);
        let icon = if expanded {
            "icons/chevron-down.svg"
        } else {
            "icons/chevron-right.svg"
        };
        let toggle = self
            .keycap("audio-format-open", "", false)
            .w_full()
            .gap(px(6.))
            .justify_start()
            .child(icon_svg(icon, px(14.), p.arena_text()))
            .child(self.tr(crate::msg::audio::FORMAT_SETTINGS))
            .child(
                self.body_text(summary)
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate(),
            )
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.drawer == Some(Drawer::Network) && this.network_panel.section.audio() {
                    this.network_panel.audio.format_open = !expanded;
                    cx.notify();
                }
            }));
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(toggle)
            .when(expanded, |row| row.child(self.audio_format_rows(cx)))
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
        let Some(profile) = host.profile() else {
            return rows;
        };
        let on_shelf = cfg!(target_os = "macos")
            && matches!(draft.backend, Backend::SystemOutput | Backend::AppOutput);
        let keep = self.tr(if on_shelf {
            crate::msg::inputs::ENABLE_ANALYSIS_THEN_TAP_PAD_EJECT
        } else {
            crate::msg::inputs::OPENS_FIRST_USE_EJECT_KEEPS_INPUT
        });
        let demand = self.tr(if on_shelf {
            crate::msg::inputs::CLOSING_F8_ENDS_TEST_ENABLE_SOURCES
        } else {
            crate::msg::inputs::F8_TEST_ENDS_CLOSE_SOURCES_STAY
        });
        let gain_hint = self.tr(crate::msg::inputs::BALANCES_ANALYSIS_SIGNAL_ONLY_START_APPLY);
        let mut action = h_flex()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(
                self.pick_audio(
                    "in-hold",
                    self.tr(crate::msg::inputs::CONTINUOUS),
                    draft.continuous,
                    Choice::Continuous(true),
                    cx,
                )
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(keep).build(w, cx)),
            )
            .child(
                self.pick_audio(
                    "in-demand",
                    self.tr(crate::msg::inputs::DEMAND),
                    !draft.continuous,
                    Choice::Continuous(false),
                    cx,
                )
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(demand).build(w, cx)),
            )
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
        if host.devices.is_some()
            && host.selected / audio::Panel::PAGE_SIZE
                != host.page_start() / audio::Panel::PAGE_SIZE
        {
            let hint = self.tr(crate::msg::audio::OFF_PAGE);
            let name = host
                .devices
                .as_ref()
                .and_then(|d| d.entries.get(host.selected))
                .map_or_else(|| profile.display_name(), |d| d.label.as_str());
            let title = format!(
                "{} · {:02}   {}",
                self.tr(if host.source() == Some(profile) {
                    crate::msg::inputs::CURRENT_INPUT
                } else {
                    crate::msg::audio::SOURCE_DRAFT
                }),
                host.selected + 1,
                name
            );
            rows = rows.child(
                self.pick_audio(
                    "audio-back-selection",
                    "",
                    false,
                    Choice::Page(host.selected),
                    cx,
                )
                .w_full()
                .justify_start()
                .child(icon_svg("icons/arrow-up.svg", px(14.), p.arena_text()))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(hint).build(w, cx)),
            );
        }
        {
            let saved = self
                .prefs
                .audio_inputs
                .iter()
                .any(|s| s.same_endpoint(profile));
            if host.checking() != Some(profile) && (host.source() != Some(profile) || host.warm()) {
                let label = match host.source() {
                    None => self.tr(crate::msg::inputs::START_ANALYSIS),
                    Some(current) if current == profile => {
                        self.tr(crate::msg::inputs::RESUME_ANALYSIS)
                    }
                    Some(current) if current.same_endpoint(profile) => {
                        self.tr(crate::msg::inputs::APPLY_CHANGES)
                    }
                    Some(_) => self.tr(crate::msg::inputs::SWITCH_INPUT),
                };
                let selected = profile.clone();
                let section = self.network_panel.section;
                action = action.child(
                    self.keycap("in-start", label, true)
                        .child(icon_svg(
                            "icons/play.svg",
                            px(13.),
                            p.arena_active_clip_text(),
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.drawer == Some(Drawer::Network)
                                && this.network_panel.section == section
                                && this.network_panel.audio.profile() == Some(&selected)
                            {
                                this.enable_audio_source(&selected, false);
                                cx.notify();
                            }
                        })),
                );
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
        rows.child(action).child(self.audio_format_toggle(cx))
    }
}

#[cfg(test)]
mod meter_tests {
    use super::{db_text, gain_caption, input_db, meter_values};

    #[test]
    fn auto_gain_switch_names_both_states_in_each_language() {
        assert_eq!(gain_caption(false, false), "自动增益 · 关");
        assert_eq!(gain_caption(true, false), "自动增益 · 开");
        assert_eq!(gain_caption(false, true), "Auto gain: Off");
        assert_eq!(gain_caption(true, true), "Auto gain: On");
    }

    #[test]
    fn input_meter_distinguishes_silent_frames_from_no_stream() {
        assert_eq!(meter_values(None), None);
        assert_eq!(meter_values(Some((0., 0.))), Some((-60, -60)));
        assert_eq!(meter_values(Some((0.5, 1.))), Some((-6, 0)));
        assert_eq!(db_text(None), "—");
        assert_eq!(db_text(Some(-60)), "≤−60");
        for bad in [f32::NAN, f32::INFINITY, -0.01] {
            assert_eq!(input_db(bad), None);
        }
        assert_eq!(input_db(0.0002), Some(-60));
        assert_eq!(input_db(0.01), Some(-40));
        assert_eq!(input_db(1.2), Some(0));
    }
}
