//! Read-only guidance for an empty Preview. MIDI input and learning still
//! belong to the regular MIDI panel and router.
use super::*;
use crate::real_midi::{MidiLearnIssue, DRUM_PADS};

impl VoidCastStudioView {
    // A pad may hold a different effect now. Match its face, not its factory name.
    fn coach_target(&self, target: MidiTarget) -> String {
        let MidiTarget::DrumPad(index) = target else {
            return target.label_ui(self.prefs.english);
        };
        let Some(pad) = DRUM_PADS.get(index) else {
            return target.label_ui(self.prefs.english);
        };
        let name = self
            .bound_drum_effect(index)
            .and_then(|id| self.desk_copy().browser_effects.get(usize::from(id)))
            .map(|effect| effect.0)
            .map(|name| {
                if self.prefs.english {
                    name
                } else {
                    name.split_whitespace().next().unwrap_or(name)
                }
            })
            .unwrap_or_else(|| pad.label(self.prefs.english));
        format!("{} · {name}", pad.key)
    }

    pub(super) fn midi_coach(&self) -> Div {
        let p = self.theme.palette;
        let input = self.midi_host.active_input_name();
        let has_ports = !self.midi_ports.inputs.is_empty();
        let device: SharedString = match input {
            Some(name) => name.to_owned().into(),
            None if has_ports => self.tr(crate::msg::outputs::NO_INPUT_SELECTED).into(),
            None => self.tr(crate::msg::outputs::NO_MIDI_INPUT).into(),
        };
        let armed = self.midi_router.armed_target();
        let issue = self.midi_router.learn_issue();
        let title: SharedString = match armed {
            Some(target) => {
                format!("{} · {}", self.tr(crate::msg::outputs::MAP), self.coach_target(target)).into()
            }
            None if input.is_some() => self.tr(crate::msg::outputs::PICK_CONTROL).into(),
            None if has_ports => self.tr(crate::msg::outputs::CHOOSE_CONTROLLER).into(),
            None => self.tr(crate::msg::outputs::CONNECT_CONTROLLER).into(),
        };
        let detail = if let Some(MidiLearnIssue::InUse(owner)) = issue {
            Some(format!(
                "{}{}",
                self.tr(crate::msg::outputs::USE),
                self.coach_target(owner)
            ))
        } else {
            armed
                .and_then(|target| self.midi_router.describe_binding(&target))
                .map(|binding| format!("{} · {binding}", self.tr(crate::msg::shared::CURRENT)))
        };
        let hint = match (input, armed, issue) {
            (None, Some(_), _) if !has_ports => {
                self.tr(crate::msg::outputs::CONNECT_MIDI_CONTROLLER)
            }
            (None, _, _) => self.tr(crate::msg::outputs::SELECT_INPUT_UNDER_MIDI),
            (_, None, _) => self.tr(crate::msg::outputs::TRY_PAD_FADER_CLIP),
            (_, _, Some(MidiLearnIssue::InUse(_))) => {
                self.tr(crate::msg::outputs::TRY_ANOTHER_CONTROL)
            }
            (_, _, Some(MidiLearnIssue::NeedNote)) => {
                self.tr(crate::msg::outputs::SEND_MIDI_NOTE_NOT_CC)
            }
            (_, Some(target), _) => midi_learn_gesture(target, self.prefs.english),
        };
        let accent = if issue.is_some() || input.is_none() {
            p.arena_amber_text()
        } else {
            p.arena_teal_bright()
        };
        // The small horizontal dock has about 210 × 100 px. Keep the device
        // and binding off the target line and leave two lines for gestures.
        v_flex()
            .w_full()
            .min_w_0()
            .max_w(px(320.))
            .px(px(10.))
            .gap(px(3.))
            .text_size(crate::theme::compact_px(12.))
            .line_height(px(16.))
            .text_color(to_gpui_rgb(p.arena_muted()))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(5.))
                    .child(icon_svg(
                        "icons/midi.svg",
                        px(14.),
                        if input.is_some() {
                            p.arena_teal_bright()
                        } else {
                            p.arena_amber_text()
                        },
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(device))
                    .child(div().flex_shrink_0().child(self.tr(crate::msg::outputs::M_BACK))),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .line_height(px(20.))
                    .text_size(crate::theme::ui_px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(title),
            )
            .when_some(detail, |col, text| {
                col.child(
                    div()
                        .w_full()
                        .truncate()
                        .text_color(to_gpui_rgb(
                            if matches!(issue, Some(MidiLearnIssue::InUse(_))) {
                                p.arena_amber_text()
                            } else {
                                p.arena_muted()
                            },
                        ))
                        .child(text),
                )
            })
            .child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .text_color(to_gpui_rgb(accent))
                    .child(hint),
            )
    }
}
