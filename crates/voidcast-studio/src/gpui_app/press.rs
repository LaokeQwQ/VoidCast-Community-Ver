//! GPUI keeps mouse-down across frames but delivers click to the newest tree.
//! A press belonging to Preview / Learn must not become a live launch on release.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Thumb(u16, u16),
    Name(u16, u16),
    Column(u16),
    Eject(u16),
    Deck(usize),
    StopAll,
    Black,
    Freeze,
    Rack(FxAction, bool),
    ClosePreview,
    Policy,
    Region(u64),
}

impl Hit {
    // The beat can arrive during the gesture. Revoke a reservation at
    // pointer-down; actual switches retain their usual validated release.
    fn cancels_reservation(self, active: usize) -> bool {
        match self {
            Self::Deck(target) => active != target,
            Self::Rack(..) => false,
            Self::Column(_)
            | Self::Thumb(..)
            | Self::Name(..)
            | Self::Policy
            | Self::Region(_)
            | Self::ClosePreview
            | Self::Black
            | Self::Freeze
            | Self::Eject(_)
            | Self::StopAll => true,
        }
    }
}

type Source = Option<(u16, u64, u64)>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FxAction {
    Preview,
    Discard,
    Before,
    After,
    Apply,
    Queue,
    Pause,
    Restore,
}

