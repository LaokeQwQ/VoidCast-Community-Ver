//! Performance inspector and browser. Keep values in the workspace; a second
//! copy here would fall out of sync with MIDI, the mixer and project reloads.
use super::*;
use crate::{msg::desk as copy, real_midi::LiveMidiPacket, theme::ui_px};
use gpui_component::tooltip::Tooltip;
use output_settings::Channel;

fn row() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap(px(5.))
}

fn column() -> Div {
    v_flex().w_full().min_w_0().flex_shrink_0().gap(px(7.))
}

fn card(p: StudioPalette) -> Div {
    column()
        .rounded(px(7.))
        .p(px(8.))
        .bg(to_gpui_rgb(p.arena_well()))
}

#[derive(Clone, Copy)]
enum Mix {
    Master,
    Crossfade,
    Opacity(u16, TrackRole),
    Take(u16, TrackRole),
}

impl Mix {
    fn target(self) -> Option<MidiTarget> {
        match self {
            Self::Master => Some(MidiTarget::MasterOpacity),
            Self::Crossfade => Some(MidiTarget::Crossfader),
            Self::Opacity(l, _) => Some(MidiTarget::LayerOpacity(l.into())),
            Self::Take(..) => None,
        }
    }

    fn accepts(self, ws: &StudioWorkspace) -> bool {
        match self {
            Self::Opacity(l, role) | Self::Take(l, role) => {
                ws.track_role(l) == Some(role) && role != TrackRole::Audio
            }
            _ => true,
        }
    }

    fn set(self, ws: &mut StudioWorkspace, value: Option<f32>) {
        let v = value.map(|f| f.clamp(0., 1.));
        match self {
            Self::Master => ws.arena.master_opacity = v.unwrap_or(1.),
            Self::Crossfade => ws.arena.crossfader = v.unwrap_or(0.5),
            Self::Opacity(layer, _) => {
                let _ = ws.clip_matrix.set_layer_opacity(layer, v.unwrap_or(1.));
            }
            Self::Take(layer, _) => {
                ws.arena.layer_strips[usize::from(layer)].auto_transition_sec =
                    v.map_or(0.5, |n| (n * 30.).round() / 10.)
            }
        }
    }
}

impl VoidCastStudioView {
    fn edit_mix(&mut self, f: Mix, project: u64, v: Option<f32>, cx: &mut Context<Self>) {
        if self.workspace.arena.project_generation != project || !f.accepts(&self.workspace) {
            return;
        }
        if v.is_some() && f.target().is_some_and(|target| self.maybe_arm_midi(target)) {
            cx.notify();
            return;
        }
        if self.inspector_editable() {
            f.set(&mut self.workspace, v);
            cx.notify();
        }
    }

    fn mix_fader(&self, f: Mix, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let a = &self.workspace.arena;
        let project = a.project_generation;
        let mut held = false;
        let (drag_id, norm) = match f {
            Mix::Master => (ParamDragId::MasterOpacity, a.master_opacity),
            Mix::Crossfade => (ParamDragId::Crossfader, a.crossfader),
            Mix::Opacity(l, _) => {
                let (value, automated) = self
                    .workspace
                    .layer_fader_readout(l, self.gpu.live_input_layer());
                held = automated;
                (ParamDragId::LayerOpacity(l.into()), value)
            }
            Mix::Take(l, _) => (
                ParamDragId::LayerAutoTrans(l.into()),
                a.layer_strips[usize::from(l)].auto_transition_sec / 3.,
            ),
        };
        let text = match f {
            Mix::Crossfade => {
                let b = (norm * 100.).round() as i32;
                format!("A {}%   /   B {b}%", 100 - b)
            }
            Mix::Take(..) if norm <= 0. => self.tr(copy::INS_CUT).to_owned(),
            Mix::Take(..) => format!("{:.1} s", norm * 3.),
            _ => format!("{:.0}%", norm * 100.),
        };
        let (midi_badge, midi_armed) = f
            .target()
            .map(|t| self.midi_badge_for(t))
            .unwrap_or_default();
        let change = cx.entity().clone();
        let reset = change.clone();
        let hint = self.tr(match f {
            Mix::Take(..) => copy::INS_TAKE_HINT,
            Mix::Crossfade => copy::INS_CROSS_HINT,
            _ if held => crate::msg::mixer::AUTO_GAIN_HINT,
            _ => copy::INS_OPACITY_HINT,
        });
        compact_inline_fader(
            CompactFaderSpec {
                elem_id: &format!("inspect-{drag_id:?}"),
                drag_id,
                norm,
                value_text: Some(text.into()),
                height_px: 25.,
                fill_color: if held {
                    p.arena_amber()
                } else {
                    p.arena_teal()
                },
                danger_mode: matches!(f, Mix::Master) && norm < 0.01,
                midi_badge,
                midi_armed,
            },
            p,
            move |v, _, cx| {
                change.update(cx, |this, cx| this.edit_mix(f, project, Some(v), cx));
            },
            move |_, cx| {
                reset.update(cx, |this, cx| this.edit_mix(f, project, None, cx));
            },
        )
        .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
    }

