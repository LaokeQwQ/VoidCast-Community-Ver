//! Operator monitor transport. A beat reservation contains no path, timer
//! callback, frame or pointer into the workspace. It is consumed by the
//! *existing* deck clock and invalidated on every change of destination.
use super::*;
use crate::gpui_app::metronome::DeskBeat;
use std::time::{Duration, Instant};

type Pad = (u16, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    project: u64,
    pad: Pad,
    epoch: u64,
    generation: u64,
    mode: StudioMode,
    serial: u64,
    program: press::ProgramGuard,
    surface: on_air::Sessions,
    blackout: bool,
    duration: u32,
}

impl Key {
    fn capture(ws: &StudioWorkspace, surface: on_air::Sessions, live: Option<u16>) -> Option<Self> {
        let a = &ws.arena;
        let pad = a.selected_clip?;
        let clip = ws.clip_matrix.slot(pad.0, pad.1)?;
        Some(Self {
            project: a.project_generation,
            pad,
            epoch: clip.transport.media_epoch,
            generation: clip.transport.generation,
            mode: ws.mode,
            serial: ws.take_serial(),
            program: press::ProgramGuard::capture(ws, live),
            surface,
            blackout: a.blackout,
            duration: a.take_seconds().to_bits(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Play {
    Normal,
    Cut,
    BeatFade,
    Next,
    NextCut,
    NextFade,
    Reverse,
    Cancel,
}

impl Play {
    fn label(self, en: bool) -> &'static str {
        let (zh, english) = match self {
            Self::Normal => crate::msg::outputs::TAKE_LAYER_TIMING,
            Self::Cut => crate::msg::outputs::CUT_NOW,
            Self::BeatFade => crate::msg::outputs::DISSOLVE_ONE_BEAT,
            Self::Next => crate::msg::outputs::TAKE_NEXT_BEAT,
            Self::NextCut => crate::msg::outputs::CUT_NEXT_BEAT,
            Self::NextFade => crate::msg::outputs::DISSOLVE_FROM_NEXT_BEAT,
            Self::Reverse => crate::msg::outputs::RETURN_PREVIOUS_PICTURE,
            Self::Cancel => crate::msg::outputs::CANCEL_QUEUED_TAKE,
        };
        if en { english } else { zh }
    }
    fn now(self) -> Option<Self> {
        match self {
            Self::Next => Some(Self::Normal),
            Self::NextCut => Some(Self::Cut),
            Self::NextFade => Some(Self::BeatFade),
            _ => None,
        }
    }
    fn duration(self, layer: f32, bpm: f32) -> Option<f32> {
        match self {
            Self::Normal => Some(layer),
            Self::Cut => Some(0.),
            Self::BeatFade if (20.0..=400.).contains(&bpm) => Some(60. / bpm),
            _ => None,
        }
    }
}

/// One edge, sampled from the monitor clock. Never fire a late request on
/// recovery from a display stall, an old edge, or a discontinuous transport.
#[derive(Clone, Copy, Debug)]
pub(super) struct BeatWait {
    pub(super) requested: Instant,
    pub(super) last_tick: Instant,
}

impl BeatWait {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            requested: now,
            last_tick: now,
        }
    }
    pub(super) fn fresh(self, now: Instant) -> bool {
        now.saturating_duration_since(self.requested) <= Duration::from_millis(3350)
            && now.saturating_duration_since(self.last_tick) <= Duration::from_millis(300)
    }
}

#[derive(Clone, Copy, Debug)]
struct Reservation {
    target: Key,
    play: Play,
    edge: BeatWait,
}
impl Reservation {
    fn stays(self, now: Instant, key: Option<Key>, ready: bool) -> bool {
        ready && key == Some(self.target) && self.edge.fresh(now)
    }
}

// Click resolves against the latest painted node. Make the action, incoming
// picture, routing and readiness immutable for the entire press instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TakePress {
    key: Option<Key>,
    revision: u64,
    action: Play,
    ready: bool,
}

pub(super) fn hit_after(beat: DeskBeat, request: Instant) -> bool {
    matches!(beat,DeskBeat::Crossed(edge) if edge>=request)
}

#[derive(Default)]
pub(in crate::gpui_app) struct Launch {
    pressed: Option<(TakePress, bool)>,
    reservation: Option<Reservation>,
    pub(super) revision: u64,
    pub(super) board: Option<Box<board::Board>>,
    test: Option<(on_air::Sessions, u64, Instant)>,
}

impl Launch {
    pub(in crate::gpui_app) fn clear(&mut self) {
        self.test = None;
        self.cancel();
    }
    fn cancel(&mut self) {
        self.pressed = None;
        self.reservation = None;
        self.board = None;
        self.revision = self.revision.wrapping_add(1);
    }
    pub(in crate::gpui_app) fn pending(&self) -> bool {
        self.reservation.is_some() || self.board.as_deref().is_some_and(board::Board::pending)
    }
    fn approve_card(&mut self, sessions: on_air::Sessions, project: u64, now: Instant) -> bool {
        if let Some((s, old, at)) = self.test {
            let age = now.saturating_duration_since(at);
            if s == sessions && project == old && age < Duration::from_secs(4) {
                if age < Duration::from_millis(450) {
                    return false;
                }
                self.test = None;
                return true;
            }
        }
        self.test = Some((sessions, project, now));
        false
    }
}

impl VoidCastStudioView {
    fn launch_key(&self) -> Option<Key> {
        Key::capture(
            &self.workspace,
            self.output_sessions(),
            self.gpu.live_stage_layer(&self.workspace),
        )
    }

