use super::*;
use gpui::MouseButton;

impl VoidCastStudioView {
    fn borrow_control(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        action: Control,
        active: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let seen = self.phrases.source.as_ref().and_then(|s| s.bar());
        let revision = self.phrases.revision;
        self.keycap(id, label, active)
            .h(px(27.))
            .px(px(9.))
            .text_size(crate::theme::compact_px(12.))
            .when(!enabled, |b| b.opacity(0.42).cursor_default())
            .when(enabled, |b| {
                b.on_click(cx.listener(move |this, e: &gpui::ClickEvent, w, cx| {
                    if e.click_count() <= 1 {
                        this.use_rhythm(action, seen, revision, w, cx);
                    } else {
                        cx.stop_propagation();
                    }
                }))
            })
    }

    pub(in crate::gpui_app::drum::phrases) fn rhythm_compare(&self, cx: &mut Context<Self>) -> Div {
        let desk = &self.phrases;
        let can = desk.source.as_ref().is_some_and(|s| {
            !s.is_waiting()
                && s.audition.phrase.is_some()
                && desk
                    .selected()
                    .phrase()
                    .is_some_and(|p| self.workspace.arena.drum.phrase_safe(p))
        });
        let original = desk.viewing_original();
        let p = self.theme.palette;
        if !can {
            return div()
                .text_size(crate::theme::compact_px(12.))
                .text_color(to_gpui_rgb(p.arena_muted()))
                .child(if desk.selected().phrase().is_some() {
                    self.tr(crate::msg::performance::DRAFT_INTACT)
                } else {
                    self.tr(crate::msg::shared::PREVIEW_ONLY)
                });
        }
        h_flex()
            .gap(px(4.))
            .items_center()
            .child(
                div()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .mr(px(3.))
                    .child(self.tr(crate::msg::performance::COMPARE)),
            )
            .child(
                self.borrow_control(
                    "borrow-before",
                    self.tr(crate::msg::performance::ORIGINAL_PANEL),
                    Control::Compare(true),
                    original,
                    !original,
                    cx,
                )
                .when(original, |b| b.opacity(1.)),
            )
            .child(
                self.borrow_control(
                    "borrow-after",
                    self.tr(crate::msg::performance::NEW),
                    Control::Compare(false),
                    !original,
                    original,
                    cx,
                )
                .when(!original, |b| b.opacity(1.)),
            )
    }

