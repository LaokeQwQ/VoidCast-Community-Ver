//! A transient source card, not a second selection. The original composited
//! Preview, its clock and decoder stay intact. No hover command can call GO.
use super::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;

#[cfg(test)]
mod tests;
mod worker;
pub(in crate::gpui_app) use worker::Sample;

type Pad = (u16, u16);
const DWELL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Target {
    pad: Pad,
    project: u64,
    epoch: u64,
    generation: u64,
    selection: Option<Pad>,
    edit: Option<Pad>,
    serial: u64,
    revision: u64,
    range: [u32; 2],
}

impl Target {
    fn capture(ws: &StudioWorkspace, pad: Pad, revision: u64) -> Option<Self> {
        let a = &ws.arena;
        let (l, c) = pad;
        if ws.mode != StudioMode::Authoring
            || ws.tally.on_air
            || ws.tally.structural_locked
            || a.show_test_card
            || a.blackout
            || a.freeze_hold
            || a.take_active
            || a.take_target.is_some()
            || a.audition.draft.is_some()
            || a.audition.next_beat
            || a.show_midi_map
            || a.midi_learn_armed.is_some()
            || a.selected_clip == Some(pad)
            || !(ws.deck_start()..ws.deck_start() + DECK_COLUMNS).contains(&c)
        {
            return None;
        }
        let s = ws.clip_matrix.slot(l, c)?;
        if s.active
            || s.manual_only()
            || s.effect_clip.is_some()
            || !ws.picture_pad(l, c)
            || !ws.can_trigger_remote_clip(l, c)
        {
            return None;
        }
        let (lo, hi) = s.transport.range();
        Some(Self {
            pad,
            project: a.project_generation,
            epoch: s.transport.media_epoch,
            generation: s.transport.generation,
            selection: a.selected_clip,
            edit: ws.edit_pad(),
            serial: ws.take_serial(),
            revision,
            range: [lo.to_bits(), hi.to_bits()],
        })
    }
}

#[derive(Clone, Copy)]
struct Visit {
    target: Target,
    since: Instant,
    visible: bool,
}

#[derive(Default)]
pub(in crate::gpui_app) struct HoverPreview {
    enabled: bool,
    down: bool,
    visit: Option<Visit>,
    // Paint-time evidence expires each frame, including a stationary mouse
    // above a panel which vanished or moved under a menu.
    painted: Rc<Cell<bool>>,
    monitor_visible: Cell<bool>,
    worker: Option<worker::Sample>,
    waiting_for_permit: bool,
    frame: Option<Arc<RenderImage>>,
    retired: Option<Arc<RenderImage>>,
}

impl HoverPreview {
    pub(super) fn note_monitor(&self) {
        self.monitor_visible.set(true);
    }

    pub(in crate::gpui_app) fn pointer_down(&mut self) {
        self.down = true;
        self.suspend();
    }
    pub(in crate::gpui_app) fn pointer_up(&mut self) {
        self.down = false;
    }
    // The operator's pad has priority over background file thumbnails.
    pub(in crate::gpui_app) fn sampling_or_pressed(&self) -> bool {
        self.down || self.visit.is_some()
    }
    pub(in crate::gpui_app) fn showing(&self) -> bool {
        self.visit.is_some_and(|visit| visit.visible)
    }
    pub(in crate::gpui_app) fn suspend(&mut self) {
        self.visit = None;
        self.worker = None;
        self.waiting_for_permit = false;
        self.painted.set(false);
        if let Some(frame) = self.frame.take() {
            self.retired = Some(frame);
        }
    }

    fn enter(&mut self, target: Target, now: Instant) {
        if !self.enabled || self.down || self.visit.is_some_and(|v| v.target == target) {
            return;
        }
        self.suspend();
        self.visit = Some(Visit {
            target,
            since: now,
            visible: false,
        });
        self.painted.set(true);
    }

    fn leave(&mut self, pad: Pad) {
        if self.visit.is_some_and(|v| v.target.pad == pad) {
            self.suspend();
        }
    }

    // True exactly once per visit, even when a decoder fails or finishes.
    fn advance(&mut self, current: Option<Target>, now: Instant) -> bool {
        let Some(v) = self.visit.as_mut() else {
            return false;
        };
        if !self.enabled || self.down || current != Some(v.target) || !self.painted.replace(false) {
            self.suspend();
            return false;
        }
        if v.visible || now.saturating_duration_since(v.since) < DWELL {
            return false;
        }
        v.visible = true;
        true
    }
}

impl VoidCastStudioView {
    fn hover_surface(&self, window: &Window, cx: &Context<Self>) -> bool {
        window.is_window_active()
            && window.is_window_hovered()
            && !cx.has_active_drag()
            && self.context_editable()
            && self.surface_hints()
            && !self.selecting()
            && !self.beginner_practice
            && !self.domo.expanded
            && !self.editing_phrases()
            && !self.focused_editor()
            && !self.expanded_monitor()
            && !self.board_open()
            && !self.launch.pending()
            && !self.gpu.phrase_auditioning()
            && !self.gpu.waiting_for_scene()
            && !self.gpu.holding_for_media_failure()
            && !self.gpu.program_fault()
    }

    fn hover_target(&self, pad: Pad) -> Option<Target> {
        if self.gpu.live_stage_layer(&self.workspace) == Some(pad.0)
            || self.waiting_spout_layer() == Some(pad.0)
            || self.gpu.media_retry_error(pad).is_some()
        {
            return None;
        }
        Target::capture(&self.workspace, pad, self.launch.revision)
    }

