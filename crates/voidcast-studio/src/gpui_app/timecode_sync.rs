//! Session-only selection. The transport can follow only after a separate,
//! deliberate performance confirmation. No device is opened from this panel.
use super::*;
use crate::msg::desk;
use crate::timecode::{Source, Status};

impl VoidCastStudioView {
    pub(super) fn poll_timecode(&mut self) {
        let source = self.timecode.source;
        #[cfg(any(windows, target_os = "macos"))]
        let ltc = self.network_panel.audio.ltc_sample(source.pcm_channel());
        #[cfg(not(any(windows, target_os = "macos")))]
        let ltc = None;
        let sample = match source {
            Source::Local => None,
            Source::LtcLeft | Source::LtcRight => ltc,
            Source::Mtc => self.midi_host.timecode(),
            Source::ArtNet => self.net_sync.as_ref().and_then(|_| {
                self.timecode.art_sample(
                    self.net_snapshot.art_timecode,
                    &self.net_snapshot.art_senders,
                )
            }),
        };
        self.timecode.update(sample, Instant::now());
    }

    pub(super) fn external_timecode_selected(&self) -> bool {
        self.timecode.source != Source::Local
    }

    pub(super) fn external_timecode(&self) -> Option<(u64, u64)> {
        self.timecode.position(Instant::now())
    }

    pub(super) fn apply_timecode_delay(&self, elapsed_ms: u64) -> u64 {
        self.timecode.apply_delay(elapsed_ms)
    }

    pub(super) fn timecode_delay_ms(&self) -> i32 {
        self.timecode.delay_ms()
    }

    fn can_edit_timecode(&self) -> bool {
        self.drawer == Some(Drawer::Preferences)
            && self.settings_page == settings::Page::Lighting
            && self.workspace.mode == StudioMode::Authoring
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
            && self.preflight.is_none()
            && self.capture_path.is_none()
            && !self.show_panel.busy()
            && !self.show_guard.reviewing()
            && !self.beginner_practice
    }

