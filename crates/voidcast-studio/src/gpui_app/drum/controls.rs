//! Explicit, reversible settings for one FX pad. These faders edit only a draft.
//! Neither the visible transport nor the keyboard is a second way to save it.
use super::auto::AutoSource;
use super::profile::Patch;
use super::*;
use crate::fx::{Group, ids::BEAT_STROBE};
use crate::widgets::{DragParam, EmptyDragGhost};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
enum Parameter {
    Strength,
    Release,
    Chroma,
    Zoom,
    Velocity,
    Sensitivity,
}

impl Parameter {
    fn limits(self) -> (u16, u16) {
        match self {
            Self::Strength | Self::Release => (0, 200),
            Self::Chroma | Self::Zoom => (0, 100),
            Self::Velocity => (1, 127),
            Self::Sensitivity => (50, 200),
        }
    }

    fn value(self, patch: Patch) -> u16 {
        match self {
            Self::Strength => patch.manual.strength,
            Self::Release => patch.manual.tail,
            Self::Chroma => patch.manual.rgb,
            Self::Zoom => patch.manual.zoom,
            Self::Velocity => patch.auto.strength.into(),
            Self::Sensitivity => patch.auto.sensitivity.into(),
        }
    }

    fn apply(self, patch: &mut Patch, value: u16) {
        let (low, high) = self.limits();
        let value = value.clamp(low, high);
        match self {
            Self::Strength => patch.manual.strength = value,
            Self::Release => patch.manual.tail = value,
            Self::Chroma => patch.manual.rgb = value,
            Self::Zoom => patch.manual.zoom = value,
            Self::Velocity => patch.auto.strength = value as u8,
            Self::Sensitivity => patch.auto.sensitivity = value as u8,
        }
    }

    fn track_value(self, position: f32) -> u16 {
        let (low, high) = self.limits();
        low + (position.clamp(0., 1.) * f32::from(high - low)).round() as u16
    }

    fn label(self, view: &VoidCastStudioView) -> &'static str {
        match self {
            Self::Strength => view.tr(crate::msg::performance::FX_LEVEL),
            Self::Release => view.tr(crate::msg::performance::RELEASE),
            Self::Chroma => view.tr(crate::msg::shared::RGB_SPLIT),
            Self::Zoom => view.tr(crate::msg::performance::ZOOM),
            Self::Velocity => view.tr(crate::msg::performance::VELOCITY),
            Self::Sensitivity => view.tr(crate::msg::shared::SENSITIVITY),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Source(AutoSource),
    Fixed,
    Every(u8),
    Adaptive(bool),
}

impl Choice {
    fn is_selected(self, patch: Patch) -> bool {
        match self {
            Self::Source(s) => patch.auto.source == s,
            Self::Fixed => !matches!(patch.auto.source, AutoSource::Song | AutoSource::Bpm),
            Self::Every(n) => patch.auto.every == n,
            Self::Adaptive(on) => patch.auto.adaptive == on,
        }
    }

    fn apply(self, patch: &mut Patch) {
        match self {
            Self::Source(s) => patch.auto.source = s,
            Self::Fixed => {
                if !self.is_selected(*patch) {
                    patch.auto.source = AutoSource::Audio
                }
            }
            Self::Every(n) => patch.auto.every = n,
            Self::Adaptive(on) => patch.auto.adaptive = on,
        }
    }
}

impl VoidCastStudioView {
    fn update_pad_draft(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Patch),
    ) {
        if let Some(patch) = self.pad_desk.draft.as_mut().filter(|p| p.auto.pad == index) {
            apply(patch);
            cx.notify();
        }
    }

