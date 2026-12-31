//! A measured suggestion is not a command. Only the operator's click can
//! change the selected clip, and never while it is feeding an output.
use super::*;
use crate::{
    playback::VideoGain,
    workspace::{ClipSlot, ClipTransport},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Target {
    pad: (u16, u16),
    project: u64,
    media: u64,
    generation: u64,
    active: bool,
    applied: Option<u16>,
}

impl Target {
    fn capture(ws: &StudioWorkspace, outputs: bool) -> Option<Self> {
        // Includes the TAKE queue, deck, project mode, Learn and private FX edits.
        let pad = ws.pad_address(None).ok()?;
        let slot = ws.clip_matrix.slot(pad.0, pad.1)?;
        if ws.arena.edit_pad.is_some()
            || ws.arena.selected_clip != Some(pad)
            || ws.tally.on_air
            || ws.tally.structural_locked
            || !slot.has_media
            || slot.media_path.is_none()
            || slot.offline_path.is_some()
            || slot.manual_only()
            || slot.effect_clip.is_some()
            || slot.shader_kind.is_some()
            || !ws.slot_role_compatible(pad.0, pad.1)
            || (outputs
                && (slot.active
                    || ws
                        .clip_matrix
                        .active_slot_per_layer
                        .get(usize::from(pad.0))
                        .copied()
                        .flatten()
                        == Some(slot.id)))
        {
            return None;
        }
        Some(Self {
            pad,
            project: ws.arena.project_generation,
            media: slot.transport.media_epoch,
            generation: slot.transport.generation,
            active: slot.active,
            applied: slot.transport.video_gain_pct,
        })
    }

    fn apply(
        self,
        ws: &mut StudioWorkspace,
        outputs: bool,
        offered: Option<VideoGain>,
        value: Option<u16>,
    ) -> bool {
        if self.applied == value || Self::capture(ws, outputs) != Some(self) {
            return false;
        }
        if value.is_some_and(|pct| {
            offered != Some(VideoGain::Ready(pct))
                || !ClipTransport::VIDEO_GAIN_RANGE.contains(&pct)
        }) {
            return false;
        }
        let Some(slot) = ws.clip_matrix.slot_mut(self.pad.0, self.pad.1) else {
            return false;
        };
        slot.transport.video_gain_pct = value;
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn picture_gain_row(
        &self,
        slot: &ClipSlot,
        serial: u64,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let current = slot.transport.video_gain_pct;
        let reading = self.gpu.video_gain(slot);
        let outputs = self.has_outputs();
        let target =
            Target::capture(&self.workspace, outputs).filter(|_| self.inspector_editable());
        let (suggestion, pct) = match reading {
            Some(VideoGain::Ready(pct)) => {
                (format!("{} {pct}%", self.tr(crate::msg::shared::AUTO)), Some(pct))
            }
            Some(VideoGain::Dark) => (
                self.tr(crate::msg::clips::WAITING_DETAIL).to_owned(),
                None,
            ),
            None if self
                .gpu
                .media_retry_error((slot.layer, slot.column))
                .is_some() =>
            {
                (self.tr(crate::msg::clips::RELOAD_CLIP).to_owned(), None)
            }
            None => (self.tr(crate::msg::clips::METERING).to_owned(), None),
        };
        let title = self.tr(crate::msg::clips::VIDEO_GAIN);
        let applied = current
            .map(|v| format!("{v}%"))
            .unwrap_or_else(|| self.tr(crate::msg::shared::OFF).to_owned());
        let help = if outputs && slot.active {
            self.tr(crate::msg::clips::CLIP_LIVE_SWITCH_AWAY_BEFORE_EDITING)
        } else if target.is_none() {
            self.tr(crate::msg::clips::SELECT_CLIP_EDIT_MODE_ADJUST_ITS)
        } else {
            self.tr(crate::msg::clips::APPLY_SUGGESTED_GAIN_ONCE_NO_FRAME)
        };
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .px(px(7.))
            .py(px(3.))
            .gap(px(4.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(crate::theme::compact_px(11.))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(format!("{title} · {applied}")),
            );
        for (id, label, value, available) in [
            ("clip-auto-picture-gain", suggestion, pct, pct.is_some()),
            (
                "clip-reset-picture-gain",
                self.tr(crate::msg::shared::RESET).to_owned(),
                None,
                current.is_some(),
            ),
        ] {
            let selected = value.is_some() && value == current;
            let mut button = clip_key(id, label, selected, p)
                .h(px(21.))
                .px(px(5.))
                .flex_shrink_0()
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(help).build(window, cx)
                });
            if let Some(owner) = target.filter(|_| available && !selected) {
                button = button.on_click(cx.listener(move |v, _, window, cx| {
                    if !window.is_window_active()
                        || !v.inspector_editable()
                        || gestures::Controls::new(v, cx).serial != serial
                    {
                        return;
                    }
                    let offered = v
                        .workspace
                        .clip_matrix
                        .slot(owner.pad.0, owner.pad.1)
                        .and_then(|s| v.gpu.video_gain(s));
                    let outputs = v.has_outputs();
                    if owner.apply(&mut v.workspace, outputs, offered, value) {
                        v.focus_handle.focus(window);
                        cx.notify();
                    }
                }));
            } else {
                button = button.cursor_default().when(!selected, |b| b.opacity(0.62));
            }
            row = row.child(button);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn video(ws: &mut StudioWorkspace, col: u16) {
        ws.assign_slot_media(
            0,
            col,
            "original.mov".into(),
            "Video".into(),
            "H264".into(),
            (10, 10),
        )
        .unwrap();
    }

    #[test]
    fn video_gain_is_explicit_reversible_and_never_seeks_or_triggers() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let live = ws.clip_transport((0, 0)).unwrap();
        video(&mut ws, 2);
        let original = ws.clip_transport((0, 2)).unwrap();
        let target = Target::capture(&ws, true).unwrap();
        let reading = Some(VideoGain::Ready(152));
        assert!(!target.apply(&mut ws, true, None, Some(152)));
        assert!(!target.apply(&mut ws, true, reading, Some(151)));
        assert!(target.apply(&mut ws, true, reading, Some(152)));
        let mut expected = original;
        expected.video_gain_pct = Some(152);
        assert_eq!(ws.clip_transport((0, 2)), Some(expected));
        assert_eq!(ws.clip_transport((0, 0)), Some(live));
        assert!(
            Target::capture(&ws, true)
                .unwrap()
                .apply(&mut ws, true, None, None)
        );
        assert_eq!(ws.clip_transport((0, 2)), Some(original));
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
    }

    #[test]
    fn video_gain_clone_keeps_the_correction_but_resets_independently() {
        let mut ws = StudioWorkspace::new();
        video(&mut ws, 6);
        let reading = Some(VideoGain::Ready(140));
        assert!(Target::capture(&ws, false).unwrap().apply(&mut ws, false, reading, Some(140)));
        let copy = ws.duplicate_selected().unwrap();
        assert_eq!(ws.clip_transport(copy).unwrap().video_gain_pct, Some(140));
        assert!(Target::capture(&ws, false).unwrap().apply(&mut ws, false, None, None));
        assert_eq!(ws.clip_transport(copy).unwrap().video_gain_pct, None);
        assert_eq!(ws.clip_transport((0, 6)).unwrap().video_gain_pct, Some(140));
    }

    #[test]
    fn video_gain_rejects_stale_measurements_take_and_live_outputs() {
        let mut ws = StudioWorkspace::new();
        video(&mut ws, 2);
        let old = Target::capture(&ws, false).unwrap();
        let reading = Some(VideoGain::Ready(144));
        video(&mut ws, 2);
        assert!(!old.apply(&mut ws, false, reading, Some(144)));
        let current = Target::capture(&ws, false).unwrap();
        ws.arena.take_target = Some((0, 2));
        assert!(!current.apply(&mut ws, false, reading, Some(144)));
        ws.arena.take_target = None;
        ws.trigger_clip_live(0, 2).unwrap();
        assert!(!current.apply(&mut ws, false, reading, Some(144)));
        let live = Target::capture(&ws, false).unwrap();
        assert!(!live.apply(&mut ws, true, reading, Some(144)));
        assert!(Target::capture(&ws, true).is_none());
        assert_eq!(ws.clip_transport((0, 2)).unwrap().video_gain_pct, None);
    }
}