    pub(in crate::gpui_app) fn toggle_test_signal(
        &mut self,
        old: bool,
        project: u64,
        sessions: on_air::Sessions,
        cx: &mut Context<Self>,
    ) {
        if !self.context_editable()
            || self.workspace.arena.show_test_card != old
            || self.workspace.arena.project_generation != project
            || self.output_sessions() != sessions
        {
            self.launch.test = None;
            return;
        }
        if !old
            && (self.workspace.arena.take_active
                || self.workspace.arena.freeze_hold
                || self.gpu.waiting_for_scene())
        {
            self.flash(self.tr(crate::msg::outputs::WAIT_PICTURE_END_TRANSITION_RELEASE_FREEZE));
        } else if !old
            && self.has_outputs()
            && !self.launch.approve_card(sessions, project, Instant::now())
        {
            self.flash(self.tr(crate::msg::outputs::TEST_CARD_WILL_COVER_PROGRAM_SELECT));
        } else {
            self.launch.clear();
            self.workspace.set_test_card(!old);
            if !old {
                self.stop_auto_drum();
                self.phrase_focus_lost();
                self.close_pad_editor();
            }
        }
        cx.notify();
    }

    // The lessons teach both hit regions. In the output-locked practice
    // desk only, a picture launches locally regardless of the show policy.
    pub(in crate::gpui_app) fn pad_preview_only(&self) -> bool {
        (self.live_cue_only || self.board_open()) && !self.beginner_practice
    }

    pub(in crate::gpui_app) fn toggle_pad_mode(
        &mut self,
        old: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.beginner_practice
            || self.live_cue_only != old
            || self.midi_routing() != MidiRouting::Perform
            || self.drawer.is_some()
            || self.workspace.arena.show_shortcuts
        {
            return;
        }
        self.live_cue_only = !old;
        self.launch.clear();
        self.focus_handle.focus(window);
        self.flash(if !old {
            self.tr(crate::msg::outputs::TAP_PAD_PREVIEW_HEADER_LAYERS_NUMBER)
        } else {
            self.tr(crate::msg::outputs::TAP_PICTURE_LAUNCH_CLICK_ITS_NAME)
        });
        cx.notify();
    }

