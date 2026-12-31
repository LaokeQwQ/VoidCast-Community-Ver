//! Domo's preference sheet. A sample clock can only reach the interactive
//! portrait raster. It never replaces the badge feed or enters a show bus.
use super::*;
use crate::gpui_app::settings::Page;
use crate::theme::compact_px;
use gpui_component::tooltip::Tooltip;

const PERIOD: f32 = 0.60;

#[derive(Default)]
pub(super) struct Preview {
    sample: Motion,
    settings: Option<Settings>,
    tick: Option<Instant>,
    phase: f32,
    replay: Option<Instant>,
    // A drag from an old visit must not edit a reopened sheet.
    session: Rc<()>,
}

impl Preview {
    fn play(&mut self, now: Instant) {
        self.tick = None;
        self.replay = Some(now);
    }

    pub(super) fn frame(
        &mut self,
        now: Instant,
        cfg: Settings,
        feed: Option<Feed>,
    ) -> Option<motion::Face> {
        let replay = self
            .replay
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(1750));
        if cfg.movement == Movement::Still
            || (!replay && !matches!(feed, None | Some(Feed::Waiting)))
        {
            self.tick = None;
            self.replay = None;
            return None;
        }
        let style = Style {
            bounce: cfg.movement == Movement::Jump,
            still: false,
            gain: cfg.gain as f32 / 100.,
        };
        let first = self.tick.is_none() || self.settings != Some(cfg);
        let dt = if first {
            self.sample = Motion::default();
            self.sample.set_restrained(true);
            self.phase = 0.;
            // Start with a real crossing so the new movement is visible immediately.
            self.sample.advance(0.01, Feed::Clock(0.96), style);
            0.04
        } else {
            now.saturating_duration_since(self.tick.unwrap_or(now))
                .as_secs_f32()
                .min(0.10)
        };
        self.settings = Some(cfg);
        self.tick = Some(now);
        self.phase = (self.phase + dt / PERIOD).fract();
        self.sample.advance(dt, Feed::Clock(self.phase), style);
        Some(self.sample.face)
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Motion(Movement),
    Follow(Source),
}

impl Choice {
    fn applied(self, mut cfg: Settings) -> Settings {
        match self {
            Self::Motion(movement) => cfg.movement = movement,
            Self::Follow(source) => cfg.source = source,
        }
        cfg
    }
}

const MIN_GAIN: u16 = 25;
const MAX_GAIN: u16 = 200;
const STEP: u16 = 5;

fn gain_fraction(value: u16) -> f32 {
    (value.clamp(MIN_GAIN, MAX_GAIN) - MIN_GAIN) as f32 / (MAX_GAIN - MIN_GAIN) as f32
}

fn gain_at(left: f32, width: f32, x: f32) -> Option<u16> {
    if !left.is_finite() || !width.is_finite() || !x.is_finite() || width <= 1. {
        return None;
    }
    let steps = (MAX_GAIN - MIN_GAIN) / STEP;
    let norm = ((x - left) / width).clamp(0., 1.);
    Some(MIN_GAIN + (norm * steps as f32).round() as u16 * STEP)
}

#[derive(Clone)]
struct GainDrag(Rc<()>);

impl VoidCastStudioView {
    pub(super) fn motion_sheet_visible(&self) -> bool {
        self.drawer == Some(Drawer::Preferences) && self.settings_page == Page::Domo
    }

    fn motion_editable(&self) -> bool {
        self.motion_sheet_visible()
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
    }