    pub(super) fn render_mix_control(&self, cx: &mut Context<Self>) -> Div {
        let ws = &self.workspace;
        let a = &ws.arena;
        let p = self.theme.palette;
        let project = a.project_generation;
        let mut panel = column().p(px(7.)).child(
            column()
                .child(self.heading(self.tr(copy::INS_CROSS)))
                .child(self.mix_fader(Mix::Crossfade, cx))
                .when(a.take_active, |el| {
                    el.child(self.body_text(format!(
                        "TAKE  {:.0}%  ·  {:.1} s",
                        a.take_mix * 100.,
                        a.take_seconds()
                    )))
                }),
        );
        // Paint order isn't identity: imported projects may have changed it,
        // and the preview layer at index two never belongs to the stage.
        for l in ws.layer_order().into_iter().rev() {
            let i = usize::from(l);
            let Some(idx) = track_index_for_layer(i) else {
                continue;
            };
            let meta = &a.track_metadata[idx];
            let role = meta.role;
            if role == TrackRole::Audio {
                continue;
            }
            let strip = &a.layer_strips[i];
            let bypassed = strip.bypassed;
            let name = meta
                .name
                .as_deref()
                .or_else(|| a.imported_layers.get(a.active_deck)?.get(i)?.as_deref())
                .unwrap_or_else(|| role.label(self.prefs.english));
            let prefix = format!("L{}", idx + 1);
            let title = if name
                .strip_prefix(&prefix)
                .is_some_and(|r| r.is_empty() || r.starts_with([' ', '·', ':', '：', '-']))
            {
                name.to_owned()
            } else {
                format!("{prefix}  {name}")
            };
            let current = strip.bus;
            let mut routing = row();
            for (bus, label) in [
                (CrossfaderBus::None, self.tr(copy::INS_DIRECT)),
                (CrossfaderBus::A, "A"),
                (CrossfaderBus::B, "B"),
            ] {
                routing = routing.child(
                    self.keycap(format!("mix-route-{i}-{bus:?}"), label, current == bus)
                        .px(px(7.))
                        .h(px(25.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.inspector_editable()
                                || this.workspace.arena.project_generation != project
                                || this.workspace.track_role(l) != Some(role)
                                || this.workspace.arena.layer_strips[i].bus != current
                                || current == bus
                            {
                                return;
                            }
                            // The native mixer treats clicking the active bus as a toggle.
                            let next = if bus == CrossfaderBus::None {
                                current
                            } else {
                                bus
                            };
                            if this.check_picture(last_picture::Action::Bus(l, next)) {
                                this.workspace.set_layer_bus(i, next);
                            }
                            cx.notify();
                        })),
                );
            }
            if role != TrackRole::Effect {
                routing = routing.child(self.layer_blend_menu(i, "mix", cx));
            }
            let mut head = row().child(
                self.heading(title.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .id(SharedString::from(format!("mix-name-{i}")))
                    .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx)),
            );
            if strip.solo || !ws.solo_allows(l) {
                head = head.child(self.body_text(if strip.solo {
                    "Solo"
                } else {
                    self.tr(copy::INS_SUPPRESSED)
                }));
            }
            head = head.child(
                self.keycap(
                    format!("mix-bypass-{i}"),
                    self.tr(if bypassed {
                        copy::INS_BYPASS
                    } else {
                        copy::INS_VISIBLE
                    }),
                    !bypassed,
                )
                .px(px(7.))
                .h(px(25.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.inspector_editable()
                        && this.workspace.arena.project_generation == project
                        && this.workspace.track_role(l) == Some(role)
                        && this.workspace.arena.layer_strips[i].bypassed == bypassed
                    {
                        this.toggle_layer_bypass(i, false);
                        cx.notify();
                    }
                })),
            );
            let mut layer = card(p).child(head).child(routing).child(self.mix_line(
                self.tr(if role == TrackRole::Effect {
                    copy::INS_EFFECT_MIX
                } else {
                    copy::INS_OPACITY
                }),
                Mix::Opacity(l, role),
                cx,
            ));
            if matches!(role, TrackRole::Material | TrackRole::Overlay) && !a.show_midi_map {
                layer = layer.child(self.mix_line(self.tr(copy::INS_TAKE), Mix::Take(l, role), cx));
            }
            panel = panel.child(layer);
        }
        panel
    }

    fn mix_line(&self, name: &'static str, f: Mix, cx: &mut Context<Self>) -> Div {
        row()
            .child(
                self.body_text(name)
                    .w(px(if self.prefs.english { 60. } else { 46. })),
            )
            .child(div().flex_1().min_w_0().child(self.mix_fader(f, cx)))
    }
}