    // Show both choices. The selected one is inert; a second tap cannot
    // change what the next pad will do.
    pub(in crate::gpui_app) fn pad_mode_key(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let cue = self.pad_preview_only();
        let p = self.theme.palette;
        let mut row = h_flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .rounded(px(7.))
            .p(px(2.))
            .bg(to_gpui_rgb(p.arena_well()));
        if self.board_open() {
            let label = self.tr(crate::msg::outputs::CLOSE_REVIEW);
            return row.child(
                self.console_tool(
                    "deck-close-review",
                    "icons/x.svg",
                    label,
                    label,
                    3. * width + 4.,
                    console::ToolState::Idle,
                )
                .stage_control(
                    press::Hit::Policy,
                    cx,
                    move |v, e: &gpui::ClickEvent, w, cx| {
                        if e.click_count() == 1 && v.board_open() {
                            v.launch.clear();
                            v.focus_handle.focus(w);
                            cx.notify();
                        }
                    },
                ),
            );
        }
        if self.beginner_practice {
            return row.child(
                self.body_text(self.tr(crate::msg::shared::LOCAL_PRACTICE))
                    .px(px(8.))
                    .max_w(px(3. * width + 4.))
                    .truncate(),
            );
        }
        let choosing = self.selecting();
        for (preview, id, icon, label, tip) in [
            (
                true,
                "deck-preview",
                "icons/eye.svg",
                self.tr(crate::msg::shared::PREVIEW_LYRIC_EDITOR),
                self.tr(crate::msg::outputs::CLICK_PAD_PREVIEW_THEN_USE_TAKE),
            ),
            (
                false,
                "deck-direct",
                "icons/projector.svg",
                self.tr(crate::msg::outputs::PLAY_NOW),
                self.tr(crate::msg::outputs::CLICK_PICTURE_PLAY_ITS_NAME_PREVIEW),
            ),
        ] {
            let active = preview == cue && !choosing;
            let tip = if choosing {
                self.tr(crate::msg::outputs::PRESS_ESC_LEAVE_SELECT_FIRST)
            } else {
                tip
            };
            let state = match (active, preview) {
                (false, _) => console::ToolState::Idle,
                (true, true) => console::ToolState::Selected,
                (true, false) => console::ToolState::Live,
            };
            let mut item = self
                .console_tool(id, icon, label, format!("{label} · {tip}"), width, state)
                .when(choosing, |el| el.opacity(0.58));
            if !active && !choosing {
                item = item.stage_control(
                    press::Hit::Policy,
                    cx,
                    move |v, e: &gpui::ClickEvent, w, cx| {
                        if e.click_count() == 1
                            && !v.board_open()
                            && !v.selecting()
                            && v.pad_preview_only() != preview
                        {
                            v.toggle_pad_mode(cue, w, cx);
                        }
                    },
                );
            } else {
                item = item.cursor_default();
            }
            row = row.child(item);
        }
        row.child(self.region_entry(width, cx))
    }

    pub(in crate::gpui_app) fn operator_preview(&mut self, l: u16, c: u16) -> bool {
        self.launch.clear();
        let taking = self.workspace.arena.take_active;
        let ok = self.workspace.browse_preview(l, c);
        if taking {
            let next = self.workspace.waiting_preview();
            if !ok {
                self.flash(self.tr(crate::msg::outputs::WAIT_TRANSITION_SELECT_PAD));
            } else if let Some((layer, col)) = next {
                let label = self.tr(crate::msg::outputs::PREVIEW_NEXT);
                let pos = status::address(self.workspace.deck_start(), layer, col);
                self.flash(format!("{label}  ·  {pos}"));
            } else {
                self.flash(self.tr(crate::msg::outputs::NEXT_PREVIEW_CLEARED_DISSOLVE_CONTINUES));
            }
        }
        ok
    }