    fn motion_preview(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let still = self.domo.settings.movement == Movement::Still;
        let demo = self
            .domo
            .preview
            .as_ref()
            .is_some_and(|preview| preview.tick.is_some());
        let caption = if still {
            self.tr(crate::msg::companion::STILL)
        } else if demo {
            self.tr(crate::msg::companion::SAMPLE_BEAT)
        } else if matches!(self.domo.feed, Some(Feed::Clock(_))) {
            self.tr(crate::msg::shared::METRONOME)
        } else {
            self.tr(crate::msg::shared::AUDIO_INPUT)
        };
        let size = if self.window_size.0 < 1100. {
            152.
        } else {
            164.
        };
        let hint = self.tr(crate::msg::companion::CLICK_SILENT_THREE_BEAT_PREVIEW);
        let portrait = div()
            .id("domo-motion-preview")
            .size(px(size))
            .flex_shrink_0()
            .child(self.domo.portraits.request(size, true))
            .when(!still, |body| {
                body.cursor_pointer()
                    .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.motion_editable() && this.domo.settings.movement != Movement::Still
                        {
                            if let Some(preview) = this.domo.preview.as_mut() {
                                preview.play(Instant::now());
                                this.domo.last_paint = None;
                                cx.notify();
                            }
                        }
                    }))
            });
        v_flex()
            .w(px(size))
            .flex_shrink_0()
            .items_center()
            .child(portrait)
            .child(
                self.body_text(caption)
                    .text_size(compact_px(12.))
                    .line_height(px(18.)),
            )
            .pb(px(4.))
            .rounded(px(9.))
            .bg(to_gpui_rgb(p.arena_well()))
    }

    fn motion_group(
        &self,
        options: &[(&'static str, &'static str, Choice)],
        cx: &mut Context<Self>,
    ) -> Div {
        let cfg = self.domo.settings;
        let p = self.theme.palette;
        let mut row = h_flex()
            .w_full()
            .gap(px(3.))
            .p(px(3.))
            .rounded(px(7.))
            .bg(to_gpui_rgb(p.arena_well()));
        for &(id, label, choice) in options {
            let selected = choice.applied(cfg) == cfg;
            let ink = if selected {
                p.arena_teal_bright()
            } else {
                p.arena_text()
            };
            let hint = match choice {
                Choice::Follow(Source::Follow) => Some(self.tr(crate::msg::companion::USE_BAND_SELECTED_F8_INCLUDING_CUSTOM)),
                Choice::Follow(Source::Auto) => Some(self.tr(crate::msg::companion::FAVOR_KICKS_THEN_VOCALS_BASS)),
                Choice::Follow(Source::Bpm) => Some(self.tr(crate::msg::companion::FOLLOW_METRONOME)),
                Choice::Follow(Source::Drum) => {
                    Some(self.tr(crate::msg::shared::KICK_SNARE_CYMBALS))
                }
                Choice::Follow(Source::Inst) => {
                    Some(self.tr(crate::msg::shared::FOLLOW_MELODIC_ACCOMPANIMENT))
                }
                _ => None,
            };
            row = row.child(
                h_flex()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .h(px(31.))
                    .items_center()
                    .justify_center()
                    .gap(px(5.))
                    .rounded(px(5.))
                    .whitespace_nowrap()
                    .text_size(compact_px(13.))
                    .text_color(to_gpui_rgb(ink))
                    .when(selected, |s| {
                        s.font_weight(FontWeight::SEMIBOLD)
                            .bg(to_gpui_rgb(p.arena_control()))
                            .border_1()
                            .border_color(to_gpui_hsla_alpha(ink, 0.58))
                            .child(icon_svg("icons/check.svg", px(14.), ink))
                    })
                    .when(!selected, |s| {
                        s.cursor_pointer()
                            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.motion_editable() {
                                    this.change_domo(choice.applied(this.domo.settings), cx);
                                }
                            }))
                    })
                    .when_some(hint, |s, hint| {
                        s.tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                    })
                    .child(label),
            );
        }
        row
    }

    fn adjust_motion_gain(&mut self, value: u16, cx: &mut Context<Self>) {
        if self.motion_editable() {
            self.change_domo(
                Settings {
                    gain: value.clamp(MIN_GAIN, MAX_GAIN),
                    ..self.domo.settings
                },
                cx,
            );
        }
    }

    fn motion_gain(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let gain = self.domo.settings.gain;
        let normal = Settings::default().gain;
        let position = gain_fraction(gain);
        let bounds = Rc::new(Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let painted = bounds.clone();
        let owner = cx.weak_entity();
        let session = self
            .domo
            .preview
            .as_ref()
            .map(|preview| preview.session.clone())
            .unwrap_or_default();
        let rail = div()
            .id("domo-gain-track")
            .flex_1()
            .relative()
            .h(px(30.))
            .cursor_ew_resize()
            .child(
                gpui::canvas(move |b, _, _| painted.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(13.))
                    .h(px(4.))
                    .w_full()
                    .rounded(px(2.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(position))
                            .rounded(px(2.))
                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(gpui::relative(gain_fraction(normal)))
                    .w(px(1.))
                    .h(px(10.))
                    .bg(to_gpui_rgb(p.arena_muted())),
            )
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .left(gpui::relative(position))
                    .ml(px(-6.))
                    .size(px(12.))
                    .rounded(px(6.))
                    .bg(to_gpui_rgb(p.arena_teal_bright())),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let b = bounds.get();
                    if let Some(value) = gain_at(
                        f32::from(b.left()),
                        f32::from(b.size.width),
                        f32::from(ev.position.x),
                    ) {
                        this.adjust_motion_gain(value, cx);
                    }
                }),
            )
            .on_drag(GainDrag(session), |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| crate::widgets::EmptyDragGhost)
            })
            .on_drag_move::<GainDrag>(move |ev, _, cx| {
                let Some(value) = gain_at(
                    f32::from(ev.bounds.left()),
                    f32::from(ev.bounds.size.width),
                    f32::from(ev.event.position.x),
                ) else {
                    return;
                };
                let session = ev.drag(cx).0.clone();
                let _ = owner.update(cx, |this, cx| {
                    if this
                        .domo
                        .preview
                        .as_ref()
                        .is_some_and(|v| Rc::ptr_eq(&v.session, &session))
                    {
                        this.adjust_motion_gain(value, cx);
                    }
                });
            });
        let step = |up, cx: &mut Context<Self>| {
            let enabled = if up { gain < MAX_GAIN } else { gain > MIN_GAIN };
            let (id, name) = if up {
                ("domo-gain-up", "+")
            } else {
                ("domo-gain-down", "−")
            };
            self.keycap(id, name, false)
                .w(px(28.))
                .px_0()
                .text_size(compact_px(15.))
                .when(!enabled, |s| s.cursor_default().opacity(0.45))
                .when(enabled, |s| {
                    s.on_click(cx.listener(move |this, _, _, cx| {
                        let current = this.domo.settings.gain;
                        this.adjust_motion_gain(
                            if up {
                                current + STEP
                            } else {
                                current.saturating_sub(STEP)
                            },
                            cx,
                        );
                    }))
                })
        };
        let reset = self.tr(crate::msg::shared::RESET_EDITOR);
        h_flex()
            .w_full()
            .items_center()
            .gap(px(11.))
            .child(step(false, cx))
            .child(rail)
            .child(step(true, cx))
            .child(
                div()
                    .w(px(48.))
                    .flex_shrink_0()
                    .text_size(compact_px(13.))
                    .text_center()
                    .child(format!("{gain}%")),
            )
            .child(
                div()
                    .id("domo-gain-reset")
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .text_size(compact_px(12.))
                    .text_color(to_gpui_rgb(if gain == normal {
                        p.arena_muted()
                    } else {
                        p.arena_teal_bright()
                    }))
                    .when(gain != normal, |b| {
                        b.cursor_pointer().on_click(
                            cx.listener(move |this, _, _, cx| this.adjust_motion_gain(normal, cx)),
                        )
                    })
                    .child(reset),
            )
    }

    pub(in crate::gpui_app) fn domo_motion_settings(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let cfg = self.domo.settings;
        let modes = self.motion_group(
            &[
                (
                    "motion-fluid",
                    self.tr(crate::msg::companion::FLUID),
                    Choice::Motion(Movement::Fluid),
                ),
                (
                    "motion-bounce",
                    self.tr(crate::msg::shared::BOUNCE),
                    Choice::Motion(Movement::Jump),
                ),
                (
                    "motion-still",
                    self.tr(crate::msg::companion::STILL),
                    Choice::Motion(Movement::Still),
                ),
            ],
            cx,
        );
        let timing = self.motion_group(
            &[
                (
                    "follow-f8",
                    self.tr(crate::msg::companion::FOLLOW_F8),
                    Choice::Follow(Source::Follow),
                ),
                (
                    "follow-auto",
                    self.tr(crate::msg::shared::AUTO),
                    Choice::Follow(Source::Auto),
                ),
                ("follow-clock", "BPM", Choice::Follow(Source::Bpm)),
            ],
            cx,
        );
        let lanes = self.motion_group(
            &[
                (
                    "follow-drum",
                    self.tr(crate::msg::shared::DRUM),
                    Choice::Follow(Source::Drum),
                ),
                (
                    "follow-inst",
                    self.tr(crate::msg::shared::INST),
                    Choice::Follow(Source::Inst),
                ),
                (
                    "follow-vocal",
                    self.tr(crate::msg::shared::VOCAL),
                    Choice::Follow(Source::Vocal),
                ),
                (
                    "follow-bass",
                    self.tr(crate::msg::shared::BASS),
                    Choice::Follow(Source::Bass),
                ),
            ],
            cx,
        );
        let row = |label: &'static str, controls: Div| {
            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(if self.prefs.english { 99. } else { 74. }))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(compact_px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(controls))
        };
        // Older profiles may point at a single percussion lane. Preserve and
        // name that narrower filter instead of showing Drum as selected.
        let legacy = match cfg.source {
            Source::Kick => Some(self.tr(crate::msg::companion::KICK_ONLY)),
            Source::Snare => Some(self.tr(crate::msg::companion::SNARE_ONLY)),
            Source::Hats => Some(self.tr(crate::msg::companion::HATS_ONLY)),
            _ => None,
        };
        let source = v_flex().w_full().gap(px(5.)).child(timing).child(lanes);
        let controls = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(12.))
            .child(row(self.tr(crate::msg::companion::MOTION), modes))
            .child(row(legacy.unwrap_or(self.tr(crate::msg::companion::FOLLOW)), source))
            .child(row(self.tr(crate::msg::companion::MOTION_SIZE), self.motion_gain(cx)));
        let note = if self.domo.save_error {
            self.tr(crate::msg::companion::COULD_NOT_SAVE_CHANGES_APPLY_SESSION)
        } else if self.domo.defer_save && self.has_outputs() {
            self.tr(crate::msg::companion::CHANGES_WILL_BE_SAVED_AFTER_OUTPUT)
        } else if cfg.movement == Movement::Still {
            self.tr(crate::msg::companion::FOLLOW_SIZE_APPLY_WHEN_MOTION_RESUMES)
        } else {
            self.tr(crate::msg::companion::SIZE_AFFECTS_DOMO_ONLY_ADJUST_AUDIO)
        };
        let practice = self.practice_blocker();
        let link = h_flex()
            .id("domo-practice-link")
            .gap(px(5.))
            .flex_shrink_0()
            .h(px(28.))
            .items_center()
            .px(px(4.))
            .rounded(px(5.))
            .text_size(compact_px(12.))
            .text_color(to_gpui_rgb(p.arena_muted()))
            .child(self.tr(crate::msg::companion::PRACTICE))
            .child(icon_svg(
                "icons/chevron-right.svg",
                px(12.),
                p.arena_muted(),
            ))
            .when_some(practice, |s, reason| {
                s.tooltip(move |w, cx| Tooltip::new(reason).build(w, cx))
            })
            .when(practice.is_none(), |s| {
                s.cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.motion_editable() && this.practice_blocker().is_none() {
                            // Open the chapter picker only; starting it is a separate gesture.
                            this.show_drawer(Some(Drawer::Beginner), window, cx);
                        }
                    }))
            });
        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(18.))
                    .items_center()
                    .child(self.motion_preview(cx))
                    .child(controls),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(14.))
                    .items_center()
                    .child(
                        self.body_text(note)
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .text_size(crate::theme::ui_px(12.))
                            .line_height(px(19.))
                            .when(self.domo.save_error, |s| {
                                s.text_color(to_gpui_rgb(p.arena_amber_text()))
                            }),
                    )
                    .child(link),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_track_reaches_both_limits_and_the_actual_default() {
        for value in (MIN_GAIN..=MAX_GAIN).step_by(STEP as usize) {
            let x = 18. + 176. * gain_fraction(value);
            assert_eq!(gain_at(18., 176., x), Some(value));
        }
        assert_eq!(gain_at(18., 176., -3.), Some(25));
        assert_eq!(gain_at(18., 176., 300.), Some(200));
        assert_eq!(gain_at(18., 0., 25.), None);
        assert_eq!(gain_at(18., 100., f32::NAN), None);
    }

    #[test]
    fn preview_replay_is_local_and_returns_to_live_input() {
        let start = Instant::now();
        let mut preview = Preview::default();
        let cfg = Settings::default();
        let feed = Some(Feed::Music {
            level: 0.2,
            accent: None,
        });
        assert!(preview.frame(start, cfg, feed).is_none());
        preview.play(start);
        assert!(preview.frame(start, cfg, feed).unwrap().pulse > 0.);
        assert!(
            preview
                .frame(start + Duration::from_secs(2), cfg, feed)
                .is_none()
        );
        assert!(
            preview
                .frame(start + Duration::from_secs(3), cfg, Some(Feed::Clock(0.25)))
                .is_none()
        );
    }

    #[test]
    fn silent_preview_uses_the_actual_selected_motion_and_gain() {
        let now = Instant::now();
        let mut preview = Preview::default();
        let cfg = Settings::default();
        let pulse = preview.frame(now, cfg, Some(Feed::Waiting)).unwrap();
        assert!(pulse.pulse > 0. && pulse.lift == 0.);
        let small = preview
            .frame(now, Settings { gain: 25, ..cfg }, None)
            .unwrap();
        assert!(small.pulse < pulse.pulse);
        let bounce = Choice::Motion(Movement::Jump).applied(cfg);
        let next = Choice::Follow(Source::Vocal).applied(bounce);
        assert_eq!(next.movement, Movement::Jump);
        assert_eq!(next.gain, cfg.gain);
        preview.frame(now, next, None);
        let lifted = preview
            .frame(now + Duration::from_millis(80), next, None)
            .unwrap();
        assert!(lifted.lift > 0.);
        preview.play(now);
        assert!(
            preview
                .frame(now, Choice::Motion(Movement::Still).applied(cfg), None)
                .is_none()
        );
    }
}