// The render path (gpu_preview::program::Program) applies modulation *after*
// the stored value. Show the base setting in that parameter's native units,
// not the raw 0..1 or a fabricated real-time modulation estimate.
const VISUALS: [crate::msg::Text; 8] = [
    copy::INS_GLOW,
    copy::INS_RGB,
    copy::INS_SAT,
    copy::INS_MIRROR,
    copy::INS_STROBE,
    copy::INS_SCALE,
    copy::INS_ROTATE,
    copy::INS_VIGNETTE,
];

fn visual_value(k: usize, n: f32, off: &str) -> String {
    let n = n.clamp(0., 1.);
    match k {
        0 => format!("{:.2}", n * 1.1),
        1 if n > 0.05 => format!("{:.1} px", n * 6.),
        2 => format!("{:.0}%", 40. + 120. * n),
        3 if n > 0.08 => format!("×{:.0}", 4. + (8. * n).round()),
        4 if n > 0.08 => format!("{:.1} Hz", 2. + 14. * n),
        5 => format!("{:.0}%", 65. + 70. * n),
        6 => format!("{:+.1}°", ((n - 0.5) * 0.6).to_degrees()),
        7 if n > 0.05 => format!("{:.2}", 1.15 - n * 0.55),
        _ => off.to_owned(),
    }
}