/// Allocated only on an actual rack button press, never on redraw.
#[derive(Debug, PartialEq)]
struct RackPress {
    ready: bool,
    comparing: bool,
    waiting: bool,
    live: crate::fx::Rack,
    draft: Option<crate::fx::Rack>,
    previous: Option<crate::fx::Rack>,
}
impl RackPress {
    fn capture(ws: &StudioWorkspace, ready: bool, action: FxAction) -> Self {
        let a = &ws.arena;
        Self {
            ready: !matches!(action, FxAction::Apply | FxAction::Queue) || ready,
            comparing: a.audition.compare,
            waiting: a.audition.next_beat,
            live: a.effects_stack.clone(),
            draft: a.audition.draft.clone(),
            previous: if action == FxAction::Restore {
                a.audition.previous.clone()
            } else {
                None
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProgramLane {
    epoch: u64,
    generation: u64,
    column: u16,
    manual_line: u16,
    role: Option<TrackRole>,
    bus: CrossfaderBus,
    routed: bool,
    participates: bool,
}

/// Only stable routing edges belong in a press or beat reservation. The
/// caller already pins project identity, TAKE serial, mode and cover state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProgramGuard {
    lanes: [ProgramLane; STAGE_LAYERS.len()],
    bypassed: [bool; STAGE_LAYERS.len()],
    solo: [bool; STAGE_LAYERS.len()],
    input: Option<u16>,
    master_up: bool,
    global_bypass: bool,
}

impl ProgramGuard {
    pub(super) fn capture(ws: &StudioWorkspace, input: Option<u16>) -> Self {
        let route = ws.picture_route();
        let strips = STAGE_LAYERS.map(|l| &ws.arena.layer_strips[usize::from(l)]);
        let lanes = std::array::from_fn(|i| {
            let layer = STAGE_LAYERS[i];
            let slot = ws.running_slot(layer);
            // Check the strip without assuming the current pad is a picture:
            // a new pad can land on a previously empty or hidden lane.
            let routed = route.visible_if(ws, i, None, true);
            let participates = if input == Some(layer) {
                routed
            } else if let Some(s) = slot.filter(|s| s.effect_clip.is_some() || s.lyrics.is_some()) {
                routed
                    && ws.slot_role_compatible(layer, s.column)
                    && s.lyrics
                        .as_ref()
                        .is_none_or(|v| v.follow_playback || v.visible_line.is_some())
            } else {
                route.visible_if(ws, i, None, false)
            };
            // Neither a column nor a manual lyric row can reach u16::MAX.
            // A timed lyric follower, unlike a manual step, is playback phase.
            let manual_line = slot
                .and_then(|s| s.lyrics.as_ref())
                .filter(|v| !v.follow_playback)
                .and_then(|v| v.visible_line)
                .and_then(|line| u16::try_from(line).ok())
                .unwrap_or(u16::MAX);
            ProgramLane {
                epoch: slot.map_or(0, |s| s.transport.media_epoch),
                generation: slot.map_or(0, |s| s.transport.generation),
                column: slot.map_or(u16::MAX, |s| s.column),
                manual_line,
                role: ws.track_role(layer),
                bus: strips[i].bus,
                routed,
                participates,
            }
        });
        Self {
            lanes,
            bypassed: strips.map(|s| s.bypassed),
            solo: strips.map(|s| s.solo),
            input,
            master_up: route.master > 0.,
            global_bypass: ws.arena.global_bypass,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Target {
    cue: bool,
    media: [Source; STAGE_LAYERS.len()],
    program: Option<ProgramGuard>,
    retry_action: bool,
}

impl Target {
    fn capture(
        ws: &StudioWorkspace,
        hit: Hit,
        input: Option<u16>,
        cue: bool,
        retry: impl FnOnce((u16, u16)) -> bool,
    ) -> Self {
        let mut media = [None; STAGE_LAYERS.len()];
        match hit {
            Hit::Thumb(l, c) | Hit::Name(l, c) => media[0] = source(ws, l, c),
            Hit::Column(c) => media = STAGE_LAYERS.map(|l| source(ws, l, c)),
            Hit::ClosePreview => {
                if let Some((l, c)) = ws.arena.selected_clip {
                    // A reused column on another layer is not the same selection.
                    media[1] = Some((l, 0, 0));
                    media[0] = source(ws, l, c);
                }
            }
            Hit::StopAll | Hit::Eject(_) => {
                // Stop the sources that were pressed, even if another strip
                // changed its routing or the operator moved a fader meanwhile.
                media = STAGE_LAYERS.map(|l| {
                    if matches!(hit, Hit::Eject(want) if want != l) {
                        return None;
                    }
                    source(ws, l, ws.running_slot(l)?.column)
                });
            }
            _ => {}
        }
        Self {
            cue,
            media,
            program: matches!(hit, Hit::Thumb(..) | Hit::Column(_) | Hit::Rack(..))
                .then(|| ProgramGuard::capture(ws, input)),
            // A completed warm-up can remove a retry without bumping the
            // transport generation. Never reinterpret that release as GO.
            retry_action: match hit {
                Hit::Thumb(l, c) => retry((l, c)),
                _ => false,
            },
        }
    }
}

#[derive(Debug, PartialEq)]
struct Grid {
    rack: Option<Box<RackPress>>,
    hit: Hit,
    cover: on_air::CoverPress,
    route: MidiRouting,
    target: Target,
    deck: usize,
    serial: u64,
    switching: bool,
    region: u64,
}
fn source(ws: &StudioWorkspace, l: u16, c: u16) -> Source {
    ws.clip_matrix
        .slot(l, c)
        .map(|slot| (c, slot.transport.media_epoch, slot.transport.generation))
}
impl Grid {
    fn capture(view: &VoidCastStudioView, hit: Hit) -> Self {
        let ws = &view.workspace;
        // A fade ending must never swallow an emergency cover.
        let grid = !matches!(hit, Hit::Black | Hit::Freeze);
        Self {
            rack: if let Hit::Rack(action, _) = hit {
                Some(Box::new(RackPress::capture(
                    ws,
                    view.gpu.fx_ready(ws),
                    action,
                )))
            } else {
                None
            },
            hit,
            cover: view.cover_press(),
            route: view.midi_routing(),
            target: Target::capture(
                ws,
                hit,
                view.gpu.live_stage_layer(ws),
                grid && view.pad_preview_only(),
                |key| view.gpu.media_retry_error(key).is_some(),
            ),
            deck: if grid { ws.arena.active_deck } else { 0 },
            serial: if grid { ws.take_serial() } else { 0 },
            switching: grid && ws.arena.take_active,
            region: if grid { view.region.revision() } else { 0 },
        }
    }
}

#[derive(Default)]
pub(super) struct StagePress(Option<Grid>);
pub(super) trait StageControl: Sized {
    fn stage_control(
        self,
        hit: Hit,
        cx: &mut Context<VoidCastStudioView>,
        handle: impl Fn(
            &mut VoidCastStudioView,
            &gpui::ClickEvent,
            &mut Window,
            &mut Context<VoidCastStudioView>,
        ) + 'static,
    ) -> Self;
}
impl StageControl for gpui::Stateful<Div> {
    fn stage_control(
        self,
        hit: Hit,
        cx: &mut Context<VoidCastStudioView>,
        handle: impl Fn(
            &mut VoidCastStudioView,
            &gpui::ClickEvent,
            &mut Window,
            &mut Context<VoidCastStudioView>,
        ) + 'static,
    ) -> Self {
        self.on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |view, _, window, cx| {
                if matches!(
                    hit,
                    Hit::Rack(FxAction::Pause | FxAction::Before | FxAction::Discard, _)
                ) && window.is_window_active()
                    && view.workspace.arena.audition.next_beat
                {
                    // Don't let an audio edge sneak in before mouse-up.
                    view.workspace.arena.audition.next_beat = false;
                    view.rack_requested = None;
                    view.stage_press.0 = None;
                    cx.notify();
                    if matches!(hit, Hit::Rack(FxAction::Pause, _)) {
                        return;
                    }
                }
                if hit.cancels_reservation(view.workspace.arena.active_deck)
                    && view.launch.pending()
                    && window.is_window_active()
                {
                    view.cancel_take_on_press();
                    cx.notify();
                }
                view.stage_press.0 = Some(Grid::capture(view, hit));
            }),
        )
        .on_click(
            cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                let initial = view.stage_press.0.take();
                if !window.is_window_active()
                    || (matches!(event, gpui::ClickEvent::Mouse(_))
                        && initial != Some(Grid::capture(view, hit)))
                {
                    return;
                }
                handle(view, event, window, cx);
            }),
        )
    }
}
/// Scrolled settings and live video lists can swap or move buttons under a
/// held pointer. Keep exactly one typed receipt per view, from down until up.
/// Its value must identify the operation, not just the current widget index.
#[derive(Default)]
pub(super) struct Receipt(Option<Box<dyn std::any::Any>>);

impl Receipt {
    fn save<T: 'static>(&mut self, value: T) {
        self.0 = Some(Box::new(value));
    }
    fn consume<T: Eq + 'static>(&mut self, expected: &T) -> bool {
        self.0
            .take()
            .is_some_and(|value| value.downcast_ref::<T>() == Some(expected))
    }
}

