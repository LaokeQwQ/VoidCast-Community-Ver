//! Program is a local setting. Changing a field, opening the drawer, and
//! discovering a display never starts a transport or rebinds another service.
use super::*;
use crate::network::Route;
use crate::theme::{compact_px, ui_px};
use crate::workspace::{
    MAX_DELAY_BYTES, PROGRAM_SIZES, delay_memory, valid_ndi_size, valid_program_size,
    valid_spout_size,
};
use gpui_component::input::InputEvent;
use std::net::Ipv4Addr;

mod destinations;
mod mapping;
mod overview;
mod program;
mod stage;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Window(DisplayTarget),
    Fullscreen(DisplayTarget),
    CloseStage,
    Spout { start: bool },
    Ndi { start: bool, ip: Ipv4Addr },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Channel {
    Program,
    Stage,
    Spout,
    Ndi,
}

impl Action {
    fn channel(&self) -> Channel {
        match self {
            Self::Window(_) | Self::Fullscreen(_) | Self::CloseStage => Channel::Stage,
            Self::Spout { .. } => Channel::Spout,
            Self::Ndi { .. } => Channel::Ndi,
        }
    }

    fn quick_video_request(&self, section: routing::Section) -> bool {
        section.video() && matches!(self, Self::Spout { start: true })
    }

    fn starts(&self) -> bool {
        match self {
            Self::Window(_) | Self::Fullscreen(_) => true,
            Self::CloseStage => false,
            Self::Spout { start } | Self::Ndi { start, .. } => *start,
        }
    }
}

// A blackout, test card, rescued frame or a replaced input may be what made
// the operator willing to open an output. Never carry that consent over to
// a different picture mode. Ordinary animation must not invalidate a click.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Picture {
    #[default]
    Program,
    Black,
    Fallback,
    FaultHold,
    Frozen,
    FrozenBlack,
    Loading,
    Test,
    Held,
    MasterDown,
    NoBackdrop,
}

// This is route readiness, not an attempt to infer brightness from pixels.
// Lyrics or effects can intentionally play over black. Keep confirmation
// available for those shows without treating them as a verified backdrop.
fn routed_picture(
    ws: &StudioWorkspace,
    live: Option<u16>,
    uploaded: impl Fn(u16) -> bool,
) -> Picture {
    if ws.arena.master_opacity <= 0. {
        return Picture::MasterDown;
    }
    let route = ws.picture_route();
    if STAGE_LAYERS
        .into_iter()
        .enumerate()
        .any(|(i, layer)| route.visible_if(ws, i, None, live == Some(layer)) && uploaded(layer))
    {
        Picture::Program
    } else {
        Picture::NoBackdrop
    }
}

// A MIDI/OSC hit can change the sources behind Picture::Program while a
// confirmation is open. Pin assignments and launches, not animation time,
// playback wraps, preview selection, or frame-by-frame audio modulation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerSource {
    slot: u32,
    media_epoch: u64,
    generation: u64,
    manual_line: Option<usize>,
    routed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct OutputLayers {
    take_serial: u64,
    layers: [Option<LayerSource>; STAGE_LAYERS.len()],
}

impl OutputLayers {
    pub(super) fn capture(ws: &StudioWorkspace) -> Self {
        let route = ws.picture_route();
        Self {
            // Promoting Preview preserves its generation, even on A -> B -> A.
            take_serial: ws.take_serial(),
            layers: std::array::from_fn(|i| {
                let slot = ws.running_slot(STAGE_LAYERS[i])?;
                Some(LayerSource {
                    slot: slot.id,
                    media_epoch: slot.transport.media_epoch,
                    generation: slot.transport.generation,
                    manual_line: slot.lyrics.as_ref()
                        .filter(|line| !line.follow_playback)
                        .and_then(|line| line.visible_line),
                    // Compare visibility edges, not continuous slider values.
                    routed: route.visible_if(ws, i, None, false),
                })
            }),
        }
    }
}

// Bind both clicks to the show, actual format and individual output sessions.
// An old Stop must never become Start after a worker exits asynchronously.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Request {
    action: Action,
    project: u64,
    size: [u32; 2],
    delay: u16,
    sessions: on_air::Sessions,
    source: Option<(Picture, Option<u16>, OutputLayers)>,
}

