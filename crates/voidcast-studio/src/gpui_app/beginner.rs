//! One desk, not a separate project or a less protected performance mode.
use super::*;
use crate::{autoshow::Style as Preset, msg::practice as m};
use metronome::starter::{Beat, Choice};

mod pack_posters;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Styles,
    Edit,
    Link(Choice),
    Effects,
    Output,
    Advanced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BeatAction {
    Setup,
    Inspect,
    Enable,
    Unlink,
    External,
}

fn beat_action(beat: Beat, score: bool, linked: bool) -> BeatAction {
    match beat {
        Beat::Timecode => BeatAction::External,
        Beat::Setup => BeatAction::Setup,
        Beat::Ready => BeatAction::Enable,
        _ if !score => BeatAction::Inspect,
        _ if linked => BeatAction::Unlink,
        _ => BeatAction::Enable,
    }
}

fn score_id(ws: &StudioWorkspace) -> (u64, Option<u64>) {
    (
        ws.arena.project_generation,
        ws.auto_show.as_ref().map(|s| s.revision()),
    )
}

impl VoidCastStudioView {
    pub(super) fn starter_mode(&self) -> bool {
        self.prefs.desk_kind() == Layout::Beginner
            && self.workspace.mode == StudioMode::Authoring
            && !self.beginner_practice
            && !self.coach.active
            && !self.workspace.arena.show_midi_map
            && !self.focused_editor()
            && !self.editing_phrases()
            && !self.expanded_monitor()
    }

    fn starter_allowed(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
            && !self.beginner_practice
            && !self.show_splash
            && !self.workspace.arena.show_shortcuts
            && self.midi_routing() == MidiRouting::Perform
            && !self.auto_live()
            && !self.auto_live_armed()
            && !self.auto_previewing()
            && !self.launch.pending()
            && !self.selecting()
            && !self.workspace.arena.take_active
            && !self.workspace.arena.take_returning
            && !self.editing_phrases()
            && !self.fx_name_pending()
            && !self.lyric_editor.pending()
            && !self.pad_editor_open()
    }

    fn choose_starter(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if !self.starter_mode() || !matches!(self.drawer, None | Some(Drawer::AutoShow)) {
            return;
        }
        if !self.starter_allowed() {
            self.flash(self.tr(m::STARTER_DRAFT));
            return;
        }
        match action {
            Action::Styles => self.open_starter_styles(w, cx),
            Action::Edit => self.show_drawer(Some(Drawer::AutoShow), w, cx),
            Action::Link(seen) if self.starter_clock() == seen => {
                let score = self.workspace.auto_show.is_some();
                match beat_action(seen.beat, score, seen.linked) {
                    BeatAction::Setup | BeatAction::Inspect => {
                        self.open_routes_at(routing::Section::Audio, w, cx)
                    }
                    BeatAction::External => self.flash(self.tr(m::STARTER_EXTERNAL_HINT)),
                    BeatAction::Unlink => self.auto_toggle_follow_beat(),
                    BeatAction::Enable => {
                        if seen.beat == Beat::Ready && !self.arm_starter_audio(seen) {
                            self.flash(self.tr(m::STARTER_AUDIO_HINT));
                            return;
                        }
                        if score && !seen.linked {
                            self.auto_toggle_follow_beat();
                        }
                    }
                }
            }
            Action::Link(_) => return,
            Action::Effects => {
                if self.drawer.is_some() {
                    self.show_drawer(None, w, cx);
                }
                if self.drawer.is_none() {
                    self.reveal_browser(ArenaBrowserTab::Effects);
                }
            }
            Action::Output => self.open_output_settings(w, cx),
            Action::Advanced => self.layout(Layout::Studio),
        }
    }

