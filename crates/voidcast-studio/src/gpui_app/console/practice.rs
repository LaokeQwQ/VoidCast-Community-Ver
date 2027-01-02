//! Practice stays in the real operator view. Navigating this guide never
//! launches a pad, opens a device or turns on an output.
use super::*;
use crate::gpui_app::guide::{FILES, FINISH, FIRST_MIX, LYRICS, SAVE, Spot};
use crate::real_midi::DRUM_PADS;

#[derive(Clone, Copy)]
struct Lesson {
    topic: &'static str,
    // An action someone can mimic and the visible consequence to look for.
    prompt: &'static str,
    watch: &'static str,
    reply: &'static str,
    hint: &'static str,
    tab: Option<ArenaBrowserTab>,
}

fn lessons(locale: Locale) -> [Lesson; 12] {
    let tr = |zh: &'static str, en: &'static str| if locale == Locale::ZhCn { zh } else { en };
    let create = Some(ArenaBrowserTab::Generators);
    [
        Lesson {
            topic: crate::msg::with(crate::msg::desk::PLAY_CLIP, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_HIGHLIGHTED_PICTURE, tr),
            watch: crate::msg::with(crate::msg::desk::LOOK_AT_PROGRAM_BOTTOM_LEFT_AT, tr),
            reply: crate::msg::with(crate::msg::desk::TRIANGLE_MARKS_PLAYING_PICTURE, tr),
            hint: crate::msg::with(crate::msg::desk::FIND_BOTTOM_ROW_L1_CLICK_INSIDE, tr),
            tab: create,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::PREVIEW, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_NAME_UNDER_CLIP, tr),
            watch: crate::msg::with(crate::msg::desk::PREVIEW_JUST_YOU_PROGRAM_KEEPS_PLAYING, tr),
            reply: crate::msg::with(crate::msg::desk::NEXT_PICTURE_ONLY_PREVIEW, tr),
            hint: crate::msg::with(crate::msg::desk::CLICK_NARROW_STRIP_TEXT_BELOW_PICTURE, tr),
            tab: create,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::desk::SWITCH, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_AMBER_TAKE_BUTTON, tr),
            watch: crate::msg::with(crate::msg::desk::PICTURE_MOVES_FROM_PREVIEW_PROGRAM_NO, tr),
            reply: crate::msg::with(crate::msg::desk::PROGRAM_HAS_SWITCHED, tr),
            hint: crate::msg::with(crate::msg::desk::LOOK_AT_TOP_RIGHT_PREVIEW_CLICK, tr),
            tab: None,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::FX_PADS, tr),
            prompt: crate::msg::with(crate::msg::desk::HOLD_KEY_THEN_LET_GO, tr),
            watch: crate::msg::with(crate::msg::desk::FX_ARE_VISUAL_EFFECTS_EFFECT_LASTS, tr),
            reply: crate::msg::with(crate::msg::desk::EFFECT_FADES_CLIP_KEEPS_PLAYING, tr),
            hint: crate::msg::with(crate::msg::desk::TRY_SHIFT_FOR_A_LIGHTER_HIT, tr),
            tab: Some(ArenaBrowserTab::Effects),
        },
        Lesson {
            topic: crate::msg::with(crate::msg::desk::LAYERS, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_PICTURE_ROW_L2, tr),
            watch: crate::msg::with(crate::msg::desk::EACH_ROW_LAYER_L1_BACKDROP_L2, tr),
            reply: crate::msg::with(crate::msg::desk::BOTH_LAYERS_CAN_PLAY_AT_ONCE, tr),
            hint: crate::msg::with(crate::msg::desk::L2_SECOND_ROW_FROM_BOTTOM_WELL, tr),
            tab: create,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::desk::BLEND, tr),
            prompt: crate::msg::with(crate::msg::desk::DRAG_L2_PERCENTAGE_BAR, tr),
            watch: crate::msg::with(crate::msg::desk::WATCH_PROGRAM_LEFT_REVEALS_BACKDROP_RIGHT, tr),
            reply: crate::msg::with(crate::msg::desk::MIX_STAYS_WHERE_YOU_LEAVE, tr),
            hint: crate::msg::with(crate::msg::desk::PRESS_BAR_LEFT_L2_PICTURES_DRAG, tr),
            tab: None,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::BEAT, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_SILENT_BEAT, tr),
            watch: crate::msg::with(crate::msg::desk::WATCH_PICTURE_PULSE_PRACTICE_BEAT_NOT, tr),
            reply: crate::msg::with(crate::msg::desk::USE_STOP_BEAT_STOP_PULSE, tr),
            hint: crate::msg::with(crate::msg::desk::LOOK_PRACTICE_BAR_AT_TOP_NUMBER, tr),
            tab: None,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::desk::SCENES, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_COLUMN_TITLE, tr),
            watch: crate::msg::with(crate::msg::desk::COLUMN_SCENE_ITS_PICTURES_SWITCH_TOGETHER, tr),
            reply: crate::msg::with(crate::msg::desk::SCENE_SWITCHED_LYRICS_AUDIO_STAY_MANUAL, tr),
            hint: crate::msg::with(crate::msg::desk::FOLLOW_COLUMN_UP_PAST_PICTURES_CLICK, tr),
            tab: None,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::FREESTYLE, tr),
            prompt: crate::msg::with(crate::msg::desk::TRY_MIX_OWN, tr),
            watch: crate::msg::with(crate::msg::desk::CLICK_NAME_PREVIEW_PICTURE_SWITCH_END, tr),
            reply: crate::msg::with(crate::msg::desk::FIND_ME_TOP_BAR_TRY_AGAIN, tr),
            hint: crate::msg::with(crate::msg::desk::PRESS_ESC_HIDE_TIPS_KEEP_PRACTISING, tr),
            tab: None,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::LYRICS, tr),
            prompt: crate::msg::with(crate::msg::desk::IMPORT_LRC_LYRICS_FILE, tr),
            watch: crate::msg::with(crate::msg::desk::PICK_STYLE_CLICK_LYRIC_PAD_FIRST, tr),
            reply: crate::msg::with(crate::msg::desk::PLAY_ANOTHER_PAD_SAME_LAYER_HIDE, tr),
            hint: crate::msg::with(crate::msg::desk::CHOOSE_FILE_ENDING_LRC_PREVIEW_FONT, tr),
            tab: create,
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::FIND_CLIPS, tr),
            prompt: crate::msg::with(crate::msg::desk::CLICK_PICK_FILE, tr),
            watch: crate::msg::with(crate::msg::desk::CHOOSE_ONE_IMAGE_VIDEO_SELECTED_PAD, tr),
            reply: crate::msg::with(crate::msg::desk::CLIP_ADDED_CLICK_ITS_NAME_PREVIEW, tr),
            hint: crate::msg::with(crate::msg::desk::ONLY_PAD_WILL_BE_FILLED_CANCEL, tr),
            tab: Some(ArenaBrowserTab::Files),
        },
        Lesson {
            topic: crate::msg::with(crate::msg::shared::SAVE, tr),
            prompt: crate::msg::with(crate::msg::desk::OPEN_SHOWS_SAVE_COPY, tr),
            watch: crate::msg::with(crate::msg::desk::MOVING_COMPUTERS_TAKE_IMAGE_VIDEO_FILES, tr),
            reply: crate::msg::with(crate::msg::desk::BIND_AUDIO_DEVICES_AGAIN_ANOTHER_COMPUTER, tr),
            hint: if cfg!(target_os = "macos") {
                crate::msg::with(crate::msg::desk::PRESS_S_USE_NEW_NAME_KEEP, tr)
            } else {
                crate::msg::with(crate::msg::desk::USE_CTRL_SHIFT_S_SAVE_UNDER, tr)
            },
            tab: None,
        },
    ]
}

