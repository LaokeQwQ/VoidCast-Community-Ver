//! Live FX, automatic hits and four-beat loops never edit the show.
pub(super) mod auto;
mod controls;
mod editor;
mod menu;
mod marks;
mod phrase_presets;

pub(super) fn recording_blocks_guide(drum: &crate::real_midi::DrumState) -> bool {
    matches!(drum.loop_mode(), DrumLoopMode::Armed | DrumLoopMode::Recording)
}

// Never remap a performer's keys for a tutorial. Reuse the phrase editor's
// exclusions (including flash, shutter, negative and a silent Impact) and
// require enough depth and release for a beginner to see both gestures.
pub(super) fn guided_pad(drum: &crate::real_midi::DrumState) -> Option<usize> {
    if recording_blocks_guide(drum) {
        return None;
    }
    (0..DRUM_PADS.len()).find(|&index| {
        let patch = drum.config(index);
        patch.strength >= 25
            && patch.tail > 0
            && phrase_presets::voice(drum, index).is_some_and(|id| {
                id != phrase_presets::IMPACT || patch.zoom.max(patch.rgb) >= 8
            })
    })
}

mod phrase_store;
mod phrases;
pub(super) use phrases::PhraseDesk;
mod profile;
mod pulse;
mod song;
mod strip;
use super::*;
use crate::real_midi::{DrumLoopMode, DrumPadConfig, DrumTail, DRUM_PADS};
pub(super) use editor::PadDesk;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadBank {
    Rack,
    Jam,
    Live,
}

use crate::fx::pad_caption as bound_caption;

// Top chrome and inspector tabs take about 115px of this space. Leave
// 211px for stacked pad labels, or 101px for inline labels and two rows
// of controls. At the smallest sizes put both controls on the same row.
const COMPACT_JAM_SPACE: f32 = 326.;
const SINGLE_ROW_JAM_SPACE: f32 = 216.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopAction {
    Arm,
    Play,
    Stop,
    Clear,
}

impl LoopAction {
    // Closing an output gate must not lock out cancel, stop or clear.
    fn available(self, mode: DrumLoopMode, enabled: bool) -> bool {
        use DrumLoopMode::*;
        match self {
            Self::Arm => enabled && matches!(mode, Empty | Stopped),
            Self::Play => enabled && mode == Stopped,
            Self::Stop => matches!(mode, Armed | Recording | Playing),
            Self::Clear => mode == Stopped,
        }
    }
}

fn key_pad(key: &str) -> Option<usize> {
    DRUM_PADS
        .iter()
        .position(|pad| key.eq_ignore_ascii_case(pad.key))
}

fn strength(soft: bool) -> u8 {
    crate::fx::pads::VELOCITY[usize::from(soft)]
}

// Keep the pad surface opaque; the existing strike envelope drives the
// colour as well as the meter without a second animation or paint layer.
fn pad_tint(base: Color, accent: Color, amount: f32) -> Color {
    let mix = |a: u8, b: u8| (f32::from(a) * (1. - amount) + f32::from(b) * amount).round() as u8;
    Color::rgb(
        mix(base.r, accent.r),
        mix(base.g, accent.g),
        mix(base.b, accent.b),
    )
}

impl VoidCastStudioView {
    pub(super) fn drums_enabled(&self) -> bool {
        let arena = &self.workspace.arena;
        !self.show_splash
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.emergency_cut_latched
            && !arena.blackout
            && !arena.freeze_hold
            && !arena.global_bypass
            && !arena.show_test_card
            && !arena.show_midi_map
    }

    fn register_pad_hit(&mut self, index: usize) {
        let arena = &self.workspace.arena;
        self.pad_desk
            .pulse
            .hit(&arena.drum, index, arena.project_generation, Instant::now());
    }

    pub(super) fn play_midi_drum(&mut self, pad: usize, velocity: u8) {
        if velocity == 0 {
            self.release_hand(phrases::Hand::Controller, pad);
        } else {
            self.attack_hand(phrases::Hand::Controller, pad, velocity);
        }
    }