    pub(super) fn starter_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let editor = self.drawer == Some(Drawer::AutoShow);
        let receipt = score_id(&self.workspace);
        let score = receipt.1.is_some();
        let timing = self.starter_clock();
        let beat = beat_action(timing.beat, score, timing.linked);
        let edit = score && !editor;
        let beat_label = match beat {
            BeatAction::Setup => m::STARTER_AUDIO,
            BeatAction::Inspect => crate::msg::shared::AUDIO_BEAT,
            BeatAction::External => m::STARTER_EXTERNAL,
            BeatAction::Unlink => m::STARTER_LINKED,
            BeatAction::Enable => m::STARTER_FOLLOW,
        };
        let beat_hint = match beat {
            BeatAction::Setup => m::STARTER_AUDIO_HINT,
            BeatAction::Inspect => crate::msg::shared::AUDIO_BEAT,
            BeatAction::External => m::STARTER_EXTERNAL_HINT,
            BeatAction::Unlink => m::STARTER_UNLINK,
            BeatAction::Enable => m::STARTER_FOLLOW_HINT,
        };
        let mut row = h_flex()
            .w_full()
            .h(px(40.))
            .flex_shrink_0()
            .gap(px(6.))
            .px(px(12.))
            .items_center()
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                self.heading(self.tr(m::SIMPLE))
                    .text_size(px(12.))
                    .mr(px(5.)),
            );
        let keys = [
            (
                "pack",
                "icons/generate.svg",
                if edit {
                    m::TEMPLATE_EDIT
                } else {
                    m::TEMPLATE_STYLE
                },
                if edit {
                    m::TEMPLATE_EDIT_HINT
                } else {
                    m::TEMPLATE_HINT
                },
                if edit { Action::Edit } else { Action::Styles },
                !score,
            ),
            (
                "sync",
                "icons/wave.svg",
                beat_label,
                beat_hint,
                Action::Link(timing),
                beat == BeatAction::Unlink,
            ),
            (
                "fx",
                "icons/zap.svg",
                m::STARTER_FX,
                m::STARTER_FX_HINT,
                Action::Effects,
                false,
            ),
            (
                "out",
                "icons/projector.svg",
                m::STARTER_OUTPUT,
                m::STARTER_OUTPUT_HINT,
                Action::Output,
                false,
            ),
            (
                "expert",
                "icons/sliders.svg",
                m::PROFESSIONAL,
                m::STARTER_PRO_HINT,
                Action::Advanced,
                false,
            ),
        ];
        for (id, icon, label, hint, action, active) in keys {
            if action == Action::Advanced {
                let text = match timing.beat {
                    Beat::Dj => self.tr(m::STARTER_DJ),
                    Beat::Listening => self.tr(m::STARTER_LISTEN),
                    Beat::Holding => self.tr(m::STARTER_HOLD),
                    Beat::Audio => self.tr(crate::msg::audio::FOLLOW_AUDIO),
                    _ => "",
                };
                row = row
                    .child(div().flex_1().min_w_0())
                    .when(!text.is_empty(), |r| {
                        r.child(
                            self.body_text(format!("{text} · {:.1} BPM", self.workspace.arena.bpm))
                                .text_size(px(11.))
                                .truncate()
                                .min_w_0()
                                .mr(px(5.)),
                        )
                    });
            }
            let help = self.tr(hint);
            let key = self
                .keycap(format!("starter-{editor}-{id}"), self.tr(label), active)
                .px(px(8.))
                .gap(px(6.))
                .text_size(px(12.))
                .child(icon_svg(
                    icon,
                    px(15.),
                    if active {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                ))
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(help).build(w, cx))
                .checked_press((receipt, editor, action), cx, move |v, _, w, cx| {
                    if score_id(&v.workspace) == receipt
                        && (v.drawer == Some(Drawer::AutoShow)) == editor
                    {
                        v.choose_starter(action, w, cx);
                    }
                });
            row = row.child(key);
        }
        row
    }

    pub(super) fn render_starter_styles(&self, session: u64, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let receipt = score_id(&self.workspace);
        let mut list = v_flex()
            .gap(px(8.))
            .w_full()
            .flex_shrink_0()
            .child(
                self.heading(self.tr(m::TEMPLATE_CHOOSE))
                    .text_size(crate::theme::ui_px(21.)),
            )
            .child(
                self.body_text(self.tr(if receipt.1.is_some() {
                    m::TEMPLATE_REPLACE
                } else {
                    m::TEMPLATE_NEW
                }))
                .mb(px(6.)),
            );
        let count = if self.window_size.0 < 560. { 1 } else { 2 };
        let height = if self.window_size.1 < 630. { 70. } else { 82. };
        for pair in Preset::ALL.chunks(count) {
            let mut row = h_flex().w_full().gap(px(8.)).flex_shrink_0();
            for &style in pair {
                row = row.child(
                    h_flex()
                        .id(SharedString::from(format!("starter-pack-{style:?}")))
                        .h(px(height))
                        .flex_1()
                        .min_w_0()
                        .rounded(px(7.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(to_gpui_rgb(p.arena_seam()))
                        .bg(to_gpui_rgb(p.arena_header()))
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(to_gpui_rgb(p.arena_control_hover()))
                                .border_color(to_gpui_rgb(p.arena_teal_bright()))
                        })
                        .child(self.pack_card_body(style, true, false))
                        .checked_press((session, receipt, style), cx, move |v, _, w, cx| {
                            if !v.starter_styles_current(session)
                                || score_id(&v.workspace) != receipt
                            {
                                return;
                            }
                            if v.has_outputs() {
                                v.flash(v.tr(m::STARTER_LOCK));
                                return;
                            }
                            if !v.starter_allowed() {
                                v.flash(v.tr(m::STARTER_DRAFT));
                                return;
                            }
                            if !v.show_action_allowed(false, cx) {
                                return;
                            }
                            if receipt.1.is_some() {
                                // Existing material must use the editor's review and confirmation.
                                v.open_auto_pack(style, w, cx);
                                if v.drawer == Some(Drawer::AutoShow) {
                                    v.layout(Layout::Beginner);
                                }
                            } else if v.create_starter_pack(style, w, cx) {
                                v.layout(Layout::Beginner);
                                // Only adopt an already active clock. Never select an
                                // input, arm playback, take a picture or change Program.
                                let clock = v.starter_clock();
                                if matches!(clock.beat, Beat::Audio | Beat::Dj) && !clock.linked {
                                    v.auto_toggle_follow_beat();
                                }
                            }
                        }),
                );
            }
            list = list.child(row);
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_start_never_takes_over_timecode_or_promotes_a_missing_input() {
        for score in [false, true] {
            for linked in [false, true] {
                assert_eq!(
                    beat_action(Beat::Timecode, score, linked),
                    BeatAction::External
                );
                assert_eq!(beat_action(Beat::Setup, score, linked), BeatAction::Setup);
            }
        }
        for clock in [Beat::Audio, Beat::Listening, Beat::Holding, Beat::Dj] {
            assert_eq!(beat_action(clock, false, false), BeatAction::Inspect);
            assert_eq!(beat_action(clock, false, true), BeatAction::Inspect);
        }
        assert_eq!(beat_action(Beat::Audio, true, true), BeatAction::Unlink);
        assert_eq!(beat_action(Beat::Dj, true, false), BeatAction::Enable);
        assert_eq!(beat_action(Beat::Ready, true, true), BeatAction::Enable);
    }

    #[test]
    fn all_eight_starters_are_bilingual_and_score_changes_invalidate_older_clicks() {
        let mut ws = StudioWorkspace::new();
        let receipt = score_id(&ws);
        assert_eq!(Preset::ALL.len(), 8);
        for style in Preset::ALL {
            for en in [true, false] {
                assert!(!style.label(en).is_empty() && !style.pack_name(en).is_empty());
            }
            let mut candidate = ws.clone();
            let packed =
                crate::scene_packs::install_localized(&mut candidate, style, None, true).unwrap();
            candidate.auto_show = Some(packed);
            assert_ne!(receipt, score_id(&candidate));
            assert_eq!(
                candidate.clip_matrix.active_slot_per_layer,
                ws.clip_matrix.active_slot_per_layer
            );
        }
        ws.arena.project_generation += 1;
        assert_ne!(receipt, score_id(&ws));
    }
}