// The highlighted pad owns the keyboard legend too. Its patch may differ
// from the factory bank, including when a chapter is resumed mid-practice.
fn pad_title(english: bool, pad: usize, action: &str) -> String {
    crate::msg::desk::PAD_KEY_ACTION!(english, action = action, key = DRUM_PADS[pad].key)
}

fn pad_hint(english: bool, hint: &str) -> String {
    let [left, right] = crate::fx::pads::GROUPS;
    crate::msg::desk::PAD_KEY_HINT!(english, hint = hint, left = left, right = right)
}

// An armed recorder replaces the last take on the first strike. Disarm
// before asking for a hit; do not erase a take or mute a MIDI controller.
fn prepare_rehearsal(drum: &mut crate::real_midi::DrumState) {
    if drum::recording_blocks_guide(drum) {
        drum.stop_loop();
    }
    drum.cancel_local();
}

fn unavailable_pad_hint(english: bool, drum: &crate::real_midi::DrumState) -> &'static str {
    let message = if drum::recording_blocks_guide(drum) {
        crate::msg::desk::STOP_RECORDING_BEFORE_PAD_LESSON
    } else {
        crate::msg::desk::SKIP_OR_CHOOSE_A_GENTLE_EFFECT
    };
    crate::msg::get(english, message)
}

