//! Learn-only targets. A controller can be patched before the shelf is filled.
//! Neither the saved performance nor the draft is an input to MIDI Learn.
use super::*;
use gpui_component::tooltip::Tooltip;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Badge {
    Free,
    Note(u8),
    Waiting,
    InUse,
    NeedNote,
}

fn badge(router: &UserMidiRouter, target: MidiTarget) -> Badge {
    if router.armed_target() == Some(target) {
        if router.learn_conflict().is_some() {
            Badge::InUse
        } else if router.learn_issue().is_some() {
            Badge::NeedNote
        } else {
            Badge::Waiting
        }
    } else {
        router
            .bindings()
            .iter()
            .find(|b| b.target == target && b.kind == MidiMsgKind::NoteOn)
            .map_or(Badge::Free, |b| Badge::Note(b.number))
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn phrase_midi_targets(&self, cx: &mut Context<Self>) -> Div {
        if self.midi_routing() != MidiRouting::LearnOnly {
            return div();
        }
        let p = self.theme.palette;
        let mut panel = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .rounded(px(5.))
            .bg(to_gpui_rgb(p.arena_well()))
            .p(px(6.))
            .gap(px(5.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::ui_px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(self.tr(crate::msg::performance::PHRASE_MIDI)),
                    )
                    .child(self.phrase_learn_key(
                        8,
                        MidiTarget::PhraseStop,
                        self.tr(crate::msg::shared::STOP),
                        cx,
                    )),
            );
        for (fill, caption) in [
            (false, self.tr(crate::msg::performance::PLAY)),
            (true, self.tr(crate::msg::performance::FILL)),
        ] {
            let mut row = h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(3.))
                .child(
                    div()
                        .w(px(32.))
                        .flex_shrink_0()
                        .text_size(crate::theme::compact_px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(caption),
                );
            for (i, letter) in LETTERS.into_iter().enumerate() {
                let target = if fill {
                    MidiTarget::PhraseFill(i)
                } else {
                    MidiTarget::PhrasePlay(i)
                };
                let id = i + if fill { LETTERS.len() } else { 0 };
                row = row.child(self.phrase_learn_key(id, target, letter, cx));
            }
            panel = panel.child(row);
        }

        let help = |text: &'static str| {
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_size(crate::theme::compact_px(12.))
                .line_height(px(17.))
                .text_color(to_gpui_rgb(p.arena_muted()))
                .child(text)
        };
        panel
            .child(help(self.tr(crate::msg::performance::NOTES_ONLY_NO_DEFAULT_BINDINGS_YOU)))
            .child(help(self.tr(crate::msg::performance::PRESS_M_EXIT_LEARN_TRIGGER_SAVED)))
    }

    fn phrase_learn_key(
        &self,
        id: usize,
        target: MidiTarget,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let state = badge(&self.midi_router, target);
        let (status, color): (SharedString, _) = match state {
            Badge::Free => ("+".into(), p.arena_muted()),
            Badge::Note(note) => (format!("N{note}").into(), p.arena_teal_bright()),
            Badge::Waiting => (self.tr(crate::msg::performance::WAIT).into(), p.arena_amber_text()),
            Badge::InUse => (self.tr(crate::msg::performance::BUSY).into(), p.arena_red_text()),
            Badge::NeedNote => ("Note".into(), p.arena_amber_text()),
        };
        let armed = matches!(state, Badge::Waiting | Badge::InUse | Badge::NeedNote);
        let stop = target == MidiTarget::PhraseStop;
        let english = self.prefs.english;
        let owner = cx.weak_entity();

        // Stack the note number below the letter. Even N127 fits a narrow
        // four-column row; the complete channel and note are in the tooltip.
        div()
            .id(("phrase-midi", id))
            .flex()
            .items_center()
            .justify_center()
            .when(stop, |b| {
                b.w(px(84.)).h(px(29.)).flex_shrink_0().gap(px(6.))
            })
            .when(!stop, |b| b.flex_1().min_w_0().flex_col().h(px(40.)))
            .overflow_hidden()
            .cursor_pointer()
            .rounded(px(5.))
            .border_1()
            .border_color(to_gpui_rgb(if armed { color } else { p.arena_seam() }))
            .bg(to_gpui_rgb(if armed {
                pad_tint(p.arena_control(), color, 0.12)
            } else {
                p.arena_control()
            }))
            .hover(move |b| {
                b.bg(to_gpui_rgb(p.arena_control_hover()))
                    .border_color(to_gpui_rgb(color))
            })
            .child(
                div()
                    .text_size(crate::theme::compact_px(if stop { 12. } else { 14. }))
                    .line_height(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(label),
            )
            .child(
                div()
                    .text_size(crate::theme::compact_px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgb(color))
                    .child(status),
            )
            .tooltip(move |window, cx| {
                let tip = owner
                    .upgrade()
                    .map(|owner| {
                        let desk = owner.read(cx);
                        let router = &desk.midi_router;
                        if router.armed_target() == Some(target) {
                            router.learn_issue_hint(english).unwrap_or_else(|| {
                                desk.tr(crate::msg::performance::PLAY_NOTE_CLICK_AGAIN_CANCEL)
                                .into()
                            })
                        } else {
                            router
                                .describe_binding_ui(&target, english)
                                .unwrap_or_else(|| {
                                    desk.tr(crate::msg::performance::CLICK_THEN_PLAY_NOTE).into()
                                })
                        }
                    })
                    .unwrap_or_default();
                Tooltip::new(format!("{} · {tip}", target.label_ui(english))).build(window, cx)
            })
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                cx.stop_propagation();
                if ev.click_count() != 1
                    || !window.is_window_active()
                    || this.midi_routing() != MidiRouting::LearnOnly
                {
                    return;
                }
                if this.maybe_arm_midi(target) {
                    this.focus_handle.focus(window);
                    cx.notify();
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learn_badges_track_only_the_armed_target_and_preserve_existing_notes() {
        let mut router = UserMidiRouter::new();
        let play = MidiTarget::PhrasePlay(0);
        let fill = MidiTarget::PhraseFill(0);
        let route = MidiRouting::LearnOnly;
        assert_eq!(badge(&router, play), Badge::Free);
        router.arm_learn(play);
        assert_eq!(badge(&router, play), Badge::Waiting);
        let _ = router.ingest_routed([0xb0, 7, 64], route);
        assert_eq!(badge(&router, play), Badge::NeedNote);
        let _ = router.ingest_routed([0x9f, 127, 90], route);
        let _ = router.ingest_routed([0x8f, 127, 0], route);
        assert_eq!(badge(&router, play), Badge::Note(127));
        router.arm_learn(fill);
        let _ = router.ingest_routed([0x9f, 127, 90], route);
        assert_eq!(badge(&router, fill), Badge::InUse);
        assert_eq!(badge(&router, play), Badge::Note(127));
        assert_eq!(badge(&router, MidiTarget::PhraseStop), Badge::Free);
        router.cancel_learn();
        assert_eq!(badge(&router, fill), Badge::Free);
    }
}