    fn pad_choice(
        &self,
        choice: Choice,
        label: impl Into<SharedString>,
        patch: Patch,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.keycap(
            format!("fx-choice-{choice:?}"),
            label,
            choice.is_selected(patch),
        )
        .flex_1()
        .min_w_0()
        .px_0()
        .h(px(32.))
        .text_size(crate::theme::compact_px(13.))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.update_pad_draft(patch.auto.pad, cx, |patch| choice.apply(patch));
        }))
    }

    fn pad_fader(&self, param: Parameter, patch: Patch, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let pad = patch.auto.pad;
        let (low, high) = param.limits();
        let value = param.value(patch);
        let norm = f32::from(value - low) / f32::from(high - low);
        let drag_id = ParamDragId::Beat("fx-pad", param as u8);
        let readout = match param {
            Parameter::Velocity => format!("{value} / 127"),
            Parameter::Zoom => format!("+{value}%"),
            _ => format!("{value}%"),
        };
        let nudge = |plus: bool, cx: &mut Context<Self>| {
            self.keycap(
                format!("fx-step-{param:?}-{plus}"),
                if plus { "+" } else { "−" },
                false,
            )
            .flex_shrink_0()
            .w(px(28.))
            .h(px(32.))
            .px_0()
            .rounded(px(7.))
            .text_size(crate::theme::compact_px(17.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_pad_draft(pad, cx, |p| {
                    let v = param.value(*p);
                    param.apply(p, if plus { v + 1 } else { v.saturating_sub(1) });
                });
            }))
        };

        let rect = Rc::new(Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let track = rect.clone();
        let well = div()
            .id(SharedString::from(format!("pad-fader-{param:?}")))
            .relative()
            .flex_1()
            .h(px(32.))
            .min_w_0()
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_control()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(7.))
            .child(
                gpui::canvas(move |bounds, _, _| track.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .w(gpui::relative(norm))
                    .h_full()
                    .bg(to_gpui_hsla_alpha(p.arena_teal(), 0.21))
                    // A center-positioned vertical marker crosses the readout
                    // at 50%. Keep the high-contrast meter below the digits.
                    .border_b_2()
                    .border_color(to_gpui_rgb(p.arena_teal_bright())),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .text_size(crate::theme::compact_px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(readout),
            );
        let well = {
            let drag_view = cx.entity();
            well.cursor_ew_resize()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        if ev.modifiers.shift {
                            return;
                        }
                        let b = rect.get();
                        let w = f32::from(b.size.width);
                        if w > 1. {
                            let pos = f32::from(ev.position.x - b.left()) / w;
                            this.update_pad_draft(pad, cx, |p| {
                                param.apply(p, param.track_value(pos))
                            });
                        }
                    }),
                )
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.update_pad_draft(pad, cx, |p| {
                            param.apply(p, param.value(Patch::initial(pad)))
                        });
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        this.update_pad_draft(pad, cx, |p| {
                            param.apply(p, param.value(Patch::initial(pad)))
                        });
                    }
                }))
                .on_drag(DragParam::new(drag_id, norm), |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| EmptyDragGhost)
                })
                .on_drag_move::<DragParam>(move |ev, _, cx| {
                    let drag = ev.drag(cx);
                    if drag.id == drag_id {
                        let pos = drag.step(
                            f32::from(ev.event.position.x),
                            ev.bounds,
                            ev.event.modifiers.shift,
                        );
                        drag_view.update(cx, |this, cx| {
                            this.update_pad_draft(pad, cx, |p| {
                                param.apply(p, param.track_value(pos))
                            });
                        });
                    }
                })
        };

        h_flex()
            .items_center()
            .gap(px(5.))
            .h(px(36.))
            .w_full()
            .flex_shrink_0()
            .child(
                div()
                    .text_size(crate::theme::compact_px(14.))
                    .w(px(88.))
                    .flex_shrink_0()
                    .child(param.label(self)),
            )
            .child(nudge(false, cx))
            .child(well)
            .child(nudge(true, cx))
    }

    fn pad_auto_controls(&self, patch: Patch, cx: &mut Context<Self>) -> Div {
        let supports_audio = cfg!(any(windows, target_os = "macos"));
        let key = DRUM_PADS[patch.auto.pad].key;
        let song = patch.auto.source == AutoSource::Song;
        let bpm = patch.auto.source == AutoSource::Bpm;
        let mut mode = h_flex().w_full().gap(px(4.));
        if supports_audio {
            mode = mode
                .child(self.pad_choice(
                    Choice::Source(AutoSource::Song),
                    self.tr(crate::msg::performance::SONG_FX),
                    patch,
                    cx,
                ))
                .child(self.pad_choice(
                    Choice::Fixed,
                    format!("{} {key}", self.tr(crate::msg::performance::FIXED)),
                    patch,
                    cx,
                ));
        }
        mode = mode.child(self.pad_choice(
            Choice::Source(AutoSource::Bpm),
            format!("BPM · {key}"),
            patch,
            cx,
        ));
        let mut source = h_flex().w_full().h(px(32.)).items_center().gap(px(4.));
        if song || bpm {
            let info = if song {
                self.tr(crate::msg::performance::MULTIPLE_PADS_DRUMS_FIRST_THEN_VOCALS)
            } else {
                self.tr(crate::msg::performance::CALIBRATE_DOWNBEAT_DELAY_F8)
            };
            source = source.child(
                self.body_text(info)
                    .text_size(crate::theme::compact_px(13.)),
            );
        } else {
            for (kind, label) in [
                (AutoSource::Audio, self.tr(crate::msg::shared::F8)),
                (AutoSource::Drum, self.tr(crate::msg::shared::DRUM)),
                (AutoSource::Inst, self.tr(crate::msg::shared::INST)),
                (AutoSource::Kick, self.tr(crate::msg::shared::KICK)),
                (AutoSource::Vocal, self.tr(crate::msg::shared::VOCAL)),
                (AutoSource::Bass, self.tr(crate::msg::shared::BASS)),
                (AutoSource::Snare, self.tr(crate::msg::shared::SNARE)),
                (AutoSource::Hats, self.tr(crate::msg::shared::HATS)),
                (AutoSource::Mids, self.tr(crate::msg::shared::MIDS)),
                (AutoSource::Treble, self.tr(crate::msg::shared::HIGH)),
            ] {
                // Show a legacy band only if it was loaded from this pad.
                if matches!(
                    kind,
                    AutoSource::Mids
                        | AutoSource::Treble
                        | AutoSource::Kick
                        | AutoSource::Snare
                        | AutoSource::Hats
                ) && kind != patch.auto.source
                {
                    continue;
                }
                source = source.child(
                    self.pad_choice(Choice::Source(kind), label, patch, cx)
                        .text_size(crate::theme::compact_px(12.)),
                );
            }
        }
        let mut interval = h_flex().w_full().gap(px(4.));
        for (every, label) in [
            (1, self.tr(crate::msg::shared::EVERY_BEAT)),
            (2, self.tr(crate::msg::performance::EVERY_2)),
            (4, self.tr(crate::msg::performance::EVERY_4)),
        ] {
            interval = interval.child(self.pad_choice(Choice::Every(every), label, patch, cx));
        }
        // Keep velocity, the editor edge and the action buttons in the
        // same places when changing source. BPM has no sensitivity knob.
        let (details, hint) = if bpm {
            let p = self.theme.palette;
            let bpm = self.workspace.arena.bpm.clamp(40., 240.);
            let period = 60. * f32::from(patch.auto.every) / bpm;
            let mut sequence = h_flex().w_full().gap(px(4.));
            for tick in 0..8 {
                let on = tick % patch.auto.every == 0;
                sequence = sequence.child(div().flex_1().h(px(6.)).rounded(px(3.)).bg(
                    to_gpui_rgb(if on {
                        p.arena_teal_bright()
                    } else {
                        p.arena_control()
                    }),
                ));
            }
            let tempo = v_flex()
                .w_full()
                .h(px(76.))
                .justify_center()
                .px(px(14.))
                .gap(px(11.))
                .rounded(px(8.))
                .bg(to_gpui_rgb(p.arena_well()))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(
                            self.heading(format!("{bpm:.1} BPM"))
                                .text_size(crate::theme::ui_px(15.)),
                        )
                        .child(
                            self.body_text(crate::msg::performance::EVERY_S!(self.prefs.english, period = period))
                            .text_size(crate::theme::compact_px(14.)),
                        ),
                )
                .child(sequence);
            (
                tempo,
                self.tr(crate::msg::performance::NO_AUDIO_NEEDED_MANUAL_HITS_TAKE),
            )
        } else {
            let adaptive = h_flex()
                .w_full()
                .gap(px(4.))
                .child(self.pad_choice(
                    Choice::Adaptive(true),
                    self.tr(crate::msg::performance::FOLLOW_F8),
                    patch,
                    cx,
                ))
                .child(self.pad_choice(
                    Choice::Adaptive(false),
                    self.tr(crate::msg::performance::FIXED_CONTROLS),
                    patch,
                    cx,
                ));
            let sensitivity = v_flex()
                .w_full()
                .gap(px(8.))
                .child(adaptive)
                .child(self.pad_fader(Parameter::Sensitivity, patch, cx));
            let hint = if patch.auto.adaptive {
                self.tr(crate::msg::performance::CHOOSE_INPUT_THRESHOLD_F8_MANUAL_HITS)
            } else {
                self.tr(crate::msg::performance::CHOOSE_INPUT_THRESHOLD_F8_HIGHER_SENSITIVITY)
            };
            (sensitivity, hint)
        };
        v_flex()
            .gap(px(8.))
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        self.heading(self.tr(crate::msg::shared::AUTO_HITS))
                            .text_size(crate::theme::ui_px(16.)),
                    )
                    .when(self.auto_drum.enabled(), |row| {
                        row.child(
                            self.body_text(self.auto_follow_label())
                                .text_size(crate::theme::compact_px(13.))
                                .text_color(to_gpui_rgb(self.theme.palette.arena_teal_bright())),
                        )
                    }),
            )
            .child(mode)
            .child(source)
            .child(interval)
            .child(self.pad_fader(Parameter::Velocity, patch, cx))
            .child(details)
            .child(
                self.body_text(hint)
                    .text_size(crate::theme::compact_px(13.))
                    .line_height(px(20.)),
            )
    }

    fn pad_effect_choice(
        &self,
        patch: Patch,
        id: u8,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let index = patch.auto.pad;
        let active = patch.effect == Some(id);
        let tip = if id == BEAT_STROBE {
            self.tr(crate::msg::performance::MANUAL_ONLY_NEVER_TRIGGERED_BY_AUTO)
        } else {
            self.desk_copy().browser_effects[usize::from(id)].3
        };
        self.keycap(format!("pad-effect-{id}"), self.pad_effect_name(id), active)
            .w_full()
            .px(px(4.))
            .h(px(30.))
            .text_size(crate::theme::compact_px(13.))
            .when(id == BEAT_STROBE && !active, |button| {
                button.text_color(to_gpui_rgb(self.theme.palette.arena_amber_text()))
            })
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.update_pad_draft(index, cx, |p| p.effect = Some(id));
                this.pad_desk.choosing_effect = false;
            }))
    }

    /// Keep library order and localised section names. The colour accent
    /// on a tile is visual metadata, not an effect category.
    fn pad_effect_picker(&self, patch: Patch, cx: &mut Context<Self>) -> Div {
        let english = self.prefs.english;
        let columns = if english && self.window_size.0 < 792. { 3 } else { 4 };
        let mut picker = v_flex().w_full().gap(px(10.));
        for &(group, effects) in Group::SECTIONS {
            let title = self
                .heading(group.name(english))
                .flex()
                .items_center()
                .h(px(30.))
                .w(px(76.))
                .flex_shrink_0()
                .text_size(crate::theme::compact_px(13.));
            let mut rows = v_flex().flex_1().min_w_0().gap(px(5.));
            for chunk in effects.chunks(columns) {
                let mut row = h_flex().w_full().gap(px(6.));
                for &id in chunk {
                    let button = self.pad_effect_choice(patch, id, cx);
                    row = row.child(div().flex_1().min_w_0().child(button));
                }
                for _ in chunk.len()..columns {
                    row = row.child(div().flex_1());
                }
                rows = rows.child(row);
            }
            picker = picker.child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(10.))
                    .child(title)
                    .child(rows),
            );
        }
        picker
    }

    pub(in crate::gpui_app) fn render_pad_editor(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(patch) = self.pad_desk.draft else {
            // Install before pointer-down. Otherwise a release between
            // two draws can join separate brush strokes or stick Break.
            return (self.pad_desk.mouse.is_some() || self.editing_phrases() || self.phrase_strip_open())
                .then(||self.mouse_pad_guard(cx));
        };
        let index = patch.auto.pad;
        let pad = &DRUM_PADS[index];
        let p = self.theme.palette;
        let running = self.auto_drum.enabled();
        let same = running && self.auto_drum.settings.pad == index;
        let choosing = self.pad_desk.choosing_effect;
        let effect_name = patch.effect.map_or_else(
            || pad.label(self.prefs.english),
            |id| self.pad_effect_name(id),
        );
        let change = patch.effect != self.bound_drum_effect(index);
        let blocked = self.binding_block(index);
        let may_save = !change || blocked.is_none();
        let manual_only = patch.effect == Some(BEAT_STROBE) && patch.auto.source != AutoSource::Song;
        let may_start = may_save && !manual_only && self.may_start_auto();
        let close =
            |this: &mut Self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                this.close_pad_editor();
                this.focus_handle.focus(window);
                cx.stop_propagation();
                cx.notify();
            };
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(42.))
                    .rounded(px(10.))
                    .bg(to_gpui_rgb(p.arena_teal()))
                    .text_color(to_gpui_rgb(p.arena_active_clip_text()))
                    .text_size(crate::theme::compact_px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(pad.key),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        self.heading(format!(
                            "{}  /  {}",
                            self.tr(crate::msg::performance::FX_PAD),
                            effect_name
                        ))
                        .text_size(crate::theme::ui_px(19.)),
                    )
                    .child(
                        self.body_text(if choosing {
                            self.tr(crate::msg::performance::CHOOSE_EFFECT_THEN_SAVE)
                        } else if patch.effect == Some(BEAT_STROBE) {
                            self.tr(crate::msg::performance::MANUAL_STROBE_ONLY_SONG_FX_LOOPS)
                        } else {
                            self.tr(crate::msg::performance::HOLD_SUSTAIN_RELEASE_FADE_SHIFT_SOFT)
                        })
                        .text_size(crate::theme::compact_px(13.)),
                    ),
            )
            .when(running, |h| {
                h.child(self.automatic_button(PadBank::Live, cx))
            })
            .child(
                self.keycap("pad-edit-close", "×", false)
                    .w(px(34.))
                    .h(px(34.))
                    .px_0()
                    .text_size(crate::theme::compact_px(20.))
                    .on_click(cx.listener(close)),
            );

        let mut voice = v_flex().flex_1().min_w_0().gap(px(8.)).child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .child(
                    self.heading(self.tr(crate::msg::performance::PAD_EFFECT))
                        .flex_1()
                        .text_size(crate::theme::ui_px(16.)),
                )
                .child(
                    self.keycap(
                        "pad-select-effect",
                        self.tr(crate::msg::performance::CHANGE_EFFECT),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pad_desk.choosing_effect = true;
                        cx.notify();
                    })),
                )
                .when(patch.effect.is_some(), |row| {
                    row.child(
                        self.keycap("pad-default-effect", self.tr(crate::msg::performance::ORIGINAL), false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.update_pad_draft(index, cx, |p| p.effect = None);
                            })),
                    )
                }),
        );
        for param in [
            Parameter::Strength,
            Parameter::Release,
            Parameter::Chroma,
            Parameter::Zoom,
        ] {
            if patch.effect.is_some() && matches!(param, Parameter::Chroma | Parameter::Zoom) {
                continue;
            }
            voice = voice.child(self.pad_fader(param, patch, cx));
        }
        voice = voice.child(
            self.body_text(self.tr(crate::msg::performance::DRAG_ADJUST_SHIFT_FINE_CONTROL_RIGHT))
            .line_height(px(20.))
            .text_size(crate::theme::compact_px(13.))
            .w_full(),
        );

        let note = if let Some(reason) = blocked.filter(|_| change) {
            reason
        } else if manual_only {
            self.tr(crate::msg::performance::STROBE_MANUAL_ONLY)
        } else if self.pad_desk.save_error {
            self.tr(crate::msg::performance::PREVIOUS_CHANGES_WERE_NOT_SAVED)
        } else if self.pad_loop_busy() {
            self.tr(crate::msg::performance::STOP_LOOP_BEFORE_STARTING_AUTO_HITS)
        } else if !may_start {
            self.tr(crate::msg::performance::RESUME_OUTPUT_START_AUTO_HITS)
        } else if same {
            self.tr(crate::msg::performance::SAVE_UPDATE_PERFORMANCE_NOW)
        } else if self.has_outputs() {
            self.tr(crate::msg::performance::LIVE_OUTPUT_AUTO_HITS_GO_PROGRAM)
        } else {
            self.tr(crate::msg::performance::STORED_COMPUTER)
        };
        let start = if patch.auto.source == AutoSource::Song {
            self.tr(crate::msg::performance::SAVE_PLAY_SONG_FX).to_owned()
        } else if running {
            format!("{} {}", self.tr(crate::msg::performance::SAVE_SWITCH), pad.key)
        } else {
            format!("{} {}", self.tr(crate::msg::performance::SAVE_START), pad.key)
        };
        let footer = h_flex()
            .w_full()
            .gap(px(8.))
            .items_center()
            .child(
                self.keycap("pad-edit-reset", self.tr(crate::msg::performance::RESET_PAD), false)
                    .h(px(36.))
                    .text_size(crate::theme::compact_px(13.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_pad_draft(index, cx, |p| *p = Patch::initial(index));
                    })),
            )
            .child(
                self.body_text(note)
                    .text_size(crate::theme::compact_px(13.))
                    .line_height(px(18.))
                    .flex_1()
                    .min_w_0()
                    .mx(px(5.))
                    .when(
                        !may_start || self.has_outputs() || self.pad_desk.save_error,
                        |label| label.text_color(to_gpui_rgb(p.arena_amber_text())),
                    ),
            )
            .child(
                self.keycap("pad-edit-cancel", self.tr(crate::msg::shared::CANCEL), false)
                    .h(px(36.))
                    .text_size(crate::theme::compact_px(14.))
                    .on_click(cx.listener(close)),
            )
            .child(
                self.keycap("pad-edit-save", self.tr(crate::msg::shared::SAVE), true)
                    .h(px(36.))
                    .px(px(18.))
                    .text_size(crate::theme::compact_px(14.))
                    .when(!may_save, |b| b.opacity(0.55).cursor_default())
                    .when(may_save, |b| {
                        b.on_click(cx.listener(move |this, _, window, cx| {
                            this.accept_pad_editor(index, false, window, cx)
                        }))
                    }),
            )
            .when(!same, |row| {
                row.child(
                    self.keycap("pad-edit-start", start, false)
                        .h(px(36.))
                        .text_size(crate::theme::compact_px(14.))
                        .border_color(to_gpui_rgb(p.arena_teal_bright()))
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .when(!may_start, |b| b.opacity(0.55).cursor_default())
                        .when(may_start, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.accept_pad_editor(index, true, window, cx)
                            }))
                        }),
                )
            });
        let (body, footer) = if choosing {
            let back = h_flex()
                .w_full()
                .gap(px(8.))
                .justify_end()
                .child(
                    self.keycap(
                        "pad-choose-default",
                        format!(
                            "{} · {}",
                            self.tr(crate::msg::performance::ORIGINAL),
                            pad.label(self.prefs.english)
                        ),
                        patch.effect.is_none(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_pad_draft(index, cx, |p| p.effect = None);
                        this.pad_desk.choosing_effect = false;
                    })),
                )
                .child(
                    self.keycap("pad-choose-back", self.tr(crate::msg::shared::BACK), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pad_desk.choosing_effect = false;
                            cx.notify();
                        })),
                );
            (self.pad_effect_picker(patch, cx), back)
        } else {
            let settings = h_flex()
                .items_start()
                .w_full()
                .gap(px(20.))
                .child(voice)
                .child(div().w(px(1.)).h(px(258.)).bg(to_gpui_rgb(p.hairline())))
                .child(self.pad_auto_controls(patch, cx));
            (settings, footer)
        };
        let separator = || div().w_full().h(px(1.)).bg(to_gpui_rgb(p.hairline()));
        let content = v_flex()
            .w_full()
            .p(px(22.))
            .gap(px(16.))
            .flex_shrink_0()
            .child(header)
            .child(separator())
            .child(body)
            .child(separator())
            .child(footer);
        Some(
            v_flex()
                .id("fx-pad-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .bg(to_gpui_hsla_alpha(Color::hex(0x050914), 0.66))
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("fx-pad-outside")
                        .absolute()
                        .inset_0()
                        .on_click(cx.listener(close)),
                )
                .child(
                    v_flex()
                        .id("fx-pad-sheet")
                        .relative()
                        .occlude()
                        .w(px((self.window_size.0 - 32.).clamp(696., 820.)))
                        .max_h(px((self.window_size.1 - 74.).max(230.)))
                        .overflow_y_scroll()
                        .bg(to_gpui_rgb(p.arena_panel()))
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .border_1()
                        .border_color(to_gpui_rgb(p.hairline()))
                        .rounded(px(16.))
                        .child(content),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_matches_the_library_groups_and_display_order_in_both_languages() {
        let mut seen = [false; crate::fx::COUNT];
        assert_eq!(Group::SECTIONS.len(), Group::ALL.len() - 1);
        for (&(group, ids), &expected) in Group::SECTIONS.iter().zip(&Group::ALL[1..]) {
            assert_eq!(group, expected);
            assert!(!ids.is_empty());
            assert!(!group.name(false).is_empty() && !group.name(true).is_empty());
            let order = crate::fx::ORDER.into_iter().filter(|&id| Group::of(id) == group);
            assert!(ids.iter().copied().eq(order));
            for &id in ids {
                assert!(!std::mem::replace(&mut seen[usize::from(id)], true));
            }
        }
        assert!(seen.into_iter().all(|found| found));
    }

    #[test]
    fn song_fixed_and_transport_are_distinct_without_retargeting_the_pad() {
        let mut patch = Patch::initial(4);
        assert!(Choice::Source(AutoSource::Song).is_selected(patch));
        Choice::Fixed.apply(&mut patch);
        assert_eq!(patch.auto.source, AutoSource::Audio);
        Choice::Source(AutoSource::Kick).apply(&mut patch);
        assert!(Choice::Fixed.is_selected(patch));
        Choice::Fixed.apply(&mut patch);
        assert_eq!(patch.auto.source, AutoSource::Kick);
        Choice::Source(AutoSource::Bpm).apply(&mut patch);
        assert!(!Choice::Fixed.is_selected(patch));
        assert!(patch.valid(4));
    }

    #[test]
    fn tracks_cover_the_full_range_and_velocity_never_hits_zero() {
        for param in [
            Parameter::Strength,
            Parameter::Release,
            Parameter::Chroma,
            Parameter::Zoom,
            Parameter::Velocity,
            Parameter::Sensitivity,
        ] {
            let (min, max) = param.limits();
            assert_eq!(param.track_value(-1.), min);
            assert_eq!(param.track_value(1.5), max);
            let mut patch = Patch::initial(0);
            for n in min..=max {
                let f = f32::from(n - min) / f32::from(max - min);
                assert_eq!(param.track_value(f), n);
                param.apply(&mut patch, n);
                assert_eq!(param.value(patch), n);
                assert!(patch.valid(0));
            }
        }
    }
}
