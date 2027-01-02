//! Program and Preview share the same state in the editor and the locked desk.
//! The locked pair never participates in the user's saved resizable layout.
use super::*;
use crate::workspace::{
    delay_memory, MAX_DELAY_BYTES, ON_AIR_MIN_HIT_TARGET_PX as TOUCH, PROGRAM_SIZES,
};

mod board;
mod focus;
mod hover;
mod status;
pub(super) use focus::MonitorFocus;
pub(super) use hover::{HoverPreview, Sample};
mod launch;
pub(super) use launch::Launch;
mod menu;
mod midi_coach;

/// Keep a quiet 60 Hz clock on systems whose timers round up to a millisecond.
/// Up to a quarter-frame of jitter is paid back on the next deadline. A real
/// stall restarts the phase; there is never a backlog of frames to replay.
pub(super) struct FrameCadence(Instant);
impl FrameCadence {
    const STEP: Duration = Duration::from_nanos(16_666_667);
    const JITTER: Duration = Duration::from_millis(4);

    pub(super) fn new(start: Instant) -> Self {
        Self(start + Self::STEP)
    }

    pub(super) fn wait(&self, now: Instant) -> Duration {
        self.0.saturating_duration_since(now).max(Duration::from_millis(1))
    }

    pub(super) fn woke(&mut self, now: Instant) {
        self.0 = if now.saturating_duration_since(self.0) > Self::JITTER
            || self.0.saturating_duration_since(now) > Self::JITTER
        {
            now + Self::STEP
        } else {
            self.0 + Self::STEP
        };
    }
}

/// Age the last *consumed* paint request. A slow first UHD upload can
/// finish after the grace period. Measuring from the start of that paint
/// used to disable the proxy and make every following paint equally slow.
#[derive(Default)]
pub(super) struct DeskDemand(Option<Instant>);

