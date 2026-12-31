//! A single preview-only control in the existing space beside Deck.
//! Its siblings never move when it appears, disappears, or changes labels.
use super::*;
use crate::workspace::ON_AIR_MIN_HIT_TARGET_PX as TOUCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ticket {
    pad: Pad,
    project: u64,
    assignment: u64,
    serial: u64,
}

// A preview is not a vote. Rotate only ideas the operator actually tried,
// only for this mix and row, and keep this short list strictly in memory.
#[derive(Default)]
pub(super) struct Rotation {
    scope: Option<(u64, usize, usize, Option<Mix>)>,
    tried: Vec<Pad>,
}

impl Rotation {
    fn scope(ws: &StudioWorkspace, mix: Option<Mix>) -> (u64, usize, usize, Option<Mix>) {
        let a = &ws.arena;
        (a.project_generation, a.active_deck, a.selected_layer, mix)
    }

    fn priority(&self, ws: &StudioWorkspace, mix: Option<Mix>, pad: Pad) -> usize {
        if self.scope != Some(Self::scope(ws, mix)) {
            return 0;
        }
        // Stable min_by_key preserves recommendation order for all unseen pads.
        self.tried
            .iter()
            .position(|p| *p == pad)
            .map_or(0, |i| i + 1)
    }

    fn remember(&mut self, ws: &StudioWorkspace, mix: Option<Mix>, pad: Pad) {
        let scope = Some(Self::scope(ws, mix));
        if self.scope != scope {
            self.scope = scope;
            self.tried.clear();
        }
        self.tried.retain(|p| *p != pad);
        self.tried.push(pad);
        debug_assert!(self.tried.len() <= usize::from(DECK_COLUMNS));
    }
}

fn candidate(ws: &StudioWorkspace, pad: Pad) -> bool {
    let a = &ws.arena;
    if ws.mode != StudioMode::OnAir
        || a.selected_layer != usize::from(pad.0)
        || a.selected_clip == Some(pad)
        || a.take_active
        || a.show_test_card
        || a.blackout
        || a.freeze_hold
        || a.master_opacity <= 0.
        || a.audition.draft.is_some()
        || !(ws.deck_start()..ws.deck_start() + DECK_COLUMNS).contains(&pad.1)
        || !ws.can_trigger_remote_clip(pad.0, pad.1)
        || ws
            .clip_matrix
            .slot(pad.0, pad.1)
            .is_none_or(|slot| slot.active)
    {
        return false;
    }
    let Some(i) = track_index_for_layer(usize::from(pad.0)) else {
        return false;
    };
    let mut route = ws.picture_route();
    route.columns[i] = Some(pad.1);
    route.visible_if(ws, i, None, false)
}

impl Ticket {
    fn new(ws: &StudioWorkspace, pad: Pad, serial: u64) -> Option<Self> {
        if !candidate(ws, pad) {
            return None;
        }
        Some(Self {
            pad,
            serial,
            project: ws.arena.project_generation,
            assignment: ws.clip_matrix.slot(pad.0, pad.1)?.transport.media_epoch,
        })
    }

    fn select(self, ws: &mut StudioWorkspace, serial: u64) -> bool {
        Self::new(ws, self.pad, serial) == Some(self)
            && ws.select_clip_for_preview(self.pad.0, self.pad.1).is_ok()
    }
}

impl VoidCastStudioView {
    pub(super) fn next_allowed(&self) -> bool {
        let a = &self.workspace.arena;
        self.workspace.mode == StudioMode::OnAir
            && self.midi_routing() == MidiRouting::Perform
            && self.drawer.is_none()
            && !a.show_shortcuts
            && !self.beginner_practice
            && !a.take_active
            && a.audition.draft.is_none()
            && !a.show_test_card
            && !a.blackout
            && !a.freeze_hold
            && a.master_opacity > 0.
            && !self.gpu.program_black()
            && !self.gpu.program_fault()
            && !self.gpu.waiting_for_scene()
            && !self.gpu.holding_for_media_failure()
            && matches!(
                self.workspace.track_role(a.selected_layer as u16),
                Some(TrackRole::Material | TrackRole::Overlay)
            )
    }

    pub(super) fn live_candidate(&self, pad: Pad) -> bool {
        self.workspace.mode != StudioMode::OnAir || candidate(&self.workspace, pad)
    }

    fn next_ticket(&self) -> Option<(Ticket, &Recommendation)> {
        let state = &self.recommendations;
        if !state.enabled || state.waiting || state.rows.is_empty() || !self.next_allowed() {
            return None;
        }
        state
            .rows
            .iter()
            .filter_map(|row| {
                // A "less often" clip can stay in Files. Do not put it under
                // an operator's hand as the one suggestion in the live desk.
                if row.reasons.contains(&Why::Less) {
                    return None;
                }
                let &(pad, _) = state
                    .candidates
                    .iter()
                    .find(|(_, a)| a.id == row.asset.id)?;
                if !self.available_pad(pad) || key(self.pad_id(pad)?) != row.asset.id {
                    return None;
                }
                Some((Ticket::new(&self.workspace, pad, state.serial)?, row))
            })
            .min_by_key(|(ticket, _)| {
                state
                    .rotation
                    .priority(&self.workspace, state.previous, ticket.pad)
            })
    }

