//! Passive instrumentation. Rendering does not enumerate adapters or send
//! anything. Discovery is a separate, explicit control, never tied to DMX arm.
use super::*;

fn frame_age(age: Duration) -> String {
    if age < Duration::from_secs(1) {
        format!("{} ms", age.as_millis())
    } else if age < Duration::from_secs(60) {
        format!("{:.1} s", age.as_secs_f32())
    } else {
        format!("{}:{:02}", age.as_secs() / 60, age.as_secs() % 60)
    }
}

impl VoidCastStudioView {
    fn dmx_rate(&self, u: u16) -> String {
        self.dmx
            .rate(u)
            .filter(|n| n.is_finite() && *n > 0. && self.dmx.online(u))
            .map(|n| format!("{n:.1} fps"))
            .unwrap_or_else(|| "— fps".into())
    }

    pub(super) fn dmx_summary(&self, u: Option<u16>) -> String {
        let Some(u) = u else {
            return "—".into();
        };
        if self.dmx.source_conflict(u) {
            return self.tr(desk::DMX_CONFLICT_SOURCE).into();
        }
        let Some(ip) = self.dmx.source(u) else {
            return self.tr(desk::DMX_NO_SIGNAL).into();
        };
        let sync = if self.dmx.sync_active(u) {
            " · ArtSync"
        } else {
            ""
        };
        format!("{ip} · {}{sync}", self.dmx_rate(u))
    }

    fn dmx_universe_stats(&self, u: u16) -> Div {
        let p = self.theme.palette;
        let last = self.dmx.last_seen(u);
        let online = self.dmx.online(u);
        let peer = match self.dmx.source(u) {
            Some(ip) => match self.dmx.physical(u) {
                Some(port) => format!("{ip} · P{port}"),
                None => ip.to_string(),
            },
            None if last.is_some() => self.tr(desk::DMX_OFFLINE).to_owned(),
            None => self.tr(desk::DMX_WAITING).to_owned(),
        };
        let age = last
            .map(|at| frame_age(at.elapsed()))
            .unwrap_or_else(|| "—".into());
        let mode = if !online {
            "—"
        } else if self.dmx.sync_active(u) {
            "ArtSync"
        } else {
            self.tr(desk::DMX_IMMEDIATE)
        };
        let color = if online {
            p.arena_teal_bright()
        } else if last.is_some() {
            p.arena_amber_text()
        } else {
            p.arena_muted()
        };
        let mut content = line()
            .gap(px(11.))
            .child(led_dot(true, color, p))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgb(color))
                    .child(peer),
            )
            .child(gap())
            .child(self.body_text(self.dmx_rate(u)))
            .child(self.body_text(format!("{}: {age}", self.tr(desk::DMX_LAST))))
            .child(self.body_text(mode).text_color(to_gpui_rgb(color)));
        if self.dmx.source_conflict(u) {
            content = content.child(
                self.body_text(self.tr(desk::DMX_CONFLICT_SOURCE))
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        content
    }

    pub(super) fn dmx_receiver(&self, cx: &mut Context<Self>) -> Div {
        let ip = self.prefs.network.control;
        let route = self.route_label(crate::network::Route::Control, ip);
        let u = self.lighting.universe(cx);
        let mut info = stack()
            .p(px(10.))
            .gap(px(7.))
            .rounded(px(6.))
            .bg(to_gpui_rgb(self.theme.palette.arena_well()))
            .child(
                row()
                    .child(self.body_text(self.tr(desk::DMX_LISTENER)))
                    .child(div().min_w_0().flex_1().truncate().child(route))
                    .child(self.dmx_field(Field::Universe, self.tr(desk::DMX_UNIVERSE), cx)),
            )
            .when_some(u, |info, n| info.child(self.dmx_universe_stats(n)));
        if self.dmx_discovery_supported() {
            let on = self.dmx_discovery_enabled();
            let available = on || self.dmx_discovery_available();
            let text = if on {
                desk::DMX_DISCOVER_OFF
            } else {
                desk::DMX_DISCOVER_ON
            };
            let mut discovery = line().child(self.body_text(format!(
                "ArtPollReply · {}",
                self.net_snapshot.art_poll_replies
            )));
            if available {
                discovery = discovery.child(self.dmx_button(
                    Action::Discovery(!on, ip),
                    self.tr(text),
                    on,
                    cx,
                ));
            }
            let hint = if available {
                desk::DMX_DISCOVER_HINT
            } else {
                desk::DMX_DISCOVER_BLOCKED
            };
            info = info.child(
                discovery.child(
                    self.body_text(self.tr(hint))
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal(),
                ),
            );
        } else {
            // A wildcard bind is not an address an operator can enter on a console.
            let hint = if ip.is_unspecified() {
                self.tr(desk::DMX_SELECT_IP).to_owned()
            } else if let Some(port) = self.dmx_listener_port() {
                format!("{} {ip}:{port}", self.tr(desk::DMX_UNICAST))
            } else {
                self.tr(desk::DMX_REBIND_IP).to_owned()
            };
            info = info.child(self.body_text(hint).whitespace_normal());
        }
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_age_includes_subsecond_timing_and_elapsed_loss() {
        assert_eq!(frame_age(Duration::from_millis(45)), "45 ms");
        assert_eq!(frame_age(Duration::from_millis(2510)), "2.5 s");
        assert_eq!(frame_age(Duration::from_secs(125)), "2:05");
    }
}