impl DeskDemand {
    pub(super) fn sample(&mut self, paint: Instant, now: Instant) -> bool {
        if self.0.is_none_or(|seen| paint > seen) {
            self.0 = Some(now);
            return true;
        }
        self.0.is_some_and(|seen| now.saturating_duration_since(seen) < Duration::from_millis(200))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Monitor {
    Picture,
    Lyrics,
    Audio { layer: u16, column: Option<u16> },
}

// A failed decoder can still have a usable last texture. Report its
// actual Program row even if the operator has changed matrix pages.
fn interrupted_row(
    ws: &StudioWorkspace,
    live: Option<u16>,
    failed: impl Fn((u16, u16)) -> bool,
) -> Option<usize> {
    let route = ws.picture_route();
    if route.master <= 0. {
        return None;
    }
    STAGE_LAYERS.into_iter().enumerate().find_map(|(row, layer)| {
        let slot = ws.running_slot(layer)?;
        (live != Some(layer)
            && slot.media_path.is_some()
            && failed((layer, slot.column))
            && route.visible_if(ws, row, None, false))
        .then_some(row)
    })
}

// A layer focus change does not replace a cued picture. FX audition owns
// Preview until it is applied or dismissed, even with a manual pad selected.
fn monitor_for(ws: &StudioWorkspace) -> Monitor {
    let arena = &ws.arena;
    if arena.audition.draft.is_some() || arena.take_active {
        return Monitor::Picture;
    }
    if let Some((layer, col)) = arena.selected_clip {
        if let Some(slot) = ws.clip_matrix.slot(layer, col) {
            if slot.lyrics.is_some() {
                return Monitor::Lyrics;
            }
            if slot.audio_input.is_some()
                || (!slot.has_media
                    && slot.offline_path.is_none()
                    && ws.track_role(layer) == Some(TrackRole::Audio))
            {
                return Monitor::Audio {
                    layer,
                    column: Some(col),
                };
            }
        }
    } else if let Ok(layer) = u16::try_from(arena.selected_layer) {
        if ws.track_role(layer) == Some(TrackRole::Audio) {
            return Monitor::Audio {
                layer,
                column: ws.running_slot(layer).map(|s| s.column),
            };
        }
    }
    Monitor::Picture
}

impl VoidCastStudioView {
    pub(super) fn size_locked(&self) -> bool {
        self.workspace.mode != StudioMode::Authoring
            || self.has_outputs()
            || self.preflight.is_some()
            || self.show_guard.reviewing()
            || self.emergency_cut_latched
            || self.beginner_practice
            || self.workspace.arena.take_active
            || self.workspace.arena.freeze_hold
            || self.gpu.waiting_for_scene()
    }

    pub(super) fn choose_program_size(&mut self, size: [u32; 2]) -> bool {
        if self.size_locked() {
            self.flash(self.tr(crate::msg::outputs::STOP_OUTPUTS_RELEASE_FREEZE_WAIT_SCENE));
            return false;
        }
        if !crate::workspace::valid_program_size(size) {
            self.flash(self.tr(crate::msg::shared::USE_648192_PER_SIDE_UP_40962160));
            return false;
        }
        if delay_memory(size, self.prefs.output_delay_ms) > MAX_DELAY_BYTES {
            self.flash(self.tr(crate::msg::outputs::WOULD_EXCEED_512_MIB_QUEUE_REDUCE));
            return false;
        }
        let current = self.workspace.arena.program_size();
        let saved = self.prefs.program_size;
        if size == current && size == saved {
            return true;
        }
        if size != current && !self.gpu.prepare_program_size(size) {
            self.flash(self.tr(crate::msg::outputs::GPU_COULD_NOT_RENDER_SIZE_REDUCE));
            return false;
        }
        if !self.workspace.set_program_size(size) {
            self.gpu.discard_program_size(size);
            return false;
        }
        self.prefs.program_size = size;
        if !self.try_save_preferences() {
            // Nothing in this synchronous operation has yielded to a frame
            // tick. Revert the model before exposing either change.
            self.prefs.program_size = saved;
            self.workspace.set_program_size(current);
            self.gpu.discard_program_size(size);
            return false;
        }
        self.output_delay.clear();
        self.flash(format!(
            "{} · {}×{}",
            self.tr(crate::msg::shared::PROGRAM),
            size[0],
            size[1]
        ));
        true
    }

    pub(super) fn render_program_settings(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let current = self.workspace.arena.program_size();
        let locked = self.size_locked();
        let mut row = h_flex().w_full().gap(px(4.));
        for size in PROGRAM_SIZES {
            row = row.child(
                self.keycap(
                    format!("{id}-pgm-{}", size[1]),
                    format!("{}p", size[1]),
                    size == current,
                )
                .flex_1()
                .h(px(24.))
                .px(px(2.))
                .text_size(crate::theme::compact_px(11.))
                .when(locked || !self.gpu.supports_program_size(size), |btn| {
                    btn.opacity(0.55)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_program_size(size);
                    cx.notify();
                })),
            );
        }
        let delay = self.prefs.output_delay_ms;
        let title = format!(
            "{} · {}×{}",
            self.tr(crate::msg::shared::PROGRAM),
            current[0],
            current[1]
        );
        v_flex()
            .w_full()
            .gap(px(4.))
            .py(px(3.))
            .flex_shrink_0()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(self.heading(title).text_size(crate::theme::compact_px(11.)).truncate())
                    .when(delay > 0 && !locked, |row| {
                        row.child(
                            self.keycap(
                                format!("{id}-off-delay"),
                                format!(
                                    "{} {:.2}s",
                                    self.tr(crate::msg::outputs::DISABLE_DELAY),
                                    f32::from(delay) / 1000.
                                ),
                                false,
                            )
                            .text_size(crate::theme::compact_px(10.))
                            .h(px(18.))
                            .px(px(4.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.size_locked() {
                                    return;
                                }
                                let previous = this.prefs.output_delay_ms;
                                this.prefs.output_delay_ms = 0;
                                if this.try_save_preferences() {
                                    this.output_delay.set_delay(0);
                                } else {
                                    this.prefs.output_delay_ms = previous;
                                }
                                cx.notify();
                            })),
                        )
                    }),
            )
            .child(row)
            .child(
                self.keycap(
                    format!("{id}-program-settings"),
                    self.tr(crate::msg::outputs::CUSTOM_SIZE_OUTPUTS),
                    false,
                )
                .w_full()
                .h(px(25.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_output_settings(window, cx);
                })),
            )
    }

    fn same_program_layer(&self) -> bool {
        let a = &self.workspace.arena;
        !self.beginner_practice && !a.take_active && a.audition.draft.is_none()
            && a.selected_clip.is_some_and(|(l,c)| {
                self.workspace.running_slot(l).is_some_and(|s| s.column == c && !s.manual_only())
            })
    }

    pub(super) fn take_blocker(&self) -> Option<&'static str> {
        let a = &self.workspace.arena;
        if self.emergency_cut_latched {
            Some(self.tr(crate::msg::shared::EMERGENCY_CUT_RECEIPT))
        } else if self.hover_preview.showing() {
            Some(self.tr(crate::msg::outputs::MOVE_OFF_PAD_CHECK_PREVIEW_FIRST))
        } else if self.selecting() {
            Some(self.tr(crate::msg::shared::EXIT_RANGE_ESC_BEFORE_TAKING))
        } else if self.gpu.phrase_auditioning() {
            Some(self.tr(crate::msg::shared::END_PHRASE_PREVIEW_FIRST))
        } else if midi_mapping_active(&self.workspace, false) {
            Some(self.tr(crate::msg::shared::EXIT_MIDI_LEARN_FIRST))
        } else if a.take_active {
            Some(self.tr(crate::msg::shared::TAKING))
        } else if self.gpu.program_fault() {
            Some(self.tr(crate::msg::shared::WAIT_PROGRAM_RECOVER))
        } else if a.show_test_card {
            Some(self.tr(crate::msg::shared::TURN_OFF_TEST_CARD))
        } else if a.freeze_hold {
            Some(self.tr(crate::msg::shared::RELEASE_FREEZE_FIRST))
        } else if a.audition.draft.is_some() {
            Some(self.tr(crate::msg::shared::FINISH_FX_AUDITION))
        } else if self.gpu.waiting_for_scene() {
            Some(self.tr(crate::msg::shared::LOADING_SCENE))
        } else if monitor_for(&self.workspace) != Monitor::Picture {
            Some(self.tr(crate::msg::shared::MANUAL_PAD_TAP_DIRECTLY))
        } else if a.selected_clip.is_some_and(|(l, _)| self.waiting_spout_layer() == Some(l)) {
            Some(self.tr(crate::msg::shared::SPOUT_WAITING_STOP_RECEIVING_FIRST))
        } else if a.selected_clip.is_some_and(|(l, _)| self.gpu.live_stage_layer(&self.workspace) == Some(l)) {
            Some(self.tr(crate::msg::shared::RELEASE_LIVE_INPUT_LAYER))
        } else if self.workspace.take_would_blank(self.has_outputs(), self.picture_signals()) {
            Some(self.tr(crate::msg::shared::CHECK_CLIP_OPACITY_NO_VISIBLE_PICTURE))
        } else if a.selected_clip.is_none() {
            Some(self.tr(crate::msg::shared::PREVIEW_CLIP_FIRST))
        } else if self.same_program_layer() {
            Some(self.tr(crate::msg::shared::ALREADY_LAYER))
        } else if !self.gpu.ordinary_preview_matches(&self.workspace) {
            Some(self.tr(crate::msg::shared::PREVIEW_NOT_READY))
        } else {
            None
        }
    }

    fn take_button(&self, live: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let blocked = self.take_blocker().is_some();
        let taking = self.workspace.arena.take_active;
        let label = if self.launch.pending() {
            self.tr(crate::msg::outputs::CANCEL_BEAT).to_owned()
        } else if taking {
            let hint = if self.workspace.arena.take_returning {
                self.tr(crate::msg::outputs::BACK)
            } else if self.workspace.arena.freeze_hold {
                self.tr(crate::msg::outputs::HOLD)
            } else {
                self.tr(crate::msg::outputs::UNDO)
            };
            format!("{hint} {:.0}%", self.workspace.arena.take_mix * 100.)
        } else if self.same_program_layer() {
            self.tr(crate::msg::shared::LAYER).to_owned()
        } else if live {
            self.tr(crate::msg::outputs::TAKE).to_owned()
        } else {
            self.desk_copy().trigger_btn.to_owned()
        };
        // Only a ready TAKE gets a solid fill. A blocked key remains tappable
        // so the operator can still ask why a transition is unavailable.
        let (fill, ink, edge) = if self.launch.pending() {
            (p.arena_panel(), p.arena_amber_text(), p.arena_amber())
        } else if !blocked {
            (p.arena_amber(), p.arena_active_clip_text(), p.arena_amber())
        } else if taking {
            (p.arena_panel(), p.arena_amber_text(), p.arena_amber())
        } else {
            (p.arena_panel(), p.arena_muted(), p.arena_control())
        };
        // A different action must not inherit the hover text of the previous one.
        let button_id = if self.launch.pending() { "pvw-cancel" }
            else if taking { "pvw-reverse" }
            else if blocked { "pvw-unavailable" } else { "pvw-take-btn" };
        let button = flat_btn(button_id, label, fill, ink, edge)
            .relative().children(self.guide_pin(Spot::Take))
            .h(px(if live { TOUCH } else { 20. }))
            .rounded(px(if live { 8. } else { 4. }))
            .hover(move |style| {
                style.border_color(to_gpui_rgb(if blocked {
                    p.arena_control_hover()
                } else {
                    p.arena_amber_text()
                }))
            })
            .when(live, |el| {
                el.w_full().text_size(px(14.)).font_weight(FontWeight::BOLD)
            })
            ;
        self.take_actions(button, cx)
    }

    fn lyric_hint(&self, cue: bool) -> &'static str {
        let Some((layer, col)) = self.workspace.arena.selected_clip else {
            return self.tr(crate::msg::outputs::MANUAL_LYRICS);
        };
        if midi_mapping_active(&self.workspace, false) {
            return self.tr(crate::msg::outputs::MIDI_LEARN);
        }
        if !self.workspace.can_trigger_clip(layer, col)
            || self.gpu.live_input_layer() == Some(layer)
        {
            return self.tr(crate::msg::outputs::CHECK_LAYER);
        }
        if cue {
            return self.tr(crate::msg::outputs::USE_DIRECT_MODE);
        }
        let visual = self
            .workspace
            .clip_matrix
            .slot(layer, col)
            .and_then(|s| s.lyrics.as_ref());
        match visual.and_then(|v| v.visible_line.map(|i| (i, v.document.lines.len()))) {
            None => self.tr(crate::msg::outputs::TAP_PAD_SHOW),
            Some((i, n)) if i.saturating_add(1) >= n => self.tr(crate::msg::outputs::TAP_PAD_FINISH),
            Some(_) => self.tr(crate::msg::outputs::TAP_NEXT_LINE),
        }
    }

    // A selected input is not necessarily the source driving the single
    // analysis bus. Reading this panel must never start or poll a device.
    fn audio_monitor(&self, layer: u16, column: Option<u16>, live: bool) -> (&'static str, Div) {
        let p = self.theme.palette;
        let ws = &self.workspace;
        let slot = column.and_then(|col| ws.clip_matrix.slot(layer, col));
        let pad = slot.and_then(|slot| slot.audio_input.as_ref());
        let source = pad.and_then(|pad| pad.source.as_ref());
        let routed = ws
            .routed_audio_input()
            .is_some_and(|(l, c, _)| l == layer && Some(c) == column);
        #[cfg(any(windows, target_os = "macos"))]
        let (connected, warm, signal) = {
            let host = &self.network_panel.audio;
            let matched = source
                .zip(host.source())
                .is_some_and(|(a, b)| a.same_endpoint(b));
            (
                matched,
                matched && host.warm(),
                matched && host.features().is_some(),
            )
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let (connected, warm, signal) = (false, false, false);

        let no_playback = self.tr(crate::msg::outputs::ANALYSIS_ONLY_NO_PLAYBACK);
        let (status, note) = if ws.track_role(layer) != Some(TrackRole::Audio) {
            (
                self.tr(crate::msg::outputs::PARKED),
                self.tr(crate::msg::outputs::SWITCH_LAYER_AUDIO),
            )
        } else if !cfg!(any(windows, target_os = "macos")) {
            (
                "Windows",
                self.tr(crate::msg::outputs::BIND_WINDOWS),
            )
        } else if source.is_none() {
            (
                if pad.is_some() {
                    self.tr(crate::msg::outputs::UNBOUND)
                } else {
                    self.tr(crate::msg::outputs::EMPTY)
                },
                no_playback,
            )
        } else if ws.arena.layer_strips[usize::from(layer)].bypassed {
            (
                self.tr(crate::msg::outputs::BYPASSED),
                self.tr(crate::msg::outputs::LAYER_NOT_DRIVING_FX),
            )
        } else if warm {
            (
                if signal {
                    self.tr(crate::msg::shared::WARM)
                } else {
                    self.tr(crate::msg::outputs::WARMING)
                },
                self.tr(crate::msg::outputs::CONNECTED_FX_IDLE),
            )
        } else if routed && signal {
            (self.tr(crate::msg::outputs::ANALYZING), no_playback)
        } else if routed {
            (self.tr(crate::msg::outputs::WAITING), no_playback)
        } else if connected {
            (
                self.tr(crate::msg::outputs::IDLE),
                self.tr(crate::msg::outputs::INPUT_USE_ELSEWHERE),
            )
        } else if midi_mapping_active(ws, false) {
            (
                self.tr(crate::msg::outputs::IDLE),
                self.tr(crate::msg::outputs::MIDI_LEARN_MAPPING_ONLY),
            )
        } else if self.pad_preview_only() {
            (
                self.tr(crate::msg::outputs::IDLE),
                self.tr(crate::msg::outputs::USE_DIRECT_THEN_TAP_PAD),
            )
        } else {
            (
                self.tr(crate::msg::outputs::IDLE),
                self.tr(crate::msg::outputs::TAP_PAD_ANALYZE_NO_PLAYBACK),
            )
        };
        let title = match source {
            Some(s) if s.backend == crate::preferences::AudioInputBackend::Asio => {
                let left = 1 + u32::from(s.channel_pair) * 2;
                format!("ASIO {left}/{} · {}", left + 1, s.display_name())
            }
            Some(s) => s.display_name().to_owned(),
            None if ws.track_role(layer) != Some(TrackRole::Audio) => {
                self.tr(crate::msg::shared::AUDIO_PAD).to_owned()
            }
            None if live => self
                .tr(crate::msg::outputs::RETURN_STUDIO_SOURCES)
                .to_owned(),
            None => self
                .tr(crate::msg::outputs::BIND_INPUT_SOURCES)
                .to_owned(),
        };
        let body = h_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .items_center()
            .px(px(8.))
            .gap(px(5.))
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_well()));
        #[cfg(any(windows, target_os = "macos"))]
        let body = body.when(routed && signal && !warm, |row| {
            row.child(self.audio_pulse_indicator())
        });
        let body = body.child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    self.heading(title)
                        .truncate()
                        .text_size(px(if live { 13. } else { 11. }))
                        .line_height(px(if live { 18. } else { 15. })),
                )
                .child(
                    self.body_text(note)
                        .truncate()
                        .text_size(px(if live { 11. } else { 10. }))
                        .line_height(px(if live { 16. } else { 14. })),
                ),
        );
        (status, body)
    }

    fn render_live_transition(&self, monitor: Monitor, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let cue = self.pad_preview_only();
        let seconds = self.workspace.arena.take_seconds();
        let status = if self.launch.pending() {
            self.tr(crate::msg::outputs::NEXT_BEAT_MONITORS).to_owned()
        } else { match self.take_blocker() {
            Some(reason) => reason.to_owned(),
            None if seconds == 0. => self.tr(crate::msg::outputs::CUT).to_owned(),
            None => format!(
                "{}  ·  {:.2} {}",
                self.tr(crate::msg::outputs::DISSOLVE),
                seconds,
                self.tr(crate::msg::outputs::S)
            ),
        }};
        let manual = match monitor {
            Monitor::Picture => None,
            _ if self.emergency_cut_latched => Some((
                self.tr(crate::msg::shared::EMERGENCY_CUT),
                self.tr(crate::msg::shared::LOCKED),
            )),
            Monitor::Lyrics => Some((self.tr(crate::msg::outputs::MANUAL_LYRICS), self.lyric_hint(cue))),
            Monitor::Audio { .. } => Some((
                self.tr(crate::msg::outputs::AUDIO_ANALYSIS),
                self.tr(crate::msg::outputs::NO_PLAYBACK),
            )),
        };
        let mode = if cue {
            self.tr(crate::msg::outputs::PADS_PREVIEW)
        } else {
            self.tr(crate::msg::outputs::PADS_DIRECT)
        };
        let mode_ink = if cue {
            p.arena_amber_text()
        } else {
            p.arena_text()
        };
        let toggle = flat_btn(
            "live-cue-mode",
            mode,
            p.arena_control(),
            mode_ink,
            if cue {
                p.arena_amber()
            } else {
                p.arena_control()
            },
        )
        .h(px(TOUCH))
        .px(px(10.))
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .w_full()
        .hover(move |style| style.border_color(to_gpui_rgb(p.arena_amber_text())))
        .stage_control(press::Hit::Policy, cx, move |this, ev: &gpui::ClickEvent, window, cx| {
            if ev.click_count() == 1 {
                this.toggle_pad_mode(cue, window, cx);
            }
        });
        let panel = v_flex()
            .h_full()
            .w(px(if self.window_size.0 < 1150. {
                144.
            } else {
                184.
            }))
            .px(px(10.))
            .gap(px(4.))
            .items_center()
            .justify_center()
            .bg(to_gpui_rgb(p.arena_well()))
            .flex_shrink_0()
            .child(toggle);
        if let Some((title, note)) = manual {
            // Keep the mode switch stationary and the full instruction visible
            // on the 104px-high locked monitor strip at 960×600.
            panel.child(
                v_flex()
                    .w_full()
                    .h(px(TOUCH))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .child(
                        self.heading(title)
                            .text_size(px(12.))
                            .text_color(to_gpui_rgb(if self.emergency_cut_latched {
                                p.arena_red_text()
                            } else {
                                p.arena_teal_bright()
                            })),
                    )
                    .child(self.body_text(note).text_size(crate::theme::compact_px(11.)).truncate()),
            )
        } else {
            panel
                .when(self.window_size.1 >= 668., |panel| {
                    let ink = if self.emergency_cut_latched {
                        p.arena_red_text()
                    } else if self.workspace.arena.freeze_hold || self.workspace.arena.take_active {
                        p.arena_amber_text()
                    } else {
                        p.arena_muted()
                    };
                    panel.child(
                        self.body_text(status)
                            .text_size(crate::theme::compact_px(11.))
                            .text_color(to_gpui_rgb(ink))
                            .truncate(),
                    )
                })
                .child(self.take_button(true, cx))
        }
    }

    pub(super) fn render_col1_monitors(&self, monitor_width: f32, cx: &mut Context<Self>) -> Div {
        self.hover_preview.note_monitor();
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let stage_open = self.stage_output.is_open();
        let live = self.workspace.mode == StudioMode::OnAir;
        // Use the actual space offered by this dock, not an estimate from a
        // different layout (e.g. a properties overlay). Keep both pictures
        // visible at minimum laptop height.
        let board = self.board_open();
        let horizontal = board || live || (!self.focused_editor() && !self.editing_phrases() && monitor_width >= 436.);
        let narrow = !live && monitor_width < if horizontal { 680. } else { 340. };
        let level = if arena.blackout || self.gpu.program_black() {
            0.
        } else {
            arena.master_opacity.clamp(0., 1.)
        };
        let (pgm_state, signal) = if arena.blackout {
            (s.blackout_active, p.arena_red())
        } else if arena.freeze_hold && self.gpu.program_black() {
            (self.tr(crate::msg::outputs::FROZEN_BLACK), p.arena_red())
        } else if self.gpu.program_fault() && self.gpu.program_black() {
            (self.tr(crate::msg::outputs::RENDER_FAULT_BLACK), p.arena_red())
        } else if self.gpu.program_fault() && arena.freeze_hold {
            (self.tr(crate::msg::outputs::FAULT_FROZEN), p.arena_amber())
        } else if self.gpu.program_fault() {
            (self.tr(crate::msg::outputs::FAULT_HOLDING), p.arena_amber())
        } else if self.gpu.program_black() {
            (self.tr(crate::msg::outputs::BLACK), p.arena_red())
        } else if arena.freeze_hold {
            (self.tr(crate::msg::outputs::FROZEN), p.arena_amber())
        } else if arena.master_opacity <= 0. {
            (self.tr(crate::msg::outputs::MASTER_AT_ZERO), p.arena_amber())
        } else if self.gpu.holding_for_media_failure() {
            (
                self.tr(crate::msg::outputs::MEDIA_ERROR_HOLDING),
                p.arena_amber(),
            )
        } else if self.gpu.waiting_for_scene() {
            (
                self.tr(crate::msg::outputs::HOLDING_MEDIA),
                p.arena_amber(),
            )
        } else if arena.show_test_card {
            (self.tr(crate::msg::outputs::TEST_CARD), p.arena_amber())
        } else if let Some(row) = interrupted_row(
            &self.workspace,
            self.gpu.live_stage_layer(&self.workspace),
            |key| self.gpu.media_error(key).is_some(),
        ) {
            let (zh, en) = [
                crate::msg::outputs::L1_MEDIA_ERROR,
                crate::msg::outputs::L2_MEDIA_ERROR,
                crate::msg::outputs::L3_MEDIA_ERROR,
                crate::msg::outputs::L4_MEDIA_ERROR,
            ][row];
            (self.t(zh, en), p.arena_amber())
        } else if arena.global_bypass {
            (self.tr(crate::msg::outputs::FX_BYPASS), p.arena_amber())
        } else {
            ("", p.arena_teal_bright())
        };
        // Fills are for the image edge and level meter, not small text.
        let program_ink = if arena.blackout || self.gpu.program_black() {
            p.arena_red_text()
        } else if pgm_state.is_empty() {
            p.arena_teal_bright()
        } else {
            p.arena_amber_text()
        };
        let mut pgm_tools =
            h_flex()
                .items_center()
                .gap(px(5.))
                .when(!pgm_state.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_color(to_gpui_rgb(program_ink))
                            .text_size(crate::theme::compact_px(11.))
                            .font_weight(FontWeight::BOLD)
                            .child(pgm_state),
                    )
                });
        if self.stage_disconnected && !stage_open {
            pgm_tools = pgm_tools.child(
                self.keycap("ack-stage-disconnect", self.tr(crate::msg::outputs::STAGE_LOST), false)
                    .text_color(to_gpui_rgb(p.arena_red_text()))
                    .text_size(crate::theme::compact_px(11.))
                    .h(px(20.))
                    .px(px(5.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stage_disconnected = false;
                        cx.notify();
                    })),
            );
        }
        if pgm_state.is_empty() && !self.stage_disconnected {
            if let Some(entry) = self.reprise_button(cx) {
                pgm_tools = pgm_tools.child(entry);
            }
        }
        if !live && !self.beginner_practice {
            pgm_tools = pgm_tools.child(
                div()
                    .id("mon-open-stage-win")
                    .px(px(5.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .bg(to_gpui_rgb(if stage_open {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    }))
                    .border_1()
                    .border_color(to_gpui_rgb(if stage_open {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    }))
                    .hover(move |style| style.border_color(to_gpui_rgb(p.arena_teal_bright())))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_output_settings(window, cx);
                    }))
                    .child(icon_svg(
                        "icons/monitor.svg",
                        px(12.),
                        if stage_open {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                    )),
            );
        }
        if stage_open && self.can_pin_stage() {
            pgm_tools = pgm_tools.child(self.stage_pin_button("mon-stage-topmost", true, cx));
        }
        let header = |cx: &mut Context<Self>,
                      program: bool,
                      name: &str,
                      detail: String,
                      label: Color,
                      tools: Option<AnyElement>| {
            let tip = self.tr(crate::msg::outputs::SET_PROGRAM_SIZE_OUTPUTS);
            h_flex()
                .w_full()
                .h(px(if live { 28. } else { 26. }))
                .flex_shrink_0()
                .bg(to_gpui_rgb(p.arena_panel()))
                .gap(px(if narrow { 4. } else { 7. }))
                .px(px(if narrow { 5. } else { 7. }))
                .items_center()
                .child(
                    div()
                        .w(px(3.))
                        .h(px(12.))
                        .rounded(px(1.5))
                        .flex_shrink_0()
                        .bg(to_gpui_rgb(label)),
                )
                .child(self.monitor_title(program, name, label, cx))
                .child(
                    div()
                        .id(if program { "program-format" } else { "preview-format" })
                        .when(program && !live && !self.beginner_practice, |item| {
                            item.cursor_pointer()
                                .hover(move |h| h.text_color(to_gpui_rgb(p.arena_teal_bright())))
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_output_settings(window, cx);
                                }))
                        })
                        .font_family(crate::theme::mono_family())
                        .text_size(px(11.))
                        .when(!program && !detail.is_empty() && self.surface_hints(), |item| {
                            let note = detail.clone();
                            item.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(note.clone()).build(w, cx))
                        })
                        .flex_1()
                        .min_w_0()
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .truncate()
                        .child(detail),
                )
                .when_some(tools, |bar, tools| bar.child(tools))
        };
        let viewport = || {
            div()
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .bg(to_gpui_rgb(Color::hex(0x050505)))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
        };
        let pgm = v_flex()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .child(header(
                cx,
                true,
                if narrow { self.tr(crate::msg::shared::PROGRAM_SURFACE) } else { s.output_monitor },
                if narrow && !pgm_state.is_empty() { String::new() } else { format!(
                    "{}×{}  ·  {:.0}%",
                    arena.program_size()[0],
                    arena.program_size()[1],
                    level * 100.
                ) },
                program_ink,
                Some(pgm_tools.into_any_element()),
            ))
            .child(self.monitor_body(
                viewport()
                    // Do not put the preceding picture behind the blackout badge
                    // while waiting for the independent output clock.
                    .when_some(self.gpu.program_image.clone().filter(|_| !arena.blackout), |el, frame| {
                        self.monitor_image(el, frame, true)
                    })
                    .when(arena.blackout, |el| {
                        el.child(
                            div()
                                .absolute()
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(3.))
                                .bg(to_gpui_rgb(p.arena_red()))
                                .text_color(to_gpui_rgb(p.destructive_foreground))
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .child(s.blackout_active),
                        )
                    }),
                true,
                cx,
            ))
            .child(
                div()
                    .w_full()
                    .h(px(3.))
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(level))
                            .bg(to_gpui_rgb(signal)),
                    ),
            );
        let monitor = monitor_for(&self.workspace);
        let badge = |label: &'static str, color: Color| {
            div()
                .flex_shrink_0()
                .text_size(px(if live { 11. } else { 10. }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(color))
                .child(label)
                .into_any_element()
        };
        let preview = v_flex().min_w_0().min_h_0().flex_1();
        let preview = if board {
            self.render_column_board(cx)
        } else if self.gpu.phrase_auditioning() {
            // This is not the previously selected clip. The private FX
            // monitor has no TAKE button or path into the live preview bus.
            preview
                .child(header(
                    cx,
                    false,
                    self.rehearsal_title(),
                    String::new(),
                    p.arena_amber_text(),
                    Some(badge(self.tr(crate::msg::shared::PREVIEW_ONLY), p.arena_amber_text())),
                ))
                .child(
                    viewport()
                        .when_some(self.gpu.preview_image.clone(), |el, frame| {
                            self.monitor_image(el, frame, false)
                        })
                        .when(self.gpu.preview_image.is_none(), |el| {
                            el.child(self.body_text(self.tr(crate::msg::outputs::PREPARING_PREVIEW)))
                        }),
                )
        } else if self.editing_phrases() {
            preview.child(header(
                cx,
                false,
                self.rehearsal_title(),
                String::new(),
                p.arena_amber_text(),
                Some(badge(self.tr(crate::msg::shared::PREVIEW_ONLY), p.arena_amber_text())),
            )).child(self.phrase_standby(cx))
        } else if let Some(card) = self.hover_card() {
            card
        } else if let Monitor::Audio { layer, column } = monitor {
            // Never fall through to a stale GPU frame from the previous pad.
            let (status, body) = self.audio_monitor(layer, column, live);
            let detail = track_index_for_layer(usize::from(layer))
                .map(|i| {
                    match column {
                        Some(c) => status::address(self.workspace.deck_start(), layer, c),
                        None => format!("L{}", i + 1),
                    }
                })
                .unwrap_or_default();
            preview
                .child(header(
                    cx,
                    false,
                    self.tr(crate::msg::outputs::AUDIO_ANALYSIS),
                    detail,
                    p.arena_teal_bright(),
                    Some(badge(status, p.arena_amber_text())),
                ))
                .child(self.monitor_body(body, false, cx))
        } else {
            let issue = status::obstacle(
                &self.workspace,
                self.gpu.live_stage_layer(&self.workspace),
                self.gpu.program_fault(),
            );
            let hidden = issue.is_none() && status::hidden_layer(&self.workspace);
            let selected = if arena.audition.draft.is_some() {
                if arena.audition.compare {
                    self.tr(crate::msg::outputs::LIVE_COMPARISON)
                } else if arena.audition.next_beat {
                    self.tr(crate::msg::outputs::FX_NEXT_BEAT)
                } else if arena.global_bypass {
                    self.tr(crate::msg::outputs::FX_BYPASSED)
                } else {
                    self.tr(crate::msg::outputs::MASTER_FX)
                }.to_owned()
            } else {
                arena.selected_clip.and_then(|(l, c)| {
                    let slot = self.workspace.clip_matrix.slot(l, c)?;
                    let deck = self.workspace.deck_start();
                    let pos = status::address(deck, l, c);
                    let note = if let Some((layer, next)) = self.workspace.waiting_preview() {
                        let next = status::address(deck, layer, next);
                        if narrow { format!("→{next}") }
                        else { format!("  ·  {} {next}", self.tr(crate::msg::outputs::PREVIEW_NEXT_MONITORS)) }
                    } else if self.launch.pending() {
                        format!("  ·  {}", self.tr(crate::msg::outputs::NEXT_BEAT_MONITORS))
                    } else if issue.is_none() && arena.master_opacity <= 0. {
                        format!("  ·  {}", self.tr(crate::msg::outputs::MASTER_AT_ZERO))
                    } else if hidden {
                        format!("  ·  {}", self.tr(crate::msg::shared::LAYER_HIDDEN))
                    } else { String::new() };
                    Some(if narrow {
                        format!("{pos}{note}")
                    } else {
                        let name = placement::pad_title(slot, self.locale);
                        format!("{pos}{note}   {name}")
                    })
                }).unwrap_or_default()
            };
            let lyrics = monitor == Monitor::Lyrics;
            let frame_matches = if arena.audition.draft.is_some() {
                self.gpu.fx_preview_matches(&self.workspace)
            } else if lyrics {
                self.gpu.lyric_preview_matches(&self.workspace)
            } else {
                self.gpu.monitor_preview_matches(&self.workspace)
            };
            let frame = self.gpu.preview_image.as_ref().filter(|_| frame_matches);
            let manual = || badge(
                self.tr(crate::msg::outputs::MANUAL_LYRICS),
                p.arena_teal_bright(),
            );
            let tools = if live {
                lyrics.then(manual)
            } else if midi_mapping_active(&self.workspace, false) {
                Some(badge(self.tr(crate::msg::outputs::MIDI_LEARN), p.arena_amber_text()))
            } else if arena.audition.draft.is_some() {
                Some(self.preview_fx_buttons(cx).into_any_element())
            } else {
                let closable = arena.selected_clip.is_some() && !arena.take_active
                    && arena.audition.draft.is_none();
                Some(h_flex().gap(px(5.)).items_center()
                    .when(closable, |row| row.child(
                        self.keycap("close-clip-preview", if narrow { "" } else { self.tr(crate::msg::outputs::CLEAR_PREVIEW) }, false)
                            .h(px(21.)).flex_shrink_0().text_size(crate::theme::compact_px(11.))
                            .when(narrow, |key| {
                                let tip = self.tr(crate::msg::outputs::CLEAR_PREVIEW_KEEP_PROGRAM);
                                key.w(px(22.)).px(px(0.))
                                    .child(icon_svg("icons/x.svg", px(14.), p.arena_muted()))
                                    .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w,cx))
                            })
                            .stage_control(press::Hit::ClosePreview, cx, |this, _, _, cx| {
                                this.launch.clear();
                                this.workspace.close_clip_preview();
                                cx.notify();
                            })
                    ))
                    .child(if lyrics {
                        manual()
                    } else {
                        self.take_button(false, cx).into_any_element()
                    })
                    .into_any_element())
            };
            preview
                .child(header(
                    cx,
                    false,
                    if narrow && arena.audition.draft.is_some() {
                        self.tr(crate::msg::shared::FX)
                    } else if narrow {
                        self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW)
                    } else {
                        s.preview_monitor
                    },
                    if narrow && arena.audition.draft.is_some() { String::new() } else { selected },
                    p.arena_amber_text(),
                    tools,
                ))
                .child(self.monitor_body(
                    viewport()
                        .when_some(frame.cloned(), |el, frame| {
                            self.monitor_image(el, frame, false)
                        })
                        .when(frame.is_none(), |el| {
                            let empty = !live
                                && issue.is_none()
                                && !lyrics
                                && arena.selected_clip.is_none()
                                && arena.audition.draft.is_none();
                            let retry = self.retry_preview_key().filter(|_| !lyrics && issue.is_none());
                            let note = if self.emergency_cut_latched {
                                self.tr(crate::msg::outputs::EMERGENCY_CUT_LOCKED)
                            } else if let Some(reason) = issue {
                                reason.label(self)
                            } else if lyrics {
                                self.lyric_hint(self.pad_preview_only())
                            } else if arena.take_active {
                                self.tr(crate::msg::outputs::DISSOLVING)
                            } else if arena.audition.draft.is_some() {
                                self.tr(crate::msg::shared::PREVIEW_NOT_READY)
                            } else if retry.is_some() {
                                self.preview_failure_label()
                            } else if arena
                                .selected_clip
                                .is_some_and(|key| self.gpu.media_error(key).is_some())
                            {
                                self.tr(crate::msg::outputs::CHECK_SOURCE_FILE)
                            } else if hidden {
                                self.tr(crate::msg::outputs::CHECK_FADERS_BYPASS_SOLO)
                            } else if arena.selected_clip.is_some() {
                                self.tr(crate::msg::outputs::LOADING_PREVIEW)
                            } else if arena.take_target.is_none()
                                && midi_mapping_active(&self.workspace, self.preflight.is_some())
                            {
                                return el.bg(to_gpui_rgb(p.arena_well())).child(self.midi_coach());
                            } else if !live {
                                self.tr(crate::msg::outputs::CLICK_CLIP_NAME_PREVIEW)
                            } else if self.pad_preview_only() {
                                self.tr(crate::msg::outputs::TAP_CLIP_PAD_PREVIEW)
                            } else {
                                self.tr(crate::msg::outputs::SWITCH_PREVIEW_THEN_TAP_PAD)
                            };
                            let missing = empty && self.offer_page_posters();
                            el.bg(to_gpui_rgb(p.arena_well())).child(
                                v_flex()
                                    .items_center()
                                    .gap(px(if retry.is_some() { 3. } else { 9. }))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(icon_svg(
                                                "icons/eye.svg",
                                                px(14.),
                                                p.arena_amber_text(),
                                            ))
                                            .child(
                                                self.body_text(note)
                                                    .text_size(crate::theme::compact_px(11.))
                                                    .text_color(to_gpui_rgb(p.arena_muted())),
                                            ),
                                    )
                                    .when_some(retry, |col, key| {
                                        col.child(
                                            self.keycap("retry-selected-preview", self.tr(crate::msg::outputs::RETRY_PREVIEW), false)
                                                .h(px(24.))
                                                .checked_press(key, cx, |v, expected, window, cx| {
                                                    if v.retry_preview_key() == Some(*expected) {
                                                        v.launch.clear();
                                                        v.focus_handle.focus(window);
                                                        v.gpu.clear_slot_media(expected.1, expected.2);
                                                        cx.notify();
                                                    }
                                                }),
                                        )
                                    })
                                    .when(missing, |col| {
                                        col.child(
                                            self.keycap(
                                                "fill-page-posters",
                                                self.tr(crate::msg::shared::FILL_MISSING_THUMBNAILS),
                                                false,
                                            )
                                            .h(px(26.))
                                            .on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.page_posters(false, window, cx);
                                                }),
                                            ),
                                        )
                                    }),
                            )
                        }),
                    false,
                    cx,
                ))
                .when(!lyrics && arena.audition.draft.is_none(), |preview| {
                    preview.child(
                        div()
                            .w_full()
                            .h(px(3.))
                            .flex_shrink_0()
                            .bg(to_gpui_rgb(p.arena_well()))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(
                                        if arena.take_active {
                                            arena.take_mix
                                        } else if frame.is_none() {
                                            0.
                                        } else {
                                            arena.clip_playhead
                                        }
                                        .clamp(0., 1.),
                                    ))
                                    .bg(to_gpui_rgb(p.arena_amber())),
                            ),
                    )
                })
        };
        if self.expanded_monitor() {
            return self.focused_pair(pgm, preview, cx);
        }
        let pair = if horizontal { h_flex() } else { v_flex() };
        pair.size_full()
            .relative()
            .when(self.coach.active, |row|row.child(self.coach.screens(horizontal)))
            .overflow_hidden()
            .gap(px(2.))
            .bg(to_gpui_rgb(p.arena_seam()))
            .child(pgm.when(horizontal, |col| col.h_full())
                .when(board, |col| col.flex_none().flex_basis(gpui::relative(0.32)))
                .overflow_hidden())
            .when(live && !board, |row| {
                row.child(self.render_live_transition(monitor, cx))
            })
            .child(
                preview
                    .when(horizontal, |col| col.h_full())
                    .overflow_hidden(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::AudioPad;

    #[test]
    fn timer_rounding_never_accumulates_or_replays_a_stalled_frame() {
        let start = Instant::now();
        let mut clock = FrameCadence::new(start);
        let mut now = start;
        let jitter = Duration::from_millis(1);
        for frame in 1..=3_600 {
            // Alternating readback times from a light desk and a UHD desk.
            let work = Duration::from_millis(if frame % 2 == 0 { 14 } else { 4 });
            let work_end = now + work;
            let slept = clock.wait(work_end);
            assert!(slept >= Duration::from_millis(1));
            now = work_end + slept + jitter;
            clock.woke(now);
            assert_eq!(now.duration_since(start), FrameCadence::STEP * frame + jitter);
        }
        let resume = now + Duration::from_secs(8);
        assert_eq!(clock.wait(resume), jitter);
        clock.woke(resume);
        assert_eq!(clock.wait(resume), FrameCadence::STEP);
        // Missing by five milliseconds also re-anchors instead of cramming
        // another full draw into a shortened 11 ms slot.
        let late = resume + FrameCadence::STEP + Duration::from_millis(5);
        clock.woke(late);
        assert_eq!(clock.wait(late), FrameCadence::STEP);
    }

    #[test]
    fn a_slow_paint_never_starves_preview_and_a_minimized_desk_goes_idle() {
        let mut demand = DeskDemand::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        assert!(demand.sample(at(0), at(15)));
        assert!(demand.sample(at(20), at(465)));
        assert!(demand.sample(at(20), at(492)));
        assert!(demand.sample(at(500), at(901)));
        assert!(!demand.sample(at(500), at(1101)));
        assert!(!demand.sample(at(500), at(30_000)));
        assert!(demand.sample(at(30_020), at(30_550)));
    }

    #[test]
    fn media_warning_follows_only_the_routed_program_row() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(
            3, 18, "fixture.mp4".into(), "Test".into(), "video".into(), (80, 48),
        ).unwrap();
        let failed = |key| key == (3, 18);
        ws.select_clip_for_preview(3, 18).unwrap();
        assert_eq!(interrupted_row(&ws, None, failed), None);
        ws.trigger_clip_live(3, 18).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        assert_eq!(interrupted_row(&ws, None, failed), Some(2));
        assert_eq!(interrupted_row(&ws, Some(3), failed), None);
        assert_eq!(interrupted_row(&ws, Some(0), failed), Some(2));
        assert_eq!(interrupted_row(&ws, None, |_| false), None);
        ws.arena.layer_strips[3].bypassed = true;
        assert_eq!(interrupted_row(&ws, None, failed), None);
        ws.arena.layer_strips[3].bypassed = false;
        ws.eject_arena_layer(3);
        assert_eq!(interrupted_row(&ws, None, failed), None);
    }

    fn audio_workspace() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.eject_arena_layer(3);
        ws.set_track_role(3, TrackRole::Audio).unwrap();
        ws
    }

    #[test]
    fn empty_audio_lane_and_unbound_show_pad_never_offer_take() {
        let mut ws = audio_workspace();
        ws.arena.selected_layer = 3;
        ws.arena.selected_clip = None;
        assert_eq!(
            monitor_for(&ws),
            Monitor::Audio {
                layer: 3,
                column: None
            }
        );
        ws.select_clip_for_preview(3, 9).unwrap();
        let audio = Monitor::Audio {
            layer: 3,
            column: Some(9),
        };
        assert_eq!(monitor_for(&ws), audio);
        let slot = ws.clip_matrix.slot_mut(3, 9).unwrap();
        slot.audio_input = Some(AudioPad::default());
        slot.has_media = true;
        assert_eq!(monitor_for(&ws), audio);
        ws.mode = StudioMode::OnAir;
        assert_eq!(monitor_for(&ws), audio);
        assert!(ws.active_audio_input().is_none());
        assert!(!ws.arena.take_active);
    }

    #[test]
    fn inspecting_a_bound_audio_source_never_opens_or_retriggers_the_pad() {
        use crate::preferences::{AudioInputBackend, AudioInputSource};
        let mut ws = audio_workspace();
        let input = AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            host: String::new(),
            device: "Mixer".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        };
        ws.assign_slot_audio(3, 9, input).unwrap();
        let audio = Monitor::Audio {
            layer: 3,
            column: Some(9),
        };
        assert_eq!(monitor_for(&ws), audio);
        assert!(ws.active_audio_input().is_none());
        ws.trigger_clip_live(3, 9).unwrap();
        ws.arena.selected_clip = None;
        assert_eq!(monitor_for(&ws), audio);
        assert!(ws.routed_audio_input().is_some());
        ws.arena.layer_strips[3].bypassed = true;
        assert_eq!(monitor_for(&ws), audio);
        assert!(ws.routed_audio_input().is_none());
        assert!(ws.active_audio_input().is_some());
    }

    #[test]
    fn layer_focus_preserves_picture_and_fx_audition_precedes_manual_pads() {
        let mut ws = audio_workspace();
        ws.select_clip_for_preview(0, 0).unwrap();
        ws.arena.selected_layer = 3;
        assert_eq!(monitor_for(&ws), Monitor::Picture);
        ws.select_clip_for_preview(3, 9).unwrap();
        ws.arena.audition.draft = Some(Vec::new());
        assert_eq!(monitor_for(&ws), Monitor::Picture);
        ws.arena.audition.draft = None;
        ws.clip_matrix.slot_mut(3, 9).unwrap().offline_path = Some("missing.mov".into());
        assert_eq!(monitor_for(&ws), Monitor::Picture);
        ws.set_track_role(1, TrackRole::Overlay).unwrap();
        let doc = crate::lyrics::parse_lrc("[00:01]A").unwrap();
        ws.assign_slot_lyrics(1, 9, crate::lyrics::LyricVisual::new(doc), "Words")
            .unwrap();
        assert_eq!(monitor_for(&ws), Monitor::Lyrics);
        ws.arena.audition.draft = Some(Vec::new());
        assert_eq!(monitor_for(&ws), Monitor::Picture);
    }
}