    pub(in crate::gpui_app) fn live_recommendation(&self, cx: &mut Context<Self>) -> Div {
        let shell = h_flex().flex_1().min_w_0().justify_center();
        let Some((ticket, row)) = self.next_ticket() else {
            return shell;
        };
        let p = self.theme.palette;
        let (l, c) = ticket.pad;
        let track = track_index_for_layer(usize::from(l)).unwrap_or_default() + 1;
        let coord = format!("L{track}·{:02}", c % DECK_COLUMNS + 1);
        let compact = self.window_size.0 < 1110.;
        let label = self.tr(crate::msg::companion::PREVIEW);
        let first = if compact {
            label.to_owned()
        } else {
            format!("{label}  {coord}")
        };
        let second = if compact {
            coord
        } else if self.window_size.0 < 1280. {
            row.asset.label.clone()
        } else {
            format!(
                "{}  ·  {}",
                row.asset.label,
                self.recommendation_reason(row, ticket.pad)
            )
        };
        let id = row.asset.id.clone();
        shell.child(
            v_flex()
                .id(SharedString::from(format!(
                    "assist-live-{l}-{c}-{}",
                    ticket.serial
                )))
                .h(px(TOUCH))
                .w_full()
                .max_w(px(222.))
                .min_w_0()
                .justify_center()
                .items_center()
                .gap(px(1.))
                .px(px(4.))
                .rounded(px(4.))
                .bg(to_gpui_rgb(p.arena_control()))
                .border_1()
                .border_color(to_gpui_rgb(p.arena_seam()))
                .hover(move |el| el.border_color(to_gpui_rgb(p.arena_teal_bright())))
                .cursor_pointer()
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .child(first),
                )
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(px(10.))
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(second),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() > 1
                        || !this
                            .next_ticket()
                            .is_some_and(|(check, r)| check == ticket && r.asset.id == id)
                    {
                        return;
                    }
                    if ticket.select(&mut this.workspace, this.recommendations.serial) {
                        let state = &mut this.recommendations;
                        state
                            .rotation
                            .remember(&this.workspace, state.previous, ticket.pad);
                        cx.notify();
                    }
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn desk() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.enter_on_air().unwrap();
        ws.arena.selected_layer = 0;
        ws
    }

    #[test]
    fn live_ideas_rotate_through_the_row_and_start_fresh_for_a_new_mix() {
        let mut ws = desk();
        let mut rotation = Rotation::default();
        let mix = Some([Some(6), None, None, None]);
        let first = [1, 3, 4, 2];
        let mut picks = Vec::new();
        for _ in 0..12 {
            let next = first
                .into_iter()
                .filter_map(|c| Ticket::new(&ws, (0, c), 42))
                .min_by_key(|t| rotation.priority(&ws, mix, t.pad))
                .unwrap();
            assert!(next.select(&mut ws, 42));
            picks.push(next.pad.1);
            rotation.remember(&ws, mix, next.pad);
        }
        assert_eq!(picks, first.repeat(3));
        assert_eq!(rotation.tried.len(), 4);
        assert_eq!(
            rotation.priority(&ws, Some([Some(7), None, None, None]), (0, 1)),
            0
        );
        assert_eq!(rotation.priority(&ws, mix, (0, 1)), 1);
        ws.arena.active_deck += 1;
        assert_eq!(rotation.priority(&ws, mix, (0, 1)), 0);
        assert!(!ws.arena.take_active);
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
    }

    #[test]
    fn even_in_direct_mode_an_idea_only_updates_preview() {
        let mut ws = desk();
        let t = Ticket::new(&ws, (0, 1), 9).unwrap();
        let before = ws.clip_matrix.active_slot_per_layer.clone();
        let generation = ws.running_slot(0).unwrap().transport.generation;
        assert!(!t.select(&mut ws, 10));
        assert!(t.select(&mut ws, 9));
        assert!(!t.select(&mut ws, 9));
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        assert!(!ws.arena.take_active);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, before);
        assert_eq!(ws.running_slot(0).unwrap().transport.generation, generation);
    }

    #[test]
    fn live_ideas_never_jump_pages_lanes_or_supersede_take() {
        let mut ws = desk();
        let t = Ticket::new(&ws, (0, 1), 13).unwrap();
        assert!(Ticket::new(&ws, (0, 0), 13).is_none());
        assert!(Ticket::new(&ws, (1, 0), 13).is_none());
        for i in 0..8 {
            let mut changed = ws.clone();
            match i {
                0 => changed.arena.selected_layer = 1,
                1 => changed.arena.active_deck = 1,
                2 => changed.arena.blackout = true,
                3 => changed.arena.take_active = true,
                4 => changed.arena.layer_strips[0].bypassed = true,
                5 => {
                    changed
                        .clip_matrix
                        .slot_mut(0, 1)
                        .unwrap()
                        .transport
                        .media_epoch += 1
                }
                6 => changed.arena.project_generation += 1,
                _ => changed.arena.master_opacity = 0.,
            }
            assert!(!t.select(&mut changed, 13));
            assert_eq!(changed.arena.selected_clip, ws.arena.selected_clip);
            assert_eq!(changed.arena.take_active, i == 3);
        }
        ws.arena.show_test_card = true;
        assert!(!t.select(&mut ws, 13));
    }
}
