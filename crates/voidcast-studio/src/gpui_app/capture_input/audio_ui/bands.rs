//! Show the raw input separately from the exact gain and trigger threshold
//! used by the live route. Warm inputs must never look like active controls.
use super::*;
use crate::workspace::{BeatBand, BeatMeter, BeatResponse};
use gpui_component::tooltip::Tooltip;

mod tuning;
use tuning::{display_lane, lane_reading, percent, selection, unit, Adjust, LANES};

impl VoidCastStudioView {
    pub(super) fn sync_beat_settings(&mut self) {
        let desk = self.workspace.arena.beat_response;
        let host = &mut self.network_panel.audio;
        host.response = desk;
        host.sensitivity = desk.sensitivity.min(200);
        host.set_band(selection(desk));
    }

    pub(in crate::gpui_app) fn edit_beat_settings(
        &mut self,
        edit: impl FnOnce(&mut BeatResponse),
        cx: &mut Context<Self>,
    ) {
        if !self.audio_edit_allowed() {
            return;
        }
        let mut next = self.workspace.arena.beat_response;
        edit(&mut next);
        if next.valid() && self.workspace.arena.beat_response != next {
            self.workspace.arena.beat_response = next;
            self.sync_beat_settings();
            self.gpu
                .set_audio_features(self.network_panel.audio.modulation());
            cx.notify();
        }
    }