#[derive(Clone, PartialEq, Eq)]
struct Pending {
    request: Request,
    issued: Instant,
    operator_screen: bool,
}

impl Pending {
    fn current(&self, request: &Request, now: Instant) -> bool {
        &self.request == request
            && now.saturating_duration_since(self.issued) < Duration::from_secs(15)
    }
}

// Settings can visit F6/F8 and return. Retain unfinished fields (including
// empty inputs) only while their original Program is current, never approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FormatOrigin {
    project: u64,
    size: [u32; 2],
    saved: [u32; 2],
    delay: u16,
}

impl FormatOrigin {
    fn retain(self, drawer: Option<Drawer>, child: bool, current: Self) -> bool {
        (drawer == Some(Drawer::Preferences)
            || (child && matches!(drawer, Some(Drawer::Layout | Drawer::Network))))
            && self == current
    }
}

pub(super) struct OutputSettings {
    origin: Option<FormatOrigin>,
    width: Entity<InputState>,
    height: Entity<InputState>,
    pending: Option<Pending>,
    mapping_press: Option<mapping::MappingPress>,
    preferred_stage: Option<Action>,
    delay: u16,
    section: Channel,
}

impl OutputSettings {
    pub(super) fn new(window: &mut Window, cx: &mut Context<VoidCastStudioView>) -> Self {
        let mut field = || {
            let field = cx.new(|cx| {
                InputState::new(window, cx)
                    .validate(|s, _| s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
            });
            cx.subscribe(&field, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.output_settings.cancel();
                    cx.notify();
                }
            })
            .detach();
            field
        };
        Self {
            origin: None,
            width: field(),
            height: field(),
            pending: None,
            mapping_press: None,
            preferred_stage: None,
            delay: 0,
            section: Channel::Program,
        }
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
        self.mapping_press = None;
    }

    fn draft(&self, cx: &App) -> Option<[u32; 2]> {
        Some([
            self.width.read(cx).value().parse().ok()?,
            self.height.read(cx).value().parse().ok()?,
        ])
    }
}

impl VoidCastStudioView {
    fn editing_outputs(&self) -> bool {
        self.drawer == Some(Drawer::Preferences)
            && self.settings_page == settings::Page::Outputs
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
    }

    pub(super) fn editing_ndi_output(&self) -> bool {
        self.editing_outputs() && self.output_settings.section == Channel::Ndi
    }

    fn output_format_origin(&self) -> FormatOrigin {
        FormatOrigin {
            project: self.workspace.arena.project_generation,
            size: self.workspace.arena.program_size(),
            saved: self.prefs.program_size,
            delay: self.prefs.output_delay_ms,
        }
    }