    pub(super) fn drum_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pad) = key_pad(&ev.keystroke.key) else {
            return false;
        };
        let mods = &ev.keystroke.modifiers;
        // Only accept letters when the stage itself owns keyboard focus.
        // Never eat a text field's keystrokes or an OS shortcut.
        if ev.is_held
            || mods.control
            || mods.platform
            || mods.alt
            || !self.focus_handle.is_focused(window)
            || self.drawer.is_some()
            || self.pad_desk.draft.is_some()
            || self.workspace.arena.show_shortcuts
            || !self.drums_enabled()
        {
            return false;
        }
        if self.attack_hand(phrases::Hand::Key, pad, strength(mods.shift))
            && self.coach.drum_pad() == Some(pad)
            && !self.editing_phrases()
        {
            self.guide_action(Spot::Drum);
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn drum_key_up(
        &mut self,
        ev: &gpui::KeyUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Focus/modifiers may have changed since key-down. Do not consume
        // this event; a text field or another shortcut might be listening.
        if let Some(pad) = key_pad(&ev.keystroke.key) {
            self.release_hand(phrases::Hand::Key, pad);
            cx.notify();
        }
    }

    // Measure what the matrix and booth leave for the desk, including the
    // workspace header and tabs. A custom layout can use any matrix density.
    fn jam_space(&self) -> f32 {
        if self.expanded_page() == Some(dock_tabs::Page::Pads) {
            return (self.window_size.1 - 128.).max(0.);
        }
        let h = self.window_size.1 - if self.beginner_practice { 40. } else { 0. };
        h - self.desk_matrix_height() - self.strip_height()
    }

    fn loop_buttons(&self, bank: PadBank, cx: &mut Context<Self>) -> Div {
        use DrumLoopMode::*;
        use LoopAction::*;
        let p = self.theme.palette;
        let mode = self.workspace.arena.drum.loop_mode();
        let actions: &[LoopAction] = match mode {
            Empty => &[Arm],
            Armed | Recording | Playing => &[Stop],
            Stopped => &[Play, Arm, Clear],
        };
        let rack = bank == PadBank::Rack;
        let live = bank == PadBank::Live;
        let small = rack || (bank == PadBank::Jam && self.jam_space() < COMPACT_JAM_SPACE);
        let mut row = h_flex()
            .gap(px(if small { 3. } else { 5. }))
            .flex_shrink_0()
            .when(bank == PadBank::Live, |row| row.w_full());
        for &action in actions {
            let label = match action {
                Arm if mode == Stopped && small => self.tr(crate::msg::performance::REC_DRUM),
                Arm if mode == Stopped => self.tr(crate::msg::performance::RETAKE),
                Arm if live && self.auto_drum.enabled() => {
                    self.tr(crate::msg::performance::STOP_AUTO_RECORD_4)
                }
                Arm if live => self.tr(crate::msg::performance::RECORD_4_BEAT_LOOP),
                Arm => self.tr(crate::msg::performance::REC_4),
                Play => self.tr(crate::msg::performance::PLAY_DRUM),
                Stop if live && mode == Armed => self.tr(crate::msg::performance::DISARM),
                Stop if live && mode == Recording => self.tr(crate::msg::performance::STOP_REC),
                Stop if live => self.tr(crate::msg::performance::STOP_LOOP),
                Stop if mode == Armed => self.tr(crate::msg::shared::CANCEL),
                Stop => self.tr(crate::msg::performance::STOP),
                Clear => self.tr(crate::msg::shared::CLEAR),
            };
            let enabled = action.available(mode, self.drums_enabled());
            let btn = self
                .keycap(
                    format!("loop-{bank:?}-{action:?}"),
                    label,
                    enabled && action == Play,
                )
                .h(px(if small { 22. } else { 28. }))
                .px(px(if small { 5. } else { 9. }))
                .rounded(px(if small { 5. } else { 6. }))
                .text_size(crate::theme::compact_px(if small { 11. } else { 12. }))
                .when(live, |btn| {
                    let keys = strip::SideKeys::at(self.window_size.0, self.strip_height() > 76.);
                    let help = self.loop_help(action, mode);
                    btn.flex_1()
                        .min_w_0()
                        .h(px(keys.height))
                        .px(px(4.))
                        .whitespace_nowrap()
                        .when(enabled && self.surface_hints(), |b| {
                            b.tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(help).build(w, cx)
                            })
                        })
                })
                .when(bank != PadBank::Live && actions.len() == 1, |btn| {
                    btn.w(px(if rack { 58. } else { 76. }))
                })
                .when(action == Stop, |btn| {
                    btn.text_color(to_gpui_rgb(p.arena_amber_text()))
                        .border_color(to_gpui_rgb(pad_tint(
                            p.arena_control(),
                            p.arena_amber_text(),
                            0.55,
                        )))
                })
                .when(enabled && mode == Empty, |btn| {
                    btn.text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .border_color(to_gpui_rgb(pad_tint(
                            p.arena_control(),
                            p.arena_teal_bright(),
                            0.4,
                        )))
                })
                .when(!enabled, |btn| btn.opacity(0.4).cursor_default())
                .when(enabled, |btn| {
                    btn.on_click(cx.listener(move |this, _, window, cx| {
                        // Keep Stop valid when the last beat rolls into playback.
                        let current = this.workspace.arena.drum.loop_mode();
                        let ready = window.is_window_active() && this.drums_enabled();
                        if !action.available(current, ready) || (current != mode && action != Stop)
                        {
                            return;
                        }
                        if matches!(action, Arm | Play) {
                            this.stop_auto_drum();
                            this.pad_desk.confirm = None;
                        }
                        this.fence_phrase_control();
                        let drum = &mut this.workspace.arena.drum;
                        match action {
                            Arm => {
                                drum.arm_loop();
                            }
                            Play => {
                                drum.play_loop();
                            }
                            Stop => {
                                drum.stop_loop();
                            }
                            Clear => {
                                drum.clear_loop();
                            }
                        }
                        this.focus_handle.focus(window);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                });
            row = row.child(btn);
        }
        row
    }

    fn auto_follow_label(&self) -> String {
        use crate::workspace::BeatBand;
        let auto = &self.auto_drum;
        let settings = auto.settings.sanitized();
        if self.workspace.arena.drum.manual_active() {
            return self.tr(crate::msg::performance::MANUAL).to_owned();
        }
        if settings.source == auto::AutoSource::Bpm {
            return format!("BPM · {}", DRUM_PADS[settings.pad].key);
        }
        if self.workspace.arena.beat_response.sensitivity == 0 {
            return self.tr(crate::msg::performance::F8_MUTED).to_owned();
        }
        if !auto.listening() {
            return self.tr(crate::msg::performance::F8_AUDIO).to_owned();
        }
        let band = match auto.following() {
            Some(BeatBand::Drum) => self.tr(crate::msg::shared::DRUM),
            Some(BeatBand::Inst) => self.tr(crate::msg::shared::INST),
            Some(BeatBand::Kick) if settings.source != auto::AutoSource::Kick => {
                self.tr(crate::msg::shared::DRUM)
            }
            Some(BeatBand::Kick) => self.tr(crate::msg::shared::KICK),
            Some(BeatBand::Bass) => self.tr(crate::msg::shared::BASS),
            Some(BeatBand::Vocal) => self.tr(crate::msg::shared::VOCAL),
            Some(BeatBand::Snare) => self.tr(crate::msg::shared::SNARE),
            Some(BeatBand::Hats) => self.tr(crate::msg::shared::HATS),
            Some(BeatBand::Low) => self.tr(crate::msg::shared::LOW),
            Some(BeatBand::Mid) => self.tr(crate::msg::shared::MID_BANDS),
            Some(BeatBand::High) => self.tr(crate::msg::shared::HIGH),
            Some(BeatBand::Custom) => self.tr(crate::msg::performance::CUSTOM),
            Some(BeatBand::Auto) => self.tr(crate::msg::shared::AUDIO),
            None => self.tr(crate::msg::shared::LISTENING_BANDS),
        };
        match auto.active_pad() {
            Some(i) => format!("{band} → {}", DRUM_PADS[i].key),
            None => band.to_owned(),
        }
    }

    fn drum_loop_strip(&self, bank: PadBank, cx: &mut Context<Self>) -> Div {
        use DrumLoopMode::*;
        let p = self.theme.palette;
        let drum = &self.workspace.arena.drum;
        let step = drum.loop_step();
        let mode = drum.loop_mode();
        let (name, accent) = match mode {
            Empty => (self.tr(crate::msg::shared::PHRASES), p.arena_teal_bright()),
            Armed => (self.tr(crate::msg::performance::ARMED_DRUM), p.arena_amber_text()),
            Recording => (self.tr(crate::msg::performance::REC), p.arena_amber_text()),
            Playing => (self.tr(crate::msg::shared::LOOP), p.arena_teal_bright()),
            Stopped => (self.tr(crate::msg::shared::PHRASES), p.arena_teal_bright()),
        };
        let playing = self.auto_drum.enabled();
        let label = if playing {
            self.auto_follow_label()
        } else if drum.active_phrase().is_some() || drum.queued_phrase().is_some() {
            self.phrase_live_label()
        } else if let Some(i) = step {
            format!("{name} {}/4", i / 4 + 1)
        } else {
            name.to_owned()
        };
        let accent = if playing {
            p.arena_teal_bright()
        } else {
            accent
        };
        let rack = bank == PadBank::Rack;
        let live = bank == PadBank::Live;
        let narrow_row = bank == PadBank::Jam
            && self.jam_space() < SINGLE_ROW_JAM_SPACE
            && self.window_size.0 < 1160.;
        let idle = mode == Empty && !playing
            && drum.active_phrase().is_none() && drum.queued_phrase().is_none();
        let height = if rack || live { 7. } else { 14. };
        let mut bars = h_flex()
            .gap(px(1.))
            .items_end()
            .h(px(height))
            .when(rack || live, |b| b.w_full())
            .when(!rack && !live, |b| b.flex_1().min_w_0());
        // Auto accompaniment and the loop don't play together. Keep that
        // distinction visible, and avoid building the hidden 16 loop cells.
        if playing && !narrow_row {
            let strength = self
                .auto_drum
                .active_pad()
                .filter(|_| self.drums_enabled() && !drum.manual_active())
                .map_or(0., |i| drum.level(i));
            bars = bars.items_center().child(
                div()
                    .w_full()
                    .h(px(3.))
                    .rounded(px(1.5))
                    .bg(to_gpui_rgb(p.arena_control()))
                    .child(
                        div()
                            .w(gpui::relative(strength))
                            .h_full()
                            .rounded(px(1.5))
                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                    ),
            );
        } else if !idle && !narrow_row {
            let tick = pad_tint(p.arena_control(), p.arena_muted(), 0.26);
            let beat = pad_tint(p.arena_control(), p.arena_muted(), 0.58);
            let hit_color = if mode == Recording {
                p.arena_amber_text()
            } else {
                p.arena_teal_bright()
            };
            let min_hit = if rack || live { 3. } else { 5. };
            for (i, hit) in drum.loop_pattern().into_iter().enumerate() {
                let cursor = step == Some(i);
                let downbeat = i % 4 == 0;
                let (ink, size) = if hit > 0 {
                    let level = f32::from(hit.min(127)) / 127.;
                    (hit_color, min_hit + (height - min_hit) * level)
                } else if cursor {
                    (p.arena_text(), height)
                } else if downbeat {
                    (beat, 3.)
                } else {
                    (tick, 2.)
                };
                bars = bars.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(size))
                        .rounded(px(1.5))
                        .when(i != 0 && downbeat, |b| b.ml(px(3.)))
                        .bg(to_gpui_rgb(ink))
                        // Never paint a white cursor over the entire recorded
                        // strike: velocity stays readable through the pass.
                        .when(cursor && hit > 0, |b| {
                            b.border_t(px(2.)).border_color(to_gpui_rgb(p.arena_text()))
                        }),
                );
            }
        }
        let readout = if rack || live {
            v_flex().gap(px(2.))
        } else {
            h_flex().items_center().gap(px(8.))
        }
        .flex_1()
        .min_w_0()
        .child(
            div()
                .min_w_0()
                .when(rack || live, |line| line.w_full())
                .when(!rack && !live, |line| line.flex_shrink_0())
                .whitespace_nowrap()
                .overflow_hidden()
                .line_height(px(if rack { 14. } else { 17. }))
                .text_size(crate::theme::compact_px(if rack { 11. } else { 12. }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(accent))
                .child(label),
        )
        .when(!idle && !narrow_row, |readout| readout.child(bars));
        let readout = self.phrase_entry(bank, readout, idle, cx);
        if live {
            let keys = strip::SideKeys::at(self.window_size.0, self.strip_height() > 76.);
            return v_flex()
                .justify_center()
                .w(px(keys.right))
                .flex_shrink_0()
                .gap(px(4.))
                .child(
                    h_flex()
                        .w_full()
                        .h(px(keys.height))
                        .items_center()
                        .gap(px(4.))
                        .child(readout.h_full())
                        .child(
                            self.automatic_button(bank, cx)
                                .w(px(keys.automatic))
                                .h_full(),
                        ),
                )
                .child(self.loop_buttons(bank, cx));
        }
        h_flex()
            .items_center()
            .w_full()
            .flex_shrink_0()
            .gap(px(7.))
            .child(readout)
            .child(self.loop_buttons(bank, cx))
    }

    /// One row of touch targets in Studio and the locked desk. Keep their
    /// choices separate; a newly connected player never replaces a playing pad.
    pub(super) fn render_live_instruments(&self, expanded: bool, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let locked = self.workspace.mode == StudioMode::OnAir;
        let pads = if locked {
            self.live_drum_bank
        } else {
            self.studio_drum_bank
        };
        let online = self
            .net_snapshot
            .decks
            .iter()
            .filter(|deck| deck.online)
            .count();
        let height = if expanded { 72. } else { 62. };
        let drum = &self.workspace.arena.drum;
        let can_stop = LoopAction::Stop.available(drum.loop_mode(), false);
        let can_stop_auto = self.auto_drum.enabled();
        let keys = strip::SideKeys::at(self.window_size.0, expanded);
        let half = keys.height;
        let switch_hint = if pads {
            self.tr(crate::msg::performance::SHOW_DJ_PLAYERS_WITHOUT_STARTING_CONNECTION)
        } else {
            self.tr(crate::msg::performance::RETURN_FX_PADS_LOOP_CONTROLS)
        };
        let switch = self
            .keycap(
                "live-bank",
                if pads && online > 0 {
                    format!("{}  {online}", self.tr(crate::msg::performance::DECKS))
                } else if pads {
                    self.tr(crate::msg::performance::SHOW_DECKS).to_owned()
                } else {
                    self.tr(crate::msg::shared::FX_PADS).to_owned()
                },
                false,
            )
            .h(px(if pads || can_stop || can_stop_auto {
                half
            } else {
                height
            }))
            .rounded(px(6.))
            .w(px(keys.left))
            .px(px(4.))
            .whitespace_nowrap()
            .flex_shrink_0()
            .when(self.surface_hints(), |b| {
                b.tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(switch_hint).build(w, cx)
                })
            })
            .when(online > 0 && pads, |b| {
                b.px_0().text_color(to_gpui_rgb(p.arena_teal_bright()))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if (this.workspace.mode == StudioMode::OnAir) != locked {
                    return;
                }
                if this.editing_phrases() { return; }
                if locked {
                    this.dismiss_phrases();
                    this.pad_desk.confirm = None;
                    this.live_drum_bank = !this.live_drum_bank;
                } else {
                    this.studio_drum_bank = !this.studio_drum_bank;
                }
                this.focus_handle.focus(window);
                cx.notify();
            }));
        let left = v_flex()
            .gap(px(4.))
            .w(px(keys.left))
            .flex_shrink_0()
            .child(switch);
        let bank = h_flex().size_full().items_center().gap(px(7.)).px(px(8.));
        if !pads {
            // Checking a deck must not hide the stop/cancel button.
            return bank
                .child(
                    left.when(can_stop, |v| v.child(self.loop_buttons(PadBank::Live, cx)))
                        .when(!can_stop && can_stop_auto, |v| {
                            v.child(
                                self.automatic_button(PadBank::Live, cx)
                                    .w_full()
                                    .h(px(half)),
                            )
                        }),
                )
                .child(self.render_deck_cards(cx));
        }
        let tail = match drum.tail {
            DrumTail::Short => self.tr(crate::msg::performance::S),
            DrumTail::Medium => self.tr(crate::msg::performance::M),
            DrumTail::Long => self.tr(crate::msg::performance::L),
        };
        let mut group = v_flex().flex_1().min_w_0().gap(px(5.));
        if expanded {
            let hint = if self.workspace.arena.global_bypass {
                self.tr(crate::msg::performance::EFFECTS_BYPASSED)
            } else if !self.drums_enabled() {
                self.tr(crate::msg::performance::RESUME_OUTPUT_PLAY_DRUM)
            } else if self.auto_drum.enabled() {
                self.tr(crate::msg::performance::SHIFT_ESC_STOPS_AUTO_HITS)
            } else {
                self.tr(crate::msg::performance::HOLD_SUSTAIN_SHIFT_SOFT_HITS)
            };
            group = group.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        self.heading(self.tr(crate::msg::performance::MASTER_FX_PADS))
                            .text_size(crate::theme::compact_px(12.)),
                    )
                    .child(
                        self.body_text(hint)
                            .text_size(crate::theme::compact_px(11.))
                            .truncate(),
                    ),
            );
        }
        group = group.child(self.drum_grid(height, PadBank::Live, false, cx));
        let left = left.child(
            self.keycap("live-drum-tail", self.tr(crate::msg::performance::RELEASE_DRUM_2), false)
                .w_full()
                .px(px(5.))
                .h(px(half))
                .rounded(px(6.))
                .flex_shrink_0()
                .gap(px(6.))
                .whitespace_nowrap()
                .child(
                    div().flex_none().rounded(px(4.)).px(px(4.)).line_height(px(18.))
                        .bg(to_gpui_rgb(p.arena_well()))
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .child(tail),
                )
                .when(self.surface_hints(), |b| {
                    let help = self.tr(crate::msg::performance::HOLD_SUSTAIN_RELEASE_FADE_CYCLE_SHORT);
                    b.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(help).build(w, cx))
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    let drum = &mut this.workspace.arena.drum;
                    drum.tail = match drum.tail {
                        DrumTail::Short => DrumTail::Medium,
                        DrumTail::Medium => DrumTail::Long,
                        DrumTail::Long => DrumTail::Short,
                    };
                    this.focus_handle.focus(window);
                    cx.notify();
                })),
        );
        bank.child(left)
            .child(group)
            .child(self.drum_loop_strip(PadBank::Live, cx))
    }

    pub(super) fn render_fx_drop_keys(&self, cx: &mut Context<Self>) -> Div {
        self.drum_grid(24., PadBank::Rack, true, cx)
    }

    pub(super) fn render_drums(&self, cx: &mut Context<Self>) -> Div {
        self.drum_panel(PadBank::Rack, cx)
    }

    pub(super) fn render_jam_panel(&self, cx: &mut Context<Self>) -> Div {
        self.drum_panel(PadBank::Jam, cx)
    }

    fn drum_panel(&self, bank: PadBank, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let drum = &self.workspace.arena.drum;
        let jam = bank == PadBank::Jam;
        let space = if jam { self.jam_space() } else { 0. };
        let compact = jam && space < COMPACT_JAM_SPACE;
        // A 600px window with the practice banner can have just 66px left
        // under the tabs. Share one row for tail and loop controls there.
        let one_row = jam && space < SINGLE_ROW_JAM_SPACE;
        let mapping = midi_mapping_active(&self.workspace, self.preflight.is_some());
        let enabled = self.drums_enabled();
        let hint = if jam && self.expanded_page() == Some(dock_tabs::Page::Pads)
            && enabled && !mapping && !self.auto_drum.enabled() && drum.loop_mode() == DrumLoopMode::Empty
        {
            self.tr(crate::msg::performance::STRENGTH_TAIL_HOLD_PLAY_SHIFT_SOFTER)
        } else { self.drum_hint(jam, mapping, enabled) };
        let mut header = h_flex()
            .w_full()
            .gap(px(4.))
            .items_center()
            .flex_shrink_0()
            .child(self.automatic_button(bank, cx));
        if !one_row {
            let title = if mapping && compact {
                hint
            } else if jam && !compact {
                self.tr(crate::msg::performance::RELEASE_DRUM)
            } else {
                self.tr(crate::msg::performance::TAIL)
            };
            header = header.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate()
                    .mr(px(4.))
                    .text_size(crate::theme::compact_px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(if mapping {
                        p.arena_amber_text()
                    } else {
                        p.arena_text()
                    }))
                    .child(title),
            );
            for (tail, zh, en, short, id) in [
                (DrumTail::Short, crate::msg::performance::SHORT.0, crate::msg::performance::SHORT.1, "S", "drum-short"),
                (DrumTail::Medium, crate::msg::shared::MID.0, crate::msg::shared::MID.1, "M", "drum-mid"),
                (DrumTail::Long, crate::msg::performance::LONG.0, crate::msg::performance::LONG.1, "L", "drum-long"),
            ] {
                let label = self.t(zh, if compact || !jam { short } else { en });
                header = header.child(
                    self.keycap(format!("{bank:?}-{id}"), label, drum.tail == tail)
                        .px(px(if jam && !compact { 8. } else { 6. }))
                        .h(px(if jam && !compact { 24. } else { 22. }))
                        .min_w(px(24.))
                        .rounded(px(5.))
                        .text_size(crate::theme::compact_px(12.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.workspace.arena.drum.tail = tail;
                            this.focus_handle.focus(window);
                            cx.notify();
                        })),
                );
            }
        }
        let panel = v_flex()
            .w_full()
            .flex_shrink_0()
            .when(jam, |v| v.h_full().min_h_0().overflow_hidden())
            .p(px(if jam { 8. } else { 5. }))
            .gap(px(if jam { 6. } else { 3. }))
            .when(compact, |v| v.py(px(2.)).gap(px(2.)))
            .when(one_row, |v| v.px(px(3.)).py(px(0.)))
            .bg(to_gpui_rgb(p.arena_well()))
            .rounded(px(if jam { 8. } else { 5. }));
        let grid = self.drum_grid(36., bank, compact, cx);
        let strip = self.drum_loop_strip(bank, cx);
        if one_row {
            return panel
                .child(header.child(strip.flex_1().min_w_0()))
                .child(grid);
        }
        panel
            .child(header)
            .child(grid)
            .child(strip)
            .when(!compact, |panel| {
                panel.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .truncate()
                        .text_size(crate::theme::compact_px(12.))
                        .text_color(to_gpui_rgb(if mapping {
                            p.arena_amber_text()
                        } else {
                            p.arena_muted()
                        }))
                        .child(hint),
                )
            })
    }

    fn drum_hint(&self, jam: bool, mapping: bool, enabled: bool) -> &'static str {
        if mapping && self.midi_router.drum_conflict() {
            self.tr(crate::msg::performance::NOTE_USE_TRY_ANOTHER)
        } else if mapping {
            self.tr(crate::msg::performance::PICK_PAD_THEN_PLAY_NOTE)
        } else if self.workspace.arena.global_bypass {
            self.tr(crate::msg::performance::TURN_OFF_FX_BYPASS_PLAY)
        } else if !enabled {
            self.tr(crate::msg::performance::RESUME_OUTPUT_PLAY)
        } else if self.auto_drum.enabled() {
            self.tr(crate::msg::performance::RIGHT_CLICK_EDIT_SHIFT_ESC_STOPS)
        } else if self.workspace.mode == StudioMode::Authoring
            && self.workspace.arena.drum.loop_mode() == DrumLoopMode::Empty
            && !self.has_outputs()
        {
            self.tr(crate::msg::performance::DROP_FX_HOLD_PLAY_RIGHT_CLICK)
        } else if jam {
            match self.workspace.arena.drum.loop_mode() {
                DrumLoopMode::Empty => self.tr(crate::msg::performance::HOLD_PLAY_RIGHT_CLICK_EDIT),
                DrumLoopMode::Armed => self.tr(crate::msg::performance::FIRST_HIT_STARTS_RECORDING),
                DrumLoopMode::Recording => self.tr(crate::msg::performance::LOOPS_AFTER_FOUR_BEATS),
                DrumLoopMode::Playing => self.tr(crate::msg::performance::STOP_ENDS_LOOP_NOT_HITS),
                DrumLoopMode::Stopped => self.tr(crate::msg::performance::RETAKE_REPLACES_LOOP),
            }
        } else if self.workspace.mode == StudioMode::OnAir {
            self.tr(crate::msg::performance::LAYER_HITS_SHIFT_SOFT_RELEASE_FADE)
        } else {
            self.tr(crate::msg::performance::HOLD_RIGHT_CLICK_EDIT_M_LEARN)
        }
    }

    fn drum_grid(&self, height: f32, bank: PadBank, compact: bool, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let drum = &self.workspace.arena.drum;
        let practice = self.editing_phrases();
        let mode = self.workspace.mode;
        let live = bank == PadBank::Live;
        let jam = bank == PadBank::Jam;
        let mapping = midi_mapping_active(&self.workspace, self.preflight.is_some());
        let enabled = self.drums_enabled();
        let quick = bank == PadBank::Rack && compact;
        let now = Instant::now();
        let project = self.workspace.arena.project_generation;
        let auto = self
            .auto_drum
            .active_pad()
            .filter(|_| !practice && enabled && self.auto_drum.enabled() && !drum.manual_active());
        let quiet = self.prefs.domo_rate == 0;
        let group_id = match bank {
            PadBank::Rack if compact => "drum-drop",
            PadBank::Rack => "drum-rack",
            PadBank::Jam => "drum-jam",
            PadBank::Live => "drum-live",
        };
        let editable = self.workspace.mode == StudioMode::Authoring && !practice;
        let show_menu =
            editable && !mapping && self.context_editable() && self.capture_path.is_none();
        let columns = if live || quick { DRUM_PADS.len() } else { 4 };
        // Only English needs a second width check. Compact Chinese pads
        // always use the localised inline label, independent of the divider.
        let short_names = if live || quick || !self.prefs.english {
            false
        } else {
            let panel = if jam { Panel::Mixer } else { Panel::Browser };
            self.visible_dock_layout()
                .sizes(self.window_size.0)
                .into_iter()
                .any(|(kind, width)| kind == panel && width < 340.)
        };
        let large_keys = jam && !compact && !mapping
            && self.expanded_page() == Some(dock_tabs::Page::Pads);
        let mark_size = ((self.window_size.1 - 400.) * 0.28).clamp(48., 88.);
        let roomy = live || (jam && !compact);
        // The live strip has a fixed control width. The movable inspector
        // never relies on a guessed width for extra status text.
        let status = large_keys || (live && self.window_size.0 >= 1440.);
        let meter = if roomy { 4. } else { 2. };
        let mut panel = v_flex()
            .w_full()
            .gap(px(if compact { 2. } else { 4. }))
            .when(jam, |v| v.flex_1().min_h_0())
            .when(!jam, |v| v.flex_shrink_0());
        for (row, group) in DRUM_PADS.chunks(columns).enumerate() {
            let mut strip = h_flex()
                .w_full()
                .gap(px(if quick { 2. } else { 4. }))
                .when(jam, |v| v.flex_1().min_h_0());
            for (col, pad) in group.iter().enumerate() {
                let index = row * columns + col;
                let bound = self.bound_drum_effect(index);
                let name = if let Some(id) = bound {
                    self.pad_effect_name(id)
                } else {
                    pad.label(self.prefs.english)
                };
                let caption = match bound {
                    Some(id) => bound_caption(
                        id,
                        self.prefs.english,
                        compact && (!self.prefs.english || short_names),
                    ),
                    None if short_names || (compact && !self.prefs.english) => {
                        crate::msg::get(self.prefs.english, crate::fx::pads::INLINE[index])
                    }
                    None => name,
                };
                let target = MidiTarget::DrumPad(index);
                let armed = mapping && self.midi_router.armed_target() == Some(target);
                let face = if enabled {
                    self.pad_face(index, now)
                } else {
                    pulse::Face::default()
                };
                let (ink, fill) = if armed || index >= 4 {
                    (p.arena_amber_text(), p.arena_amber())
                } else {
                    (p.arena_teal_bright(), p.arena_teal())
                };
                let available = (enabled && (!practice || drum.allows_automation(index))) || mapping;
                let automatic = auto == Some(index) && face.level > 0.;
                let can_bind = editable && self.binding_block(index).is_none();
                let lit = armed || face.down;
                let (surface, edge) = if available {
                    face.colors(p, fill, ink, armed, quiet)
                } else {
                    (p.arena_panel(), p.arena_seam())
                };
                let badge_bg = if lit { fill } else { p.arena_well() };
                let badge_fg = if lit {
                    p.arena_active_clip_text()
                } else if available {
                    ink
                } else {
                    p.arena_dim()
                };
                let badge = if mapping {
                    // An auto-width truncated flex child can measure as just
                    // the ellipsis. Fit the label to the actual pad instead:
                    // channel + note, then note, then number on the FX rail.
                    let variants: [SharedString; 3] = if armed {
                        let (full, short, tiny) = if self.midi_router.learn_conflict().is_some() {
                            (self.tr(crate::msg::performance::USE), self.tr(crate::msg::performance::BUSY), "!")
                        } else if self.midi_router.learn_issue().is_some() {
                            (self.tr(crate::msg::performance::USE_NOTE), self.tr(crate::msg::performance::NOTE), "!")
                        } else {
                            (self.desk_copy().midi_waiting_badge, self.tr(crate::msg::performance::WAIT), self.tr(crate::msg::performance::LABEL))
                        };
                        [full.into(), short.into(), tiny.into()]
                    } else if let Some(binding) = self.midi_router.bindings().iter().find(|b| b.target == target) {
                        let number = binding.number;
                        let (signal, tiny) = match binding.kind {
                            MidiMsgKind::NoteOn => (format!("N{number}"), number.to_string()),
                            MidiMsgKind::ControlChange => (format!("CC{number}"), number.to_string()),
                            MidiMsgKind::PitchBend => ("PB".to_owned(), "PB".to_owned()),
                        };
                        [format!("{}·{signal}", binding.channel).into(), signal.into(), tiny.into()]
                    } else {
                        ["+MIDI".into(), "+".into(), "+".into()]
                    };
                    let font_size = crate::theme::compact_px(if roomy { 13. } else { 11. });
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let width = bounds.size.width;
                            if width <= px(0.) || bounds.size.height <= px(0.) {
                                return;
                            }
                            let mut font = crate::theme::desk_font();
                            font.weight = FontWeight::SEMIBOLD;
                            let shape = |text: SharedString, size| {
                                let run = gpui::TextRun {
                                    len: text.len(),
                                    font: font.clone(),
                                    color: crate::theme::to_gpui_hsla(badge_fg),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                window.text_system().shape_line(text, size, &[run], None)
                            };
                            let [full, short, tiny] = variants;
                            let mut line = shape(full, font_size);
                            if line.width + px(2.) > width {
                                line = shape(short, font_size);
                            }
                            if line.width > width {
                                line = shape(tiny.clone(), font_size);
                                if line.width > width {
                                    let scale = f32::from(width) / f32::from(line.width);
                                    line = shape(tiny, (font_size * scale).floor().max(px(8.)));
                                }
                            }
                            let cap = (line.width + px(if roomy { 10. } else { 5. })).min(width);
                            let y = bounds.origin.y;
                            let x = bounds.origin.x + (width - cap) * 0.5;
                            window.paint_quad(
                                gpui::fill(
                                    gpui::Bounds::new(point(x, y), size(cap, bounds.size.height)),
                                    crate::theme::to_gpui_hsla(badge_bg),
                                )
                                .corner_radii(px(if roomy { 5. } else { 3. })),
                            );
                            let origin = point(x + (cap - line.width) * 0.5, y);
                            let _ = line.paint(origin, bounds.size.height, window, cx);
                        },
                    )
                    .w_full()
                    .when(compact && !quick, |b| b.max_w(px(54.)))
                    .h(px(if roomy { 22. } else { 15. }))
                    .flex_shrink_0()
                    .into_any_element()
                } else {
                    div()
                        .max_w_full()
                        .flex_shrink_0()
                        .w(px(if roomy { 30. } else { 17. }))
                        .truncate()
                        .text_center()
                        .rounded(px(if roomy { 5. } else { 3. }))
                        .bg(to_gpui_rgb(badge_bg))
                        .line_height(px(if roomy { 22. } else { 15. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(crate::theme::compact_px(if roomy { 15. } else { 12. }))
                        .text_color(to_gpui_rgb(badge_fg))
                        .child(pad.key)
                        .into_any_element()
                };
                let button = if compact { h_flex() } else { v_flex() };
                let button = button
                    .id((group_id, index))
                    .when(bank == PadBank::Rack && self.coach.drum_pad() == Some(index), |button| {
                        button.children(self.guide_pin(Spot::Drum))
                    })
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .when(jam, |b| b.h_full().min_h_0())
                    .when(!jam, |b| b.h(px(height)))
                    .items_center()
                    .justify_center()
                    .gap(px(if roomy {
                        4.
                    } else if compact {
                        3.
                    } else {
                        1.
                    }))
                    .pb(px(meter))
                    .when(live && index == 4, |b| b.ml(px(6.)))
                    .rounded(px(if roomy { 8. } else { 5. }))
                    .overflow_hidden()
                    .bg(to_gpui_rgb(surface))
                    .border_1()
                    .border_color(to_gpui_rgb(edge))
                    .when(available, |b| b.cursor_pointer())
                    .when(available && !lit && face.level == 0., |b| {
                        b.hover(move |style| {
                            style
                                .bg(to_gpui_rgb(p.arena_control_hover()))
                                .border_color(to_gpui_rgb(ink))
                        })
                    })
                    .when(editable, |b| {
                        b.drag_over::<FxDrag>(move |style, _, _, _| {
                            let color = if can_bind {
                                p.arena_teal_bright()
                            } else {
                                p.arena_amber_text()
                            };
                            style
                                .border_2()
                                .border_color(to_gpui_rgb(color))
                                .bg(to_gpui_rgb(p.arena_control_hover()))
                        })
                        .on_drop::<FxDrag>(cx.listener(
                            move |this, drag: &FxDrag, window, cx| {
                                cx.stop_propagation();
                                if window.is_window_active()
                                    && drag.project == this.workspace.arena.project_generation
                                {
                                    this.bind_drum_effect(index, Some(drag.kind), cx);
                                    this.focus_handle.focus(window);
                                }
                            },
                        ))
                    })
                    .when(show_menu, |b| {
                        let view = cx.weak_entity();
                        b.studio_menu(cx, move |menu, window, cx| {
                            let Some(view) = view.upgrade() else {
                                return menu;
                            };
                            menu::popup(menu, window, cx, &view, project, index)
                        })
                    })
                    .when(mapping, |b| {
                        let owner = cx.weak_entity();
                        let key = pad.key;
                        let label = bound.map_or_else(
                            || pad.label(self.prefs.english),
                            |id| self.pad_effect_name(id),
                        );
                        b.tooltip(move |window, cx| {
                            let mut tip = format!("{key} · {label}");
                            if let Some(view) = owner.upgrade() {
                                let desk = view.read(cx);
                                let router = &desk.midi_router;
                                let english = desk.prefs.english;
                                let binding = router.describe_binding_ui(&target, english);
                                if let Some(binding) = &binding {
                                    tip.push_str(&format!(" · {binding}"));
                                }
                                if router.armed_target() == Some(target) {
                                    let hint = router.learn_issue_hint(english).unwrap_or_else(|| {
                                        desk.tr(crate::msg::performance::PLAY_MIDI_NOTE_CLICK_AGAIN_CANCEL).into()
                                    });
                                    tip.push('\n');
                                    tip.push_str(&hint);
                                } else if binding.is_none() {
                                    tip.push_str(desk.tr(crate::msg::performance::CLICK_LEARN_NOTE));
                                }
                            }
                            gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                        })
                    })
                    .when(!editable && (bound.is_some() || quick) && !mapping, |b| {
                        let hint = if bound == Some(crate::fx::ids::BEAT_STROBE) {
                            self.tr(crate::msg::performance::MANUAL_ONLY)
                        } else {
                            ""
                        };
                        let key = pad.key;
                        b.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(format!("{key} · {name}{hint}"))
                                .build(window, cx)
                        })
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if !window.is_window_active() || this.pad_desk.draft.is_some()
                                || this.editing_phrases() != practice
                                || this.workspace.mode!=mode || this.workspace.arena.project_generation!=project
                            {
                                return;
                            }
                            #[cfg(target_os = "macos")]
                            if ev.modifiers.control {
                                if !practice {this.open_pad_editor(index, window, cx);}
                                return;
                            }
                            this.release_mouse_pad();
                            if !this.maybe_arm_midi(target) && this.attack_hand(
                                phrases::Hand::Pointer, index, strength(ev.modifiers.shift),
                            ) {
                                this.pad_desk.mouse = Some(index);
                                if this.coach.drum_pad() == Some(index) && !practice {
                                    this.guide_action(Spot::Drum);
                                }
                            }
                            this.focus_handle.focus(window);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.pad_desk.mouse == Some(index) {
                                this.release_mouse_pad();
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.pad_desk.mouse == Some(index) {
                                this.release_mouse_pad();
                                cx.notify();
                            }
                        }),
                    )
                    // Keep the follow marker off the key label. Only an
                    // active automatic voice owns it, not the last pad used.
                    .when(automatic && !compact && !status, |b| {
                        b.child(
                            div()
                                .absolute()
                                .right(px(4.))
                                .top(px(4.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(to_gpui_rgb(p.arena_teal_bright())),
                        )
                    })
                    .when(status && (face.down || automatic), |b| {
                        b.child(
                            div()
                                .absolute()
                                .right(px(6.))
                                .top(px(5.))
                                .line_height(px(14.))
                                .text_size(crate::theme::compact_px(10.5))
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if automatic {
                                    self.tr(crate::msg::performance::AUTO)
                                } else {
                                    self.tr(crate::msg::performance::HOLD)
                                }),
                        )
                    })
                    .when(large_keys, |b| b
                        .pt(px(14.))
                        .child(marks::glyph(index, bound, if available { ink } else { p.arena_muted() },
                            if quiet { 0. } else { face.level }, mark_size))
                    )
                    .child(if large_keys {
                        div().absolute().top(px(8.)).left(px(8.)).child(badge).into_any_element()
                    } else { badge })
                    .when(!quick, |b| {
                        b.child(
                            div()
                                .when(!compact, |label| label.w_full())
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_center()
                                .line_height(px(if large_keys { 23. } else if roomy { 18. } else { 14. }))
                                .font_weight(if large_keys { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                .text_size(crate::theme::compact_px(if large_keys { 17. } else if roomy { 14. } else { 12. }))
                                .text_color(to_gpui_rgb(if available {
                                    p.arena_text()
                                } else {
                                    p.arena_muted()
                                }))
                                .child(caption),
                        )
                    })
                    .when(large_keys, |b| {
                        let config = drum.config(index);
                        let ms = (config.seconds(drum.tail) * 1000.).round() as u32;
                        b.child(
                            h_flex().gap(px(5.)).items_center()
                                .text_size(crate::theme::compact_px(11.5)).line_height(px(16.))
                                .font_family(crate::theme::mono_family())
                                .text_color(to_gpui_rgb(p.arena_muted()))
                                .child(format!("{}% · {ms} ms", config.strength))
                        )
                    })
                    // Idle pads have no extra meter subtree. The faint
                    // underlay remembers brief strikes; the solid rail
                    // follows only the output level, down to true silence.
                    .when(face.level > 0. || face.trace > 0., |button| {
                        let rail = if automatic {
                            p.arena_teal_bright()
                        } else {
                            ink
                        };
                        button.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .h(px(meter))
                                .bg(to_gpui_rgb(p.arena_well()))
                                .when(face.trace > 0., |bar| {
                                    bar.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .bottom_0()
                                            .w(gpui::relative(face.trace))
                                            .h_full()
                                            .bg(to_gpui_rgb(pad_tint(p.arena_well(), rail, 0.52))),
                                    )
                                })
                                .when(face.level > 0., |bar| {
                                    bar.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .bottom_0()
                                            .w(gpui::relative(face.level))
                                            .h_full()
                                            .bg(to_gpui_rgb(rail)),
                                    )
                                }),
                        )
                    });
                strip = strip.child(button);
            }
            panel = panel.child(strip);
        }
        panel
    }
}