    pub(in crate::gpui_app) fn surface_hints(&self) -> bool {
        self.command_surface.is_none()
            && self.drawer.is_none()
            && !self.workspace.arena.show_shortcuts
            && !self.coach.active
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
    }
    pub(in crate::gpui_app) fn launch_allowed(&self) -> bool {
        self.desk_active
            && self.drawer.is_none()
            && self.midi_routing() == MidiRouting::Perform
            && !self.workspace.arena.show_shortcuts
            && !self.editing_phrases()
            && !self.pad_editor_open()
            && self.column_rename.is_none()
            && !self.show_guard.reviewing()
            && self.preflight.is_none()
            && !self.emergency_cut_latched
    }

    fn launch_now(&mut self, play: Play) {
        let a = &self.workspace.arena;
        let target = a.selected_clip;
        let serial = self.workspace.take_serial();
        if let Some(seconds) = play.duration(a.take_seconds(), a.bpm) {
            let signals = self.picture_signals();
            if matches!(play, Play::Normal) {
                self.workspace.start_take_with(signals);
            } else {
                self.workspace.start_take_timed(signals, seconds);
            }
        }
        if self.workspace.take_serial() != serial {
            self.guide_take(target);
        } else {
            self.flash(self.tr(crate::msg::outputs::NOT_TAKEN_CHECK_PREVIEW_LAYER));
        }
    }

    fn activate_take(
        &mut self,
        key: Option<Key>,
        rev: u64,
        ready: bool,
        action: Play,
        cx: &mut Context<Self>,
    ) {
        if rev != self.launch.revision || !self.launch_allowed() {
            return;
        }
        cx.notify();
        if action == Play::Cancel {
            self.launch.clear();
            return;
        }
        if self.launch_key() != key {
            self.launch.clear();
            self.flash(self.tr(crate::msg::outputs::PREVIEW_OUTPUT_CHANGED_CHECK_BEFORE_TAKING));
            return;
        }
        if action == Play::Reverse {
            if let Some(k) = key {
                if !self.workspace.return_take(k.serial) && self.workspace.arena.freeze_hold {
                    self.flash(self.tr(crate::msg::outputs::RELEASE_FREEZE_BEFORE_RETURNING));
                }
            }
            return;
        }
        if let Some(note) = self.take_blocker() {
            self.flash(note);
            return;
        }
        let Some(target) = key.filter(|_| ready) else {
            self.flash(self.tr(crate::msg::outputs::PREVIEW_JUST_BECAME_READY_CHECK_BEFORE));
            return;
        };
        self.launch.clear();
        if let Some(play) = action.now() {
            if self.workspace.arena.blackout || !(20.0..=400.).contains(&self.workspace.arena.bpm) {
                self.flash(self.tr(crate::msg::outputs::RELEASE_BLACKOUT_CHECK_BPM_FIRST));
                return;
            }
            let now = Instant::now();
            self.launch.reservation = Some(Reservation {
                target,
                play,
                edge: BeatWait::new(now),
            });
        } else {
            self.launch_now(action);
        }
    }