    pub(super) fn refresh_output_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.output_settings.cancel();
        self.output_settings.preferred_stage = None;
        self.network_panel.cancel_ndi_actions();
        let current = self.output_format_origin();
        self.output_settings.origin = self
            .output_settings
            .origin
            .filter(|base| base.retain(self.drawer, self.settings_tool, current));
        if self.editing_outputs() {
            if self.output_settings.origin.is_none() {
                self.output_settings.section = overview::initial_section(self.output_masks().0);
                self.reset_format(window, cx);
            }
            if !self.beginner_practice {
                self.refresh_adapters(cx);
            }
        }
    }

    fn output_request(&self, action: Action) -> Request {
        Request {
            source: action.starts().then(|| {
                (
                    self.output_picture(),
                    self.gpu.live_input_layer(),
                    OutputLayers::capture(&self.workspace),
                )
            }),
            action,
            project: self.workspace.arena.project_generation,
            size: self.workspace.arena.program_size(),
            delay: self.prefs.output_delay_ms,
            sessions: self.output_sessions(),
        }
    }

    pub(super) fn output_picture(&self) -> Picture {
        let arena = &self.workspace.arena;
        if arena.blackout {
            Picture::Black
        } else if arena.freeze_hold && self.gpu.program_black() {
            Picture::FrozenBlack
        } else if self.gpu.program_black() && self.gpu.program_fault() {
            Picture::Fallback
        } else if self.gpu.program_black() {
            Picture::Black
        } else if self.gpu.program_fault() {
            Picture::FaultHold
        } else if arena.freeze_hold {
            Picture::Frozen
        } else if arena.master_opacity <= 0. {
            Picture::MasterDown
        } else if self.gpu.waiting_for_scene() {
            Picture::Loading
        } else if self.gpu.holding_for_media_failure() {
            Picture::Held
        } else if arena.show_test_card {
            Picture::Test
        } else {
            let ws = &self.workspace;
            routed_picture(ws, self.gpu.live_stage_layer(ws), |l| {
                self.gpu.picture_uploaded(ws, l)
            })
        }
    }

    pub(super) fn output_picture_note(&self) -> Option<&'static str> {
        Some(match self.output_picture() {
            Picture::Black => self.tr(crate::msg::output_settings::PROGRAM_BLACKED_OUT),
            Picture::Fallback => self.tr(crate::msg::output_settings::RENDER_INTERRUPTED_PROGRAM_BLACK),
            Picture::FaultHold => self.tr(crate::msg::output_settings::RENDER_INTERRUPTED_PROGRAM_HOLDING_FRAME),
            Picture::Frozen => self.tr(crate::msg::output_settings::PROGRAM_FROZEN),
            Picture::FrozenBlack => self.tr(crate::msg::output_settings::PROGRAM_FROZEN_BLACK),
            Picture::Loading => self.tr(crate::msg::output_settings::PROGRAM_WAITING_MEDIA),
            Picture::Held => self.tr(crate::msg::output_settings::MEDIA_UNAVAILABLE_PROGRAM_HOLDING_FRAME),
            Picture::Test => self.tr(crate::msg::output_settings::PROGRAM_SHOWS_TEST_CARD),
            Picture::MasterDown => self.tr(crate::msg::output_settings::MASTER_AT_ZERO),
            Picture::NoBackdrop => self.tr(crate::msg::output_settings::NO_VISIBLE_BACKGROUND_LAYER_CHECK_PROGRAM),
            Picture::Program => return None,
        })
    }

    // Checking a rendered image must not trigger readback or re-render. A size
    // change can reach the controls before it reaches the next GPU tick.
    pub(super) fn output_frame_ready(&self) -> bool {
        self.gpu.program_image.as_ref().is_some_and(|image| {
            if image.frame_count() == 0 {
                return false;
            }
            let size = image.size(0);
            [u32::from(size.width), u32::from(size.height)] == self.workspace.arena.program_size()
        })
    }

    pub(super) fn pending_program_edit(&self, cx: &App) -> bool {
        // A standalone F8 has no editor. Ignore its uninitialized inputs.
        self.output_settings.origin.is_some()
            && (self.editing_outputs()
                || (self.settings_tool && self.drawer == Some(Drawer::Network)))
            && self.format_dirty(cx)
    }

    fn output_blocker(&self, cx: &App) -> Option<&'static str> {
        self.output_start_blocker().or_else(|| {
            self.pending_program_edit(cx).then(|| {
                self.tr(crate::msg::output_settings::APPLY_RESET_PROGRAM_CHANGES_BEFORE_STARTING)
            })
        })
    }

    // The menu has no draft. Everything else, including frame readiness,
    // is identical to starting from the settings page.
    fn output_start_blocker(&self) -> Option<&'static str> {
        let size = self.workspace.arena.program_size();
        if self.beginner_practice {
            Some(self.tr(crate::msg::output_settings::EXTERNAL_OUTPUTS_STAY_OFF_PRACTICE))
        } else if self.emergency_cut_latched {
            Some(self.tr(crate::msg::output_settings::RESET_EMERGENCY_CUT_BEFORE_STARTING_OUTPUT))
        } else if !valid_program_size(size)
            || delay_memory(size, self.prefs.output_delay_ms) > MAX_DELAY_BYTES
        {
            Some(self.tr(crate::msg::output_settings::CHECK_PROGRAM_DIMENSIONS_DELAY_BUFFER))
        } else if self.workspace.arena.freeze_hold {
            Some(self.tr(crate::msg::output_settings::RELEASE_FREEZE_BEFORE_STARTING_OUTPUT))
        } else if self.show_guard.reviewing()
            || self.show_panel.busy()
            || self.workspace.arena.take_active
            || self.gpu.waiting_for_scene()
            || !self.output_frame_ready()
        {
            Some(self.tr(crate::msg::output_settings::WAITING_PROGRAM))
        } else {
            None
        }
    }

    fn accepts_output_request(&self, request: &Request, cx: &App) -> bool {
        let active_page =
            self.editing_outputs() && self.output_settings.section == request.action.channel();
        // Only a local Spout *start* may be armed in F8.
        let quick_start = self.drawer == Some(Drawer::Network)
            && request
                .action
                .quick_video_request(self.network_panel.section)
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none();
        if !(active_page || quick_start)
            || (request.action.starts() && self.output_blocker(cx).is_some())
            || self.output_request(request.action.clone()) != *request
        {
            return false;
        }
        let net = &self.network_panel;
        match &request.action {
            Action::Window(_) => !self.stage_output.is_open(),
            Action::Fullscreen(display) => !self.stage_output.is_open() && display.can_project(),
            Action::CloseStage => self.stage_output.is_open(),
            Action::Spout { start } => {
                *start == net.spout.output_session().is_none()
                    && (!*start || (spout::SUPPORTED && valid_spout_size(request.size)))
            }
            Action::Ndi { start, ip } => {
                *start == net.ndi_session().is_none()
                    && (!*start
                        || (*ip == self.prefs.network.ndi
                            && *ip == net.draft.ndi
                            && !net.ndi_scanning()
                            && net.can_start_ndi(*ip)
                            && valid_ndi_size(request.size)))
            }
        }
    }

    fn confirm_output(&mut self, ticket: &Pending, window: &mut Window, cx: &mut Context<Self>) {
        let request = &ticket.request;
        if self.output_settings.pending.take().as_ref() != Some(ticket)
            || !window.is_window_active()
            || !ticket.current(request, Instant::now())
            || !self.accepts_output_request(request, cx)
        {
            self.flash(self.tr(crate::msg::output_settings::OUTPUT_CHANGED_SELECT_DESTINATION_AGAIN));
            return;
        }
        match &request.action {
            Action::Window(display) => {
                self.network_panel.meter.stop_local_test();
                if let Err(error) = self
                    .stage_output
                    .open_program_window(display, request.size, cx)
                {
                    self.flash(format!(
                        "{}: {error}",
                        self.tr(crate::msg::output_settings::CANNOT_OPEN_OUTPUT_WINDOW)
                    ));
                }
            }
            Action::Fullscreen(display) => {
                if !ticket.operator_screen
                    && window.display(cx).is_none_or(|d| d.id() == display.id)
                {
                    self.flash(self.tr(crate::msg::output_settings::CONSOLE_MOVED_DISPLAY_CONFIRM_AGAIN));
                    return;
                }
                self.open_stage(Some(display), cx);
            }
            Action::CloseStage => self.stage_output.close(),
            Action::Spout { .. } => self.toggle_spout_sender(),
            Action::Ndi { .. } => self.toggle_ndi_sender(),
        }
    }

    fn output_button(
        &self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        active: bool,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        self.keycap(id, text, active)
            .h(px(34.))
            .text_size(compact_px(13.))
            .flex_shrink_0()
            .when(!enabled, |b| b.opacity(0.5).cursor_default())
    }

    fn output_card(&self) -> Div {
        let p = self.theme.palette;
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(10.))
            .p(px(14.))
            .rounded(px(12.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
    }

    fn output_note(&self, text: impl Into<SharedString>, warning: bool) -> Div {
        let p = self.theme.palette;
        self.body_text(text)
            .min_w_0()
            .text_size(ui_px(13.))
            .line_height(px(21.))
            .text_color(to_gpui_rgb(if warning {
                p.arena_amber_text()
            } else {
                p.arena_muted()
            }))
    }

    /// Intrinsic labels in GPUI wrapping rows must keep a measured width.
    /// Otherwise the row can shrink CJK and numbers to one glyph per line.
    fn output_label(&self, text: impl Into<SharedString>, warning: bool) -> Div {
        self.output_note(text, warning).flex_shrink_0().whitespace_nowrap()
    }

    pub(super) fn render_output_settings(&self, cx: &mut Context<Self>) -> Div {
        let section = self.output_settings.section;
        let mut page = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(10.))
            .child(self.output_overview(cx));
        if section != Channel::Program {
            if let Some(reason) = self.output_blocker(cx) {
                page = page.child(self.output_note(reason, true));
            }
        }
        page.child(match section {
            Channel::Program => self.program_card(cx),
            Channel::Stage => self.stage_card(cx),
            Channel::Spout => self.spout_card(cx),
            Channel::Ndi => self.ndi_card(cx),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_needs_a_routed_and_uploaded_picture_or_explicit_confirmation() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.arena.layer_strips[0].bus = CrossfaderBus::None;
        let picture = |ws: &StudioWorkspace| routed_picture(ws, None, |_| true);
        assert_eq!(picture(&ws), Picture::NoBackdrop);
        assert_eq!(routed_picture(&ws, Some(0), |_| false), Picture::NoBackdrop);
        assert_eq!(routed_picture(&ws, Some(0), |l| l == 0), Picture::Program);
        ws.assign_slot_shader(0, 8, 1, "Background").unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        assert_eq!(picture(&ws), Picture::Program);
        assert_eq!(routed_picture(&ws, None, |_| false), Picture::NoBackdrop);
        ws.arena.layer_strips[0].bypassed = true;
        assert_eq!(picture(&ws), Picture::NoBackdrop);
        ws.arena.layer_strips[0].bypassed = false;
        ws.arena.master_opacity = 0.;
        assert_eq!(picture(&ws), Picture::MasterDown);
        ws.arena.master_opacity = 1.;
        ws.arena.layer_strips[0].bus = CrossfaderBus::A;
        ws.arena.crossfader = 1.;
        assert_eq!(picture(&ws), Picture::NoBackdrop);
        ws.arena.crossfader = 0.5;
        assert_eq!(picture(&ws), Picture::Program);
    }

    #[test]
    fn output_approval_tracks_live_launches_but_not_animation_or_preview() {
        let issued = Instant::now();
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(3, 0).unwrap();
        let request = |ws: &StudioWorkspace, start| Request {
            action: Action::Ndi { start, ip: Ipv4Addr::UNSPECIFIED },
            project: ws.arena.project_generation,
            size: ws.arena.program_size(),
            delay: 0,
            sessions: on_air::Sessions::default(),
            source: start.then(|| (Picture::Program, None, OutputLayers::capture(ws))),
        };
        let ticket = |start| Pending { request: request(&ws, start), issued, operator_screen: false };
        let launch = ticket(true);
        let stop = ticket(false);
        let now = issued + Duration::from_secs(1);
        ws.advance_playback(0.1);
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.active_deck = 1;
        ws.clip_matrix.set_layer_opacity(0, 0.7).unwrap();
        assert!(launch.current(&request(&ws, true), now));
        ws.arena.layer_strips[0].bypassed = true;
        assert!(!launch.current(&request(&ws, true), now));
        ws.arena.layer_strips[0].bypassed = false;
        ws.trigger_clip_live(3, 1).unwrap();
        assert!(!launch.current(&request(&ws, true), now));
        assert!(stop.current(&request(&ws, false), now));
        // A -> B -> A must not restore consent for the first launch of A.
        ws.trigger_clip_live(3, 0).unwrap();
        assert!(!launch.current(&request(&ws, true), now));
        let current = OutputLayers::capture(&ws);
        let t = &mut ws.clip_matrix.slot_mut(3, 0).unwrap().transport;
        t.media_epoch = t.media_epoch.wrapping_add(1);
        assert_ne!(current, OutputLayers::capture(&ws));
        let assigned = OutputLayers::capture(&ws);
        ws.eject_arena_layer(3);
        assert_ne!(assigned, OutputLayers::capture(&ws));
        assert!(stop.current(&request(&ws, false), now));
    }

    #[test]
    fn output_approval_cannot_be_restored_by_taking_the_same_pad_back() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.layer_strips[0].auto_transition_sec = 0.;
        let first = OutputLayers::capture(&ws);
        for col in [1, 0] {
            ws.select_clip_for_preview(0, col).unwrap();
            ws.start_take_transition();
        }
        let again = OutputLayers::capture(&ws);
        assert_eq!(first.layers, again.layers);
        assert_ne!(first, again);
    }

    #[test]
    fn program_draft_only_follows_the_original_settings_session() {
        let draft = FormatOrigin {
            project: 7,
            size: [1280, 720],
            saved: [1920, 1080],
            delay: 500,
        };
        for child in [Drawer::Layout, Drawer::Network] {
            assert!(draft.retain(Some(child), true, draft));
            assert!(!draft.retain(Some(child), false, draft));
        }
        assert!(draft.retain(Some(Drawer::Preferences), false, draft));
        assert!(!draft.retain(None, false, draft));
        assert!(!draft.retain(Some(Drawer::Shows), true, draft));
        for changed in [
            FormatOrigin {
                project: 8,
                ..draft
            },
            FormatOrigin {
                size: [768, 432],
                ..draft
            },
            FormatOrigin {
                saved: [768, 432],
                ..draft
            },
            FormatOrigin {
                delay: 250,
                ..draft
            },
        ] {
            assert!(!draft.retain(Some(Drawer::Preferences), false, changed));
            assert!(!draft.retain(Some(Drawer::Network), true, changed));
        }
    }

    #[test]
    fn only_f8_video_can_confirm_a_local_spout_start() {
        use routing::Section;
        let start = Action::Spout { start: true };
        for page in [Section::Video, Section::All] {
            assert!(start.quick_video_request(page));
            assert!(!Action::Spout { start: false }.quick_video_request(page));
            assert!(
                !Action::Ndi {
                    start: true,
                    ip: Ipv4Addr::LOCALHOST
                }
                .quick_video_request(page)
            );
            assert!(!Action::CloseStage.quick_video_request(page));
        }
        for page in [Section::Audio, Section::Adapters, Section::Sharing] {
            assert!(!start.quick_video_request(page));
        }
        let request = Request {
            action: start,
            project: 7,
            size: [1280, 720],
            delay: 0,
            sessions: on_air::Sessions::default(),
            source: Some((Picture::Program, None, OutputLayers::default())),
        };
        let now = Instant::now();
        let ticket = Pending {
            request: request.clone(),
            issued: now,
            operator_screen: false,
        };
        assert!(ticket.current(&request, now));
        assert!(!ticket.current(
            &Request {
                source: Some((Picture::Black, None, OutputLayers::default())),
                ..request.clone()
            },
            now
        ));
        assert!(!ticket.current(
            &Request {
                delay: 250,
                ..request.clone()
            },
            now
        ));
        assert!(!ticket.current(
            &Request {
                action: Action::Spout { start: false },
                ..request.clone()
            },
            now
        ));
        assert!(!ticket.current(&request, now + Duration::from_secs(15)));
    }

    #[test]
    fn stale_confirmation_does_not_start_or_replace_an_output() {
        let issued = Instant::now();
        let request = Request {
            action: Action::Ndi {
                start: true,
                ip: Ipv4Addr::UNSPECIFIED,
            },
            project: 12,
            size: [1920, 1080],
            delay: 0,
            sessions: on_air::Sessions::default(),
            source: Some((Picture::Program, None, OutputLayers::default())),
        };
        let ticket = Pending {
            request: request.clone(),
            issued,
            operator_screen: false,
        };
        assert!(ticket.current(&request, issued + Duration::from_secs(14)));
        assert!(!ticket.current(&request, issued + Duration::from_secs(15)));
        for other in [
            Request {
                source: Some((Picture::Test, None, OutputLayers::default())),
                ..request.clone()
            },
            Request {
                source: Some((Picture::Black, None, OutputLayers::default())),
                ..request.clone()
            },
            Request {
                source: Some((Picture::Program, Some(1), OutputLayers::default())),
                ..request.clone()
            },
            Request {
                project: 13,
                ..request.clone()
            },
            Request {
                size: [1280, 720],
                ..request.clone()
            },
            Request {
                delay: 250,
                ..request.clone()
            },
            Request {
                action: Action::Ndi {
                    start: true,
                    ip: Ipv4Addr::LOCALHOST,
                },
                ..request.clone()
            },
            Request {
                action: Action::Spout { start: true },
                ..request.clone()
            },
            Request {
                sessions: on_air::Sessions::test_stage(1),
                ..request.clone()
            },
        ] {
            assert!(!ticket.current(&other, issued));
        }
        let stop = Request {
            action: Action::CloseStage,
            source: None,
            sessions: on_air::Sessions::test_stage(9),
            ..request
        };
        let old = Pending {
            request: stop.clone(),
            issued,
            operator_screen: false,
        };
        assert!(!old.current(
            &Request {
                sessions: on_air::Sessions::test_stage(10),
                ..stop
            },
            issued
        ));
    }
}