// Disarm delayed changes *before* releasing the practice output lock.
// Authored work, the audition draft, and the recorded FX bar stay intact.
fn finish_rehearsal(ws: &mut StudioWorkspace) {
    ws.cancel_take();
    ws.arena.audition.next_beat = false;
    ws.arena.drum.end_rehearsal();
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn select_practice_step(&mut self, step: usize) {
        let list = lessons(self.locale);
        self.beginner_step = step.min(list.len() - 1);
        if (FIRST_MIX..FINISH).contains(&self.beginner_step) || self.beginner_step > FINISH {
            self.coach.course.extend();
        }
        self.beginner_tools_for = None;
        if let Some(tab) = list[self.beginner_step].tab {
            self.workspace.arena.browser_tab = tab;
        }
    }

    pub(in crate::gpui_app) fn focus_lesson(
        &mut self,
        step: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_practice_step(step);
        if self.coach.active {
            self.coach.start(&self.workspace);
        }
        self.focus_handle.focus(window);
        cx.notify();
    }

    /// The welcome screen, chapter picker and click handler use the same guard.
    pub(in crate::gpui_app) fn practice_blocker(&self) -> Option<&'static str> {
        let outputs = self.has_outputs();
        let on_air = self.workspace.mode == StudioMode::OnAir
            || self.workspace.tally.on_air
            || self.workspace.tally.structural_locked;
        if self.emergency_cut_latched {
            return Some(self.tr(crate::msg::desk::PRACTICE_UNAVAILABLE_DURING_EMERGENCY_CUT));
        }
        if !can_begin_beginner_practice(outputs, on_air, self.preflight.is_some()) {
            return Some(if on_air {
                self.tr(crate::msg::desk::RETURN_DESK_AFTER_SHOW_PRACTISE)
            } else if outputs {
                self.tr(crate::msg::desk::PRACTICE_AVAILABLE_ONCE_EXTERNAL_OUTPUTS_ARE)
            } else {
                self.tr(crate::msg::desk::LEAVE_PREFLIGHT_BEFORE_STARTING_PRACTICE)
            });
        }
        if self.workspace.arena.audition.draft.is_some() {
            return Some(self.tr(crate::msg::desk::APPLY_DISCARD_FX_PREVIEW_BEFORE_STARTING));
        }
        if self.workspace.arena.take_active {
            return Some(self.tr(crate::msg::desk::WAIT_TRANSITION_FINISH));
        }
        if self.show_guard.reviewing() {
            return Some(self.tr(crate::msg::desk::FINISH_PENDING_SHOW_CONFIRMATION_FIRST));
        }
        self.workspace
            .arena
            .show_midi_map
            .then(|| self.tr(crate::msg::shared::LEAVE_MIDI_LEARN_FIRST))
    }

    pub(in crate::gpui_app) fn begin_safe_practice(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.practice_blocker() {
            self.flash(reason);
            cx.notify();
            return;
        }
        self.dismiss_phrases();
        self.close_pad_editor();
        self.stop_auto_drum();
        prepare_rehearsal(&mut self.workspace.arena.drum);
        self.launch.clear();
        self.region.close();
        self.dock.close();
        self.stage_press = Default::default();
        let starting = !self.beginner_practice;
        if starting {
            self.coach.course = Default::default();
            self.coach.set_manual(false);
            self.practice_return_layout = Some(self.prefs.layout);
            self.beginner_practice = true;
        }
        self.prefs.layout = Layout::Beginner;
        self.workspace.arena.show_dj_booth = false;
        self.show_drawer(None, window, cx);
        self.select_practice_step(self.beginner_step);
        self.coach.start(&self.workspace);
        self.focus_handle.focus(window);
        cx.notify();
    }

    fn practice_pulse_key(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let playing = self
            .gpu
            .practice_pulse()
            .and_then(|l| track_index_for_layer(l as usize));
        let label = if let Some(i) = playing {
            format!("{} L{}", self.tr(crate::msg::desk::STOP_BEAT), i + 1)
        } else {
            let title = self.tr(crate::msg::desk::SILENT_BEAT);
            match self
                .practice_pulse_hint()
                .and_then(|l| track_index_for_layer(l as usize))
            {
                Some(i) => format!("{title} L{}", i + 1),
                None => title.to_owned(),
            }
        };
        self.keycap("practice-pulse", label, playing.is_some())
            .relative()
            .children(self.guide_pin(Spot::Pulse))
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus_handle.focus(window);
                let before = this.gpu.practice_pulse();
                this.toggle_practice_pulse();
                if before != this.gpu.practice_pulse() {
                    this.guide_action(Spot::Pulse);
                }
                cx.notify();
            }))
    }

    fn end_safe_practice(&mut self, cx: &mut Context<Self>) {
        self.dismiss_phrases();
        self.close_pad_editor();
        self.stop_auto_drum();
        self.gpu.set_practice_pulse(None);
        self.coach.set_manual(false);
        self.launch.clear();
        self.stage_press = Default::default();
        finish_rehearsal(&mut self.workspace);
        self.coach.pause();
        self.coach.course = Default::default();
        self.beginner_step = 0;
        self.beginner_practice = false;
        if let Some(layout) = self.practice_return_layout.take() {
            self.prefs.layout = layout;
            self.workspace.arena.show_dj_booth = self.prefs.arrangement().booth;
        }
        self.flash(self.tr(crate::msg::desk::PRACTICE_ENDED_OUTPUTS_ARE_OFF_SAVE));
        cx.notify();
    }

    pub(in crate::gpui_app) fn render_beginner_practice_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let guided = self.coach.active;
        let lesson = lessons(self.locale)[self.beginner_step];
        let status = if guided {
            lesson.topic
        } else {
            self.tr(crate::msg::desk::TIPS_PAUSED)
        };
        h_flex()
            .relative()
            .w_full()
            .h(px(40.))
            .flex_shrink_0()
            .items_center()
            .gap(px(9.))
            .px(px(14.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_b_1()
            .border_color(to_gpui_rgb(p.border))
            .child(self.coach.ribbon())
            .child(
                div()
                    .size(px(7.))
                    .rounded(px(4.))
                    .bg(to_gpui_rgb(p.arena_teal())),
            )
            .child(
                self.heading(self.tr(crate::msg::shared::LOCAL_PRACTICE))
                    .text_size(crate::theme::compact_px(13.))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .flex_shrink_0(),
            )
            .child(
                self.body_text(status)
                    .text_size(crate::theme::compact_px(13.))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .min_w_0()
                    .flex_1()
                    .truncate(),
            )
            .child(self.practice_pulse_key(cx))
            .when(!guided && self.coaching_allowed(), |row| {
                row.child(
                    self.keycap("beginner-resume", self.tr(crate::msg::desk::RESUME), true)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.coach.active || !this.coaching_allowed() {
                                return;
                            }
                            if this.editing_phrases()
                                || this.pad_editor_open()
                                || this.domo.expanded
                            {
                                this.flash(this.tr(crate::msg::desk::CLOSE_OPEN_PANEL_BEFORE_RESUMING));
                                cx.notify();
                                return;
                            }
                            // Do not restart practice: it would stop the player's FX.
                            this.select_practice_step(this.beginner_step);
                            this.coach.start(&this.workspace);
                            this.focus_handle.focus(window);
                            cx.notify();
                        })),
                )
            })
            .child(
                self.keycap("beginner-open-guide", self.tr(crate::msg::desk::LESSONS), false)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_drawer(Some(Drawer::Beginner), window, cx)
                    })),
            )
            .child(
                self.keycap(
                    "beginner-end-practice",
                    self.tr(crate::msg::desk::END_PRACTICE),
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.end_safe_practice(cx))),
            )
    }

    fn practice_prompt(&self, lesson: Lesson) -> (&'static str, &'static str) {
        let step = self.beginner_step;
        let spot = self.coach.spot();
        if self.coach.waiting_for_release() {
            return (
                self.tr(crate::msg::desk::WATCH_PROGRAM_WHILE_HOLDING),
                self.tr(crate::msg::desk::RELEASE_KEY_OR_MOUSE),
            );
        }
        if step == FINISH && self.coach.course.len() == FIRST_MIX {
            return if self.coach.course.first_gap().is_some() {
                (
                    self.tr(crate::msg::desk::SOME_STEPS_ARE_STILL_OPEN),
                    self.tr(crate::msg::desk::RETRY_FROM_FIRST_MISSED_STEP_CONTINUE),
                )
            } else {
                (
                    self.tr(crate::msg::desk::FIRST_MIX_DONE),
                    self.tr(crate::msg::desk::NAME_PREVIEW_TAKE_SWITCH_RELEASE_PAD),
                )
            };
        }
        if self.coach.acknowledged() {
            if step == 6 && self.gpu.practice_pulse().is_none() {
                return (
                    self.tr(crate::msg::desk::SILENT_BEAT_STOPPED),
                    self.tr(crate::msg::desk::PRACTICE_PULSE_OFF),
                );
            }
            return (self.tr(crate::msg::desk::DONE), lesson.reply);
        }
        if self.coach.hidden_target() {
            if spot == Spot::Drum {
                return (
                    self.tr(crate::msg::desk::PAD_OUT_OF_VIEW_USE_KEY),
                    self.tr(crate::msg::desk::WATCH_PROGRAM_THEN_LET_GO_RETRY),
                );
            }
            return (
                self.tr(crate::msg::desk::CONTROL_OUT_VIEW),
                self.tr(crate::msg::desk::ENLARGE_WINDOW_CHOOSE_RETRY_YOU_CAN),
            );
        }
        if step < FINISH && self.workspace.arena.blackout {
            return (
                self.tr(crate::msg::desk::BLACKOUT),
                self.tr(crate::msg::desk::PRESS_B_LEAVE_BLACKOUT_THEN_CHECK),
            );
        }
        if step < FINISH && self.workspace.arena.freeze_hold {
            return (
                self.tr(crate::msg::desk::PICTURE_FROZEN),
                self.tr(crate::msg::desk::PRESS_F_RELEASE_FREEZE_LET_PICTURE),
            );
        }
        if step < FINISH && self.workspace.arena.show_test_card {
            return (
                self.tr(crate::msg::desk::TEST_CARD_COVERS_CLIPS),
                self.tr(crate::msg::desk::PAUSE_TIPS_TURN_OFF_TEST_CARD),
            );
        }
        if step < FINISH && self.workspace.arena.master_opacity <= 0.001 {
            return (
                self.tr(crate::msg::desk::MASTER_AT_ZERO),
                self.tr(crate::msg::desk::PAUSE_TIPS_CHECK_MASTER_RESUME_WHEN),
            );
        }
        if self.coach.hint() && !matches!(spot, Spot::None | Spot::Empty(..) | Spot::Generator) {
            return (self.tr(crate::msg::desk::TRY), lesson.hint);
        }
        if spot == Spot::None && matches!(step, 0 | 1 | 4) {
            let layer = u16::from(step == 4);
            let ws = &self.workspace;
            if self.gpu.live_input_layer() == Some(layer) {
                return (
                    self.tr(crate::msg::desk::LAYER_HAS_LIVE_INPUT),
                    self.tr(crate::msg::desk::INPUT_COVERS_CLIP_SKIP_STEP_PAUSE),
                );
            }
            if !matches!(
                ws.track_role(layer),
                Some(TrackRole::Material | TrackRole::Overlay)
            ) {
                return (
                    self.tr(crate::msg::desk::NOT_PICTURE_LAYER),
                    self.tr(crate::msg::desk::NEEDS_MEDIA_OVERLAY_LAYER_SKIP_KEEP),
                );
            }
            if !ws.solo_allows(layer)
                || ws
                    .arena
                    .layer_strips
                    .get(usize::from(layer))
                    .is_some_and(|s| s.bypassed)
            {
                return (
                    self.tr(crate::msg::desk::LAYER_MUTED_BY_BYPASS_SOLO),
                    self.tr(crate::msg::desk::PAUSE_TIPS_CHECK_BYPASS_SOLO_AT),
                );
            }
            if ws
                .clip_matrix
                .layer_opacity
                .get(usize::from(layer))
                .is_some_and(|&v| v <= 0.)
            {
                return (
                    self.tr(crate::msg::desk::LAYER_AT_ZERO),
                    self.tr(crate::msg::desk::PAUSE_TIPS_CHECK_PERCENTAGE_AT_LEFT),
                );
            }
        }
        match spot {
            Spot::Empty(_, _) if step == LYRICS => (
                self.tr(crate::msg::desk::PICK_SPACE_LYRICS),
                self.tr(crate::msg::desk::CLICK_EMPTY_PAD_ONCE_WELL_CHOOSE),
            ),
            Spot::ImportLyrics if self.workspace.edit_pad().is_some_and(|(l, _)| self.workspace.track_role(l) == Some(TrackRole::Material)) => (
                self.tr(crate::msg::desk::CHOOSE_LRC_LYRICS_FILE),
                self.tr(crate::msg::desk::IMPORTING_LYRICS_MAKES_ROW_OVERLAY_KEEPS),
            ),
            Spot::Empty(_, _) if step == FILES => (
                self.tr(crate::msg::desk::CLICK_EMPTY_PAD_ONCE_PRACTICE),
                self.tr(crate::msg::desk::SELECT_EMPTY_MATERIAL_OVERLAY_PAD_THEN),
            ),
            Spot::Empty(_, _) => (
                self.tr(crate::msg::desk::CLICK_EMPTY_PAD_ONCE),
                self.tr(crate::msg::desk::PAD_EMPTY_NEXT_WELL_CHOOSE_BUILT),
            ),
            Spot::Generator => (
                self.tr(crate::msg::desk::CHOOSE_BUILT_VISUAL),
                self.tr(crate::msg::desk::GOES_EMPTY_PAD_THEN_FOLLOW_ARROW),
            ),
            Spot::Take if self.workspace.arena.take_active => (
                self.tr(crate::msg::desk::SWITCHING_PICTURES),
                self.tr(crate::msg::desk::WATCH_PROGRAM_CHANGE_WAIT_TRANSITION_NO),
            ),
            Spot::Take => match self.take_blocker() {
                None => (lesson.prompt, lesson.watch),
                Some(reason) => (
                    reason,
                    self.tr(crate::msg::desk::WAIT_TAKE_TURN_AMBER_STILL_DIM),
                ),
            },
            Spot::Pulse if self.gpu.practice_pulse().is_some() => (
                self.tr(crate::msg::desk::PICTURE_PULSING),
                self.tr(crate::msg::desk::CLICK_STOP_BEAT_SEE_DIFFERENCE),
            ),
            Spot::None if step == 1 => (
                self.tr(crate::msg::desk::YOU_NEED_SECOND_PICTURE),
                self.tr(crate::msg::desk::PAUSE_TIPS_ADD_ANOTHER_PICTURE_L1),
            ),
            Spot::None if step == 2 => (
                self.tr(crate::msg::desk::CHOOSE_NEXT_PICTURE),
                self.tr(crate::msg::desk::GO_BACK_CLICK_NAME_UNDER_DIFFERENT),
            ),
            Spot::None if step == 3 && !crate::gpui_app::guide::practice_picture(&self.workspace) => (
                self.tr(crate::msg::desk::PLAY_PICTURE_FIRST),
                self.tr(crate::msg::desk::CHOOSE_PLAY_CLIP_START_AT_STEP),
            ),
            Spot::None if step == 3 && drum::guided_pad(&self.workspace.arena.drum).is_none() => (
                self.tr(crate::msg::desk::NO_PRACTICE_PAD),
                unavailable_pad_hint(self.prefs.english, &self.workspace.arena.drum),
            ),
            Spot::None if step == 3 => (
                self.tr(crate::msg::desk::EFFECTS_ARENT_VISIBLE),
                self.tr(crate::msg::desk::PAUSE_TIPS_CHECK_WHETHER_GLOBAL_BYPASS),
            ),
            Spot::None if step == 5 => (
                self.tr(crate::msg::desk::L2_NEEDS_PICTURE),
                self.tr(crate::msg::desk::GO_BACK_CLICK_PICTURE_L2_ROW),
            ),
            Spot::None if step == 6 => (
                self.tr(crate::msg::desk::SILENT_BEAT_UNAVAILABLE),
                self.tr(crate::msg::desk::PLAY_PICTURE_FIRST_IF_YOU_ALREADY),
            ),
            Spot::None if step == 7 => (
                self.tr(crate::msg::desk::NO_OTHER_SCENE_READY),
                self.tr(crate::msg::desk::CHECK_THAT_ANOTHER_COLUMN_HAS_PLAYABLE),
            ),
            Spot::None if step == LYRICS || step == FILES => (
                self.tr(crate::msg::desk::FIND_EMPTY_PAD_FIRST),
                self.tr(crate::msg::desk::PAUSE_TIPS_SWITCH_PAGE_ROOM_THEN),
            ),
            Spot::None if step != FINISH => (
                self.tr(crate::msg::desk::LAYER_ISNT_READY),
                self.tr(crate::msg::desk::PAUSE_TIPS_CHECK_CLIPS_BYPASS_SOLO),
            ),
            _ => (lesson.prompt, lesson.watch),
        }
    }

    pub(in crate::gpui_app) fn practice_callout(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let step = self.beginner_step;
        let done = step == FINISH;
        let success = self.coach.acknowledged();
        let lesson = lessons(self.locale)[step];
        let course = &self.coach.course;
        let next = course.next(step);
        let count = if step < FINISH {
            format!("Domo    {} / {}", step + 1, course.len())
        } else if done {
            let title = self.tr(crate::msg::desk::PLAYED);
            format!("Domo    {title}  {} / {}", course.count(), course.len())
        } else {
            format!("Domo    {}", lesson.topic)
        };
        let (action, result) = self.practice_prompt(lesson);
        let (action, result): (SharedString, SharedString) =
            if let Some(pad) = self.coach.drum_pad().filter(|_| !success) {
                let english = self.prefs.english;
                let hint = self.coach.hint()
                    && !self.coach.waiting_for_release()
                    && !self.coach.hidden_target();
                (
                    pad_title(english, pad, action).into(),
                    if hint { pad_hint(english, result).into() } else { result.into() },
                )
            } else {
                (action.into(), result.into())
            };
        let mut header = h_flex()
            .w_full()
            .gap(px(8.))
            .justify_between()
            .items_center()
            .child(
                self.heading(count)
                    .text_color(to_gpui_rgb(p.arena_teal_bright())),
            );
        if step < FINISH {
            let manual = self.coach.manual();
            header = header.child(
                self.keycap(
                    "practice-pace",
                    if manual {
                        self.tr(crate::msg::desk::AUTO_NEXT_OFF)
                    } else {
                        self.tr(crate::msg::desk::AUTO_NEXT)
                    },
                    false,
                )
                .h(px(25.))
                .px(px(8.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.coach.set_manual(!manual);
                    this.focus_handle.focus(window);
                    cx.notify();
                })),
            );
        }
        let mut actions = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(5.))
            .child(
                self.keycap(
                    "practice-free",
                    if done {
                        self.tr(crate::msg::desk::FREESTYLE)
                    } else {
                        self.tr(crate::msg::desk::PAUSE_TIPS)
                    },
                    done,
                )
                .px(px(8.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.coach.pause();
                    this.focus_handle.focus(window);
                    cx.notify();
                })),
            )
            .child(div().flex_1());
        if step > 0 && step < FINISH {
            actions = actions.child(
                self.keycap("practice-back", self.tr(crate::msg::desk::BACK), false)
                    .px(px(8.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_lesson(step - 1, window, cx)
                    })),
            );
        }
        if done {
            let gap = course.first_gap();
            let again = if gap.is_some() {
                self.tr(crate::msg::desk::RETRY)
            } else {
                self.tr(crate::msg::desk::AGAIN)
            };
            actions = actions.child(
                self.keycap("practice-again", again, false)
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if gap.is_none() {
                            this.coach.course.restart();
                        }
                        this.focus_lesson(gap.unwrap_or(0), window, cx);
                    })),
            );
            if course.len() == FIRST_MIX {
                actions = actions.child(
                    self.keycap("practice-layers", self.tr(crate::msg::desk::LAYERS_PRACTICE), true)
                        .px(px(7.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_lesson(FIRST_MIX, window, cx)
                        })),
                );
            }
            actions = actions.child(
                self.keycap("practice-end", self.tr(crate::msg::desk::END), false)
                    .px(px(7.))
                    .on_click(cx.listener(|this, _, _, cx| this.end_safe_practice(cx))),
            );
        } else if self.coach.waiting_for_release() {
            actions = actions.child(
                self.heading(self.tr(crate::msg::desk::RELEASE_FINISH))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .text_size(crate::theme::compact_px(13.)),
            );
        } else {
            let spot = self.coach.spot();
            let empty_stage = spot == Spot::None
                && matches!(step, 3 | 6)
                && !crate::gpui_app::guide::practice_picture(&self.workspace);
            let no_pad = step == 3 && !success && !empty_stage
                && drum::guided_pad(&self.workspace.arena.drum).is_none();
            let retry = !no_pad && (success || spot == Spot::None || self.coach.hidden_target());
            if retry {
                // Retry navigates only. Never replay a live gesture on the user's behalf.
                let restart = if empty_stage {
                    0
                } else if step == 2 || step == 5 && spot == Spot::None {
                    step - 1
                } else {
                    step
                };
                let again = if empty_stage {
                    self.tr(crate::msg::desk::PLAY_CLIP)
                } else if success {
                    self.tr(crate::msg::desk::TRY_AGAIN)
                } else {
                    self.tr(crate::msg::shared::RETRY)
                };
                actions = actions.child(
                    self.keycap("practice-retry", again, false)
                        .px(px(8.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_lesson(restart, window, cx)
                        })),
                );
            } else if !no_pad && !matches!(spot, Spot::Empty(..) | Spot::Generator) {
                let hint = if self.coach.hint() {
                    self.tr(crate::msg::desk::STEP)
                } else {
                    self.tr(crate::msg::desk::HINT)
                };
                actions = actions.child(
                    self.keycap("practice-hint", hint, self.coach.hint())
                        .px(px(8.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.coach.show_hint();
                            this.focus_handle.focus(window);
                            cx.notify();
                        })),
                );
            }
            let label = if success {
                self.tr(crate::msg::desk::NEXT)
            } else if step > FINISH {
                self.tr(crate::msg::desk::GOT)
            } else {
                self.tr(crate::msg::desk::SKIP)
            };
            actions = actions.child(
                self.keycap("practice-next", label, success || no_pad)
                    .px(px(8.))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.focus_lesson(next, window, cx)),
                    ),
            );
        }
        let mut progress = h_flex().w_full().gap(px(3.)).flex_shrink_0();
        if step <= FINISH {
            for i in 0..course.len() {
                let color = if course.passed(i) {
                    p.arena_teal()
                } else if i == step {
                    p.arena_amber()
                } else {
                    p.arena_control_hover()
                };
                progress = progress.child(
                    div()
                        .flex_1()
                        .h(px(3.))
                        .rounded(px(2.))
                        .bg(to_gpui_rgb(color)),
                );
            }
        }
        v_flex()
            .id("domo-tip")
            .size_full()
            .occlude()
            .gap(px(6.))
            .p(px(12.))
            .rounded(px(15.))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .bg(to_gpui_rgb(p.arena_panel()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x00000080).into(),
                offset: point(px(0.), px(9.)),
                blur_radius: px(22.),
                spread_radius: px(0.),
            }])
            .child(progress)
            .child(header)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(9.))
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .child(self.interactive_domo_portrait(66., cx))
                    .child(
                        v_flex()
                            .id(("practice-copy", step))
                            .overflow_y_scroll()
                            .whitespace_normal()
                            .max_h_full()
                            .min_w_0()
                            .flex_1()
                            .gap(px(4.))
                            .child(
                                self.heading(action)
                                    .w_full()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::ui_px(16.))
                                    .line_height(px(21.)),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(crate::theme::ui_px(14.))
                                    .line_height(px(20.))
                                    .flex_shrink_0()
                                    .child(result),
                            ),
                    ),
            )
            .child(actions)
    }

    pub(super) fn render_beginner_guide(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let list = lessons(self.locale);
        let active = self
            .coach
            .chapter
            .unwrap_or(if self.beginner_step == FINISH {
                0
            } else {
                self.beginner_step
            });
        let selected = list[active];
        let teaser = match active {
            0..=2 => self.tr(crate::msg::desk::CLICK_PICTURE_SWITCH_CLICK_ITS_NAME),
            3 => self.tr(crate::msg::desk::HOLD_PAD_FOR_FX),
            4 | 5 => self.tr(crate::msg::desk::EACH_ROW_LAYER_STACK_TWO_PICTURES),
            6 => self.tr(crate::msg::desk::PULSE_PICTURE_SILENT_BEAT_NO_MICROPHONE),
            7 => self.tr(crate::msg::desk::SWITCH_SEVERAL_LAYERS_AT_ONCE_KEEP),
            LYRICS => self.tr(crate::msg::desk::IMPORT_LRC_FILE_STYLE_WORDS_ADVANCE),
            FILES => self.tr(crate::msg::desk::CHOOSE_EMPTY_PAD_THEN_BRING_IMAGES),
            _ => self.tr(crate::msg::desk::SAVE_MIX_AS_COPY_KEEP_ORIGINAL),
        };
        let teaser: SharedString = if active == 3 {
            match drum::guided_pad(&self.workspace.arena.drum) {
                Some(pad) => pad_title(self.prefs.english, pad, teaser).into(),
                None => unavailable_pad_hint(self.prefs.english, &self.workspace.arena.drum).into(),
            }
        } else {
            teaser.into()
        };
        let width = (self.window_size.0 - 36.).clamp(330., 620.);
        let mut chapters = v_flex().gap(px(6.)).w_full();
        for line in [[0, 3, 4, 6], [7, LYRICS, FILES, SAVE]] {
            let mut row = h_flex().w_full().gap(px(6.));
            for i in line {
                let chosen = match i {
                    0 => active <= 2,
                    4 => matches!(active, 4 | 5),
                    _ => active == i,
                };
                let color = if chosen {
                    p.arena_teal_bright()
                } else {
                    p.arena_text()
                };
                row = row.child(
                    self.keycap(
                        format!("domo-chapter-{i}"),
                        if i == 0 {
                            self.tr(crate::msg::desk::ALL_8_STEPS)
                        } else {
                            list[i].topic
                        },
                        false,
                    )
                    .px_0()
                    .text_size(crate::theme::compact_px(13.))
                    .h(px(34.))
                    .min_w_0()
                    .flex_1()
                    .text_color(to_gpui_rgb(color))
                    .border_color(to_gpui_rgb(if chosen {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.coach.chapter = Some(i);
                        cx.notify();
                    })),
                );
            }
            chapters = chapters.child(row);
        }
        let reason = self.practice_blocker();
        let blocked = reason.is_some();
        let foot = reason.unwrap_or_else(|| {
            self.tr(crate::msg::desk::EXTERNAL_SCREENS_STAY_OFF_CHANGES_SHOW)
        });
        let title = if self.beginner_practice {
            self.tr(crate::msg::desk::WHAT_SHALL_WE_TRY)
        } else {
            self.tr(crate::msg::desk::HI_IM_DOMO)
        };
        let caption = if self.beginner_practice {
            self.tr(crate::msg::desk::RESUME_STEP_CHOOSE_TOPIC_BELOW)
        } else {
            self.tr(crate::msg::desk::NEW_HERE_FOLLOW_ARROWS_MIX_PICTURES)
        };
        let hero = h_flex()
            .w_full()
            .gap(px(14.))
            .items_center()
            .py(px(4.))
            .child(self.domo_portrait(122.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(crate::theme::ui_px(24.))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        self.body_text(caption)
                            .text_size(crate::theme::ui_px(14.))
                            .line_height(px(22.)),
                    ),
            )
            .child(
                self.keycap("beginner-close", "×", false)
                    .mt(px(6.))
                    .h(px(30.))
                    .w(px(30.))
                    .mb(px(86.))
                    .px_0()
                    .text_size(px(18.))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.show_drawer(None, window, cx)),
                    ),
            );
        let body = v_flex()
            .w_full()
            .p(px(24.))
            .pt(px(14.))
            .gap(px(15.))
            .child(hero)
            .child(chapters)
            .child(
                v_flex()
                    .w_full()
                    .min_h(px(68.))
                    .gap(px(5.))
                    .justify_center()
                    .child(
                        self.heading(selected.topic)
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .text_size(crate::theme::compact_px(13.)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::ui_px(14.))
                            .line_height(px(21.))
                            .child(teaser),
                    ),
            )
            .child(div().w_full().h(px(1.)).bg(to_gpui_rgb(p.border)))
            .child(
                self.body_text(foot)
                    .when(blocked, |s| s.text_color(to_gpui_rgb(p.arena_amber_text()))),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(9.))
                    .items_center()
                    .child(div().flex_1())
                    .child(
                        self.keycap(
                            "beginner-skip",
                            if self.beginner_practice {
                                self.tr(crate::msg::desk::FREESTYLE)
                            } else {
                                self.tr(crate::msg::desk::EXPLORE_MY_OWN)
                            },
                            false,
                        )
                        .px(px(15.))
                        .h(px(39.))
                        .rounded(px(9.))
                        .text_size(crate::theme::compact_px(13.))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_drawer(None, window, cx)),
                        ),
                    )
                    .child(
                        self.keycap(
                            "beginner-practice",
                            if self.beginner_practice {
                                self.tr(crate::msg::desk::CONTINUE_PRACTICE)
                            } else {
                                self.tr(crate::msg::desk::START_LOCAL_PRACTICE)
                            },
                            true,
                        )
                        .h(px(39.))
                        .px(px(19.))
                        .rounded(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(crate::theme::compact_px(13.))
                        .when(blocked, |b| b.opacity(0.52).cursor_default())
                        .when(!blocked, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                // A chapter click only previews the lesson in this menu.
                                // Commit it on Start, not when the operator presses Esc.
                                if this.drawer != Some(Drawer::Beginner)
                                    || this.coach.chapter.unwrap_or(active) != active
                                {
                                    return;
                                }
                                if this.practice_blocker().is_none() {
                                    if this.coach.chapter.is_some() || this.beginner_step == FINISH
                                    {
                                        this.coach.course.extend();
                                        if active == 0 {
                                            this.coach.course.restart();
                                        }
                                    }
                                    this.beginner_step = active;
                                }
                                this.begin_safe_practice(window, cx);
                            }))
                        }),
                    ),
            );
        v_flex()
            .id("beginner-welcome")
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .occlude()
            .bg(to_gpui_hsla_alpha(Color::hex(0x030811), 0.76))
            .child(
                div().id("intro-backdrop").absolute().inset_0().on_click(
                    cx.listener(|this, _, window, cx| this.show_drawer(None, window, cx)),
                ),
            )
            .child(
                v_flex()
                    .id("intro-card")
                    .relative()
                    .occlude()
                    .w(px(width))
                    .max_h(px((self.window_size.1 - 34.).max(220.)))
                    .overflow_y_scroll()
                    .rounded(px(20.))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .shadow(vec![BoxShadow {
                        color: gpui::rgba(0x00000099).into(),
                        offset: point(px(0.), px(18.)),
                        blur_radius: px(42.),
                        spread_radius: px(0.),
                    }])
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entering_practice_never_records_the_lesson_over_a_take() {
        use crate::real_midi::{DrumLoopMode, DrumState};

        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.mouse(2, 99);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Recording);
        prepare_rehearsal(&mut drum);
        let pattern = drum.loop_pattern();
        assert!(pattern.contains(&99));
        drum.midi(1, 100);
        drum.arm_loop();
        assert!(drum::guided_pad(&drum).is_none());
        prepare_rehearsal(&mut drum);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Stopped);
        assert!(drum.level(1) > 0.);
        drum.keyboard(drum::guided_pad(&drum).unwrap(), 80);
        assert_eq!(drum.loop_pattern(), pattern);
        assert!(drum.play_loop());
        prepare_rehearsal(&mut drum);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Playing);
        assert_eq!(drum.loop_pattern(), pattern);
    }

    #[test]
    fn rehearsal_cannot_send_delayed_changes_to_a_later_output() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.layer_strips[0].auto_transition_sec = 1.;
        ws.start_take_transition();
        ws.advance_playback(0.3);
        ws.arena.audition.next_beat = true;
        ws.arena.drum.arm_loop();
        ws.arena.drum.keyboard(0, 116);
        ws.arena.drum.mouse(1, 118);
        ws.arena.drum.midi(2, 99);
        let pattern = ws.arena.drum.loop_pattern();
        assert!(pattern.contains(&118) && ws.arena.take_active);

        finish_rehearsal(&mut ws);

        for pad in 0..3 {
            assert_eq!(ws.arena.drum.level(pad), 0.);
        }
        assert!(!ws.arena.audition.next_beat);
        assert!(!ws.arena.take_active && ws.arena.take_target.is_none());
        for _ in 0..360 {
            ws.advance_playback(1. / 60.);
        }
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
        assert_eq!(ws.arena.drum.loop_pattern(), pattern);
        for pad in 0..3 {
            assert_eq!(ws.arena.drum.level(pad), 0.);
        }
        assert!(ws.arena.drum.play_loop());
    }

    #[test]
    fn lessons_are_bilingual_and_navigation_never_targets_external_outputs() {
        let cn = lessons(Locale::ZhCn);
        let en = lessons(Locale::EnUs);
        for (zh, en) in cn.iter().zip(en) {
            assert_eq!(zh.tab, en.tab);
            assert_ne!(zh.tab, Some(ArenaBrowserTab::Outputs));
            for entry in [zh, &en] {
                assert!(!entry.topic.is_empty());
                assert!(!entry.prompt.is_empty() && !entry.reply.is_empty());
                assert!(!entry.watch.is_empty() && !entry.hint.is_empty());
            }
        }
        assert!(cn
            .iter()
            .any(|entry| entry.tab == Some(ArenaBrowserTab::Effects)));
        assert_eq!(cn[0].tab, Some(ArenaBrowserTab::Generators));
        assert_eq!(cn[LYRICS].tab, Some(ArenaBrowserTab::Generators));
        assert!(cn.iter().all(|entry| entry.tab != Some(ArenaBrowserTab::Sources)));
    }

    #[test]
    fn the_first_three_lessons_distinguish_the_views_and_fx_cover_release() {
        let zh = lessons(Locale::ZhCn);
        let en = lessons(Locale::EnUs);
        assert!(zh[0].watch.contains("主输出") && en[0].watch.contains("Program"));
        assert!(zh[1].watch.contains("预监") && en[1].watch.contains("Preview"));
        for (locale, lesson) in [(Locale::ZhCn, zh[2]), (Locale::EnUs, en[2])] {
            let take = crate::i18n::strings(locale).trigger_btn;
            assert!(lesson.prompt.contains(take));
            for hint in [
                crate::msg::desk::CLICK_PICTURE_SWITCH_CLICK_ITS_NAME,
                crate::msg::desk::NAME_PREVIEW_TAKE_SWITCH_RELEASE_PAD,
                crate::msg::desk::WAIT_TAKE_TURN_AMBER_STILL_DIM,
                crate::msg::companion::PREVIEW_READY_TAP_TAKE_WHEN_MOMENT,
            ] {
                assert!(crate::msg::get(locale == Locale::EnUs, hint).contains(take));
            }
        }
        assert!(zh[3].prompt.contains("松开") && en[3].prompt.contains("let go"));
        for (english, lesson) in [(false, zh[3]), (true, en[3])] {
            let keyboard_hint = pad_hint(english, lesson.hint);
            assert!(keyboard_hint.contains("Shift"));
            for keys in crate::fx::pads::GROUPS {
                assert!(keyboard_hint.contains(keys));
            }
            for (pad, binding) in DRUM_PADS.iter().enumerate() {
                let title = pad_title(english, pad, lesson.prompt);
                assert!(title.contains(binding.key));
                assert!(title.contains(lesson.prompt));
            }
        }
    }
}