impl VoidCastStudioView {
    fn visual_mod_menu(&self, k: usize, cx: &mut Context<Self>) -> AnyElement {
        let project = self.workspace.arena.project_generation;
        let current = self.workspace.arena.knobs[k].mod_source;
        let choices = [
            (ModSource::None, self.tr(copy::INS_MANUAL)),
            (ModSource::Fft, self.tr(copy::INS_AUDIO)),
            (ModSource::Bpm, self.tr(copy::INS_BEAT)),
            (ModSource::Lfo, self.tr(copy::INS_LFO)),
            (ModSource::Env, self.tr(copy::INS_ENV)),
        ];
        let label = choices
            .iter()
            .find(|(s, _)| *s == current)
            .map_or("—", |(_, t)| *t);
        let view = cx.entity().clone();
        let p = self.theme.palette;
        Button::new(SharedString::from(format!("visual-source-{k}")))
            .label(SharedString::from(format!("{label} ▾")))
            .xsmall()
            .compact()
            .custom(
                Self::button_variant(
                    cx,
                    p.arena_control(),
                    p.arena_text(),
                    Some(p.arena_control()),
                )
                .hover(to_gpui_rgb(p.arena_control_hover()).into()),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for (source, text) in choices {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(text)
                            .checked(current == source)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if this.inspector_editable()
                                        && this.workspace.arena.project_generation == project
                                        && this.workspace.arena.knobs[k].mod_source == current
                                    {
                                        this.workspace.arena.knobs[k].mod_source = source;
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn edit_visual(&mut self, project: u64, k: usize, value: Option<f32>, cx: &mut Context<Self>) {
        if self.workspace.arena.project_generation != project {
            return;
        }
        if value.is_some() && self.maybe_arm_midi(MidiTarget::DashboardKnob(k)) {
            cx.notify();
            return;
        }
        if self.inspector_editable() {
            let knob = &mut self.workspace.arena.knobs[k];
            knob.value = value.unwrap_or(knob.default_value).clamp(0., 1.);
            cx.notify();
        }
    }

    pub(super) fn render_visual_controls(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let a = &self.workspace.arena;
        let project = a.project_generation;
        let mut tiles = row();
        for (k, knob) in a.knobs.iter().enumerate() {
            let (midi, armed) = self.midi_badge_for(MidiTarget::DashboardKnob(k));
            let change = cx.entity().clone();
            let reset = change.clone();
            let name = self.tr(VISUALS[k]);
            let off = self.tr(copy::INS_OFF);
            let value = visual_value(k, knob.value, off);
            let tip = format!("{name}  ·  {value}\n{}", self.tr(copy::INS_DIAL_HINT));
            let reset_tip = format!(
                "{}  ·  {}",
                self.tr(copy::INS_RESET_BASE),
                visual_value(k, knob.default_value, off)
            );
            let dial = rotary_knob_widget(
                RotaryKnobSpec {
                    elem_id: &format!("dial-{k}"),
                    idx: k,
                    label: format!("D{}", k + 1).into(),
                    show_midi_badge: midi.is_some(),
                    cc_tag: midi.unwrap_or_default(),
                    value: knob.value,
                    mod_source: knob.mod_source,
                    mod_level: self.audio_mod_level(knob.mod_source),
                    accent: p.arena_teal_bright(),
                },
                p,
                move |v, _, cx| {
                    change.update(cx, |this, cx| this.edit_visual(project, k, Some(v), cx));
                },
                move |_, cx| {
                    reset.update(cx, |this, cx| this.edit_visual(project, k, None, cx));
                },
            )
            .w(px(87.))
            .h(px(81.))
            .flex_shrink_0()
            .rounded(px(6.))
            .when(armed, |el| {
                el.border_color(to_gpui_rgb(p.arena_teal_bright()))
            })
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
            let mut info = v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(self.heading(name).text_size(ui_px(13.)))
                .child(
                    self.body_text(value)
                        .text_size(ui_px(14.))
                        .text_color(to_gpui_rgb(p.arena_teal_bright())),
                );
            if self.inspector_editable() {
                info = info.child(
                    row().child(self.visual_mod_menu(k, cx)).child(
                        self.keycap(format!("visual-reset-{k}"), self.tr(copy::INS_RESET), false)
                            .h(px(23.))
                            .px(px(6.))
                            .text_size(ui_px(11.))
                            .tooltip(move |w, cx| Tooltip::new(reset_tip.clone()).build(w, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_visual(project, k, None, cx)
                            })),
                    ),
                );
            }
            tiles = tiles.child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .flex_grow()
                    .flex_basis(px(224.))
                    .rounded(px(7.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .p(px(7.))
                    .child(dial)
                    .child(info),
            );
        }
        column()
            .p(px(7.))
            .child(self.body_text(self.tr(if a.show_midi_map {
                copy::INS_DIAL_MAP
            } else {
                copy::INS_DIAL_INTRO
            })))
            .child(tiles)
    }
}

impl VoidCastStudioView {
    pub(super) fn warp_buttons(&self, cx: &mut Context<Self>) -> Div {
        let a = &self.workspace.arena;
        let enabled = a.slice_warp_enabled;
        let project = a.project_generation;
        row()
            .child(
                self.keycap("adv-warp-toggle", self.tr(copy::INS_WARP), enabled)
                    .flex_grow()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.inspector_editable()
                            && this.workspace.arena.project_generation == project
                            && this.workspace.arena.slice_warp_enabled == enabled
                        {
                            this.workspace.arena.slice_warp_enabled = !enabled;
                            cx.notify();
                        }
                    })),
            )
            .child(
                self.keycap("adv-warp-reset", self.tr(copy::INS_RESET), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.inspector_editable()
                            && this.workspace.arena.project_generation == project
                        {
                            let _ = this.workspace.reset_slice_warp();
                            cx.notify();
                        }
                    })),
            )
    }

    fn destination(
        &self,
        channel: Channel,
        label: &'static str,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let status = self.local_output_label(channel);
        let full = match detail.as_deref() {
            Some(text) => format!("{label}  ·  {status}\n{text}"),
            None => format!("{label}  ·  {status}"),
        };
        let (requested, ready) = self.output_masks();
        let mask = match channel {
            Channel::Stage => 1,
            Channel::Ndi => 2,
            Channel::Spout => 4,
            Channel::Program => 0,
        };
        let light = if requested & mask == 0 {
            p.arena_muted()
        } else if ready & mask != 0 {
            p.arena_teal_bright()
        } else {
            p.arena_amber_text()
        };
        let mut name = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(self.heading(label).text_size(ui_px(13.)).truncate());
        if let Some(text) = detail {
            name = name.child(self.body_text(text).truncate());
        }
        h_flex()
            .items_center()
            .min_w_0()
            .w_full()
            .gap(px(7.))
            .p(px(8.))
            .id(SharedString::from(format!("inspect-output-{channel:?}")))
            .cursor_pointer()
            .rounded(px(7.))
            .bg(to_gpui_rgb(p.arena_well()))
            .hover(move |e| e.bg(to_gpui_rgb(p.arena_control_hover())))
            .child(
                div()
                    .size(px(7.))
                    .rounded(px(4.))
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(light)),
            )
            .child(name)
            .child(
                self.body_text(status)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .flex_shrink_0(),
            )
            .child(self.body_text("›").text_size(ui_px(16.)))
            .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.inspector_editable() {
                    this.open_output_settings(window, cx);
                    this.select_output_section(channel, window, cx);
                }
            }))
    }

    pub(super) fn render_browser_outputs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let displays = enumerate_displays(cx);
        let target = if !self.stage_output.is_open() {
            None
        } else if self.stage_output.is_fullscreen() {
            displays
                .iter()
                .find(|d| self.stage_output.is_active_display(d))
                .map(|d| d.label.clone())
        } else {
            Some(self.tr(crate::msg::shared::WINDOW_DISPLAY).to_owned())
        };
        let connections = self
            .network_panel
            .ndi_status()
            .and_then(|s| s.connections)
            .map(|n| {
                format!(
                    "{}  {n}",
                    self.tr(crate::msg::output_settings::RECEIVER_CONNECTIONS)
                )
            });
        let mut master = card(p)
            .child(
                row()
                    .justify_between()
                    .child(self.heading(self.tr(copy::INS_MASTER)))
                    .child(self.body_text(self.output_format_label())),
            )
            .child(self.mix_fader(Mix::Master, cx));
        if let Some(note) = self.output_picture_note() {
            master = master.child(
                self.body_text(note)
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        let mut panel = column()
            .p(px(7.))
            .child(master)
            .child(self.destination(Channel::Stage, self.tr(copy::INS_DISPLAY), target, cx))
            .child(self.render_mapping_targets(displays, cx))
            .child(self.destination(Channel::Ndi, "NDI", connections, cx));
        if spout::SUPPORTED {
            panel = panel.child(self.destination(
                Channel::Spout,
                spout::BRAND,
                self.network_panel.spout.output_name(),
                cx,
            ));
        }
        panel
            .child(self.render_program_settings("mapping", cx))
            .child(self.render_warp_surface(cx))
            .into_any_element()
    }
}

