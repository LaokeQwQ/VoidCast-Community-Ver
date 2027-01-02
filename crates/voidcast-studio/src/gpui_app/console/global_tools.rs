//! Global actions belong beside the menu, not beside the live controls.
use super::*;

// Keep all menu labels, the drag island and the 132px show target at 960 px.
// Only the protocol labels can give way; their status lights remain visible.
pub(in crate::gpui_app) fn compact_title_lights(width: f32, feedback: bool) -> bool {
    !width.is_finite() || width < if feedback { 1460. } else { 1280. }
}

pub(super) fn feedback_room(width: f32, compact_lights: bool) -> f32 {
    // The title, frame, caption insets, five LEDs and MIDI key share this row.
    let other_controls = if compact_lights { 846. } else { 1110. };
    // Reserve room for the English labels even while switching locale.
    // Never pre-truncate the second-press blackout warning.
    (width - other_controls - 132.).max(132.)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GlobalTool {
    Settings,
    About,
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn title_devices(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let light =
            |label: &'static str, active: bool, receiving: bool, color: Color, tip: String| {
                title_region(h_flex())
                    .id(label)
                    .h(px(24.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .px(px(if compact { 3. } else { 4. }))
                    .child(led_dot(
                        active,
                        if receiving { color } else { p.arena_amber() },
                        p,
                    ))
                    .when(!compact, |row| {
                        row.child(
                            div()
                                .font_family(crate::theme::mono_family())
                                .text_size(crate::theme::compact_px(9.5))
                                .text_color(to_gpui_rgb(if receiving {
                                    p.arena_text()
                                } else {
                                    p.arena_muted()
                                }))
                                .child(label),
                        )
                    })
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
            };
        let midi_in = self.midi_host.active_input_name().is_some();
        let midi_out = self.midi_host.active_output_name().is_some();
        let connected = midi_in || midi_out;
        let midi_status = self.tr(if connected {
            crate::msg::desk::MIDI_CONNECTED
        } else {
            crate::msg::desk::MIDI_DISCONNECTED
        });
        let mut lights = h_flex().flex_none().items_center().gap(px(2.)).child(light(
            "MIDI",
            connected,
            midi_in,
            p.arena_teal_bright(),
            midi_status.to_owned(),
        ));
        if let Some(hub) = self.net_sync.as_ref() {
            let states = hub.indicators(&self.net_snapshot, Instant::now());
            let legend = self.tr(crate::msg::desk::GREEN_RECENT_VALID_DATA_AMBER_LISTENING);
            for (label, state) in ["ProLink", "StageLinQ", "OSC", "DMX"]
                .into_iter()
                .zip(states)
            {
                if label == "DMX" && !self.dmx.manual() {
                    lights = lights.child(self.dmx_takeover(compact, cx));
                    continue;
                }
                let status = self.tr(match state {
                    ReceiveState::Off => crate::msg::desk::NOT_LISTENING,
                    ReceiveState::Listening => crate::msg::desk::WAITING_DATA,
                    ReceiveState::Receiving => crate::msg::desk::DATA_RECEIVED,
                });
                lights = lights.child(light(
                    label,
                    state != ReceiveState::Off,
                    state == ReceiveState::Receiving,
                    p.signal_ok,
                    format!("{label} · {status}\n{legend}"),
                ));
            }
        }
        let state = if self.workspace.arena.show_midi_map {
            ToolState::Selected
        } else {
            ToolState::Idle
        };
        let midi = self
            .console_tool(
                "top-midi-overlay",
                "icons/midi.svg",
                self.tr(crate::msg::desk::MIDI_MAP),
                format!("{} · M", self.tr(crate::msg::keymap::TOGGLE_MIDI_LEARN)),
                if compact { strip::ICON } else { 96. },
                state,
            )
            .h(px(26.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_midi_map();
                cx.notify();
            }));
        h_flex()
            .items_center()
            .gap(px(5.))
            .child(lights)
            .child(div().w(px(1.)).h(px(16.)).bg(to_gpui_rgb(p.arena_seam())))
            .child(midi)
    }

    fn global_tools_available(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && self.drawer.is_none()
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.show_splash
            && !self.workspace.arena.show_shortcuts
    }

    pub(in crate::gpui_app) fn render_global_tools(&self, cx: &mut Context<Self>) -> Div {
        let project = self.workspace.arena.project_generation;
        let mut row = h_flex().flex_none().items_center().gap(px(1.));
        let shortcut = if cfg!(target_os = "macos") {
            "⌘,"
        } else {
            "Ctrl+,"
        };
        for (tool, id, label, tip) in [
            (
                GlobalTool::Settings,
                "desk-settings",
                self.tr(crate::msg::shared::SETTINGS),
                shortcut,
            ),
            (
                GlobalTool::About,
                "desk-about",
                self.tr(crate::msg::desk::ABOUT),
                self.tr(crate::msg::desk::ABOUT_VOIDCAST),
            ),
        ] {
            let button = self
                .title_tool(id, label)
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                })
                .checked_press(
                    (tool, project),
                    cx,
                    |v, &(action, generation), window, cx| {
                        if !v.global_tools_available()
                            || generation != v.workspace.arena.project_generation
                        {
                            return;
                        }
                        match action {
                            GlobalTool::Settings => {
                                v.show_drawer(Some(Drawer::Preferences), window, cx)
                            }
                            GlobalTool::About => v.open_about_card(window, cx),
                        }
                    },
                );
            row = row.child(button);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_caption_keeps_the_blackout_warning_in_both_languages() {
        for width in [960., 1024., 1152., 1280., 1366., 1440., 1920.] {
            let lights = compact_title_lights(width, true);
            let room = feedback_room(width, lights);
            for warning in ["2 秒内再按将切黑", "Again in 2 s: black"] {
                assert_eq!(layer_strip::pad_caption(warning, room, 12.5), warning);
            }
        }
        assert!(compact_title_lights(960., false));
        assert!(compact_title_lights(1366., true));
        assert!(!compact_title_lights(1366., false));
        assert!(!compact_title_lights(1920., true));
    }
}