    pub(in crate::gpui_app) fn poll_quantized_changes(&mut self, beat: DeskBeat, now: Instant) {
        // Sample once, after incoming controllers and before presentation. A
        // click that arrived a few ms *after* the edge must wait another beat.
        self.poll_board(beat, now);
        let discontinuity = beat == DeskBeat::Discontinuity;
        if !self.workspace.arena.audition.next_beat {
            self.rack_requested = None;
        } else if discontinuity
            || self
                .rack_requested
                .is_none_or(|at| now.saturating_duration_since(at) > Duration::from_millis(3350))
            || !self.desk_active
            || self.drawer.is_some()
            || self.command_surface.is_some()
            || self.workspace.arena.show_shortcuts
            || self.workspace.mode == StudioMode::OnAir
            || self.workspace.arena.take_active
            || self.workspace.arena.blackout
            || self.workspace.arena.freeze_hold
            || self.workspace.arena.show_test_card
            || !self.gpu.fx_ready(&self.workspace)
            || self.midi_routing() != MidiRouting::Perform
        {
            self.workspace.arena.audition.next_beat = false;
            self.rack_requested = None;
            self.flash(self.tr(crate::msg::outputs::FX_KEPT_PREVIEW_NEXT_BEAT_CANCELLED));
        } else if self.rack_requested.is_some_and(|at| hit_after(beat, at)) {
            self.rack_requested = None;
            if self.workspace.apply_rack() {
                self.fx_history.committed(&self.workspace);
            } else {
                self.workspace.arena.audition.next_beat = false;
            }
        }
        let Some(wait) = self.launch.reservation else {
            return;
        };
        let valid = self.launch_allowed()
            && self.command_surface.is_none()
            && !self.workspace.arena.blackout
            && self.take_blocker().is_none();
        if discontinuity || !wait.stays(now, self.launch_key(), valid) {
            self.launch.clear();
            self.flash(self.tr(crate::msg::outputs::QUEUED_TAKE_CANCELLED_CHECK_PREVIEW));
        } else if hit_after(beat, wait.edge.requested) {
            self.launch.clear();
            self.launch_now(wait.play);
        } else if let Some(next) = self.launch.reservation.as_mut() {
            next.edge.last_tick = now;
        }
    }