// Last channel message, never a second MIDI subscriber. The router remains
// the only consumer that learns bindings, deduplicates notes or triggers pads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reading {
    channel: u8,
    kind: MidiMsgKind,
    number: u8,
    value: u16,
    at: Instant,
}

impl Reading {
    fn from_packet(packet: LiveMidiPacket) -> Option<Self> {
        let [status, a, b] = packet.raw;
        if a >= 128 || b >= 128 {
            return None;
        }
        let (kind, value) = match status & 0xf0 {
            0x80 => (MidiMsgKind::NoteOn, 0),
            0x90 => (MidiMsgKind::NoteOn, u16::from(b)),
            0xb0 => (MidiMsgKind::ControlChange, u16::from(b)),
            0xe0 => (MidiMsgKind::PitchBend, u16::from(a) | (u16::from(b) << 7)),
            _ => return None,
        };
        Some(Self {
            channel: 1 + (status & 15),
            kind,
            number: a,
            value,
            at: packet.received_at,
        })
    }

    fn mapped(self, b: &MidiBinding) -> bool {
        b.channel == self.channel
            && b.kind == self.kind
            && (self.kind == MidiMsgKind::PitchBend || b.number == self.number)
    }

    fn level(self) -> f32 {
        f32::from(self.value)
            / if self.kind == MidiMsgKind::PitchBend {
                16383.
            } else {
                127.
            }
    }
}

#[derive(Default)]
pub(super) struct MidiReadout {
    last: Option<Reading>,
    touch: Option<Reading>,
    // Never show log messages left by a previous input device.
    log_rows: usize,
}

