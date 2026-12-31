//! Operator-only companion. No device ownership, scene entries, input events
//! sent to the deck, or drawing in Program, Stage, Preview or capture textures.
use super::*;
#[cfg(any(windows, target_os = "macos", test))]
use crate::fx::Trigger;
#[cfg(any(windows, target_os = "macos"))]
use crate::workspace::{BeatBand, BeatResponse};
use std::{cell::Cell, rc::Rc};
mod card;
mod config;
mod ink;
mod motion;
mod panel;
mod portrait;
mod preferences;
mod quick_help;
#[cfg(any(windows, target_os = "macos", test))]
mod rhythm;
use config::{Movement, Settings, Source};
use motion::{Feed, Motion, Style};

type Anchor = Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>;

#[derive(Default)]
pub(super) struct Companion {
    settings: Settings,
    motion: Motion,
    #[cfg(any(windows, target_os = "macos"))]
    listener: rhythm::Listener,
    #[cfg(any(windows, target_os = "macos"))]
    route: Option<BeatResponse>,
    feed: Option<Feed>,
    pub(super) anchor: Anchor,
    last_paint: Option<Instant>,
    portraits: portrait::Portraits,
    preview: Option<Box<preferences::Preview>>,
    touch: card::Touch,
    quick_help: Option<quick_help::Topic>,
    panel_scroll: gpui::ScrollHandle,
    mouse: Option<gpui::Point<gpui::Pixels>>,
    pub(super) expanded: bool,
    strikes: u8,
    saving: bool,
    defer_save: bool,
    save_error: bool,
}

impl Companion {
    pub(super) fn new(capture: bool) -> Self {
        let mut result = Self::default();
        if !capture {
            result.settings = Settings::load(&studio_dir().join("domo.json"));
            if let Ok(t) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                result.motion.vary(t.subsec_nanos());
            }
            result.hello();
        }
        result
    }
    fn reset_feed(&mut self) {
        self.motion.reset_drive();
        self.feed = None;
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.listener = rhythm::Listener::default();
            self.route = None;
        }
    }

    pub(super) fn activity(&mut self) {
        self.motion.activity();
    }

    pub(super) fn hello(&mut self) {
        self.activity();
        self.motion.hello();
    }
    // Count accepted key / MIDI / pointer contacts, not pad levels. A new
    // strike can land during the tail of the same pad or between UI frames.
    pub(super) fn strike(&mut self) {
        self.activity();
        self.strikes = self.strikes.saturating_add(1);
    }
    pub(super) fn tempo_found(&mut self) {
        self.motion.tempo_found();
    }
    pub(super) fn thanks(&mut self) {
        self.motion.cheer();
    }
    pub(super) fn celebrate(&mut self) {
        self.motion.finale();
    }
    pub(super) fn close(&mut self) -> bool {
        std::mem::take(&mut self.expanded)
    }
}