pub(super) trait StableButton: Sized {
    fn checked_press<T: Clone + Eq + 'static>(
        self,
        receipt: T,
        cx: &mut Context<VoidCastStudioView>,
        commit: impl Fn(&mut VoidCastStudioView, &T, &mut Window, &mut Context<VoidCastStudioView>)
        + 'static,
    ) -> Self;
}

impl StableButton for gpui::Stateful<Div> {
    fn checked_press<T: Clone + Eq + 'static>(
        self,
        receipt: T,
        cx: &mut Context<VoidCastStudioView>,
        commit: impl Fn(&mut VoidCastStudioView, &T, &mut Window, &mut Context<VoidCastStudioView>)
        + 'static,
    ) -> Self {
        let start = receipt.clone();
        self.on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |view, _, w, _| {
                if w.is_window_active() {
                    view.button_press.save(start.clone());
                }
            }),
        )
        .on_click(cx.listener(move |view, event: &gpui::ClickEvent, w, cx| {
            let valid = view.button_press.consume(&receipt);
            if w.is_window_active()
                && event.click_count() <= 1
                && (!matches!(event, gpui::ClickEvent::Mouse(_)) || valid)
            {
                commit(view, &receipt, w, cx);
                cx.notify();
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(1, 1).unwrap();
        ws
    }

    fn guard(ws: &StudioWorkspace) -> ProgramGuard {
        ProgramGuard::capture(ws, None)
    }

    #[test]
    fn stop_cover_and_deck_gestures_revoke_even_an_empty_layer_reservation_on_press() {
        for h in [
            Hit::Eject(1),
            Hit::StopAll,
            Hit::Black,
            Hit::Freeze,
            Hit::Deck(1),
            Hit::ClosePreview,
            Hit::Policy,
            Hit::Column(2),
            Hit::Name(1, 2),
        ] {
            assert!(h.cancels_reservation(0), "{h:?}");
        }
        assert!(!Hit::Deck(1).cancels_reservation(1));
        assert!(!Hit::Rack(FxAction::Before, false).cancels_reservation(0));
    }

    #[test]
    fn program_guard_ignores_playback_preview_and_continuous_levels() {
        assert!(std::mem::size_of::<ProgramGuard>() <= 112);
        assert!(!std::mem::needs_drop::<ProgramGuard>());
        let mut ws = playing();
        let down = guard(&ws);
        ws.advance_playback(0.1);
        ws.arena.master_opacity = 0.8;
        ws.arena.crossfader = 0.4;
        ws.arena.layer_strips[0].audio_level = 0.;
        ws.clip_matrix.set_layer_opacity(0, 0.7).unwrap();
        ws.arena.clip_opacity = 0.6;
        assert_eq!(down, guard(&ws));
        ws.select_clip_for_preview(3, 2).unwrap();
        assert_eq!(down, guard(&ws));
    }

    #[test]
    fn program_guard_checks_the_real_four_rows_and_zero_crossings() {
        let mut ws = playing();
        let down = guard(&ws);
        assert_ne!(down, ProgramGuard::capture(&ws, Some(0)));
        ws.arena.clip_opacity = 0.;
        assert_ne!(down, guard(&ws));
        ws.arena.clip_opacity = 1.;
        ws.clip_matrix.set_layer_opacity(0, 0.).unwrap();
        assert_ne!(down, guard(&ws));
        ws.clip_matrix.set_layer_opacity(0, 1.).unwrap();
        ws.arena.master_opacity = 0.;
        assert_ne!(down, guard(&ws));
        ws.arena.master_opacity = 1.;
        ws.arena.crossfader = 1.;
        assert_ne!(down, guard(&ws));
        ws.arena.crossfader = 0.5;
        ws.arena.layer_strips[0].bus = CrossfaderBus::B;
        assert_ne!(down, guard(&ws));
        ws.arena.layer_strips[0].bus = CrossfaderBus::A;
        ws.arena.layer_strips[4].bypassed = true;
        assert_ne!(down, guard(&ws));
        ws.arena.layer_strips[4].bypassed = false;
        ws.arena.layer_strips[1].solo = true;
        assert_ne!(down, guard(&ws));
        ws.arena.layer_strips[1].solo = false;
        ws.arena.global_bypass = true;
        assert_ne!(down, guard(&ws));
        ws.arena.global_bypass = false;
        assert_eq!(down, guard(&ws));
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        assert_ne!(down, guard(&ws));
    }

    #[test]
    fn program_guard_checks_same_slot_restarts_replacements_and_manual_steps() {
        use crate::lyrics::{LyricVisual, parse_lrc};
        let mut ws = playing();
        let down = guard(&ws);
        ws.trigger_clip_live(1, 1).unwrap();
        assert_ne!(down, guard(&ws));
        let restarted = guard(&ws);
        ws.clip_matrix.slot_mut(1, 1).unwrap().transport.media_epoch += 1;
        assert_ne!(restarted, guard(&ws));

        ws.set_track_role(4, TrackRole::Lyrics).unwrap();
        let visual = LyricVisual::new(parse_lrc("[00:00]One\n[00:01]Two").unwrap());
        ws.assign_slot_lyrics(4, 12, visual, "Verse").unwrap();
        ws.trigger_clip_live(4, 12).unwrap();
        let first = guard(&ws);
        ws.trigger_clip_live(4, 12).unwrap();
        assert_ne!(first, guard(&ws));
    }

    #[test]
    fn releasing_after_controller_switch_or_cue_change_never_goes_live() {
        let mut ws = playing();
        let press = |w: &StudioWorkspace, hit, cue| Target::capture(w, hit, None, cue, |_| false);
        let actions = [
            Hit::Thumb(0, 2),
            Hit::Column(2),
            Hit::Rack(FxAction::Apply, false),
        ];
        let down = actions.map(|hit| press(&ws, hit, false));
        assert_ne!(down[1], press(&ws, Hit::Column(2), true));
        let eject = press(&ws, Hit::Eject(0), false);
        let stop = press(&ws, Hit::StopAll, false);
        ws.arena.layer_strips[0].bypassed = true;
        assert_eq!(eject, press(&ws, Hit::Eject(0), false));
        assert_eq!(stop, press(&ws, Hit::StopAll, false));
        ws.arena.layer_strips[0].bypassed = false;
        ws.trigger_clip_live(1, 0).unwrap();
        for (hit, before) in actions.into_iter().zip(down) {
            let after = press(&ws, hit, false);
            assert_eq!(before.media, after.media);
            assert_ne!(before, after);
        }
        assert_eq!(eject, press(&ws, Hit::Eject(0), false));
        assert_ne!(stop, press(&ws, Hit::StopAll, false));
    }

    #[test]
    fn a_retry_cannot_become_a_launch_when_the_decoder_recovers() {
        let mut ws = playing();
        ws.assign_slot_media(
            0,
            8,
            "retry.mov".into(),
            "Pending".into(),
            "video".into(),
            (1, 1),
        )
        .unwrap();
        for cue in [false, true] {
            let press = |failed| {
                Target::capture(&ws, Hit::Thumb(0, 8), None, cue, |key| {
                    failed && key == (0, 8)
                })
            };
            let retry = press(true);
            let launch = press(false);
            assert_eq!(retry.media, launch.media);
            assert_eq!(retry.program, launch.program);
            assert_ne!(retry, launch);
        }
    }

    #[test]
    fn a_press_is_single_use_even_when_a_list_is_rebuilt_before_release() {
        let mut receipt = Receipt::default();
        receipt.save(("route", 1u64, true));
        assert!(!receipt.consume(&("route", 2u64, true)));
        assert!(!receipt.consume(&("route", 1u64, true)));
        receipt.save(("route", 1u64, true));
        assert!(!receipt.consume(&("route", 1u64, false)));
        receipt.save(("route", 1u64, true));
        assert!(receipt.consume(&("route", 1u64, true)));
        assert!(!receipt.consume(&("route", 1u64, true)));
    }

    #[test]
    fn press_does_not_apply_a_changed_or_late_draft() {
        use FxAction::Apply;
        let mut ws = StudioWorkspace::new();
        ws.audition_rack(crate::fx::PRESETS[1].rack());
        let press = RackPress::capture(&ws, true, Apply);
        assert_ne!(press, RackPress::capture(&ws, false, Apply));
        assert!(ws.arm_rack());
        assert_ne!(press, RackPress::capture(&ws, true, Apply));
        assert!(ws.compare_rack(true));
        assert_ne!(press, RackPress::capture(&ws, true, Apply));
        assert!(ws.audition_rack(crate::fx::PRESETS[0].rack()));
        assert_ne!(press, RackPress::capture(&ws, true, Apply));
    }

    #[test]
    fn bindings_do_not_follow_an_overwritten_pad_or_a_restarted_source() {
        let mut ws = StudioWorkspace::new();
        let original = source(&ws, 0, 1).unwrap();
        ws.clip_matrix.slot_mut(0, 1).unwrap().transport.media_epoch += 1;
        assert_ne!(source(&ws, 0, 1), Some(original));
        let replaced = source(&ws, 0, 1).unwrap();
        ws.clip_matrix.slot_mut(0, 1).unwrap().transport.generation += 1;
        assert_ne!(source(&ws, 0, 1), Some(replaced));
    }
}