impl MidiReadout {
    pub(super) fn preset_anchor(&self, cc: bool) -> Option<(u8, u8)> {
        let touch = self.touch?;
        let wanted = if cc {
            MidiMsgKind::ControlChange
        } else {
            MidiMsgKind::NoteOn
        };
        (touch.kind == wanted && touch.at.elapsed() < Duration::from_secs(8))
            .then_some((touch.channel, touch.number))
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(super) fn observe(&mut self, packet: LiveMidiPacket) {
        if let Some(message) = Reading::from_packet(packet) {
            if message.kind == MidiMsgKind::ControlChange
                || (message.kind == MidiMsgKind::NoteOn && message.value > 0)
            {
                self.touch = Some(message);
            }
            self.last = Some(message);
            self.log_rows = (self.log_rows + 1).min(4);
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn mapped_name(&self, target: MidiTarget) -> String {
        match target {
            MidiTarget::DashboardKnob(k) if k < VISUALS.len() => {
                format!("D{}  {}", k + 1, self.tr(VISUALS[k]))
            }
            MidiTarget::DrumPad(i) => {
                if let Some((name, ..)) = self
                    .bound_drum_effect(i)
                    .and_then(|id| self.desk_copy().browser_effects.get(usize::from(id)))
                {
                    return format!("FX {}  ·  {name}", i + 1);
                }
                target.label_ui(self.prefs.english)
            }
            _ => target.label_ui(self.prefs.english),
        }
    }

    fn midi_signal(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let signal = &self.midi_ports.signal;
        let input = self.midi_host.active_input_name();
        let last = signal.last.filter(|_| input.is_some());
        let hot = last.is_some_and(|r| r.at.elapsed() < Duration::from_millis(150));
        let refresh = if self.midi_ports.scanning {
            copy::INS_SEARCHING
        } else {
            copy::INS_REFRESH
        };
        let name = input
            .unwrap_or_else(|| self.tr(copy::INS_DISCONNECTED))
            .to_owned();
        let mut panel = card(p).child(
            row()
                .child(div().size(px(8.)).rounded(px(4.)).bg(to_gpui_rgb(if hot {
                    p.arena_teal_bright()
                } else {
                    p.arena_muted()
                })))
                .child(
                    self.heading(name.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .id("midi-source-name")
                        .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx)),
                )
                .child(
                    self.keycap("midi-refresh", self.tr(refresh), false)
                        .px(px(6.))
                        .h(px(24.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.midi_ports.scanning {
                                this.midi_ports.next_scan = None;
                                this.refresh_midi_ports(Instant::now(), cx);
                                cx.notify();
                            }
                        })),
                ),
        );
        if let Some(r) = last {
            let raw = match r.kind {
                MidiMsgKind::NoteOn if r.value == 0 => format!("Note {}  OFF", r.number),
                MidiMsgKind::NoteOn => format!("Note {}  ·  {}", r.number, r.value),
                MidiMsgKind::ControlChange => format!("CC {}  ·  {}", r.number, r.value),
                MidiMsgKind::PitchBend => format!("PB  ·  {}", r.value),
            };
            let target = self
                .midi_router
                .bindings()
                .iter()
                .find(|b| r.mapped(b))
                .map(|b| self.mapped_name(b.target))
                .unwrap_or_else(|| self.tr(copy::INS_UNMAPPED).to_owned());
            panel = panel
                .child(self.body_text(format!(
                    "{}  ·  CH{}  {raw}",
                    self.tr(copy::INS_LAST),
                    r.channel
                )))
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded(px(2.))
                        .overflow_hidden()
                        .bg(to_gpui_rgb(p.arena_control()))
                        .child(div().h_full().w(gpui::relative(r.level())).bg(to_gpui_rgb(
                            if hot {
                                p.arena_teal_bright()
                            } else {
                                p.arena_muted()
                            },
                        ))),
                )
                .child(self.heading(format!("→  {target}")).text_size(ui_px(13.)));
        } else if input.is_some() {
            panel = panel.child(self.body_text(self.tr(copy::INS_WAIT)));
        }
        panel
    }

