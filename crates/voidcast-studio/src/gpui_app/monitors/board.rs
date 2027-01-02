//! Scene review borrows the lower dock, not a playback bus. The four tiles
//! are cached posters. A foreground column can run silently in the private
//! review worker. Neither its pixels nor its transports can go to Program.
//! Only an explicit, still-current button can hand a column to the real GO.
mod reprise;
use super::launch::{BeatWait, hit_after};
use super::*;
use crate::gpu_preview::SketchError;
use crate::gpui_app::metronome::DeskBeat;
use crate::workspace::column_check::{ColumnCheck, LaneAction, LaneCheck};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Block {
    Invalid,
    Missing,
    Hidden,
    Cover,
    Input,
    Loading,
    Unreadable,
    RetryLive,
    AwaitFrame,
    Spout(u16),
    RenderFault,
}

impl Block {
    fn label(self, en: bool) -> &'static str {
        let (zh, english) = match self {
            Self::Invalid => crate::msg::shared::NO_PLAYABLE_VISUAL,
            Self::Missing => crate::msg::shared::RELINK_MISSING_FILES_FIRST,
            Self::Hidden => crate::msg::shared::NO_PICTURE_CHECK_BYPASS_SOLO_FADERS,
            Self::Cover => crate::msg::shared::RELEASE_BLACKOUT_FREEZE_TEST_CARD,
            Self::Input => crate::msg::shared::RELEASE_LIVE_INPUT_TARGET_LAYER,
            Self::Loading => crate::msg::shared::WAITING_CURRENT_SCENE,
            Self::RenderFault => crate::msg::shared::WAIT_PROGRAM_RECOVER,
            Self::Unreadable => crate::msg::outputs::SELECT_FAILED_TILE_RETRY_PREVIEW,
            Self::RetryLive => crate::msg::outputs::RETRY_PLAYING_PAD_GRID,
            Self::AwaitFrame => crate::msg::outputs::WAITING_RETAINED_PAD,
            Self::Spout(_) => crate::msg::outputs::SPOUT_WAITING_STOP_RECEIVING_FIRST,
        };
        if en { english } else { zh }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Review {
    check: ColumnCheck,
    outputs: on_air::Sessions,
    failed: [bool; 4],
    block: Option<Block>,
}

impl Review {
    fn gate(
        check: &ColumnCheck,
        output: bool,
        covered: bool,
        loading: bool,
        failed: [bool; 4],
    ) -> Option<Block> {
        use LaneAction::*;
        if check.lanes.iter().any(|l| l.action == Offline) {
            return Some(Block::Missing);
        }
        if !check.valid {
            return Some(Block::Invalid);
        }
        if failed.iter().zip(check.lanes).any(|(&bad, lane)| {
            bad && (lane.action == KeepRunning
                || (lane.action == Launch && lane.current == check.target(&lane)))
        }) {
            return Some(Block::RetryLive);
        }
        if failed.contains(&true) {
            return Some(Block::Unreadable);
        }
        if check.lanes.iter().any(LaneCheck::waiting_to_continue) {
            return Some(Block::AwaitFrame);
        }
        if check.lanes.iter().any(|l| l.changed && l.capture.is_some()) {
            return Some(Block::Input);
        }
        if covered {
            return Some(Block::Cover);
        }
        if loading {
            return Some(Block::Loading);
        }
        // The review promises a picture. Do not silently replace it with
        // invisible layers, even at the start of a set with no old picture.
        if !check.can_launch(output) || !check.lanes.iter().any(|l| l.visible) {
            return Some(Block::Hidden);
        }
        None
    }
    fn tile_action(&self, index: usize) -> Option<Action> {
        let lane = self.check.lanes.get(index)?;
        if lane.action != LaneAction::Launch {
            return None;
        }
        if self.failed[index] {
            // Retrying the running file would alter Program, not just Preview.
            return (lane.current != self.check.target(lane)).then_some(Action::Retry(lane.layer));
        }
        Some(Action::Single(lane.layer))
    }

    fn spout_wait(check: &ColumnCheck, reserved: Option<u16>) -> Option<Block> {
        reserved
            .filter(|&layer| {
                check.reprise.is_some()
                    || check
                        .lanes
                        .iter()
                        .any(|lane| lane.layer == layer && lane.changed)
            })
            .map(Block::Spout)
    }