    pub(super) fn take_actions(
        &self,
        button: gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let key = self.launch_key();
        let rev = self.launch.revision;
        let ready = self.take_blocker().is_none();
        let active = self.workspace.arena.take_active;
        let queued = self.launch.pending();
        let action = if queued {
            Play::Cancel
        } else if active {
            Play::Reverse
        } else {
            Play::Normal
        };
        let press = TakePress {
            key,
            revision: rev,
            action,
            ready,
        };
        let tip = match action {
            Play::Cancel => self.tr(crate::msg::outputs::QUEUED_NEXT_DESK_BEAT_CLICK_CANCEL),
            Play::Reverse => self.tr(crate::msg::outputs::FADE_BACK_FROM_CURRENT_MIX),
            _ if !ready => self.take_blocker().unwrap_or(""),
            _ => self.tr(crate::msg::outputs::TAKE_SHIFT_CLICK_NEXT_BEAT_RIGHT),
        };
        let owner = cx.weak_entity();
        button
            .when(self.surface_hints(), |b| {
                b.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |v, e: &gpui::MouseDownEvent, w, cx| {
                    v.launch.pressed = None;
                    if !w.is_window_active()
                        || !v.launch_allowed()
                        || v.launch.revision != rev
                        || v.launch_key() != key
                    {
                        return;
                    }
                    if action == Play::Cancel {
                        // Cancel at mouse-down. Even a rapid second tap must beat
                        // the next audio edge; its release must not become TAKE.
                        v.launch.clear();
                        cx.notify();
                    } else {
                        v.launch.pressed = Some((press, e.modifiers.shift));
                    }
                }),
            )
            .on_click(cx.listener(move |v, e: &gpui::ClickEvent, w, cx| {
                let pressed = v.launch.pressed.take();
                if !w.is_window_active() || (e.click_count() > 1 && action != Play::Cancel) {
                    return;
                }
                let shift = match e {
                    gpui::ClickEvent::Mouse(_) => {
                        let Some((original, shift)) = pressed else {
                            return;
                        };
                        if original != press {
                            v.flash(v.tr(crate::msg::outputs::PREVIEW_CHANGED_RELEASE_IGNORED));
                            cx.notify();
                            return;
                        }
                        shift
                    }
                    gpui::ClickEvent::Keyboard(_) => false,
                };
                let act = if action == Play::Normal && shift {
                    Play::Next
                } else {
                    action
                };
                v.focus_handle.focus(w);
                v.activate_take(key, rev, ready, act, cx);
            }))
            .studio_menu_for(context_ui::Surface::Timing, cx, move |menu, _, cx| {
                let Some(view) = owner.upgrade() else {
                    return menu;
                };
                let v = view.read(cx);
                if v.launch_key() != key || rev != v.launch.revision {
                    return menu;
                }
                let p = v.theme.palette;
                let a = &v.workspace.arena;
                let mut m = context_ui::panel(
                    menu,
                    p,
                    v.tr(crate::msg::outputs::TAKE_FROM_PREVIEW),
                    format!("{:.1} BPM", a.bpm),
                );
                if !active && !queued && (!ready || v.take_blocker().is_some()) {
                    // A wall of disabled transitions looks like a broken menu.
                    // Show the reason instead; replay belongs to pad commands.
                    return m.label(v.take_blocker().unwrap_or_else(|| {
                        v.tr(crate::msg::outputs::PREVIEW_CHANGED_OPEN_MENU_AGAIN)
                    }));
                }
                let actions: &[Play] = if active {
                    &[Play::Reverse]
                } else if queued {
                    &[Play::Cancel]
                } else {
                    &[
                        Play::Normal,
                        Play::Cut,
                        Play::BeatFade,
                        Play::Next,
                        Play::NextCut,
                        Play::NextFade,
                    ]
                };
                for &intent in actions {
                    if intent == Play::Next {
                        m = m.separator();
                    }
                    let token = view.downgrade();
                    let enabled = match intent {
                        Play::Reverse => active && !a.take_returning && !a.freeze_hold,
                        Play::Cancel => queued,
                        _ if intent.now().is_some() => ready && !a.blackout,
                        _ => ready,
                    };
                    let hint = match intent {
                        Play::Normal => format!("{:.2} s", a.take_seconds()),
                        Play::Next => "Shift".to_owned(),
                        Play::NextFade | Play::BeatFade => format!("{:.2} s", 60. / a.bpm.max(20.)),
                        _ => String::new(),
                    };
                    m = m.item(
                        context_ui::action(
                            p,
                            "icons/monitor.svg",
                            intent.label(v.prefs.english),
                            hint,
                        )
                        .disabled(!enabled)
                        .on_click(move |_, window, cx| {
                            if !enabled {
                                return;
                            }
                            let _ = token.update(cx, |v, cx| {
                                v.focus_handle.focus(window);
                                v.activate_take(key, rev, ready, intent, cx);
                            });
                        }),
                    );
                }
                m
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pressing_reverse_or_an_unready_control_never_becomes_a_take() {
        let original = TakePress {
            key: Some(key(&active())),
            revision: 23,
            action: Play::Normal,
            ready: true,
        };
        assert_ne!(
            original,
            TakePress {
                action: Play::Reverse,
                ..original
            }
        );
        assert_ne!(
            original,
            TakePress {
                ready: false,
                ..original
            }
        );
        assert_ne!(
            original,
            TakePress {
                revision: 24,
                ..original
            }
        );
        assert_ne!(
            original,
            TakePress {
                action: Play::Cancel,
                ..original
            }
        );
        let mut latch = Launch {
            pressed: Some((original, true)),
            ..Default::default()
        };
        latch.clear();
        assert!(latch.pressed.is_none());
    }
    #[test]
    fn scheduling_does_not_catch_up_a_sampled_edge_just_before_the_click() {
        let now = Instant::now();
        assert!(!hit_after(DeskBeat::Waiting, now));
        assert!(!hit_after(DeskBeat::Discontinuity, now));
        assert!(!hit_after(
            DeskBeat::Crossed(now),
            now + Duration::from_millis(2)
        ));
        assert!(hit_after(
            DeskBeat::Crossed(now + Duration::from_millis(40)),
            now
        ));
    }

    fn active() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws
    }
    fn key(ws: &StudioWorkspace) -> Key {
        Key::capture(ws, on_air::Sessions::default(), None).unwrap()
    }

    #[test]
    fn take_identity_is_stable_during_playback_but_rejects_program_input_and_surface_changes() {
        let mut ws = active();
        let a = key(&ws);
        ws.advance_playback(0.3);
        assert_eq!(key(&ws), a);
        assert_ne!(
            Key::capture(&ws, on_air::Sessions::test_stage(46), None),
            Some(a)
        );
        assert_ne!(Key::capture(&ws, Default::default(), Some(0)), Some(a));
        ws.arena.layer_strips[1].bypassed = true;
        assert_ne!(key(&ws), a);
        ws.arena.layer_strips[1].bypassed = false;
        assert_eq!(key(&ws), a);
        ws.arena.blackout = true;
        assert_ne!(key(&ws), a);
        ws.arena.blackout = false;
        ws.clip_matrix.slot_mut(1, 0).unwrap().transport.generation += 1;
        assert_ne!(key(&ws), a);
        let mut ws = active();
        let b = key(&ws);
        ws.clip_matrix.slot_mut(0, 1).unwrap().transport.media_epoch += 1;
        assert_ne!(key(&ws), b);
    }

    #[test]
    fn beat_requests_expire_on_stall_or_lost_preview_and_do_not_fire_on_a_new_selection() {
        let mut ws = active();
        let now = Instant::now();
        let wait = Reservation {
            target: key(&ws),
            play: Play::Cut,
            edge: BeatWait::new(now),
        };
        assert!(wait.stays(now, Some(key(&ws)), true));
        assert!(!wait.stays(now, Some(key(&ws)), false));
        assert!(!wait.stays(now + Duration::from_millis(301), Some(key(&ws)), true));
        let late = now + Duration::from_millis(3390);
        assert!(
            !Reservation {
                edge: BeatWait {
                    last_tick: late,
                    ..wait.edge
                },
                ..wait
            }
            .stays(late, Some(key(&ws)), true)
        );
        ws.browse_preview(0, 2);
        assert!(!wait.stays(now, Some(key(&ws)), true));
        assert_eq!(Play::NextCut.now(), Some(Play::Cut));
        assert_eq!(Play::NextFade.now().unwrap().duration(1., 120.), Some(0.5));
        assert_eq!(Play::BeatFade.duration(1., f32::NAN), None);
    }

    #[test]
    fn custom_timing_is_one_off_and_zero_cut_keeps_the_cued_transport() {
        let mut ws = active();
        let saved = ws.arena.take_seconds();
        let original = key(&ws);
        ws.start_take_timed(Default::default(), f32::INFINITY);
        assert_eq!(key(&ws), original);
        ws.start_take_timed(Default::default(), 0.15);
        assert_eq!(ws.arena.take_seconds(), 0.15);
        ws.advance_playback(0.16);
        assert_eq!(ws.arena.take_seconds(), saved);
        ws.browse_preview(0, 2);
        ws.seek_selected_clip(0.6);
        let head = ws.arena.clip_playhead;
        let serial = ws.take_serial();
        ws.start_take_timed(Default::default(), 0.);
        assert_eq!(ws.arena.clip_playhead, head);
        assert_ne!(ws.take_serial(), serial);
        assert_eq!(ws.running_slot(0).unwrap().column, 2);
        assert!(!ws.arena.take_active);
    }

    #[test]
    fn test_card_confirmation_requires_a_second_deliberate_action_on_the_same_outputs() {
        let mut d = Launch::default();
        let t = Instant::now();
        let s = on_air::Sessions::test_stage(23);
        assert!(!d.approve_card(s, 1, t));
        assert!(!d.approve_card(s, 1, t + Duration::from_millis(200)));
        assert!(!d.approve_card(s, 2, t + Duration::from_millis(900)));
        assert!(!d.approve_card(s, 2, t + Duration::from_secs(5)));
        assert!(!d.approve_card(
            on_air::Sessions::test_stage(24),
            2,
            t + Duration::from_secs(6)
        ));
        assert!(!d.approve_card(s, 2, t + Duration::from_secs(7)));
        assert!(d.approve_card(s, 2, t + Duration::from_secs(8)));
        assert!(!d.approve_card(s, 2, t + Duration::from_secs(9)));
    }
}
