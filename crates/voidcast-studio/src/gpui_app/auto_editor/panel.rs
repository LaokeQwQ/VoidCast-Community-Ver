use super::*;
use gpui_component::tooltip::Tooltip;
use timeline::stamp;

pub(super) fn row() -> Div {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(6.))
        .flex_shrink_0()
        .flex_wrap()
}

impl VoidCastStudioView {
    pub(super) fn auto_key(
        &self,
        id: impl Into<String>,
        text: impl Into<SharedString>,
        action: Action,
        active: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = format!("auto-{}", id.into());
        let enabled = enabled
            && (!self.auto_live() || matches!(action, Action::Stop | Action::Close | Action::Fold))
            && (self.auto_editor.job.is_none()
                || matches!(action, Action::Cancel | Action::Close | Action::Listen));
        let generation = self.auto_editor.project;
        let revision = self.auto_editor.revision;
        let score = self.workspace.auto_show.as_ref().map(AutoShow::revision);
        let receipt = (
            id.clone(),
            generation,
            revision,
            score,
            self.auto_live_armed(),
        );
        self.keycap(id, text, active)
            .px(px(9.))
            .h(px(30.))
            .rounded(px(5.))
            .when(!enabled, |d| d.opacity(0.40).cursor_default())
            .when(enabled, |d| {
                d.checked_press(receipt, cx, move |v, _, w, cx| {
                    if v.auto_editor.project == generation
                        && v.auto_editor.revision == revision
                        && score == v.workspace.auto_show.as_ref().map(AutoShow::revision)
                    {
                        v.auto_action(action, w, cx);
                    }
                })
            })
    }

    pub(super) fn auto_caption(&self, label: crate::msg::Text) -> Div {
        self.body_text(self.tr(label))
            .w(px(if self.prefs.english { 94. } else { 74. }))
            .flex_shrink_0()
    }

    fn auto_heading(&self, number: &'static str, label: crate::msg::Text) -> Div {
        row()
            .child(
                div()
                    .font_family(crate::theme::mono_family())
                    .text_size(px(12.))
                    .text_color(to_gpui_rgb(self.theme.palette.arena_teal_bright()))
                    .child(number),
            )
            .child(self.heading(self.tr(label)))
    }