    pub(in crate::gpui_app) fn track_hover_cell(
        &self,
        cell: gpui::Stateful<Div>,
        pad: Pad,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        if !self.hover_preview.enabled {
            return cell;
        }
        let cell = cell
            .on_mouse_move(cx.listener(|v, ev: &gpui::MouseMoveEvent, _, _| {
                // A press can originate outside Studio, or end outside the root.
                if ev.pressed_button.is_some() {
                    v.hover_preview.pointer_down();
                } else {
                    v.hover_preview.pointer_up();
                }
            }))
            .on_hover(cx.listener(move |v, over: &bool, window, cx| {
                if *over && v.hover_surface(window, cx) {
                    if let Some(target) = v.hover_target(pad) {
                        v.hover_preview.enter(target, Instant::now());
                        cx.notify();
                    }
                } else {
                    v.hover_preview.leave(pad);
                    cx.notify();
                }
            }));
        if !self
            .hover_preview
            .visit
            .is_some_and(|v| v.target.pad == pad)
        {
            return cell;
        }
        let painted = self.hover_preview.painted.clone();
        cell.child(
            gpui::canvas(
                |bounds, window, _| {
                    bounds.contains(&window.mouse_position()).then(|| {
                        window
                            .insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
                            .id
                    })
                },
                move |_, hit, window, _| painted.set(hit.is_some_and(|id| id.is_hovered(window))),
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(in crate::gpui_app) fn tick_hover_preview(
        &mut self,
        window: &mut Window,
        cx: &Context<Self>,
        enabled: bool,
    ) {
        let monitor = self.hover_preview.monitor_visible.replace(false);
        let target = self
            .hover_preview
            .visit
            .filter(|_| enabled && monitor && self.hover_surface(window, cx))
            .and_then(|v| self.hover_target(v.target.pad));
        let outputs = target.is_some() && self.has_outputs();
        let state = &mut self.hover_preview;
        // Keep the entry listener mounted on an idle, unfocused window.
        // The actual event and every render still recheck all conditions.
        state.enabled = enabled;
        if !window.is_window_active() {
            state.pointer_up();
        }
        let begin = state.advance(target, Instant::now());
        if let Some(old) = state.retired.take() {
            let _ = window.drop_image(old);
        }
        let Some(visit) = state.visit else {
            return;
        };
        let (l, c) = visit.target.pad;
        // A connected stage gets cached artwork only. Never contend for a
        // live decoder, and stop a sample immediately when output starts.
        if outputs {
            state.worker = None;
            state.waiting_for_permit = false;
        } else if begin || state.waiting_for_permit {
            // A cancelled shelf thumbnail can still be releasing the lane.
            // Retry contention only; never restart a failed or finished sample.
            state.waiting_for_permit = false;
            if let Some(slot) = self.workspace.clip_matrix.slot(l, c) {
                if let Some(path) = slot.media_path.as_deref() {
                    if Sample::busy() {
                        state.waiting_for_permit = true;
                    } else {
                        state.worker = Sample::start(path, slot.transport.range());
                    }
                }
            }
        }
        if let Some(sample) = &state.worker {
            match sample.poll() {
                Ok(image) => {
                    if let Some(old) = state.frame.replace(image) {
                        let _ = window.drop_image(old);
                    }
                }
                Err(TryRecvError::Disconnected) => state.worker = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        // The studio clock already repaints the view. Requesting additional
        // frames here would also redraw Program on a 144 Hz operator monitor.
    }

    pub(super) fn hover_card(&self) -> Option<Div> {
        let state = &self.hover_preview;
        let visit = state.visit.filter(|v| v.visible)?;
        let pad = visit.target.pad;
        if self.hover_target(pad) != Some(visit.target) {
            return None;
        }
        let (l, c) = pad;
        let ws = &self.workspace;
        let slot = ws.clip_matrix.slot(l, c)?;
        let frame = if slot.media_path.is_some() {
            state
                .frame
                .clone()
                .or_else(|| self.gpu.board_poster(ws, pad).cloned())
        } else if !self.gpu.custom_thumbs.contains_key(&pad) {
            self.gpu
                .slot_thumb(l.into(), c.into(), slot.shader_kind?, None)
        } else {
            None
        };
        let p = self.theme.palette;
        let source = if state.frame.is_some() {
            self.tr(crate::msg::outputs::SOURCE)
        } else {
            self.tr(crate::msg::outputs::POSTER)
        };
        let note = if state.worker.is_some() {
            self.tr(crate::msg::outputs::LOADING_SOURCE)
        } else {
            self.tr(crate::msg::outputs::NO_POSTER)
        };
        let pos = status::address(ws.deck_start(), l, c);
        let name = placement::pad_title(slot, self.locale);
        Some(
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    h_flex()
                        .h(px(26.))
                        .w_full()
                        .flex_shrink_0()
                        .items_center()
                        .px(px(7.))
                        .gap(px(7.))
                        .bg(to_gpui_rgb(p.arena_panel()))
                        .text_size(px(11.))
                        .text_color(to_gpui_rgb(p.arena_amber_text()))
                        .child(icon_svg("icons/eye.svg", px(13.), p.arena_amber_text()))
                        .child(self.tr(crate::msg::outputs::HOVER))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(format!("{pos}   {name}")),
                        )
                        .child(source),
                )
                .child(
                    div()
                        .w_full()
                        .min_h_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(to_gpui_rgb(p.arena_well()))
                        .when(frame.is_none(), |el| el.child(self.body_text(note)))
                        .when_some(frame, |el, image| {
                            el.child(self.gpu.monitors.image(image, false))
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(3.))
                        .flex_shrink_0()
                        .bg(to_gpui_rgb(p.arena_amber())),
                ),
        )
    }
}