    fn ready(&self, now: &Self) -> bool {
        self.block.is_none() && self == now
    }
}

pub(super) struct Board {
    seen: Review,
    waiting: Option<BeatWait>,
    shift: bool,
    sketch: Option<u64>,
}

impl Board {
    pub(super) fn pending(&self) -> bool {
        self.waiting.is_some()
    }
    fn new(seen: Review) -> Self {
        Self {
            seen,
            waiting: None,
            shift: false,
            sketch: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Close,
    Now,
    Next,
    Cancel,
    Single(u16),
    Retry(u16),
    Sketch,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Button(u64, Action);

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn board_column(&self) -> Option<u16> {
        let check = &self.launch.board.as_ref()?.seen.check;
        check.reprise.is_none().then_some(check.column)
    }

    // A gesture on the next grid cell takes precedence over a pending
    // quantized action, even if the next beat lands before mouse-up.
    pub(in crate::gpui_app) fn cancel_take_on_press(&mut self) {
        if let Some(board) = &mut self.launch.board {
            if board.waiting.take().is_some() {
                self.launch.revision = self.launch.revision.wrapping_add(1);
            }
        } else if self.launch.pending() {
            self.launch.clear();
        }
    }

    fn column_available(&self, col: u16) -> bool {
        let a = &self.workspace.arena;
        self.launch_allowed()
            && !self.beginner_practice
            && !self.coach.active
            && !self.focused_editor()
            && !self.selecting()
            && !self.phrase_strip_open()
            && !self.gpu.phrase_auditioning()
            && !a.take_active
            && a.audition.draft.is_none()
            && col / DECK_COLUMNS == self.workspace.deck_start() / DECK_COLUMNS
    }


    fn review(&self, col: u16) -> Review {
        self.review_check(self.workspace.column_check(col, self.picture_signals()))
    }

    fn recheck(&self, plan: &ColumnCheck) -> Option<Review> {
        match plan.reprise {
            Some(value) => self
                .workspace
                .reprise_check(value, self.picture_signals())
                .map(|c| self.review_check(c)),
            None => Some(self.review(plan.column)),
        }
    }

    fn review_check(&self, check: ColumnCheck) -> Review {
        let ws = &self.workspace;
        let a = &ws.arena;
        let failed = check.lanes.map(|lane| {
            let Some(col) = check.target(&lane) else {
                return false;
            };
            let key = (lane.layer, col);
            if !ws
                .clip_matrix
                .slot(key.0, key.1)
                .is_some_and(|s| s.media_path.is_some())
            {
                return false;
            }
            match lane.action {
                LaneAction::Launch => self.gpu.media_retry_error(key).is_some(),
                LaneAction::KeepRunning => self.gpu.media_error(key).is_some(),
                _ => false,
            }
        });
        let block = if self.gpu.program_fault() {
            Some(Block::RenderFault)
        } else if let Some(input) = Review::spout_wait(&check, self.waiting_spout_layer()) {
            Some(input)
        } else {
            Review::gate(
                &check,
                self.has_outputs(),
                a.blackout || a.show_test_card || a.freeze_hold,
                self.gpu.waiting_for_scene(),
                failed,
            )
        };
        Review {
            check,
            outputs: self.output_sessions(),
            failed,
            block,
        }
    }

    pub(in crate::gpui_app) fn inspect_column(&mut self, col: u16) {
        if !self.column_available(col) || !self.workspace.preview_storyboard() {
            let a = &self.workspace.arena;
            self.flash(if a.take_active {
                self.tr(crate::msg::outputs::WAIT_TRANSITION_FINISH)
            } else if a.audition.draft.is_some() {
                self.tr(crate::msg::outputs::FINISH_FX_PREVIEW_REVIEW_COLUMN)
            } else {
                self.tr(crate::msg::outputs::RETURN_PAD_GRID_FIRST)
            });
            return;
        }
        self.launch.clear();
        self.gpu.stop_sketch();
        let mut board = Board::new(self.review(col));
        if self.column_motion_allowed(&board.seen) {
            // A blocked review or unsupported input keeps the layer cards.
            board.sketch = self.start_board_monitor(&board.seen).ok();
        }
        self.launch.board = Some(Box::new(board));
    }

    fn column_motion_allowed(&self, review: &Review) -> bool {
        self.motion_allowed()
            && !self.on_air_hold.armed()
            && !self.auto_previewing()
            && !self.auto_live()
            && !self.auto_live_armed()
            && self.command_surface.is_none()
            && self.drawer.is_none()
            && review.block.is_none()
            && review.check.reprise.is_none()
    }

    fn start_board_monitor(&mut self, review: &Review) -> Result<u64, SketchError> {
        let now = Instant::now();
        if self.column_motion_allowed(review) {
            self.gpu.start_column_motion(&self.workspace, review.check, self.elapsed_sec, now)
        } else {
            self.gpu.start_sketch(&self.workspace, review.check, self.elapsed_sec, now)
        }
    }

    fn board_current(&self, check: &ColumnCheck) -> bool {
        let deck = if check.reprise.is_some() {
            self.workspace.deck_start()
        } else {
            check.column
        };
        self.column_available(deck)
            && self.workspace.arena.selected_clip.is_none()
            && self.workspace.edit_pad().is_none()
    }

    pub(super) fn poll_board(&mut self, beat: DeskBeat, now: Instant) {
        let Some(board) = self.launch.board.as_ref() else {
            self.gpu.stop_sketch();
            return;
        };
        let check = board.seen.check;
        // Opening the assistant is safe for inspection, never for an
        // unattended take. Validate the target again after it is dismissed.
        if !self.board_current(&check) {
            self.gpu.stop_sketch();
            self.launch.clear();
            return;
        }
        // Never retarget a reservation. Updating the strip after an ordinary
        // switch is safe only when all the old buttons have expired.
        let Some(next) = self.recheck(&check) else {
            self.launch.clear();
            self.gpu.stop_sketch();
            self.flash(self.tr(crate::msg::outputs::PROGRAM_CHANGED_REPRISE_CLOSED));
            return;
        };
        let pending = board.waiting;
        let changed = board.seen != next;
        if changed
            || pending.is_some_and(|wait| {
                !wait.fresh(now)
                    || beat == DeskBeat::Discontinuity
                    || self.command_surface.is_some()
            })
        {
            self.launch.clear();
            self.gpu.stop_sketch();
            self.launch.board = Some(Box::new(Board::new(next)));
            if pending.is_some() {
                self.flash(self.tr(crate::msg::outputs::QUEUED_TAKE_CANCELLED_CHECK_LAYERS_AGAIN));
            }
            return;
        }
        if let Some(board) = self.launch.board.as_ref() {
            if let Some(id) = board.sketch {
                if self.gpu.column_motion(id).is_some() && !self.column_motion_allowed(&board.seen) {
                    self.cancel_take_on_press();
                    self.end_board_sketch();
                    return;
                }
                let result = self.gpu.poll_sketch(
                    &self.workspace,
                    &board.seen.check,
                    id,
                    self.elapsed_sec,
                    now,
                );
                if let Err(err) = result {
                    let queued = board.pending();
                    // A changed image must not leave a queued action behind.
                    self.cancel_take_on_press();
                    self.end_board_sketch();
                    if queued {
                        self.flash(self.tr(crate::msg::outputs::SKETCH_CHANGED_BEAT_CANCELLED));
                    } else {
                        self.sketch_error(err);
                    }
                    return;
                }
            }
        } else {
            self.gpu.stop_sketch();
        }
        if let Some(edge) = pending {
            if hit_after(beat, edge.requested) {
                self.commit_reviewed(check);
            } else if let Some(wait) = self.launch.board.as_mut().and_then(|b| b.waiting.as_mut()) {
                wait.last_tick = now;
            }
        }
    }

    fn end_board_sketch(&mut self) {
        self.gpu.stop_sketch();
        if self
            .launch
            .board
            .as_mut()
            .and_then(|b| b.sketch.take())
            .is_some()
        {
            self.launch.revision = self.launch.revision.wrapping_add(1);
        }
    }

    fn sketch_error(&mut self, err: SketchError) {
        self.flash(match err {
            SketchError::MissingPoster => self.tr(crate::msg::outputs::NO_POSTER_YET_PREVIEW_CLIP_ITS),
            SketchError::Unsupported => self.tr(crate::msg::outputs::USE_LAYERS_LIVE_INPUTS_ACTIVE_LYRICS),
            SketchError::Changed => self.tr(crate::msg::outputs::CLIP_CANVAS_CHANGED_START_NEW_SKETCH),
            SketchError::Busy => self.tr(crate::msg::outputs::SKETCH_UNAVAILABLE),
        });
    }

    fn commit_board(&mut self, key: Button) {
        if self.launch.revision != key.0 {
            return;
        }
        let Some(board) = &self.launch.board else {
            return;
        };
        let check = board.seen.check;
        if key.1 == Action::Close {
            self.gpu.stop_sketch();
            self.launch.clear();
            return;
        }
        if key.1 == Action::Cancel {
            self.cancel_take_on_press();
            return;
        }
        if board.pending() || self.command_surface.is_some() || !self.board_current(&check) {
            return;
        }
        let Some(review) = self.recheck(&check) else {
            self.launch.clear();
            self.gpu.stop_sketch();
            self.flash(self.tr(crate::msg::outputs::PROGRAM_CHANGED_REPRISE_CLOSED));
            return;
        };
        if let action @ (Action::Single(l) | Action::Retry(l)) = key.1 {
            if review != board.seen {
                return;
            }
            let Some(index) = track_index_for_layer(usize::from(l)) else {
                return;
            };
            if review.tile_action(index) != Some(action) {
                return;
            }
            let Some(column) = check.target(&check.lanes[index]) else {
                return;
            };
            if self.operator_preview(l, column) && matches!(action, Action::Retry(_)) {
                self.gpu.clear_slot_media(l, column);
                self.flash(self.tr(crate::msg::shared::RETRYING_PREVIEW));
            }
            return;
        }
        if !board.seen.ready(&review) {
            let message = review
                .block
                .map(|b| b.label(self.prefs.english))
                .unwrap_or_else(|| {
                    self.tr(crate::msg::outputs::LAYERS_CHANGED_REVIEW_BEFORE_TAKING)
                });
            self.flash(message);
            return;
        }
        if key.1 == Action::Sketch {
            if board.sketch.is_some() {
                self.end_board_sketch();
            } else {
                match self.start_board_monitor(&review) {
                    Ok(id) => {
                        self.launch.revision = self.launch.revision.wrapping_add(1);
                        if let Some(board) = &mut self.launch.board {
                            board.sketch = Some(id);
                        }
                    }
                    Err(err) => self.sketch_error(err),
                }
            }
            return;
        }
        if key.1 == Action::Next || board.shift {
            if !(20.0..=400.0).contains(&self.workspace.arena.bpm) {
                self.flash(self.tr(crate::msg::outputs::CHECK_TEMPO_FIRST));
                return;
            }
            self.launch.revision = self.launch.revision.wrapping_add(1);
            if let Some(board) = &mut self.launch.board {
                board.waiting = Some(BeatWait::new(Instant::now()));
            }
        } else if key.1 == Action::Now {
            self.commit_reviewed(check);
        }
    }

    fn board_button(
        &self,
        action: Action,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let (id, label) = match action {
            Action::Cancel => ("review-stop", self.tr(crate::msg::outputs::CANCEL_BEAT)),
            Action::Next => ("review-next", self.tr(crate::msg::outputs::NEXT_BEAT)),
            _ if self.reprise_board().is_some() => ("review-take", self.tr(crate::msg::outputs::TAKE_PADS)),
            _ => ("review-take", self.tr(crate::msg::outputs::TAKE_COLUMN)),
        };
        let fill = if blocked {
            p.arena_well()
        } else if action == Action::Now {
            p.arena_amber()
        } else {
            p.arena_control()
        };
        let ink = if blocked {
            p.arena_dim()
        } else if action == Action::Now {
            p.arena_active_clip_text()
        } else {
            p.arena_text()
        };
        let receipt = Button(self.launch.revision, action);
        let button = flat_btn(
            id,
            label,
            fill,
            ink,
            if action == Action::Cancel {
                p.arena_amber()
            } else {
                fill
            },
        )
        .min_h_0()
        .flex_1()
        .w_full()
        .px(px(6.))
        .rounded(px(7.))
        .text_size(crate::theme::compact_px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!blocked, |el| {
            el.hover(move |s| s.border_color(to_gpui_rgb(p.arena_amber_text())))
        })
        .when(blocked, |el| el.cursor_default());
        if action == Action::Cancel {
            return button
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |v, _, w, cx| {
                        if w.is_window_active() {
                            v.commit_board(receipt);
                            cx.notify();
                        }
                    }),
                )
                .checked_press(receipt, cx, |v, key, _, _| v.commit_board(*key));
        }
        button
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |v, e: &gpui::MouseDownEvent, _, _| {
                    if v.launch.revision == receipt.0 {
                        if let Some(board) = &mut v.launch.board {
                            board.shift = e.modifiers.shift;
                        }
                    }
                }),
            )
            .checked_press(receipt, cx, |v, key, w, _| {
                v.focus_handle.focus(w);
                v.commit_board(*key);
            })
    }

    fn lane_status(
        &self,
        index: usize,
        lane: &LaneCheck,
        board: &Board,
    ) -> (&'static str, crate::theme::Color, Option<u16>, String) {
        use LaneAction::*;
        let p = self.theme.palette;
        let check = board.seen.check;
        let col = check.target(lane);
        let ws = &self.workspace;
        let launch = lane.action == Launch;
        let hidden = launch
            && !lane.visible
            && col.and_then(|c| ws.slot_kind(lane.layer, c))
                != Some(crate::smart_assist::AssetKind::Effect);
        let failed = board.seen.failed[index];
        let (label, ink) = match lane.action {
            Invalid | Offline => (self.tr(crate::msg::shared::OFFLINE), p.arena_red_text()),
            _ if failed && matches!(board.seen.tile_action(index), Some(Action::Retry(_))) => {
                (self.tr(crate::msg::outputs::RETRY), p.arena_red_text())
            }
            _ if failed => (self.tr(crate::msg::shared::FAILED_CLIP_MENU), p.arena_red_text()),
            KeepRunning if lane.waiting_to_continue() => {
                (self.tr(crate::msg::outputs::WAITING_BOARD), p.arena_amber_text())
            }
            _ if board.seen.block == Some(Block::Spout(lane.layer)) => {
                (self.tr(crate::msg::outputs::RESERVED), p.arena_red_text())
            }
            _ if lane.capture.is_some() && lane.changed => {
                (self.tr(crate::msg::outputs::INPUT_BUSY), p.arena_red_text())
            }
            ClearLyrics => (self.tr(crate::msg::outputs::END_LYRICS), p.arena_amber_text()),
            Stop if !lane.changed => (self.tr(crate::msg::outputs::KEEP), p.arena_muted()),
            Stop => (self.tr(crate::msg::outputs::STOP), p.arena_amber_text()),
            Launch if !lane.changed => (self.tr(crate::msg::outputs::NOT_TAKEN), p.arena_muted()),
            Empty => (self.tr(crate::msg::shared::EMPTY), p.arena_dim()),
            KeepManual | KeepIncompatible => (self.tr(crate::msg::outputs::KEEP), p.arena_muted()),
            KeepRunning => (self.tr(crate::msg::outputs::CONTINUE), p.arena_teal_bright()),
            Launch if hidden => (self.tr(crate::msg::outputs::HIDDEN), p.arena_amber_text()),
            Launch if lane.clears_lyrics => {
                (self.tr(crate::msg::outputs::REPLACE_TEXT), p.arena_amber_text())
            }
            Launch if lane.current == col => (self.tr(crate::msg::outputs::RESTART), p.arena_teal_bright()),
            Launch => (self.tr(crate::msg::outputs::PLAY), p.arena_teal_bright()),
        };
        let source = if matches!(lane.action, Launch | Offline | Invalid) {
            col
        } else {
            lane.current
        };
        let slot = source.and_then(|c| ws.clip_matrix.slot(lane.layer, c));
        let name = slot
            .map(|s| placement::pad_title(s, self.locale))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| match lane.action {
                KeepManual => self.tr(crate::msg::outputs::MANUAL),
                KeepIncompatible => self.tr(crate::msg::outputs::INCOMPATIBLE),
                _ => "—",
            })
            .to_owned();
        let name = if let Some(c) = source.filter(|_| check.reprise.is_some()) {
            format!(
                "D{}/{:02}  {name}",
                c / DECK_COLUMNS + 1,
                c % DECK_COLUMNS + 1
            )
        } else {
            name
        };
        (label, ink, source, name)
    }

    fn lane_card(
        &self,
        index: usize,
        lane: &LaneCheck,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let ws = &self.workspace;
        let failed = board.seen.failed[index];
        let launch = lane.action == LaneAction::Launch;
        let (label, ink, source, name) = self.lane_status(index, lane, board);
        let slot = source.and_then(|c| ws.clip_matrix.slot(lane.layer, c));
        let thumb = slot.and_then(|s| {
            if failed || s.manual_only() || !s.has_media || s.offline_path.is_some() {
                None
            } else if s.media_path.is_some() {
                self.gpu.board_poster(ws, (lane.layer, s.column)).cloned()
            } else {
                self.gpu.slot_thumb(
                    usize::from(lane.layer),
                    usize::from(s.column),
                    s.shader_kind.unwrap_or(0),
                    s.effect_clip,
                )
            }
        });
        let title = format!("L{}  ·  {label}", index + 1);
        let action = board.seen.tile_action(index).filter(|_| !board.pending());
        let tip = if matches!(action, Some(Action::Retry(_))) {
            format!(
                "{name}  ·  {}",
                self.tr(crate::msg::outputs::RETRY_PREVIEW_ONLY)
            )
        } else if action.is_some() {
            format!(
                "{name}  ·  {}",
                self.tr(crate::msg::outputs::PREVIEW_PAD_ONLY)
            )
        } else {
            format!("{title}  ·  {name}")
        };
        let image = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_well()))
            .when(!launch && lane.action != LaneAction::KeepRunning, |el| {
                el.opacity(0.45)
            })
            .when_some(thumb, |el, image| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(self.gpu.monitors.image(image, false)),
                )
            });
        v_flex()
            .id(("review-lane", index))
            .min_w_0()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_panel()))
            .rounded(px(5.))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .flex_none()
                    .h(px(18.))
                    .px(px(6.))
                    .w_full()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(crate::theme::compact_px(11.))
                    .text_color(to_gpui_rgb(ink))
                    .child(title),
            )
            .child(image)
            .child(
                div()
                    .w_full()
                    .h(px(18.))
                    .px(px(6.))
                    .flex_none()
                    .truncate()
                    .text_size(crate::theme::compact_px(11.))
                    .text_color(to_gpui_rgb(if launch {
                        p.arena_text()
                    } else {
                        p.arena_muted()
                    }))
                    .child(name),
            )
            .when(self.surface_hints(), |el| {
                el.tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                })
            })
            .when_some(action, |el, action| {
                el.cursor_pointer()
                    .hover(move |s| s.border_color(to_gpui_rgb(p.arena_amber())))
                    .checked_press(Button(self.launch.revision, action), cx, |v, key, w, _| {
                        v.focus_handle.focus(w);
                        v.commit_board(*key);
                    })
            })
    }

    fn sketch_cells(
        &self,
        board: &Board,
        image: Option<std::sync::Arc<gpui::RenderImage>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let canvas = div()
            .id("review-sketch-canvas")
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .rounded(px(5.))
            .bg(gpui::rgb(0))
            .when(image.is_none(), |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(crate::theme::compact_px(12.))
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(self.tr(if board.sketch.and_then(|id| self.gpu.column_motion(id)).is_some() {
                            crate::msg::outputs::COLUMN_LOADING
                        } else {
                            crate::msg::outputs::PREPARING_SKETCH
                        })),
                )
            })
            .when_some(image, |el, image| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(self.gpu.monitors.image_aspect(
                            image,
                            false,
                            self.workspace.arena.program_size(),
                        )),
                )
            })
            .when(!board.pending(), |el| {
                el.cursor_pointer().checked_press(
                    Button(self.launch.revision, Action::Sketch),
                    cx,
                    |v, key, w, _| {
                        v.focus_handle.focus(w);
                        v.commit_board(*key);
                    },
                )
            });
        let lanes = v_flex()
            .w(px((self.window_size.0 * 0.19).clamp(166., 310.)))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .children(
                board
                    .seen
                    .check
                    .lanes
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(i, lane)| {
                        let (action, ink, _, name) = self.lane_status(i, lane, board);
                        h_flex()
                            .w_full()
                            .min_h_0()
                            .flex_1()
                            .items_center()
                            .gap(px(7.))
                            .px(px(6.))
                            .text_size(crate::theme::compact_px(11.))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(ink))
                                    .child(format!("L{}  ·  {action}", i + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(to_gpui_rgb(if lane.changed {
                                        p.arena_text()
                                    } else {
                                        p.arena_muted()
                                    }))
                                    .child(name),
                            )
                    }),
            );
        h_flex()
            .w_full()
            .min_h_0()
            .flex_1()
            .gap(px(5.))
            .child(canvas)
            .child(lanes)
    }

    pub(super) fn render_column_board(&self, cx: &mut Context<Self>) -> Div {
        let Some(board) = self.launch.board.as_deref() else {
            return div();
        };
        let p = self.theme.palette;
        let check = &board.seen.check;
        let blocked = board.seen.block.is_some();
        let sketch = board.sketch.and_then(|id| self.gpu.sketch_view(id));
        let compact = self.window_size.0 < 1150.;
        let sketching = sketch.is_some();
        let motion = board.sketch.and_then(|id| self.gpu.column_motion(id));
        let caption = if let Some(block) = board.seen.block {
            block.label(self.prefs.english)
        } else if board.pending() {
            self.tr(crate::msg::outputs::WAITING_BEAT_ESC_CANCEL)
        } else if let Some(moving) = motion {
            if moving {
                self.tr(crate::msg::outputs::COLUMN_MOTION_HINT)
            } else {
                self.tr(crate::msg::outputs::COLUMN_POSTER_FALLBACK)
            }
        } else if let Some((_, files)) = &sketch {
            if *files {
                self.tr(crate::msg::outputs::POSTERS_NO_WARP)
            } else {
                self.tr(crate::msg::outputs::NO_HITS_WARP)
            }
        } else if check.reprise.is_some() {
            self.tr(crate::msg::shared::CURRENT_FADERS_FX)
        } else if compact {
            self.tr(crate::msg::outputs::CLICK_PREVIEW_KEYS_LIVE)
        } else {
            self.tr(crate::msg::outputs::CLICK_TILE_PREVIEW_NUMBER_KEYS_STAY)
        };
        let title = if check.reprise.is_some() {
            self.tr(crate::msg::shared::REPRISE).to_owned()
        } else {
            format!(
                "{} {:02}",
                if motion.is_some() {
                    self.tr(crate::msg::outputs::COLUMN_MONITOR)
                } else if sketching {
                    self.tr(crate::msg::outputs::SKETCH)
                } else {
                    self.tr(crate::msg::outputs::COLUMN)
                },
                check.column % DECK_COLUMNS + 1
            )
        };
        let header = h_flex()
            .w_full()
            .h(px(25.))
            .flex_none()
            .items_center()
            .gap(px(8.))
            .pl(px(6.))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.))
                    .text_color(to_gpui_rgb(p.arena_amber_text()))
                    .child(title),
            )
            .when_some(self.reprise_navigation(board, cx), |el, nav| el.child(nav))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::compact_px(11.))
                    .text_color(to_gpui_rgb(if blocked {
                        p.arena_amber_text()
                    } else {
                        p.arena_muted()
                    }))
                    .child(caption),
            )
            .when(!board.pending() && !blocked, |row| {
                row.child(
                    self.keycap(
                        "review-sketch",
                        if sketching {
                            self.tr(crate::msg::outputs::LAYERS)
                        } else if self.column_motion_allowed(&board.seen) {
                            self.tr(crate::msg::outputs::COLUMN_MONITOR)
                        } else {
                            self.tr(crate::msg::outputs::SKETCH)
                        },
                        sketching,
                    )
                    .h(px(22.))
                    .flex_none()
                    .px(px(8.))
                    .text_size(crate::theme::compact_px(11.))
                    .checked_press(
                        Button(self.launch.revision, Action::Sketch),
                        cx,
                        |v, key, w, _| {
                            v.focus_handle.focus(w);
                            v.commit_board(*key);
                        },
                    ),
                )
            })
            .child(
                self.keycap("review-close", self.tr(crate::msg::shared::CLOSE_ESC), false)
                    .h(px(22.))
                    .flex_none()
                    .px(px(7.))
                    .text_size(crate::theme::compact_px(11.))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|v, _, w, cx| {
                            if w.is_window_active() && v.launch.pending() {
                                v.launch.clear();
                                cx.notify();
                            }
                        }),
                    )
                    .checked_press(
                        Button(self.launch.revision, Action::Close),
                        cx,
                        |v, key, w, _| {
                            v.focus_handle.focus(w);
                            v.commit_board(*key);
                        },
                    ),
            );
        let cells = if let Some((image, _)) = sketch {
            self.sketch_cells(board, image, cx)
        } else {
            h_flex().w_full().min_h_0().flex_1().gap(px(4.)).children(
                check
                    .lanes
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(i, lane)| self.lane_card(i, lane, board, cx)),
            )
        };
        let mut controls = v_flex()
            .h_full()
            .w(px(if self.window_size.0 < 1150. {
                124.
            } else {
                150.
            }))
            .flex_none()
            .py(px(3.))
            .gap(px(3.));
        if board.pending() {
            controls = controls.child(self.board_button(Action::Cancel, false, cx));
        } else {
            controls = controls
                .child(self.board_button(Action::Now, blocked, cx))
                .child(self.board_button(Action::Next, blocked, cx));
        }
        h_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .gap(px(6.))
            .px(px(5.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                v_flex()
                    .min_w_0()
                    .h_full()
                    .flex_1()
                    .pb(px(3.))
                    .gap(px(2.))
                    .child(header)
                    .child(cells),
            )
            .child(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::PictureSignals;

    fn sample(ws: &StudioWorkspace, capture: Option<u16>, surface: u64) -> Review {
        let check = ws.column_check(1, PictureSignals::observe(ws, capture, [true; 4]));
        Review {
            block: Review::gate(&check, true, false, false, [false; 4]),
            check,
            outputs: on_air::Sessions::test_stage(surface),
            failed: [false; 4],
        }
    }

    #[test]
    fn spout_wait_reserves_only_the_affected_lane_and_retry_never_restarts_program() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let mut review = sample(&ws, None, 8);
        assert_eq!(Review::spout_wait(&review.check, None), None);
        assert_eq!(
            Review::spout_wait(&review.check, Some(0)),
            Some(Block::Spout(0))
        );
        assert_eq!(review.tile_action(0), Some(Action::Single(0)));
        review.failed[0] = true;
        assert_eq!(review.tile_action(0), Some(Action::Retry(0)));
        ws.trigger_clip_live(0, 1).unwrap();
        let mut running = sample(&ws, None, 8);
        running.failed[0] = true;
        assert_eq!(running.tile_action(0), None);
        assert_eq!(
            Review::gate(&running.check, true, false, false, running.failed),
            Some(Block::RetryLive)
        );
    }

    #[test]
    fn changing_owner_never_restarts_or_ejects_a_playing_layer() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        let before = STAGE_LAYERS.map(|l| {
            ws.running_slot(l)
                .map(|s| (s.column, s.transport.generation))
        });
        assert!(ws.preview_storyboard());
        assert_eq!(ws.arena.selected_clip, None);
        assert_eq!(
            STAGE_LAYERS.map(|l| ws
                .running_slot(l)
                .map(|s| (s.column, s.transport.generation))),
            before
        );
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.take_active = true;
        assert!(!ws.preview_storyboard());
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
    }

    #[test]
    fn a_layer_preview_cannot_authorize_a_different_scene_or_output() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let review = sample(&ws, None, 45);
        assert_eq!(review.block, None);
        ws.advance_playback(0.27);
        assert!(review.ready(&sample(&ws, None, 45)));
        assert!(!review.ready(&sample(&ws, None, 46)));
        assert!(!review.ready(&sample(&ws, Some(0), 45)));
        ws.clip_matrix.slot_mut(0, 1).unwrap().transport.media_epoch += 1;
        assert!(!review.ready(&sample(&ws, None, 45)));
        ws.clip_matrix.slot_mut(0, 1).unwrap().transport.media_epoch -= 1;
        ws.arena.layer_strips[0].bypassed = true;
        assert!(!review.ready(&sample(&ws, None, 45)));
    }

    #[test]
    fn live_receivers_covers_missing_and_loading_are_explained_not_silently_taken() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        assert_eq!(sample(&ws, Some(0), 45).block, Some(Block::Input));
        let r = sample(&ws, None, 45);
        assert_eq!(
            Review::gate(&r.check, false, true, false, [false; 4]),
            Some(Block::Cover)
        );
        assert_eq!(
            Review::gate(&r.check, false, false, true, [false; 4]),
            Some(Block::Loading)
        );
        assert_eq!(
            Review::gate(&r.check, false, false, false, [true; 4]),
            Some(Block::Unreadable)
        );
        ws.clip_matrix.slot_mut(0, 1).unwrap().offline_path = Some("gone.mov".into());
        assert_eq!(sample(&ws, None, 45).block, Some(Block::Missing));
    }

    #[test]
    fn leaving_a_board_retires_its_timer_and_the_button_held_during_cancel() {
        let mut state = Launch::default();
        let mut board = Board::new(sample(&StudioWorkspace::new(), None, 1));
        board.waiting = Some(BeatWait::new(Instant::now()));
        state.board = Some(Box::new(board));
        let old = Button(state.revision, Action::Now);
        assert!(state.pending());
        state.clear();
        assert!(!state.pending() && state.board.is_none());
        assert!(old != Button(state.revision, Action::Now));
    }
}