    pub(in crate::gpui_app) fn render_auto_editor(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let d = &self.auto_editor;
        let builder = d.building(&self.workspace);
        let score = self.workspace.auto_show.as_ref();
        let width = self.window_size.0.min(1040.).max(1.);
        let mut top = row()
            .px(px(18.))
            .py(px(12.))
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(18.))
                    .child("AutoShow"),
            )
            .child(self.body_text(self.tr(if builder {
                m::AUTO_COMPOSE
            } else {
                m::AUTO_TIMELINE
            })))
            .child(div().flex_1());
        if !builder {
            top = top
                .child(self.auto_key(
                    "new",
                    self.tr(m::AUTO_NEW),
                    Action::Build(true),
                    false,
                    true,
                    cx,
                ))
                .child(self.auto_key(
                    "quick",
                    self.tr(m::AUTO_QUICK),
                    Action::Advanced(false),
                    !d.advanced,
                    true,
                    cx,
                ))
                .child(self.auto_key(
                    "expert",
                    self.tr(m::AUTO_EXPERT),
                    Action::Advanced(true),
                    d.advanced,
                    true,
                    cx,
                ))
                .child(self.auto_key(
                    "undo",
                    self.tr(m::AUTO_UNDO),
                    Action::Undo,
                    false,
                    score.is_some_and(AutoShow::can_undo),
                    cx,
                ))
                .child(self.auto_key(
                    "redo",
                    self.tr(m::AUTO_REDO),
                    Action::Redo,
                    false,
                    score.is_some_and(AutoShow::can_redo),
                    cx,
                ))
                .child(self.auto_key(
                    "save",
                    self.tr(m::AUTO_SAVE),
                    Action::Save(false),
                    true,
                    true,
                    cx,
                ));
        } else if score.is_some() {
            top = top.child(self.auto_key(
                "back",
                self.tr(m::AUTO_BACK),
                Action::Build(false),
                false,
                true,
                cx,
            ));
        }
        top = top.child(self.auto_key(
            "close",
            self.tr(crate::msg::shared::CLOSE_ESC),
            Action::Close,
            false,
            true,
            cx,
        ));
        let (body, footer) = if let Some(show) = score.filter(|_| !builder) {
            (self.auto_inspector(show, cx), self.auto_transport(cx))
        } else {
            (self.auto_setup(cx), self.auto_generate_bar(cx))
        };
        let notification = self
            .notice
            .as_ref()
            .filter(|(_, until)| *until > self.elapsed_sec)
            .map(|(msg, _)| msg.clone());
        let status = d
            .error
            .clone()
            .or(notification)
            .or_else(|| (!builder).then(|| self.auto_status()).flatten());
        let sheet = v_flex()
            .h_full()
            .w(px(width))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_panel()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .text_size(crate::theme::ui_px(13.))
            .border_l_1()
            .border_color(to_gpui_rgb(p.arena_control_hover()))
            .child(top)
            .when(
                !builder
                    && self.starter_mode()
                    && self.window_size.1 >= 640.
                    && !self.auto_previewing()
                    && !self.auto_live()
                    && !self.auto_live_armed(),
                |sheet| sheet.child(self.starter_bar(cx)),
            )
            .child(
                div()
                    .id(if builder {
                        "auto-builder"
                    } else {
                        "auto-inspector"
                    })
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .when_some(status, |el, text| {
                el.child(
                    div()
                        .id("auto-show-status")
                        .flex_shrink_0()
                        .w_full()
                        .py(px(6.))
                        .px(px(18.))
                        .bg(to_gpui_rgb(p.arena_well()))
                        .text_color(to_gpui_rgb(if d.error.is_some() {
                            p.arena_amber()
                        } else {
                            p.arena_text()
                        }))
                        .text_size(px(12.))
                        .truncate()
                        .child(text.clone())
                        .tooltip(move |w, cx| Tooltip::new(text.clone()).build(w, cx)),
                )
            })
            .child(
                footer
                    .px(px(18.))
                    .py(px(12.))
                    .bg(to_gpui_rgb(p.arena_menu_bar()))
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.arena_seam())),
            );
        h_flex()
            .id("auto-show-drawer")
            .absolute()
            .inset_0()
            .occlude()
            .bg(to_gpui_hsla_alpha(Color::hex(0x060809), 0.58))
            .child(
                div()
                    .id("auto-dismiss")
                    .h_full()
                    .flex_1()
                    .when(!self.auto_live(), |d| {
                        d.on_click(cx.listener(|v, _, w, cx| v.show_drawer(None, w, cx)))
                    }),
            )
            .child(sheet)
    }

    fn auto_setup(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let d = &self.auto_editor;
        let en = self.prefs.english;
        let style = d.style();
        let idle = d.job.is_none();
        let mut setup = v_flex()
            .w_full()
            .p(px(20.))
            .gap(px(12.))
            .child(self.auto_heading("01", m::AUTO_RHYTHM))
            .child(
                row()
                    .child(self.auto_key(
                        "preset",
                        self.tr(m::AUTO_PRESET),
                        Action::Preset,
                        d.audio.is_none() && d.fixed.is_none(),
                        idle,
                        cx,
                    ))
                    .child(self.auto_key(
                        "fixed",
                        self.tr(m::AUTO_FIXED),
                        Action::Fixed(style.bpm() as u16, 120),
                        d.fixed.is_some(),
                        idle,
                        cx,
                    ))
                    .child(self.auto_key(
                        "file",
                        self.tr(m::AUTO_PICK_SONG),
                        Action::Pick(false),
                        d.audio.is_some(),
                        idle,
                        cx,
                    ))
                    .child(self.auto_key(
                        "listen",
                        self.tr(m::AUTO_INPUT),
                        Action::Listen,
                        false,
                        idle,
                        cx,
                    ))
                    .child(self.auto_key(
                        "audio-setup",
                        self.tr(m::AUTO_INPUT_CONFIG),
                        Action::AudioSettings,
                        false,
                        idle,
                        cx,
                    )),
            );
        if let Some((bpm, seconds)) = d.fixed {
            setup = setup.child(
                row()
                    .child(self.auto_key(
                        "bpm-down",
                        "−",
                        Action::Fixed(bpm.saturating_sub(1), seconds),
                        false,
                        bpm > 20,
                        cx,
                    ))
                    .child(self.heading(format!("{bpm} BPM")))
                    .child(self.auto_key(
                        "bpm-up",
                        "+",
                        Action::Fixed(bpm + 1, seconds),
                        false,
                        bpm < 300,
                        cx,
                    ))
                    .child(self.auto_key(
                        "seconds-down",
                        "−30s",
                        Action::Fixed(bpm, seconds.saturating_sub(30)),
                        false,
                        seconds > 30,
                        cx,
                    ))
                    .child(self.heading(stamp(u32::from(seconds) * 1000)))
                    .child(self.auto_key(
                        "seconds-up",
                        "+30s",
                        Action::Fixed(bpm, seconds + 30),
                        false,
                        seconds < 1200,
                        cx,
                    )),
            );
        } else if let Some(report) = &d.audio {
            let song = d.measured_grid().unwrap_or(&report.song);
            let selected = d.adjusted.as_ref().map_or(GridRate::Original, |(rate, _)| *rate);
            let mut grid = row().child(self.auto_caption(m::SONG_GRID_RATE));
            for (index, rate) in GridRate::ALL.into_iter().enumerate() {
                grid = grid.child(self.auto_key(
                    format!("grid-{index}"), rate.label(en), Action::Grid(rate),
                    selected == rate,
                    self.auto_grid_editable() && song.bar_origin.is_none()
                        && (20.0..=300.0).contains(&rate.bpm(report.song.bpm)), cx,
                ));
            }
            setup = setup
                .child(grid)
                .child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(d.audio_name.clone()),
                        )
                        .child(self.heading(format!(
                            "{:.1} BPM   ·   {}",
                            song.bpm,
                            stamp(song.duration_ms)
                        )))
                        .child(self.body_text(format!(
                            "{} {:.0}%   ·   {} {}",
                            self.tr(m::AUTO_CONFIDENCE),
                            report.confidence * 100.,
                            self.tr(m::AUTO_TEMPO_CHANGES),
                            report.tempo_changes
                        ))),
                )
                .child(self.auto_wave(song, None, 0, cx))
                .child(self.auto_bar_keys(song, cx));
            if let Some((from, to)) = report.longest_bridge_ms {
                let description = if from == 0 || to == report.song.duration_ms {
                    m::AUTO_BAR_EXTRAPOLATED
                } else {
                    m::AUTO_BAR_INTERPOLATED
                };
                setup = setup.child(self.body_text(format!(
                    "{} – {}  ·  {}", stamp(from), stamp(to), self.tr(description),
                )).text_color(to_gpui_rgb(p.arena_amber_text())));
            }
        } else {
            setup = setup.child(self.body_text(self.tr(m::AUTO_SOURCE_HINT)));
        }
        setup = setup.child(self.auto_heading("02", m::AUTO_STYLE));
        let compact = self.window_size.0 < 870.;
        let count = if self.window_size.0 < 560. { 1 } else if compact { 2 } else { 4 };
        // Keep all eight packs near the fold even when a song graph is open.
        let height = if compact {
            76.
        } else {
            ((self.window_size.1 - if d.audio.is_some() { 575. } else { 485. }) * 0.5)
                .clamp(94., 148.)
        };
        for chunk in Style::ALL.chunks(count) {
            let mut cards = h_flex().w_full().flex_shrink_0().gap(px(9.));
            for &item in chunk {
                let selected = style == item;
                let desc = format!("{}   ·   {}   ·   {:.0} BPM", item.label(en), item.pack_name(en), item.bpm());
                let card = self.auto_key(
                    format!("pack-{item:?}"), "", Action::Style(item), selected, idle, cx,
                )
                .flex_1()
                .min_w_0()
                .h(px(height))
                .gap(px(0.))
                .px_0()
                .py_0()
                .overflow_hidden()
                .when(selected, |k| k.border_color(to_gpui_rgb(p.arena_teal_bright())))
                .child(self.pack_card_body(item, compact, selected))
                .tooltip(move |w, cx| Tooltip::new(desc.clone()).build(w, cx));
                cards = cards.child(card);
            }
            setup = setup.child(cards);
        }
        setup = setup.child(self.auto_heading("03", m::AUTO_POOL)).child(
            row()
                .child(self.auto_key(
                    "pack",
                    self.tr(m::AUTO_PACK),
                    Action::Pool(Pool::Pack),
                    d.pool == Pool::Pack,
                    idle,
                    cx,
                ))
                .child(self.auto_key(
                    "deck",
                    self.tr(m::AUTO_DECK),
                    Action::Pool(Pool::Deck),
                    d.pool == Pool::Deck,
                    idle,
                    cx,
                ))
                .child(self.auto_key(
                    "folder",
                    self.tr(m::AUTO_PICK_FOLDER),
                    Action::Pick(true),
                    d.pool == Pool::Folder,
                    idle,
                    cx,
                )),
        );
        let media = match d.pool {
            Pool::Pack => format!(
                "{}   ·   {}",
                style.pack_name(en),
                self.tr(m::AUTO_PACK_HINT)
            ),
            Pool::Deck => self.tr(m::AUTO_DECK_HINT).to_string(),
            Pool::Folder => d.folder.as_ref().map_or_else(
                || self.tr(m::AUTO_NO_CLIPS).to_owned(),
                |(name, folder)| folder.describe(en, name, d.song_id()),
            ),
        };
        setup
            .child(
                self.body_text(media)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .truncate(),
            )
            .child(self.body_text(self.tr(m::AUTO_SILENT)))
    }

    fn auto_bar_keys(&self, song: &SongAnalysis, cx: &mut Context<Self>) -> Div {
        let can = self.auto_grid_editable();
        let window = downbeat_window(&song.beats_ms, self.auto_editor.grid_focus_ms);
        if window.is_empty() {
            return self.body_text(self.tr(m::AUTO_BAR_TOO_SHORT));
        }
        let phase = song.bar_origin.unwrap_or(0);
        let mut choices = row().child(self.auto_caption(m::AUTO_BAR_FIRST));
        for i in window {
            let offset = (i % 4) as u8;
            choices = choices.child(self.auto_key(
                format!("bar-time-{i}"), stamp(song.beats_ms[i]), Action::Downbeat(Some(offset)),
                offset == phase, can, cx,
            ));
        }
        let tools = row()
            .child(self.auto_key("bar-prev", self.tr(m::AUTO_BAR_PREV),
                Action::Downbeat(Some((phase + 3) % 4)), false, can, cx))
            .child(self.auto_key("bar-next", self.tr(m::AUTO_BAR_NEXT),
                Action::Downbeat(Some((phase + 1) % 4)), false, can, cx))
            .child(self.auto_key("bar-off", self.tr(m::AUTO_BAR_RESET),
                Action::Downbeat(None), false, can && song.bar_origin.is_some(), cx));
        let hint = if !can {
            m::AUTO_BAR_LOCKED
        } else if song.bar_origin.is_some() {
            m::AUTO_BAR_CALIBRATED
        } else {
            m::AUTO_BAR_HINT
        };
        v_flex().w_full().min_w_0().gap(px(5.)).flex_shrink_0()
            .child(choices).child(tools).child(self.body_text(self.tr(hint)))
    }

    fn auto_generate_bar(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.auto_editor;
        if let Some((status, listening)) = self.auto_job_label() {
            return row()
                .child(self.heading(status))
                .child(div().flex_1())
                .when(listening, |r| {
                    r.child(self.auto_key(
                        "finish",
                        self.tr(m::AUTO_USE_INPUT),
                        Action::Listen,
                        true,
                        true,
                        cx,
                    ))
                })
                .child(self.auto_key(
                    "cancel",
                    self.tr(crate::msg::shared::CANCEL),
                    Action::Cancel,
                    false,
                    true,
                    cx,
                ));
        }
        let label = if d.replace {
            m::AUTO_REPLACE
        } else if d.pool == Pool::Pack {
            m::AUTO_MAKE_PACK
        } else {
            m::AUTO_MAKE
        };
        let hint = if d.pool == Pool::Folder && !self.auto_pool_safe() {
            m::POOL_LOCKED
        } else if d.replace {
            m::AUTO_REPLACE_HINT
        } else {
            m::AUTO_NO_LIVE
        };
        row()
            .child(self.body_text(self.tr(hint)).flex_1().min_w(px(220.)))
            .child(
                self.auto_key(
                    if d.replace { "replace" } else { "make" },
                    self.tr(label),
                    Action::Generate,
                    true,
                    (d.measured_grid().is_none() || self.auto_grid_editable())
                        && (d.pool != Pool::Folder
                            || (d.folder.is_some() && self.auto_pool_safe())),
                    cx,
                )
                .h(px(38.))
                .px(px(18.))
                .when(d.replace, |d| {
                    d.bg(to_gpui_rgb(self.theme.palette.arena_amber()))
                }),
            )
    }

    fn auto_transport(&self, cx: &mut Context<Self>) -> Div {
        let armed = self.auto_live_armed();
        let live = self.auto_live();
        let running = self.auto_previewing() || live;
        let cursor = self.auto_editor.cursor_ms;
        let position = if running {
            (self.auto_seconds() * 1000.) as u32
        } else {
            cursor
        };
        let p = self.theme.palette;
        let follow = self.auto_follow_beat();
        let clock = div()
            .font_family(crate::theme::mono_family())
            .text_size(px(15.))
            .text_color(to_gpui_rgb(if running {
                p.arena_teal_bright()
            } else {
                p.arena_text()
            }))
            .child(stamp(position));
        let can_go = !self.beginner_practice;
        #[cfg(any(windows, target_os = "macos"))]
        let can_go = can_go && self.song_check_route().is_none() && self.auto_editor.song_pick.is_none();
        let mut bar = row()
            .child(clock)
            .child(self.auto_key(
                "preview",
                self.tr(m::AUTO_PREVIEW),
                Action::Preview(0),
                self.auto_previewing(),
                !armed,
                cx,
            ))
            .child(self.auto_key(
                "from",
                self.tr(m::AUTO_FROM),
                Action::Preview(cursor),
                false,
                !armed && cursor > 0,
                cx,
            ))
            .child(
                self.auto_key(
                    "stop",
                    self.tr(if live {
                        m::AUTO_TAKE
                    } else if armed {
                        m::AUTO_DISARM
                    } else {
                        m::AUTO_STOP
                    }),
                    Action::Stop,
                    live,
                    running || armed,
                    cx,
                )
                .h(px(36.))
                .when(live, |k| k.bg(to_gpui_rgb(p.arena_amber()))),
            )
            .child(div().flex_1());
        if !live {
            bar = bar
                .child(
                    self.auto_key(
                        "sync",
                        self.tr(m::AUTO_SYNC),
                        Action::Sync,
                        follow,
                        !armed,
                        cx,
                    )
                    .tooltip({
                        let hint = self.tr(m::AUTO_SYNC_HINT);
                        move |w, cx| Tooltip::new(hint).build(w, cx)
                    }),
                )
                .child(
                    self.auto_key(
                        if armed { "go-confirm" } else { "go-arm" },
                        self.tr(if armed { m::AUTO_CONFIRM } else { m::AUTO_GO }),
                        Action::Play,
                        false,
                        can_go,
                        cx,
                    )
                    .h(px(36.))
                    .border_color(to_gpui_rgb(p.arena_red()))
                    .when(armed, |k| {
                        k.bg(to_gpui_rgb(p.arena_red()))
                            .text_color(to_gpui_rgb(Color::hex(0xffffff)))
                    }),
                );
        }
        if live {
            bar = bar.child(self.auto_key(
                "fold", self.tr(m::AUTO_AIR_FOLD), Action::Fold, false, true, cx,
            ).h(px(36.)));
        }
        let note = if live {
            m::AUTO_LIVE_HINT
        } else if armed {
            m::AUTO_GO_HINT
        } else {
            m::AUTO_TRANSPORT_HINT
        };
        let footer = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(6.))
            .child(bar);
        #[cfg(any(windows, target_os = "macos"))]
        if !live && !armed && (!running || self.song_check_route().is_some()) {
            return footer.child(self.song_row(cx));
        }
        footer.child(self.body_text(self.tr(note)))
    }
}