    fn rhythm_source_choice(&self, s: &Session, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let revision = self.phrases.revision;
        let compact = self.window_size.1 < 675.;
        let mut choices = h_flex().size_full().gap(px(9.)).min_h_0();
        for (id, action, icon, tone, title, hint, cta) in [
            (
                "borrow-from-input",
                Control::Audio,
                "icons/mic.svg",
                p.arena_teal_bright(),
                self.tr(crate::msg::performance::LIVE_SOUND),
                match s.signal {
                    Signal::Muted => self.tr(crate::msg::performance::SENSITIVITY_ZERO_RAISE_HEAR_ATTACKS),
                    Signal::Waiting => self.tr(crate::msg::performance::WAITING_SOUND_CHECK_INPUT_METER),
                    _ => self.tr(crate::msg::performance::CATCH_FOUR_BEATS_FROM_MIXER_MICROPHONE),
                },
                self.tr(crate::msg::performance::INPUT_SETTINGS_F8),
            ),
            (
                "borrow-from-file",
                Control::Pick,
                "icons/film.svg",
                p.cat_violet(),
                self.tr(crate::msg::performance::LOCAL_FILE),
                self.tr(crate::msg::performance::PICK_FOUR_BEATS_FROM_AUDIO_VIDEO),
                self.tr(crate::msg::performance::CHOOSE_FILE),
            ),
        ] {
            let enabled = s.picker.is_none();
            let bg = pad_tint(p.arena_well(), tone, 0.065);
            choices = choices.child(
                v_flex()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_gpui_rgb(pad_tint(bg, tone, 0.20)))
                    .bg(to_gpui_rgb(bg))
                    .justify_center()
                    .px(px(if compact { 15. } else { 21. }))
                    .gap(px(if compact { 11. } else { 16. }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(9.))
                            .child(icon_svg(icon, px(18.), tone))
                            .child(self.heading(title).text_size(crate::theme::ui_px(15.))),
                    )
                    .child(
                        self.body_text(hint)
                            .text_size(crate::theme::compact_px(12.)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_color(to_gpui_rgb(tone))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(crate::theme::compact_px(13.))
                                    .child(cta),
                            )
                            .child(icon_svg("icons/chevron-right.svg", px(13.), tone)),
                    )
                    .when(enabled, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |h| {
                                h.border_color(to_gpui_rgb(tone))
                                    .bg(to_gpui_rgb(pad_tint(bg, tone, 0.075)))
                            })
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, w, cx| {
                                if e.click_count() <= 1 {
                                    this.use_rhythm(action, None, revision, w, cx);
                                }
                            }))
                    }),
            );
        }
        choices
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn file_bars(&self, file: &local::File, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut row = h_flex()
            .w_full()
            .gap(px(5.))
            .items_center()
            .h(px(26.))
            .flex_shrink_0()
            .child(
                self.borrow_control(
                    "borrow-prev",
                    "−12 s",
                    Control::Page(false),
                    false,
                    file.start > 0 && !file.busy(),
                    cx,
                )
                .h(px(25.))
                .px(px(7.)),
            )
            .child(
                self.borrow_control(
                    "borrow-next",
                    "+12 s",
                    Control::Page(true),
                    false,
                    file.can_advance(),
                    cx,
                )
                .h(px(25.))
                .px(px(7.)),
            );
        if let Some(section) = file.current() {
            let time = f32::from(section.end) * 0.01 + file.start as f32
                - 2400. / f32::from(section.bar.bpm10);
            let seconds = time.max(0.).round() as u32;
            let reading = file.reading.as_ref().unwrap();
            let source = if reading.measured {
                self.tr(crate::msg::performance::EST)
            } else {
                self.tr(crate::msg::performance::DESK)
            };
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(format!(
                        "{:02}:{:02}    {source}  {:.1} BPM",
                        seconds / 60,
                        seconds % 60,
                        f32::from(section.bar.bpm10) / 10.
                    )),
            );
            for (i, id) in [
                "take1", "take2", "take3", "take4", "take5", "take6", "take7", "take8",
            ]
            .iter()
            .take(reading.sections.len())
            .enumerate()
            {
                row = row.child(
                    self.borrow_control(
                        id,
                        format!("{}", i + 1),
                        Control::Bar(i),
                        file.selection == i,
                        true,
                        cx,
                    )
                    .px_0()
                    .w(px(26.))
                    .h(px(25.)),
                );
            }
        } else {
            row = row.child(
                div()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(format!("  {:02}:{:02}", file.start / 60, file.start % 60)),
            );
        }
        row
    }

    fn rhythm_rows(&self, s: &Session, bar: Window4, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let en = self.prefs.english;
        let mut labels = v_flex()
            .w(px(if en { 111. } else { 99. }))
            .h_full()
            .flex_shrink_0();
        let pads = arrange::routes(&self.workspace.arena.drum);
        let names = if en {
            ["Drum", "Bass", "Vocal", "Inst"]
        } else {
            ["鼓组", "贝斯", "人声", "伴奏"]
        };
        let revision = self.phrases.revision;
        for (i, title) in names.into_iter().enumerate() {
            let active = s.mask & (1 << i) != 0;
            let tone = ribbon::ink(p, i);
            let label = pads[i].map(|index| DRUM_PADS[index].key).unwrap_or("–");
            let color = if active { tone } else { p.arena_dim() };
            let item = h_flex()
                .id(("borrow-source", i))
                .flex_1()
                .min_h_0()
                .w_full()
                .gap(px(7.))
                .px(px(8.))
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |b| b.bg(to_gpui_rgb(p.arena_control_hover())))
                .child(
                    div()
                        .size(px(7.))
                        .rounded(px(2.))
                        .border_1()
                        .border_color(to_gpui_rgb(color))
                        .when(active, |b| b.bg(to_gpui_rgb(color))),
                )
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(crate::theme::compact_px(12.))
                        .text_color(to_gpui_rgb(if active {
                            p.arena_text()
                        } else {
                            p.arena_muted()
                        }))
                        .child(title),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(11.))
                        .text_color(to_gpui_rgb(color))
                        .child(label),
                )
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, w, cx| {
                    if e.click_count() <= 1 {
                        this.use_rhythm(Control::Lane(i), None, revision, w, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, w, cx| {
                        this.use_rhythm(Control::Solo(i), None, revision, w, cx);
                    }),
                );
            labels = labels.child(item);
        }
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(px(6.))
            .bg(to_gpui_rgb(p.arena_well()))
            .overflow_hidden()
            .child(labels)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pr(px(5.))
                    .child(ribbon::ribbon(
                        p,
                        bar.lanes,
                        bar.progress,
                        s.mask,
                        s.file_mode() || s.pinned.is_some(),
                        self.gpu.phrase_preview_step(),
                    )),
            )
    }

    pub(in crate::gpui_app::drum::phrases) fn source_panel(&self, cx: &mut Context<Self>) -> Div {
        let Some(s) = self.phrases.source.as_deref() else {
            return div();
        };
        if !s.file_mode() && s.pinned.is_none() && s.signal != Signal::Listening {
            return self.rhythm_source_choice(s, cx);
        }
        let p = self.theme.palette;
        let en = self.prefs.english;
        let live = !s.file_mode();
        let held = s.pinned.is_some();
        let bar = s.bar().unwrap_or_default();
        let ready = bar.progress == 16;
        let count = s.audition.plan.count();
        let mut head = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .child(
                self.borrow_control(
                    "borrow-live",
                    self.tr(crate::msg::performance::LIVE),
                    Control::Live,
                    live,
                    !live,
                    cx,
                )
                .when(live, |b| b.opacity(1.)),
            )
            .child(self.borrow_control(
                "borrow-pick",
                if live {
                    self.tr(crate::msg::performance::FILE)
                } else {
                    self.tr(crate::msg::performance::CHANGE_FILE)
                },
                Control::Pick,
                !live,
                !s.is_waiting(),
                cx,
            ));
        let mut empty = None;
        if live {
            let status = if held {
                self.tr(crate::msg::performance::FOUR_BEATS_HELD).to_owned()
            } else if ready {
                self.tr(crate::msg::performance::FIRST_HIT_DESK_TEMPO)
                    .to_owned()
            } else if bar.progress == 0 {
                self.tr(crate::msg::performance::WAITING_ATTACK).to_owned()
            } else {
                format!("{}    {} / 16", self.tr(crate::msg::shared::LISTENING), bar.progress)
            };
            head = head
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::compact_px(12.))
                        .child(status),
                )
                .child(self.borrow_control(
                    "borrow-pin",
                    if held {
                        self.tr(crate::msg::performance::LISTEN_AGAIN)
                    } else {
                        self.tr(crate::msg::performance::HOLD_4_BEATS)
                    },
                    Control::Hold,
                    held,
                    ready,
                    cx,
                ));
        }
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(file) = &s.file {
            head = head.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .text_size(crate::theme::compact_px(12.))
                    .child(file.name()),
            );
            empty = file.error.map(|e| e.label(en));
            if file.busy() {
                empty = Some(self.tr(crate::msg::performance::FINDING_RHYTHM));
            }
        }
        let mut body = v_flex().size_full().min_h_0().gap(px(5.)).child(head);
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(file) = &s.file {
            body = body.child(self.file_bars(file, cx));
        }
        if let Some(reason) = empty {
            return body.child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .rounded(px(7.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .items_center()
                    .justify_center()
                    .child(self.body_text(reason)),
            );
        }
        // Source attacks stay put. Keep the result on its own staff so
        // offbeats, sparse gestures and original-vs-new are never confused.
        let pattern = self
            .phrases
            .monitor_phrase()
            .map_or([0; 16], DrumPhrase::pattern);
        let tone = if s.original {
            p.arena_amber_text()
        } else {
            p.arena_teal_bright()
        };
        body = body.child(self.rhythm_rows(s, bar, cx)).child(
            h_flex()
                .w_full()
                .items_center()
                .flex_shrink_0()
                .h(px(17.))
                .pr(px(5.))
                .child(
                    div()
                        .w(px(if en { 111. } else { 99. }))
                        .flex_shrink_0()
                        .pl(px(8.))
                        .text_size(crate::theme::compact_px(12.))
                        .text_color(to_gpui_rgb(tone))
                        .child(if s.original {
                            self.tr(crate::msg::performance::ORIGINAL_FX)
                        } else {
                            self.tr(crate::msg::performance::FX_RHYTHM)
                        }),
                )
                .child(div().min_w_0().flex_1().h(px(14.)).child(ribbon::result(
                    p,
                    tone,
                    pattern,
                    self.gpu.phrase_preview_step(),
                ))),
        );
        let mut foot = h_flex().w_full().gap(px(5.)).items_center().flex_shrink_0();
        for (id, style) in [
            ("borrow-follow", Style::Follow),
            ("borrow-reply", Style::Answer),
            ("borrow-rest", Style::Space),
        ] {
            foot = foot.child(self.borrow_control(
                id,
                style.name(en),
                Control::Style(style),
                s.style == style,
                true,
                cx,
            ));
        }
        let caption = if s.original {
            self.tr(crate::msg::performance::ORIGINAL_PANEL).into()
        } else if !ready {
            String::new()
        } else if count == 0 {
            self.tr(crate::msg::performance::NO_SELECTED_HITS).into()
        } else {
            format!(
                "{count} {}",
                if count == 1 {
                    self.tr(crate::msg::performance::ACCENT)
                } else {
                    self.tr(crate::msg::performance::ACCENTS)
                }
            )
        };
        body.child(
            foot.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .ml(px(6.))
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(caption),
            )
            .child(self.borrow_control(
                "borrow-print",
                self.tr(crate::msg::performance::USE_DRAFT),
                Control::Print,
                true,
                ready && !s.original && s.audition.phrase.is_some(),
                cx,
            )),
        )
    }
}
