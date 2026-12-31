//! Only a picture-layer inspector edits the session-only beat effect.
//! Editing the target/depth while stopped must not write to Program.
use super::*;
use crate::workspace::{AudioReaction, AudioReactionMode as Mode};

pub(super) fn picture_layer(ws: &StudioWorkspace, layer: u16) -> bool {
    STAGE_LAYERS.contains(&layer)
        && matches!(
            ws.track_role(layer),
            Some(TrackRole::Material | TrackRole::Overlay | TrackRole::Lyrics)
        )
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Draft {
    project: u64,
    selected: usize,
    layer: u16,
    role: TrackRole,
    amount: f32,
    mode: Option<Mode>,
}
#[derive(Clone, Copy)]
enum Change {
    Layer(u16, TrackRole),
    Amount(f32),
    Mode(Option<Mode>),
}

impl Draft {
    fn read(ws: &StudioWorkspace, stored: Option<Self>) -> Option<Self> {
        let active = ws.arena.audio_reaction;
        let project = ws.arena.project_generation;
        let selected = ws.arena.selected_layer;
        let saved = stored.filter(|x| {
            x.project == project
                && x.selected == selected
                && picture_layer(ws, x.layer)
                && ws.track_role(x.layer) == Some(x.role)
        });
        let (layer, amount, mode) = if let Some(x) = active {
            (x.layer, x.amount, Some(x.mode))
        } else if let Some(prev) = saved {
            (prev.layer, prev.amount, None)
        } else {
            (
                std::iter::once(selected as u16)
                    .chain(STAGE_LAYERS)
                    .find(|&l| picture_layer(ws, l))?,
                0.6,
                None,
            )
        };
        Some(Self {
            project,
            selected,
            layer,
            role: ws.track_role(layer)?,
            amount,
            mode,
        })
    }

    fn edit(mut self, ws: &mut StudioWorkspace, stored: &mut Option<Self>, change: Change) -> bool {
        // A menu can outlive a project, role or new selection. Never redirect
        // the operator's click to a different layer than the one displayed.
        if Some(self) != Self::read(ws, *stored) {
            return false;
        }
        match change {
            Change::Layer(l, role) if picture_layer(ws, l) && ws.track_role(l) == Some(role) => {
                self.layer = l;
                self.role = role;
            }
            Change::Amount(v) if (0.0..=1.0).contains(&v) => self.amount = v,
            Change::Mode(m) => self.mode = m,
            _ => return false,
        }
        if self.mode.is_some() && !picture_layer(ws, self.layer) {
            return false;
        }
        *stored = Some(self);
        ws.arena.audio_reaction = self.mode.map(|mode| AudioReaction {
            layer: self.layer,
            mode,
            amount: self.amount,
        });
        true
    }
}

impl VoidCastStudioView {
    fn adjust_reaction(&mut self, current: Draft, change: Change, cx: &mut Context<Self>) {
        if !self.audio_edit_allowed() {
            return;
        }
        if current.edit(&mut self.workspace, &mut self.reaction_draft, change) {
            if matches!(change, Change::Mode(None)) {
                self.gpu.set_practice_pulse(None);
            }
        } else {
            self.flash(self.tr(crate::msg::reaction::BEAT_SETTINGS_CHANGED_CHOOSE_AGAIN));
        }
        cx.notify();
    }

    pub(super) fn render_layer_audio_response(&self, cx: &mut Context<Self>) -> Div {
        let ws = &self.workspace;
        let layer = ws.arena.selected_layer as u16;
        if ws.mode != StudioMode::Authoring
            || self.midi_routing() != MidiRouting::Perform
            || !picture_layer(ws, layer)
        {
            return div();
        }
        let Some(current) = Draft::read(ws, self.reaction_draft) else {
            return div();
        };
        let mut card = v_flex()
            .w_full()
            .gap(px(5.))
            .p(px(8.))
            .child(self.heading(self.tr(crate::msg::reaction::AUDIO_REACTION)));
        if current.layer == layer {
            return card.child(self.render_reaction_settings(current, cx));
        }
        // Never redirect a live effect by merely inspecting another layer.
        // Do not display controls for the previous layer under the new title.
        let Some(role) = ws.track_role(layer) else {
            return div();
        };
        let Some(index) = STAGE_LAYERS.iter().position(|&id| id == current.layer) else {
            return div();
        };
        let num = index + 1;
        let caption = if current.mode.is_some() {
            card = card.child(self.body_text(crate::msg::reaction::ACTIVE_L_MOVING_CHANGES_PROGRAM_NOW!(self.prefs.english, num = num)));
            self.tr(crate::msg::reaction::MOVE_LAYER)
        } else {
            self.tr(crate::msg::reaction::SET_UP_LAYER)
        };
        card.child(
            self.keycap("picture-audio-target", caption, false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.adjust_reaction(current, Change::Layer(layer, role), cx);
                })),
        )
    }

    fn render_reaction_settings(
        &self,
        current: Draft,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = || h_flex().items_center().flex_wrap().gap(px(4.));
        let label = |text: &'static str| self.body_text(text).text_size(px(12.));
        let show_ceiling = matches!(current.mode, Some(Mode::Zoom | Mode::Both));
        let mut strength = row().child(label(if show_ceiling {
            self.tr(crate::msg::reaction::MAX_ZOOM)
        } else {
            self.tr(crate::msg::reaction::DEPTH)
        }));
        for (i, (amount, name)) in [
            (0.3, self.tr(crate::msg::reaction::LOW)),
            (0.6, self.tr(crate::msg::shared::MID)),
            (1., self.tr(crate::msg::reaction::HIGH)),
        ]
        .into_iter()
        .enumerate()
        {
            let text = if show_ceiling {
                format!("{name} +{:.0}%", amount * 70.)
            } else {
                name.to_owned()
            };
            strength = strength.child(
                self.keycap(
                    format!("picture-amt-{i}"),
                    text,
                    (amount - current.amount).abs() < 0.001,
                )
                .px(px(7.))
                .text_size(px(12.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.adjust_reaction(current, Change::Amount(amount), cx)
                })),
            );
        }
        let mut modes = row().child(label(self.tr(crate::msg::reaction::REACT)));
        for (i, (mode, text)) in [
            (None, self.tr(crate::msg::shared::OFF)),
            (Some(Mode::Zoom), self.tr(crate::msg::shared::ZOOM)),
            (Some(Mode::Glow), self.tr(crate::msg::reaction::GLOW)),
            (Some(Mode::Both), self.tr(crate::msg::reaction::BOTH)),
        ]
        .into_iter()
        .enumerate()
        {
            modes = modes.child(
                self.keycap(format!("picture-react-{i}"), text, current.mode == mode)
                    .px(px(7.))
                    .text_size(px(12.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.adjust_reaction(current, Change::Mode(mode), cx)
                    })),
            );
        }
        let p = self.theme.palette;
        let (note, color) = if current.mode.is_some() {
            (
                self.tr(crate::msg::reaction::EDITS_AFFECT_PROGRAM_NOW),
                p.arena_amber(),
            )
        } else {
            (
                self.tr(crate::msg::reaction::CHOOSE_EFFECT_APPLY_PROGRAM),
                p.arena_muted(),
            )
        };
        v_flex()
            .w_full()
            .gap(px(5.))
            .child(strength)
            .child(
                row()
                    .w_full()
                    .gap(px(9.))
                    .child(modes)
                    .child(label(note).text_color(to_gpui_rgb(color))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layer_and_depth_can_be_staged_before_activation_and_preserved_when_stopped() {
        let mut ws = StudioWorkspace::new();
        let mut saved = None;
        let third = ws.track_role(3).unwrap();
        for change in [Change::Layer(3, third), Change::Amount(0.3)] {
            assert!(Draft::read(&ws, saved)
                .unwrap()
                .edit(&mut ws, &mut saved, change));
            assert!(ws.arena.audio_reaction.is_none());
        }
        let ready = Draft::read(&ws, saved).unwrap();
        assert!(ready.edit(&mut ws, &mut saved, Change::Mode(Some(Mode::Zoom))));
        assert_eq!(
            ws.arena.audio_reaction,
            Some(AudioReaction {
                layer: 3,
                mode: Mode::Zoom,
                amount: 0.3
            })
        );
        assert!(!ready.edit(&mut ws, &mut saved, Change::Mode(Some(Mode::Both))));
        let live = Draft::read(&ws, saved).unwrap();
        assert!(live.edit(&mut ws, &mut saved, Change::Mode(None)));
        assert_eq!(ws.arena.audio_reaction, None);
        assert_eq!(Draft::read(&ws, saved), Some(ready));
    }
    #[test]
    fn inspecting_another_picture_layer_does_not_move_a_live_reaction() {
        let mut ws = StudioWorkspace::new();
        ws.arena.selected_layer = 0;
        let mut saved = None;
        let current = Draft::read(&ws, saved).unwrap();
        assert!(current.edit(&mut ws, &mut saved, Change::Mode(Some(Mode::Zoom))));
        ws.arena.selected_layer = 3;
        let visible = Draft::read(&ws, saved).unwrap();
        assert_eq!(visible.layer, 0);
        assert_eq!(ws.arena.audio_reaction.unwrap().layer, 0);
        let target = Change::Layer(3, ws.track_role(3).unwrap());
        ws.arena.selected_layer = 1;
        assert!(!visible.edit(&mut ws, &mut saved, target));
        assert_eq!(ws.arena.audio_reaction.unwrap().layer, 0);
        ws.arena.selected_layer = 3;
        assert!(visible.edit(&mut ws, &mut saved, target));
        assert_eq!(ws.arena.audio_reaction.unwrap().layer, 3);
    }

    #[test]
    fn old_controls_cannot_switch_another_project_or_an_audio_track() {
        let mut ws = StudioWorkspace::new();
        let mut saved = None;
        let old = Draft::read(&ws, saved).unwrap();
        let role = ws.track_role(3).unwrap();
        ws.set_track_role(3, TrackRole::Audio).unwrap();
        assert!(!old.edit(&mut ws, &mut saved, Change::Layer(3, role)));
        assert!(!old.edit(&mut ws, &mut saved, Change::Layer(2, role)));
        assert!(!old.edit(&mut ws, &mut saved, Change::Amount(f32::NAN)));
        let mut fresh = StudioWorkspace::new();
        assert!(!old.edit(&mut fresh, &mut saved, Change::Mode(Some(Mode::Glow))));
        assert_eq!(fresh.arena.audio_reaction, None);
    }
}