    fn midi_port_list(&self, input: bool, cx: &mut Context<Self>) -> Div {
        let s = self.desk_copy();
        let (ports, active, label) = if input {
            (
                &self.midi_ports.inputs,
                self.midi_host.active_input_name(),
                s.midi_in_ports_label,
            )
        } else {
            (
                &self.midi_ports.outputs,
                self.midi_host.active_output_name(),
                s.midi_out_ports_label,
            )
        };
        let mut panel = column().child(self.heading(label).text_size(ui_px(13.)));
        let lost = self
            .midi_banks
            .missing_controller(input)
            .filter(|_| active.is_none());
        if let Some(name) = lost {
            let matches = ports.iter().filter(|p| p.as_str() == name).count();
            let reason = match matches {
                0 => copy::MP_MISSING,
                1 => copy::MP_RETURNED,
                _ => copy::DUPLICATE_MIDI_PORT_NAME_GIVE_EACH,
            };
            let title = format!("{name} · {}", self.tr(reason));
            panel = panel.child(
                self.body_text(title)
                    .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
            );
        }
        if ports.is_empty() {
            return panel.child(self.body_text(if self.midi_ports.scanning {
                self.tr(copy::INS_SEARCHING)
            } else {
                s.midi_no_ports
            }));
        }
        let project = self.workspace.arena.project_generation;
        for (index, name) in ports.iter().enumerate() {
            let connected = active == Some(name.as_str());
            let expected = active.map(str::to_owned);
            let name = name.clone();
            let tip = name.clone();
            let action = if connected {
                copy::INS_DISCONNECT
            } else if lost == Some(name.as_str())
                && ports.iter().filter(|v| v.as_str() == name.as_str()).count() == 1
            {
                copy::MP_RECONNECT
            } else {
                copy::INS_CONNECT
            };
            panel = panel.child(
                row()
                    .child(
                        self.body_text(name.clone())
                            .text_color(to_gpui_rgb(self.theme.palette.arena_text()))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .id(SharedString::from(format!("midi-name-{input}-{index}")))
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                    )
                    .child(
                        self.keycap(
                            format!("midi-port-{input}-{index}"),
                            self.tr(action),
                            connected,
                        )
                        .px(px(7.))
                        .h(px(25.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let active = if input {
                                this.midi_host.active_input_name()
                            } else {
                                this.midi_host.active_output_name()
                            };
                            if active == expected.as_deref()
                                && project == this.workspace.arena.project_generation
                                && this.workspace.arena.browser_tab == ArenaBrowserTab::MidiMap
                                && this.drawer.is_none()
                            {
                                this.switch_midi_port(input, index, &name);
                                cx.notify();
                            }
                        })),
                    ),
            );
        }
        panel
    }

    fn midi_bindings_list(&self, learn: bool, cx: &mut Context<Self>) -> Div {
        let list = self.midi_router.bindings();
        let mut rows = v_flex()
            .id("midi-binding-list")
            .w_full()
            .max_h(px(185.))
            .gap(px(5.))
            .overflow_y_scrollbar();
        let last = self
            .midi_ports
            .signal
            .last
            .filter(|_| self.midi_host.active_input_name().is_some());
        for b in list {
            let tag = self
                .midi_router
                .describe_binding_ui(&b.target, self.prefs.english)
                .unwrap_or_default();
            let title = self.mapped_name(b.target);
            let active = last.is_some_and(|m| m.mapped(b));
            let fg = if active {
                self.theme.palette.arena_teal_bright()
            } else {
                self.theme.palette.arena_text()
            };
            let mut item = row().flex_shrink_0().child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        self.body_text(title.clone())
                            .truncate()
                            .text_color(to_gpui_rgb(fg))
                            .id(SharedString::from(format!("midi-title-{:?}", b.target)))
                            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx)),
                    )
                    .child(self.body_text(tag)),
            );
            if learn {
                let expected = b.clone();
                let project = self.workspace.arena.project_generation;
                let armed = self.midi_router.armed_target() == Some(b.target);
                item = item
                    .child(
                        self.keycap(
                            format!("mp-relearn-{:?}", b.target),
                            self.tr(if armed {
                                copy::CANCEL_LEARN
                            } else {
                                copy::MP_RELEARN
                            }),
                            armed,
                        )
                        .px(px(5.))
                        .h(px(24.))
                        .text_size(ui_px(11.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.midi_routing() == MidiRouting::LearnOnly
                                && this.workspace.arena.browser_tab == ArenaBrowserTab::MidiMap
                                && this.workspace.arena.project_generation == project
                                && this.midi_router.bindings().contains(&expected)
                                && (this.midi_router.armed_target() == Some(expected.target))
                                    == armed
                            {
                                this.maybe_arm_midi(expected.target);
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        self.unbind_key(b, cx)
                            .h(px(24.))
                            .text_size(ui_px(11.))
                            .px(px(6.)),
                    );
            }
            rows = rows.child(item);
        }
        card(self.theme.palette)
            .child(
                self.heading(format!(
                    "{}  ·  {}",
                    self.tr(copy::ACTIVE_BINDINGS),
                    list.len()
                ))
                .text_size(ui_px(13.)),
            )
            .child(rows)
    }

    pub(super) fn render_browser_midi(&self, cx: &mut Context<Self>) -> AnyElement {
        let route = self.midi_routing();
        let learn = route == MidiRouting::LearnOnly;
        let armed = self.midi_router.armed_target();
        let action = if learn {
            copy::INS_FINISH
        } else {
            copy::INS_LEARN
        };
        let mut controls = row().child(
            self.keycap("midi-mode", self.tr(action), learn)
                .flex_grow()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.midi_routing() == route {
                        this.toggle_midi_map();
                        cx.notify();
                    }
                })),
        );
        if learn && armed.is_some() {
            controls = controls.child(
                self.keycap("midi-cancel", self.tr(copy::CANCEL_LEARN), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.midi_routing() == MidiRouting::LearnOnly
                            && this.midi_router.armed_target() == armed
                        {
                            this.cancel_midi_assignment();
                            cx.notify();
                        }
                    })),
            );
        }
        let mut panel = column()
            .p(px(7.))
            .gap(px(10.))
            .child(self.midi_signal(cx))
            .child(controls);
        if learn {
            let hint = self
                .midi_router
                .learn_issue_hint(self.prefs.english)
                .unwrap_or_else(|| match armed {
                    Some(target) => format!(
                        "{}  ·  {}",
                        self.mapped_name(target),
                        midi_learn_gesture(target, self.prefs.english)
                    ),
                    None => self.tr(copy::INS_LEARN_HINT).to_owned(),
                });
            panel = panel
                .child(self.body_text(hint))
                .child(self.render_midi_memory(cx));
        } else if self.midi_host.active_input_name().is_none() {
            panel = panel.child(self.body_text(self.tr(copy::INS_CONNECT_HINT)));
        }
        panel = panel
            .child(self.midi_port_list(true, cx))
            .child(self.midi_port_list(false, cx));
        if learn {
            panel = panel.child(self.phrase_midi_targets(cx));
        }
        panel = panel.child(self.midi_bindings_list(learn, cx));
        if self.midi_host.active_input_name().is_some() && self.midi_ports.signal.log_rows > 0 {
            let mut log = column().child(
                self.heading(self.desk_copy().midi_live_log_label)
                    .text_size(ui_px(13.)),
            );
            for line in self
                .midi_router
                .recent_log()
                .iter()
                .rev()
                .take(self.midi_ports.signal.log_rows)
            {
                log = log
                    .child(self.body_text(UserMidiRouter::format_log_ui(line, self.prefs.english)));
            }
            panel = panel.child(log);
        }
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(raw: [u8; 3]) -> LiveMidiPacket {
        LiveMidiPacket {
            raw,
            received_at: Instant::now(),
            timestamp_us: 0,
        }
    }
    #[test]
    fn midi_clock_is_not_a_hit_and_reconnect_starts_silent() {
        let mut data = MidiReadout::default();
        data.observe(packet([0xf8, 0, 0]));
        data.observe(packet([0x90, 128, 1]));
        assert!(data.last.is_none());
        data.observe(packet([0x9f, 36, 127]));
        let on = data.last.unwrap();
        assert_eq!((on.channel, on.number, on.level()), (16, 36, 1.));
        data.observe(packet([0x8f, 36, 99]));
        assert_eq!(data.last.unwrap().level(), 0.);
        data.observe(packet([0x90, 36, 0]));
        assert_eq!(data.last.unwrap().level(), 0.);
        data.observe(packet([0xb0, 14, 64]));
        let cc = data.last.unwrap();
        let router = default_user_midi_router();
        assert!(router
            .bindings()
            .iter()
            .any(|b| cc.mapped(b) && b.target == MidiTarget::MasterOpacity));
        assert_eq!(data.log_rows, 4);
        data.observe(packet([0xe0, 0, 64]));
        assert_eq!(data.last.unwrap().value, 8192);
        assert_eq!(data.preset_anchor(true), Some((1, 14)));
        assert_eq!(data.preset_anchor(false), None);
        data.observe(packet([0xe0, 127, 127]));
        assert_eq!(data.last.unwrap().level(), 1.);
        assert_eq!(data.log_rows, 4);
        data.clear();
        assert!(data.last.is_none());
        assert_eq!(data.log_rows, 0);
        assert_eq!(data.preset_anchor(true), None);
        data.observe(packet([0x91, 47, 90]));
        data.observe(packet([0x81, 47, 0]));
        assert_eq!(data.preset_anchor(false), Some((2, 47)));
    }
    #[test]
    fn visual_units_follow_program_base_and_disable_thresholds() {
        assert_eq!(visual_value(0, 1., "off"), "1.10");
        assert_eq!(visual_value(1, 0.05, "off"), "off");
        assert_eq!(visual_value(1, 1., "off"), "6.0 px");
        assert_eq!(visual_value(2, 0.5, "off"), "100%");
        assert_eq!(visual_value(3, 1., "off"), "×12");
        assert_eq!(visual_value(4, 0.08, "off"), "off");
        assert_eq!(visual_value(4, 1., "off"), "16.0 Hz");
        assert_eq!(visual_value(5, 0.5, "off"), "100%");
        assert_eq!(visual_value(6, 0.5, "off"), "+0.0°");
        assert_eq!(visual_value(7, 1., "off"), "0.60");
    }
    #[test]
    fn transition_and_fade_reset_do_not_touch_the_master() {
        let mut ws = StudioWorkspace::default();
        ws.arena.master_opacity = 0.25;
        let mix = Mix::Take(0, TrackRole::Material);
        mix.set(&mut ws, Some(0.51));
        assert_eq!(ws.arena.layer_strips[0].auto_transition_sec, 1.5);
        mix.set(&mut ws, None);
        assert_eq!(ws.arena.layer_strips[0].auto_transition_sec, 0.5);
        Mix::Crossfade.set(&mut ws, None);
        assert_eq!(ws.arena.crossfader, 0.5);
        assert_eq!(ws.arena.master_opacity, 0.25);
    }
}
