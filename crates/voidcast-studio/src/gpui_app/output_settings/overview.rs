//! The selectors describe local sessions, not receiver or projector health.
//! They navigate only. Switching sections must never start or stop a feed.
use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Signal {
    Off,
    Starting,
    Warming,
    Active,
    Standby,
    Slowing,
}

impl Channel {
    fn bit(self) -> u32 {
        // Same mask as on_air::output_masks (also shared with local status).
        match self {
            Self::Stage => 1,
            Self::Ndi => 2,
            Self::Spout => 4,
            Self::Program => 0,
        }
    }

    fn signal(self, (requested, ready): (u32, u32), delay: u16) -> Signal {
        let bit = self.bit();
        if requested & bit == 0 {
            Signal::Off
        } else if ready & bit != 0 {
            Signal::Active
        } else if delay > 0 {
            Signal::Warming
        } else {
            Signal::Starting
        }
    }
}

pub(super) fn initial_section(requested: u32) -> Channel {
    [Channel::Stage, Channel::Ndi, Channel::Spout]
        .into_iter()
        .find(|c| requested & c.bit() != 0)
        .unwrap_or(Channel::Program)
}

impl VoidCastStudioView {
    fn output_status_label(&self, signal: &Signal) -> &'static str {
        match signal {
            Signal::Off => self.tr(crate::msg::output_settings::OFF),
            Signal::Starting => self.tr(crate::msg::output_settings::STARTING),
            Signal::Warming => self.tr(crate::msg::output_settings::WARMING_UP),
            Signal::Active => self.tr(crate::msg::output_settings::ACTIVE),
            Signal::Standby => self.tr(crate::msg::output_settings::STANDBY),
            Signal::Slowing => self.tr(crate::msg::output_settings::WRITER_BUSY),
        }
    }

    fn output_signal(&self, channel: Channel, masks: (u32, u32)) -> Signal {
        use ndi_output::Traffic;
        let signal = channel.signal(masks, self.prefs.output_delay_ms);
        if channel == Channel::Spout
            && signal != Signal::Off
            && self.network_panel.spout.output_waiting(Instant::now())
        {
            return Signal::Slowing;
        }
        if channel != Channel::Ndi || signal == Signal::Off {
            return signal;
        }
        match self.network_panel.ndi_status().map(|status| status.traffic) {
            Some(Traffic::Standby) => Signal::Standby,
            Some(Traffic::Replacing | Traffic::WaitingForWrite) => Signal::Slowing,
            _ => signal,
        }
    }

    pub(in crate::gpui_app) fn local_output_label(&self, channel: Channel) -> &'static str {
        self.output_status_label(&self.output_signal(channel, self.output_masks()))
    }

    pub(in crate::gpui_app) fn ndi_delivery_note(&self) -> Option<Div> {
        use ndi_output::Traffic;
        let net = &self.network_panel;
        let status = net.ndi_status()?;
        let mut detail = match status.connections {
            Some(n) => format!("{} {n}", self.tr(crate::msg::output_settings::RECEIVER_CONNECTIONS)),
            None => self
                .tr(crate::msg::output_settings::RECEIVER_COUNT_UNKNOWN)
                .to_owned(),
        };
        let (note, warn) = match status.traffic {
            Traffic::Standby => (
                self.tr(crate::msg::output_settings::SAVING_BANDWIDTH_UNTIL_RECEIVER_CONNECTS),
                false,
            ),
            Traffic::WaitingForWrite => (
                self.tr(crate::msg::output_settings::LOCAL_WRITE_WAITING_250_MS_MORE),
                true,
            ),
            Traffic::Replacing => (
                self.tr(crate::msg::output_settings::LOCAL_SENDER_FALLING_BEHIND_KEEPING_NEWEST),
                true,
            ),
            Traffic::Regular => ("", false),
        };
        if !note.is_empty() {
            detail.push_str("  ·  ");
            detail.push_str(note);
        }
        if matches!(status.traffic, Traffic::Regular | Traffic::Replacing) {
            if let Some(fps) = net.ndi_fps() {
                use std::fmt::Write;
                let _ = write!(
                    detail,
                    "  ·  {} {fps:.1} fps",
                    self.tr(crate::msg::output_settings::LOCAL_SUBMISSION)
                );
            }
        }
        Some(self.output_note(detail, warn))
    }

    pub(in crate::gpui_app) fn output_format_label(&self) -> String {
        let [w, h] = self.workspace.arena.program_size();
        let ms = self.prefs.output_delay_ms;
        if ms == 0 {
            format!("{w}×{h}")
        } else {
            format!("{w}×{h}  ·  +{ms} ms")
        }
    }

    pub(in crate::gpui_app) fn select_output_section(
        &mut self,
        section: Channel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.output_settings.cancel();
        self.output_settings.preferred_stage = None;
        self.output_settings.section = section;
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(super) fn output_overview(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let masks = self.output_masks();
        let dirty = self.format_dirty(cx);
        let mut tabs = h_flex().w_full().min_w_0().gap(px(7.)).flex_wrap();
        for (section, title) in [
            (Channel::Program, self.tr(crate::msg::shared::PROGRAM)),
            (Channel::Stage, self.tr(crate::msg::output_settings::DISPLAYS)),
            (Channel::Spout, spout::BRAND),
            (Channel::Ndi, "NDI"),
        ] {
            if section == Channel::Spout && !spout::SUPPORTED {
                continue;
            }
            let selected = self.output_settings.section == section;
            let signal = self.output_signal(section, masks);
            let (status, ink) = if section == Channel::Program {
                if dirty {
                    (self.tr(crate::msg::shared::PENDING), p.arena_amber_text())
                } else if self.size_locked() {
                    (self.tr(crate::msg::shared::LOCKED), p.arena_muted())
                } else {
                    (self.tr(crate::msg::output_settings::SIZE_DELAY), p.arena_muted())
                }
            } else {
                let color = match signal {
                    Signal::Active => p.arena_teal_bright(),
                    Signal::Off => p.arena_muted(),
                    Signal::Starting | Signal::Warming | Signal::Slowing => p.arena_amber_text(),
                    Signal::Standby => p.arena_muted(),
                };
                (self.output_status_label(&signal), color)
            };
            let tab = v_flex()
                .id(SharedString::from(format!("output-section-{section:?}")))
                .min_w(px(138.))
                .flex_1()
                .px(px(12.))
                .py(px(8.))
                .gap(px(3.))
                .rounded(px(10.))
                .border_1()
                .border_color(to_gpui_rgb(if selected {
                    p.arena_teal()
                } else {
                    p.arena_seam()
                }))
                .bg(to_gpui_rgb(if selected {
                    p.arena_control()
                } else {
                    p.arena_well()
                }))
                .child(self.heading(title))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .when(section != Channel::Program, |row| {
                            row.child(led_dot(true, ink, p))
                        })
                        .child(self.body_text(status).text_color(to_gpui_rgb(ink))),
                )
                .when(!selected, |tab| {
                    tab.cursor_pointer()
                        .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.editing_outputs() {
                                this.select_output_section(section, window, cx);
                            }
                        }))
                });
            tabs = tabs.child(tab);
        }
        let summary = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .flex_wrap()
            .child(self.heading(format!(
                "{}  ·  {}",
                self.tr(crate::msg::output_settings::CURRENT_PROGRAM),
                self.output_format_label()
            )))
            .when_some(self.output_picture_note(), |row, message| {
                row.child(self.output_note(message, true).max_w_full().flex_shrink_0())
            });
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(9.))
            .child(summary)
            .child(tabs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_requested_ready_local_sessions() {
        assert_eq!(initial_section(0), Channel::Program);
        assert_eq!(initial_section(4), Channel::Spout);
        assert_eq!(initial_section(6), Channel::Ndi);
        assert_eq!(initial_section(7), Channel::Stage);
        for (channel, bit) in [(Channel::Stage, 1), (Channel::Ndi, 2), (Channel::Spout, 4)] {
            assert_eq!(channel.signal((0, bit), 250), Signal::Off);
            assert_eq!(channel.signal((bit, 7 ^ bit), 0), Signal::Starting);
            assert_eq!(channel.signal((7, 7 ^ bit), 250), Signal::Warming);
            assert_eq!(channel.signal((7, bit), 250), Signal::Active);
        }
    }
}
