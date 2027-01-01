use super::*;

impl VoidCastStudioView {
    fn adapter_metrics(&self, sample: Option<traffic::Sample>) -> Div {
        let p = self.theme.palette;
        // Reserve the same two rows while the first counter interval is
        // pending. Showing a zero would incorrectly imply an idle interface.
        let mode = match sample {
            None => self.tr(crate::msg::ndi_meter::WAIT_TRAFFIC).to_owned(),
            Some(s) if self.prefs.network.ndi.is_unspecified() => {
                crate::msg::ndi_meter::MANY!(self.locale == Locale::EnUs, n = s.adapters)
            }
            Some(_) => self.tr(crate::msg::ndi_meter::SINGLE).to_owned(),
        };
        let link = sample.and_then(|s| s.speed_mbps);
        let speed = link.map(|s| format!(" · {s:.0} Mbps")).unwrap_or_default();
        let mut cards = routing::network_row().flex_wrap();
        for (dir, label, now, peak) in [
            (
                "↓",
                self.tr(crate::msg::ndi_meter::IN),
                sample.map(|s| s.rx_mbps),
                sample.map(|s| s.peak_rx_mbps),
            ),
            (
                "↑",
                self.tr(crate::msg::ndi_meter::OUT),
                sample.map(|s| s.tx_mbps),
                sample.map(|s| s.peak_tx_mbps),
            ),
        ] {
            // Full-duplex directions have independent limits; never add them.
            let fraction = now.zip(link).map(|(value, capacity)| value / capacity);
            let rate = |v: Option<f64>| {
                v.map(|n| format!("{n:.1} Mbps"))
                    .unwrap_or_else(|| "—".to_owned())
            };
            let accent = if fraction.is_some_and(|f| f >= 0.85) {
                p.arena_amber_text()
            } else {
                p.arena_teal_bright()
            };
            let mut line = routing::network_row()
                .items_center()
                .flex_wrap()
                .child(self.body_text(format!("{dir} {label}")))
                .child(self.heading(rate(now)).text_color(to_gpui_rgb(accent)));
            if let Some(usage) = fraction {
                line = line.child(self.body_text(format!("{:.0}%", usage * 100.0)));
            }
            let mut col = v_flex()
                .min_w(px(190.))
                .flex_1()
                .gap(px(3.))
                .child(line)
                .child(self.body_text(format!(
                    "{}  {}",
                    self.tr(crate::msg::ndi_meter::PEAK),
                    rate(peak)
                )));
            if let Some(usage) = fraction {
                col = col.child(
                    div()
                        .w_full()
                        .h(px(3.))
                        .rounded(px(2.))
                        .overflow_hidden()
                        .bg(to_gpui_rgb(p.arena_seam()))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(usage.clamp(0., 1.) as f32))
                                .bg(to_gpui_rgb(accent)),
                        ),
                );
            } else {
                col = col.child(div().h(px(3.)));
            }
            cards = cards.child(col);
        }
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(5.))
            .child(
                routing::network_row()
                    .flex_wrap()
                    .justify_between()
                    .child(self.body_text(self.tr(crate::msg::ndi_meter::WAN)))
                    .child(self.body_text(format!("{mode}{speed}"))),
            )
            .child(cards)
    }

    fn ndi_pipe_metrics(&self) -> Option<Div> {
        let net = &self.network_panel;
        let send = net
            .ndi_status()
            .filter(|s| {
                matches!(
                    s.traffic,
                    ndi_output::Traffic::Regular | ndi_output::Traffic::Replacing
                )
            })
            .and_then(|_| net.ndi_fps())
            .map(|fps| raw_megabytes(self.workspace.arena.program_size(), f64::from(fps)));
        let input = net.ndi_input.measured_input();
        if send.is_none() && input.is_none() {
            return None;
        }
        let mut text = self.tr(crate::msg::ndi_meter::PIPE).to_owned();
        if let Some(rate) = send {
            text.push_str(&format!("   ↑ {rate:.1} MB/s"));
        }
        if let Some((size, fps)) = input {
            text.push_str(&format!("   ↓ {:.1} MB/s", raw_megabytes(size, fps)));
        }
        let mut row = routing::network_row()
            .flex_wrap()
            .child(self.body_text(text));
        if let Some(([w, h], fps)) = input {
            row = row.child(self.body_text(crate::msg::ndi_meter::RX_FPS!(
                self.locale == Locale::EnUs,
                w = w,
                h = h,
                fps = fps
            )));
        }
        Some(row)
    }

    fn ndi_result(&self) -> Option<Div> {
        let en = self.locale == Locale::EnUs;
        let meter = &self.network_panel.meter;
        let amber = to_gpui_rgb(self.theme.palette.arena_amber_text());
        if let Some(live) = meter.live_result {
            let Ok(r) = live else {
                return Some(
                    self.body_text(self.tr(crate::msg::ndi_meter::INTERRUPTED))
                        .text_color(amber),
                );
            };
            let mut row = routing::network_row().flex_wrap().justify_between();
            for (label, avg, peak) in [
                (self.tr(crate::msg::ndi_meter::IN), r.down, r.peak_down),
                (self.tr(crate::msg::ndi_meter::OUT), r.up, r.peak_up),
            ] {
                row = row.child(self.body_text(crate::msg::ndi_meter::STREAM!(
                    en,
                    label = label,
                    avg = avg,
                    peak = peak
                )));
            }
            return Some(
                v_flex()
                    .w_full()
                    .gap(px(3.))
                    .child(self.heading(self.tr(crate::msg::ndi_meter::LAST_LIVE)))
                    .child(row),
            );
        }
        use probe::Fault;
        if let Err(fault) = meter.probe.outcome()? {
            let msg = match fault {
                Fault::Timeout => crate::msg::ndi_meter::TIMEOUT,
                Fault::Unavailable if cfg!(target_os = "macos") => {
                    crate::msg::ndi_meter::MAC_CHECK
                }
                Fault::Unavailable => crate::msg::ndi_meter::UNAVAILABLE,
                Fault::Invalid => crate::msg::ndi_meter::INVALID,
            };
            return Some(self.body_text(self.tr(msg)).text_color(amber));
        }
        let report = meter.local_report()?;
        let title = format!(
            "{} · {}×{}",
            self.tr(crate::msg::ndi_meter::LOCAL_RESULT),
            report.width,
            report.height
        );
        let headline = crate::msg::ndi_meter::RESULT!(
            en,
            tx = report.send_fps,
            rx = report.receive_fps,
            ms = report.p95_ms
        );
        let counts = crate::msg::ndi_meter::COUNTS!(
            en,
            got = report.received,
            sent = report.sent,
            lost = report.missing,
            dup = report.repeats
        );
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(3.))
                .child(
                    routing::network_row()
                        .flex_wrap()
                        .justify_between()
                        .child(self.heading(title))
                        .child(self.heading(headline)),
                )
                .child(
                    routing::network_row()
                        .flex_wrap()
                        .justify_between()
                        .child(
                            self.body_text(counts)
                                .when(report.missing != 0, |d| d.text_color(amber)),
                        )
                        .child(self.body_text(format!(
                            "{}  {:.1} MB/s",
                            self.tr(crate::msg::ndi_meter::PIPE),
                            report.raw_mbps / 8.
                        ))),
                ),
        )
    }

    pub(in crate::gpui_app) fn ndi_measurements(&self, cx: &mut Context<Self>) -> Div {
        let en = self.locale == Locale::EnUs;
        let (origin, streams) = self.meter_key();
        let request = self.meter_request(cx);
        let meter = &self.network_panel.meter;
        let traffic = meter.traffic(origin.ip);
        let running = meter.busy();
        let label = if running {
            self.tr(crate::msg::shared::CANCEL)
        } else if streams.active() {
            self.tr(crate::msg::ndi_meter::CURRENT)
        } else {
            self.tr(crate::msg::ndi_meter::LOCAL)
        };
        let key = self.keycap("ndi-measure", label, running);
        let key = if running {
            // Never reinterpret a late cancel click as a new test.
            let old = meter.ticket;
            key.checked_press(old, cx, move |this, _, _, cx| {
                let meter = &mut this.network_panel.meter;
                if old == meter.ticket {
                    meter.cancel();
                    cx.notify();
                }
            })
        } else if let Ok(req) = request {
            key.checked_press(req, cx, move |this, _, _, cx| {
                if this.meter_request(cx) == Ok(req) && !this.network_panel.meter.busy() {
                    this.cancel_settings_actions();
                    this.network_panel.meter.start(req);
                    cx.notify();
                }
            })
        } else {
            key.opacity(0.5).cursor_default()
        };
        let note = if running && meter.ticket.is_none() {
            self.tr(crate::msg::ndi_meter::STOPPING).to_owned()
        } else if let Some(watch) = &meter.watch {
            crate::msg::ndi_meter::WATCH!(en, seconds = watch.seconds())
        } else if meter.probe.busy() {
            crate::msg::ndi_meter::BENCH!(en, seconds = meter.probe.elapsed().as_secs())
        } else if let Err(reason) = request {
            reason.to_owned()
        } else if streams.active() {
            self.tr(crate::msg::ndi_meter::PASSIVE).to_owned()
        } else {
            crate::msg::ndi_meter::TEST_INFO!(en, w = origin.size[0], h = origin.size[1])
        };
        let mut panel = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(7.))
            .border_t_1()
            .border_color(to_gpui_rgb(self.theme.palette.arena_seam()))
            .pt(px(9.))
            .child(
                routing::network_row()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .child(self.heading(self.tr(crate::msg::ndi_meter::MODE)))
                    .child(key),
            )
            .child(self.body_text(self.tr(crate::msg::ndi_meter::FORMAT)))
            .child(self.body_text(note))
            .children(self.ndi_pipe_metrics());
        if meter.previous == Some((origin, streams)) {
            panel = panel.children(self.ndi_result());
        }
        panel.child(self.adapter_metrics(traffic))
    }
}