    fn beat_band_name(&self, band: BeatBand) -> &'static str {
        match band {
            BeatBand::Auto => self.tr(crate::msg::shared::AUTO),
            BeatBand::Drum => self.tr(crate::msg::shared::DRUM),
            BeatBand::Inst => self.tr(crate::msg::shared::INST),
            BeatBand::Kick => self.tr(crate::msg::shared::KICK),
            BeatBand::Vocal => self.tr(crate::msg::shared::VOCAL),
            BeatBand::Bass => self.tr(crate::msg::shared::BASS),
            BeatBand::Snare => self.tr(crate::msg::shared::SNARE),
            BeatBand::Hats => self.tr(crate::msg::shared::HATS_BANDS),
            BeatBand::Custom => self.tr(crate::msg::shared::CUSTOM),
            BeatBand::Low => self.tr(crate::msg::shared::LOW),
            BeatBand::Mid => self.tr(crate::msg::shared::MID_BANDS),
            BeatBand::High => self.tr(crate::msg::shared::HIGH),
        }
    }

    /// Input meters are pre-gain. Use the same per-lane measurements as the
    /// detector, not old low/mid/high values relabeled as instruments.
    pub(super) fn render_audio_levels(&self, wide: bool) -> Div {
        let p = self.theme.palette;
        let desk = self.workspace.arena.beat_response;
        let inputs = self.meter_inputs();
        let active = inputs.as_ref().and_then(|(raw, routed)| {
            routed
                .as_ref()
                .filter(|_| desk.sensitivity != 0 && raw.music.sample_rate != 0)
                .map(|_| display_lane(desk, desk.measure(raw).band))
        });
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(if wide { 10. } else { 4. }))
            .child(self.audio_pulse_indicator());
        for band in LANES {
            let (level, hit) = lane_reading(desk, band, inputs.as_ref());
            let color = if active == Some(band) {
                p.arena_teal_bright()
            } else {
                p.arena_muted()
            };
            // The raw bars use a perceptual scale so a quiet kick is visible.
            // The post-gain meter below stays linear to match its marker.
            let bar = div()
                .flex_1()
                .min_w_0()
                .h(px(5.))
                .rounded(px(3.))
                .overflow_hidden()
                .bg(to_gpui_rgb(p.arena_control()))
                .child(
                    div()
                        .h_full()
                        .rounded(px(3.))
                        .w(gpui::relative(level.sqrt()))
                        .bg(to_gpui_rgb(color)),
                );
            let dot = div()
                .size(px(7.))
                .flex_shrink_0()
                .rounded(px(4.))
                .bg(to_gpui_rgb(if hit {
                    p.arena_amber_text()
                } else {
                    p.arena_control()
                }));
            row = row.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        self.body_text(self.beat_band_name(band))
                            .text_size(px(12.))
                            .text_color(to_gpui_rgb(color)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(4.))
                            .items_center()
                            .child(bar)
                            .child(dot),
                    ),
            );
        }
        // Stack the unit on narrow shelves so all four labels keep their width.
        let bpm = self
            .audio_meter
            .tempo
            .map_or_else(|| "—".to_owned(), |b| format!("≈{b}"));
        let tempo = |text: String| {
            self.body_text(text)
                .w_full()
                .font_family("Consolas")
                .text_right()
                .text_size(px(12.))
                .text_color(to_gpui_rgb(p.arena_text()))
        };
        row.child(if wide {
            tempo(format!("{bpm} BPM")).w(px(67.)).flex_shrink_0()
        } else {
            v_flex()
                .w(px(34.))
                .flex_shrink_0()
                .child(tempo(bpm))
                .child(tempo("BPM".to_owned()))
        })
    }

    fn beat_fader(
        &self,
        id: &'static str,
        control: Adjust,
        live: Option<&BeatMeter>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let wide = id == "f8";
        let desk = self.workspace.arena.beat_response;
        let label = match control {
            Adjust::Low => self.tr(crate::msg::inputs::FROM),
            Adjust::High => self.tr(crate::msg::inputs::TO),
            Adjust::Sensitivity if wide => self.tr(crate::msg::shared::SENSITIVITY),
            Adjust::Sensitivity => self.tr(crate::msg::inputs::GAIN_BANDS),
            Adjust::Threshold if wide => self.tr(crate::msg::inputs::THRESHOLD),
            Adjust::Threshold => self.tr(crate::msg::inputs::GATE),
        };
        let threshold = live.map(|m| m.threshold);
        let current = control.shown(desk, threshold);
        let auto = control.auto(desk);
        let key = format!("{id}-beat-{}", control as u8);
        let nudge = |forward: bool, cx: &mut Context<Self>| {
            self.keycap(
                format!("{key}-nudge-{forward}"),
                if forward { "+" } else { "−" },
                false,
            )
            .size(px(if wide { 28. } else { 23. }))
            .px(px(0.))
            .flex_shrink_0()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit_beat_settings(|state| control.nudge(state, forward, threshold), cx);
            }))
        };
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(if wide { 6. } else { 3. }))
            .child(
                self.body_text(label)
                    .text_size(px(12.))
                    .w(px(if wide { 78. } else { 39. }))
                    .flex_shrink_0(),
            );
        if let Some(enabled) = auto {
            let tip = match control {
                Adjust::Sensitivity => self.tr(crate::msg::inputs::ADAPT_INPUT_LEVEL_USE_FADER_TRIM),
                _ => self.tr(crate::msg::inputs::LOWER_SOFTER_HITS_RAISE_REJECT_NOISE),
            };
            let mode = |on: bool, cx: &mut Context<Self>| {
                let text = if on {
                    self.tr(crate::msg::shared::AUTO)
                } else {
                    self.tr(crate::msg::inputs::MANUAL)
                };
                self.keycap(
                    format!("{key}-auto-{on}"),
                    text,
                    if wide { on == enabled } else { enabled },
                )
                .w(px(if wide { 61. } else { 46. }))
                .h(px(if wide { 28. } else { 25. }))
                .px(px(0.))
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_beat_settings(
                        |state| control.set_auto(state, if wide { on } else { !on }),
                        cx,
                    );
                }))
            };
            row = if wide {
                row.child(mode(true, cx)).child(mode(false, cx))
            } else {
                row.child(mode(enabled, cx))
            };
        }
        let value = match control {
            Adjust::Low | Adjust::High => format!("{current} Hz"),
            Adjust::Sensitivity if desk.auto_sensitivity && wide => {
                format!("{}  {current}%", self.tr(crate::msg::inputs::TRIM))
            }
            Adjust::Threshold if desk.auto_threshold && live.is_none() => if wide {
                self.tr(crate::msg::inputs::WAITING_INPUT)
            } else {
                "—"
            }
            .to_owned(),
            _ => format!("{current}%"),
        };
        let change = cx.weak_entity();
        let reset = change.clone();
        let fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &key,
                drag_id: ParamDragId::Beat(id, control as u8),
                norm: if control == Adjust::Threshold && desk.auto_threshold && live.is_none() {
                    0.
                } else {
                    control.norm(current)
                },
                value_text: Some(value.into()),
                height_px: if wide { 28. } else { 25. },
                fill_color: p.arena_teal(),
                danger_mode: false,
                midi_badge: None,
                midi_armed: false,
            },
            p,
            move |norm, _, cx| {
                if !norm.is_finite() {
                    return;
                }
                let value = control.value_at(norm);
                let _ = change.update(cx, |this, cx| {
                    this.edit_beat_settings(|state| control.set(state, value), cx)
                });
            },
            move |_, cx| {
                let _ = reset.update(cx, |this, cx| {
                    this.edit_beat_settings(
                        |state| control.set(state, control.read(BeatResponse::default())),
                        cx,
                    )
                });
            },
        )
        .rounded(px(6.))
        .min_w_0();
        row.child(nudge(false, cx))
            .child(fader)
            .child(nudge(true, cx))
    }

    fn beat_readout(
        &self,
        id: &'static str,
        live: Option<&BeatMeter>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let wide = id == "f8";
        let host = &self.network_panel.audio;
        let desk = self.workspace.arena.beat_response;
        let title = if host.source().is_none() {
            self.tr(crate::msg::inputs::OFF)
        } else if host.warm() {
            self.tr(crate::msg::inputs::PAUSED)
        } else if desk.sensitivity == 0 {
            self.tr(crate::msg::inputs::MUTED)
        } else if let Some(m) = live {
            if self.audio_meter.levels.iter().all(|v| *v < 0.001)
                && m.level < 0.001
                && m.drive < 0.001
            {
                self.tr(crate::msg::inputs::QUIET)
            } else if m.band == BeatBand::Auto {
                self.tr(crate::msg::shared::LISTENING_BANDS)
            } else {
                self.beat_band_name(display_lane(desk, m.band))
            }
        } else {
            self.tr(crate::msg::inputs::WAITING)
        };
        // Preserve the compact shelf labels. In F8 distinguish the actual
        // detector (e.g. Kick) from the grouped Drum lane and show the
        // exact passband for a custom filter.
        let title: SharedString =
            match live.filter(|m| wide && desk.sensitivity != 0 && m.level >= 0.001) {
                Some(m) if desk.band == BeatBand::Auto && m.band != BeatBand::Auto => format!(
                    "{} · {}",
                    self.beat_band_name(desk.band),
                    self.beat_band_name(m.band)
                )
                .into(),
                Some(_) if desk.band == BeatBand::Custom => {
                    format!("{}–{} Hz", desk.low_hz, desk.high_hz).into()
                }
                _ => title.into(),
            };
        let mut meter = div()
            .h(px(12.))
            .min_w_0()
            .flex_1()
            .relative()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top(px(3.))
                    .h(px(6.))
                    .w_full()
                    .rounded(px(3.))
                    .bg(to_gpui_rgb(p.arena_control()))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(live.map_or(0., |m| unit(m.drive))))
                            .bg(to_gpui_rgb(p.arena_teal())),
                    ),
            );
        if let Some(m) = live {
            // The marker must remain visible at both 0% and 100%.
            meter = meter.child(
                div()
                    .absolute()
                    .top_0()
                    .left(gpui::relative(unit(m.threshold)))
                    .ml(px(-1.5))
                    .h_full()
                    .w(px(3.))
                    .rounded(px(1.5))
                    .bg(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        let mut row =
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(if wide { 10. } else { 5. }));
        if wide {
            row = row.child(self.heading(self.tr(crate::msg::shared::FOLLOW)));
        }
        row = row
            .child(
                self.body_text(title)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .text_size(px(12.))
                    .w(px(if wide { 144. } else { 60. }))
                    .flex_shrink_0()
                    .truncate(),
            )
            .child(meter);
        if wide {
            let gain = live.map_or_else(|| "—".to_owned(), |m| format!("×{:.2}", m.gain));
            let gate =
                live.map_or_else(|| "—".to_owned(), |m| format!("{}%", percent(m.threshold)));
            row = row
                .child(
                    self.body_text(format!("{}  {gain}", self.tr(crate::msg::inputs::GAIN)))
                        .text_size(px(12.))
                        .w(px(84.))
                        .flex_shrink_0(),
                )
                .child(
                    self.body_text(format!("{}  {gate}", self.tr(crate::msg::inputs::GATE)))
                        .text_size(px(12.))
                        .w(px(68.))
                        .flex_shrink_0()
                        .text_color(to_gpui_rgb(p.arena_amber_text())),
                );
        }
        row.child(
            self.keycap(
                format!("{id}-response-reset"),
                self.tr(crate::msg::shared::RESET_BANDS),
                false,
            )
            .h(px(24.))
            .px(px(6.))
            .text_size(px(12.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.edit_beat_settings(|state| *state = BeatResponse::default(), cx);
            })),
        )
    }

    pub(in crate::gpui_app) fn render_band_picker(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let wide = id == "f8";
        let settings = self.workspace.arena.beat_response;
        // A warm route still shows its raw lane meters above this section,
        // never a phantom selected level, live threshold or live gain.
        let live = self
            .meter_inputs()
            .and_then(|(raw, routed)| routed.map(|_| settings.measure(&raw)));
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(if wide { 7. } else { 5. }))
            .child(self.beat_readout(id, live.as_ref(), cx));
        if !matches!(settings.band, BeatBand::Auto | BeatBand::Custom)
            && !LANES.contains(&settings.band)
        {
            body = body.child(
                self.body_text(format!(
                    "{} · {}",
                    self.tr(crate::msg::inputs::SAVED_FILTER),
                    self.beat_band_name(settings.band)
                ))
                .text_size(px(12.)),
            );
        }
        let bands = std::iter::once(BeatBand::Auto)
            .chain(LANES)
            .chain(std::iter::once(BeatBand::Custom));
        let line = || {
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(if wide { 6. } else { 4. }))
        };
        let mut row = line();
        for (i, band) in bands.enumerate() {
            if !wide && i == 3 {
                body = body.child(row);
                row = line();
            }
            let hint = match band {
                BeatBand::Drum => Some(self.tr(crate::msg::shared::KICK_SNARE_CYMBALS)),
                BeatBand::Inst => Some(self.tr(crate::msg::shared::FOLLOW_MELODIC_ACCOMPANIMENT)),
                BeatBand::Auto => Some(self.tr(crate::msg::shared::FAVOR_KICKS_THEN_VOCALS_BASS)),
                _ => None,
            };
            row = row.child(
                self.keycap(
                    format!("{id}-band-{i}"),
                    self.beat_band_name(band),
                    settings.band == band,
                )
                .h(px(if wide { 28. } else { 26. }))
                .px(px(1.))
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .when_some(hint, |button, hint| {
                    button.tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_beat_settings(|state| state.band = band, cx);
                })),
            );
        }
        body = body.child(row);
        if settings.band == BeatBand::Custom {
            body = body
                .child(self.beat_fader(id, Adjust::Low, None, cx))
                .child(self.beat_fader(id, Adjust::High, None, cx));
        }
        body.child(self.beat_fader(id, Adjust::Sensitivity, live.as_ref(), cx))
            .child(self.beat_fader(id, Adjust::Threshold, live.as_ref(), cx))
    }
}