fn choose_feed(source: Source, phase: f32, practice: bool, live: Option<Feed>) -> Feed {
    match source {
        Source::Bpm => Feed::Clock(phase),
        Source::Follow | Source::Auto if practice && live.is_none() => Feed::Clock(phase),
        _ => live.unwrap_or(Feed::Waiting),
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl Source {
    fn response(self, mut f8: BeatResponse) -> BeatResponse {
        // Override only this portrait's frequency lane. Sensitivity, gain and
        // threshold are evaluated exactly once on the raw block by F8's DSP.
        f8.band = match self {
            Self::Follow | Self::Bpm => f8.band,
            Self::Auto => BeatBand::Auto,
            Self::Drum => BeatBand::Drum,
            Self::Inst => BeatBand::Inst,
            Self::Kick => BeatBand::Kick,
            Self::Vocal => BeatBand::Vocal,
            Self::Bass => BeatBand::Bass,
            Self::Snare => BeatBand::Snare,
            Self::Hats => BeatBand::Hats,
        };
        f8
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn musical_feed(
    listener: &mut rhythm::Listener,
    response: BeatResponse,
    raw: &voidcast_native::audio_analysis::AudioFeatures,
) -> Feed {
    let meter = response.measure(raw);
    let hit = response.hit(raw).map(|hit| rhythm::Hit {
        frame: hit.frame,
        age: hit.age,
        power: hit.power,
    });
    // The note may have decayed by the time the UI sees it. Keep the
    // accepted strike but silence the held level below the same F8 gate.
    let level = if meter.drive > meter.threshold {
        meter.drive
    } else {
        0.
    };
    listener.listen(raw.music.sample_rate, raw.frames_processed, level, hit)
}

#[cfg(any(windows, target_os = "macos", test))]
fn legacy_feed(source: Source, meter: impl Fn(Trigger) -> Option<f32>) -> Option<Feed> {
    let trigger = match source {
        Source::Follow | Source::Auto => Trigger::Band,
        Source::Kick | Source::Bass => Trigger::Bass,
        Source::Vocal | Source::Snare => Trigger::Mids,
        Source::Hats => Trigger::Treble,
        // This fallback only runs without a classifier. Broadband energy
        // is not evidence of a drum hit or a melodic note.
        Source::Drum | Source::Inst | Source::Bpm => return None,
    };
    let level = meter(trigger)?;
    let hit = if trigger == Trigger::Band {
        meter(Trigger::Hit).unwrap_or(0.)
    } else {
        0.
    };
    Some(Feed::Live { level, hit })
}

impl VoidCastStudioView {
    fn domo_available(&self) -> bool {
        self.drawer.is_none()
            && !self.workspace.arena.show_shortcuts
            && !self.show_splash
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.emergency_cut_latched
            && !self.workspace.arena.show_midi_map
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn domo_audio(&mut self, source: Source) -> Option<Feed> {
        // A warm or bypassed input may still be metered in F8. Never animate
        // it, nor replace a disconnected device with the project clock.
        let (raw, routed) = self.meter_inputs()?;
        // An unselected instrument, a muted FX route, or a warm monitor can
        // keep Domo awake. Only the active visual route can make it dance.
        if raw.low.max(raw.mid).max(raw.high).max(raw.envelope) > 0.008
            || raw.full_beat_pulse > 0.04
        {
            self.domo.activity();
        }
        routed?;
        let response = source.response(self.workspace.arena.beat_response);
        if response.sensitivity == 0 {
            return None;
        }
        if self.domo.route != Some(response) {
            self.domo.reset_feed();
            self.domo.route = Some(response);
        }
        if raw.music.sample_rate == 0 {
            return legacy_feed(source, |trigger| self.gpu.fx_trigger_level(trigger));
        }
        Some(musical_feed(&mut self.domo.listener, response, &raw))
    }

    pub(super) fn step_domo(&mut self, dt: f32, cx: &mut Context<Self>) {
        let choice = self.domo.settings;
        #[cfg(any(windows, target_os = "macos"))]
        let live = if choice.source == Source::Bpm {
            None
        } else {
            self.domo_audio(choice.source)
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let live = None;
        let feed = choose_feed(
            choice.source,
            self.metronome_phase(),
            self.gpu.practice_pulse().is_some(),
            live,
        );
        if self
            .domo
            .feed
            .is_some_and(|last| std::mem::discriminant(&last) != std::mem::discriminant(&feed))
        {
            self.domo.reset_feed();
        }
        self.domo.feed = Some(feed);
        let restrained = self.workspace.mode == StudioMode::OnAir
            || self.has_outputs()
            || self.emergency_cut_latched
            || self.preflight.is_some()
            || self.workspace.arena.blackout
            || self.workspace.arena.freeze_hold;
        if self.drawer.is_some()
            || self.domo.expanded
            || self.coach.active
            || self.workspace.arena.show_shortcuts
            || self.workspace.arena.show_midi_map
            || self.beginner_practice
            || self.show_guard.reviewing()
        {
            self.domo.activity();
        }
        self.domo.motion.set_interaction_rate(self.prefs.domo_rate);
        self.domo.motion.set_restrained(restrained);
        let hits = std::mem::take(&mut self.domo.strikes);
        let playing =
            self.workspace.arena.drum.loop_mode() == crate::real_midi::DrumLoopMode::Playing;
        self.domo.motion.observe_pads(hits, playing);
        let airborne = self.domo.motion.face.lift > 0.;
        self.domo.motion.advance(
            dt,
            feed,
            Style {
                bounce: choice.movement == Movement::Jump,
                still: choice.movement == Movement::Still,
                gain: choice.gain as f32 / 100.,
            },
        );
        // Do not lose a weak strike or a touchdown between portrait paints.
        let attack = matches!(
            feed,
            Feed::Music {
                accent: Some(_),
                ..
            }
        );
        if choice.movement != Movement::Still
            && (attack || (airborne && self.domo.motion.face.lift == 0.))
        {
            self.domo.last_paint = None;
        }
        self.save_domo(cx);
    }

    pub(super) fn prepare_domo(&mut self, window: &mut Window) {
        if !self.domo_available() {
            self.domo.close();
        }
        if self.domo.quick_help.is_some() && self.domo_help_scroll().is_none() {
            self.domo.quick_help = None;
        }
        let motion_sheet = self.motion_sheet_visible();
        let d = &mut self.domo;
        if window.is_window_active() && window.is_window_hovered() {
            let mouse = window.mouse_position();
            if d.mouse.replace(mouse) != Some(mouse) {
                d.activity();
            }
        }
        let still = d.settings.movement == Movement::Still;
        let now = Instant::now();
        // The settings sheet can borrow the interactive portrait's raster:
        // cards and lessons are hidden here. The badge always uses the real face.
        let switching = motion_sheet != d.preview.is_some();
        let touch = if motion_sheet {
            d.preview.get_or_insert_with(Default::default).frame(now, d.settings, d.feed)
        } else {
            d.preview = None;
            d.touch.pose(now, d.motion.face, still)
        };
        let forced = d.last_paint.is_none();
        let due = d.last_paint.is_none_or(|last| {
            !still && now.saturating_duration_since(last) >= Duration::from_millis(31)
        });
        if due {
            d.last_paint = Some(now);
        }
        d.portraits.begin(
            window,
            d.motion.face,
            touch,
            d.settings.movement == Movement::Jump,
            due || switching,
            forced,
        );
    }

    pub(super) fn domo_portrait(&self, extent: f32) -> Div {
        div()
            .size(px(extent))
            .flex_shrink_0()
            .child(self.domo.portraits.request(extent, false))
    }

    pub(in crate::gpui_app) fn interactive_domo_portrait(
        &self,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = div()
            .id(("domo-touch", size.round() as usize))
            .size_full()
            .cursor_pointer()
            .child(self.domo.portraits.request(size, true))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.domo.activity();
                if this.domo.touch.tap(Instant::now()) {
                    this.domo.last_paint = None;
                    cx.notify();
                }
            }));
        div().size(px(size)).flex_shrink_0().child(body)
    }

    pub(super) fn render_domo_badge(
        &self,
        live: bool,
        _compact: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let anchor = self.domo.anchor.clone();
        let chatting = false;
        let enabled = self.domo_available() || chatting;
        let unread = false;
        h_flex()
            .id("domo-badge")
            .relative()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .h(px(if live { 48. } else { 40. }))
            .child(self.domo_portrait(if live { 52. } else { 44. }))
            .when(unread, |b| {
                b.child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .right(px(2.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(to_gpui_rgb(p.arena_teal_bright())),
                )
            })
            .child(
                gpui::canvas(
                    move |bounds, _, _| anchor.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(self.domo.expanded || chatting, |b| {
                b.bg(to_gpui_rgb(p.arena_control()))
            })
            .when(enabled, |b| {
                b.cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        if !this.domo_available() {
                            return;
                        }
                        this.cancel_take_on_press();
                        this.fence_phrase_control();
                        this.domo.expanded = !this.domo.expanded;
                        if this.domo.expanded {
                            this.domo.panel_scroll.set_offset(point(px(0.), px(0.)));
                            this.coach.pause();
                        }
                        cx.notify();
                    }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_or_unstarted_audio_does_not_fake_a_beat() {
        use Source::*;
        for source in [Follow, Auto, Drum, Inst, Kick, Vocal, Bass, Snare, Hats] {
            assert_eq!(choose_feed(source, 0.4, false, None), Feed::Waiting);
        }
        assert_eq!(choose_feed(Bpm, 0.4, false, None), Feed::Clock(0.4));
        assert_eq!(choose_feed(Follow, 0.4, true, None), Feed::Clock(0.4));
        assert_eq!(choose_feed(Auto, 0.4, true, None), Feed::Clock(0.4));
        for source in [Drum, Inst, Vocal, Bass] {
            assert_eq!(choose_feed(source, 0.4, true, None), Feed::Waiting);
        }
        for source in [Drum, Inst] {
            assert_eq!(legacy_feed(source, |_| Some(1.)), None);
        }
        let real = Feed::Live {
            level: 0.23,
            hit: 0.,
        };
        assert_eq!(choose_feed(Auto, 0.4, true, Some(real)), real);
        assert_eq!(choose_feed(Bpm, 0.4, true, Some(real)), Feed::Clock(0.4));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn overriding_a_lane_does_not_rescale_the_audio_route() {
        let f8 = BeatResponse {
            band: BeatBand::Custom,
            sensitivity: 155,
            ..BeatResponse::default()
        };
        for (source, band) in [
            (Source::Follow, BeatBand::Custom),
            (Source::Auto, BeatBand::Auto),
            (Source::Drum, BeatBand::Drum),
            (Source::Inst, BeatBand::Inst),
            (Source::Kick, BeatBand::Kick),
            (Source::Vocal, BeatBand::Vocal),
            (Source::Bass, BeatBand::Bass),
            (Source::Snare, BeatBand::Snare),
            (Source::Hats, BeatBand::Hats),
        ] {
            assert_eq!(source.response(f8), BeatResponse { band, ..f8 });
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_quiet_kick_under_a_louder_held_tone_keeps_the_downbeat_through_f8() {
        use voidcast_native::audio_analysis::AudioAnalyzer;
        const RATE: u32 = 48_000;
        const PERIOD: usize = 22_500; // 128 BPM
        const START: usize = 24_000;
        let mut analyzer = AudioAnalyzer::new(RATE, 1);
        let mut ear = rhythm::Listener::default();
        let mut closed = rhythm::Listener::default();
        let f8 = BeatResponse::default();
        let blocked = BeatResponse {
            threshold: 100,
            auto_threshold: false,
            ..f8
        };
        let mut pulses = 0;
        // The GUI only sees every fourth callback. A real hit must outlive
        // the packet in which it occurred but not count more than once.
        for block in 0..(START + 10 * PERIOD) / 256 {
            let signal: [f32; 256] = std::array::from_fn(|i| {
                let frame = block * 256 + i;
                let angle = std::f64::consts::TAU / f64::from(RATE);
                let bed = 0.20 * (650. * angle * frame as f64).sin();
                let kick = frame.saturating_sub(START) % PERIOD;
                let bass = if kick < 3840 {
                    0.04 * (75. * angle * kick as f64).sin()
                } else {
                    0.
                };
                (bed + bass) as f32
            });
            let raw = analyzer.process_mono(&signal);
            if block % 4 != 3 {
                continue;
            }
            let feed = musical_feed(&mut ear, f8, &raw);
            let muted = musical_feed(&mut closed, blocked, &raw);
            assert_eq!(
                muted,
                Feed::Music {
                    level: 0.,
                    accent: None
                }
            );
            if raw.frames_processed >= (START + 4 * PERIOD) as u64
                && matches!(
                    feed,
                    Feed::Music {
                        accent: Some(_),
                        ..
                    }
                )
            {
                pulses += 1;
            }
        }
        assert_eq!(pulses, 6);
    }

    #[test]
    fn legacy_band_choices_reject_other_bands_and_unrelated_hit_pulses() {
        for (source, band) in [
            (Source::Bass, Trigger::Bass),
            (Source::Kick, Trigger::Bass),
            (Source::Vocal, Trigger::Mids),
            (Source::Snare, Trigger::Mids),
            (Source::Hats, Trigger::Treble),
        ] {
            assert_eq!(
                legacy_feed(source, |b| Some(if b == band { 0.31 } else { 0.9 })),
                Some(Feed::Live {
                    level: 0.31,
                    hit: 0.
                })
            );
        }
        assert_eq!(
            legacy_feed(Source::Auto, |b| Some(if b == Trigger::Hit {
                0.82
            } else {
                0.3
            })),
            Some(Feed::Live {
                level: 0.3,
                hit: 0.82
            })
        );
    }
}