    fn source_name(&self, value: Source) -> &'static str {
        match value {
            Source::Local => self.tr(crate::msg::live::LOCAL_CLOCK),
            Source::LtcLeft => "LTC L",
            Source::LtcRight => "LTC R",
            Source::Mtc => "MTC",
            Source::ArtNet => "Art-Net",
        }
    }

    fn timecode_state(&self) -> &'static str {
        self.tr(match self.timecode.status(Instant::now()) {
            Status::Waiting => desk::TC_WAITING,
            Status::Acquiring => desk::TC_ACQUIRING,
            Status::Locked => desk::TC_LOCKED,
            Status::Locate => desk::TC_LOCATE,
            Status::Reverse => desk::TC_REVERSE,
            Status::Jump => desk::TC_JUMP,
            Status::Lost => desk::TC_LOST,
        })
    }

    pub(super) fn timecode_readout(&self) -> String {
        let source = self.source_name(self.timecode.source);
        if !self.external_timecode_selected() {
            let local = &self.workspace.arena.pro_link;
            return format!(
                "{source}  {}",
                format_smpte(local.smpte_frames_total, local.smpte_fps)
            );
        }
        let status = self.timecode_state();
        if let Some(frame) = self.timecode.frame() {
            format!("{source}  {status}  {frame}  {}", frame.rate.label())
        } else {
            format!("{source}  {status}  --:--:--:--")
        }
    }

    fn timecode_hint(&self) -> String {
        match self.timecode.source {
            Source::Local => self.tr(desk::TC_LOCAL_HINT).into(),
            Source::LtcLeft | Source::LtcRight => {
                self.tr(desk::TC_LTC_HINT).into()
            }
            Source::Mtc => match self.midi_host.active_input_name() {
                Some(name) => format!("{}  ·  {name}", self.tr(desk::TC_MTC_CONNECTED)),
                None => self.tr(desk::TC_MTC_HINT).into(),
            },
            Source::ArtNet => {
                if self.net_sync.is_none() || !self.net_snapshot.ports.artnet_6454.is_listening() {
                    return self.tr(desk::TC_ART_OFF).into();
                }
                if self.timecode.art_sender().is_some() {
                    return self.tr(desk::TC_ART_PINNED).into();
                }
                let hint = self.tr(desk::TC_ART_HINT);
                if let Some((ip, _)) = self.net_snapshot.art_timecode {
                    format!("{hint}  ·  {ip}")
                } else {
                    hint.into()
                }
            }
        }
    }

    fn art_sender_buttons(&self, cx: &mut Context<Self>) -> Div {
        let pin = self.timecode.art_sender();
        let mut peers = self.net_snapshot.art_senders.recent(Instant::now());
        if let Some(ip) = pin.filter(|ip| !peers.contains(ip)) {
            peers.push(ip);
        }
        let mut choices = h_flex()
            .items_center()
            .flex_wrap()
            .gap(px(5.))
            .child(self.body_text(self.tr(desk::TC_ART_SOURCE)));
        for target in std::iter::once(None).chain(peers.into_iter().map(Some)) {
            let label = target
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| self.tr(desk::DMX_AUTO).to_owned());
            choices = choices.child(
                self.keycap(format!("tc-sender-{target:?}"), label, pin == target)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !view.can_edit_timecode()
                            || view.timecode.source != Source::ArtNet
                            || view.timecode.art_sender() != pin
                            || target == pin
                        {
                            return;
                        }
                        let now = Instant::now();
                        // Verify the IP itself, not the screen position of a
                        // button: peers can change between painting and release.
                        if target.is_some_and(|ip| {
                            view.net_sync.is_none()
                                || !view.net_snapshot.art_senders.recent(now).contains(&ip)
                        }) {
                            view.flash(view.tr(desk::TC_ART_GONE));
                            cx.notify();
                            return;
                        }
                        view.timecode.choose_art_sender(target, now);
                        view.poll_timecode();
                        cx.notify();
                    })),
            );
        }
        choices
    }

    pub(super) fn render_timecode_sync(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let selected = self.timecode.source;
        let mut sources = h_flex().items_center().flex_wrap().gap(px(6.));
        for src in [
            Source::Local,
            Source::LtcLeft,
            Source::LtcRight,
            Source::Mtc,
            Source::ArtNet,
        ] {
            sources = sources.child(
                self.keycap(
                    format!("tc-src-{src:?}"),
                    self.source_name(src),
                    src == selected,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    if view.can_edit_timecode() && view.timecode.source != src {
                        view.timecode.select(src, Instant::now());
                        view.poll_timecode();
                        cx.notify();
                    }
                })),
            );
        }
        if selected != Source::Local {
            sources = sources.child(
                self.keycap("tc-resync", self.tr(desk::TC_RESYNC), false)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.can_edit_timecode() && view.timecode.source == selected {
                            view.timecode.select(selected, Instant::now());
                            cx.notify();
                        }
                    })),
            );
        }
        let color = if selected == Source::Local {
            p.arena_text()
        } else if self.external_timecode().is_some() {
            p.arena_teal_bright()
        } else {
            p.arena_amber_text()
        };
        let mut body = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(7.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(14.))
                    .child(self.body_text(self.tr(desk::TC_TITLE)))
                    .child(
                        self.body_text(self.timecode_readout())
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(color)),
                    ),
            )
            .child(sources)
            .when(
                selected == Source::ArtNet
                    && (self.timecode.art_sender().is_some()
                        || (self.net_sync.is_some()
                            && !self
                                .net_snapshot
                                .art_senders
                                .recent(Instant::now())
                                .is_empty())),
                |panel| panel.child(self.art_sender_buttons(cx)),
            )
            .child(
                self.body_text(self.timecode_hint())
                    .w_full()
                    .whitespace_normal(),
            );
        if selected != Source::Local {
            let mut calibration = h_flex().items_center().flex_wrap().gap(px(5.)).child(
                self.body_text(format!(
                    "{}  {:+} ms",
                    self.tr(desk::TC_DELAY),
                    self.timecode_delay_ms()
                ))
                .text_color(to_gpui_rgb(p.arena_text())),
            );
            for amount in [-100, -10, -1, 0, 1, 10, 100] {
                let label = if amount == 0 {
                    self.tr(desk::TC_RESET).to_owned()
                } else {
                    format!("{amount:+}")
                };
                calibration = calibration.child(
                    self.keycap(format!("tc-delay-{amount}"), label, false)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if !view.can_edit_timecode() || view.timecode.source != selected {
                                return;
                            }
                            let next = if amount == 0 {
                                0
                            } else {
                                view.timecode_delay_ms() + amount
                            };
                            view.timecode.set_delay_ms(next);
                            cx.notify();
                        })),
                );
            }
            body = body
                .child(calibration)
                .child(
                    self.body_text(self.tr(desk::TC_DELAY_HINT))
                        .whitespace_normal(),
                )
                .child(
                    self.body_text(self.tr(desk::TC_LOCK_HINT))
                        .whitespace_normal(),
                );
        }
        body
    }
}
