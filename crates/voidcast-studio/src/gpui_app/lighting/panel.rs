use super::*;

mod artnet;
mod monitor;

fn row() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap(px(7.))
        .items_center()
}

fn line() -> Div {
    row().flex_wrap()
}

fn stack() -> Div {
    v_flex().w_full().min_w_0().flex_shrink_0().gap(px(9.))
}

fn gap() -> Div {
    div().flex_1().min_w_0()
}

fn patch_columns(address: Div, span: Div, target: Div, value: Div, actions: Div) -> Div {
    row()
        .child(address.w(px(152.)).flex_shrink_0())
        .child(span.w(px(96.)).flex_shrink_0())
        .child(target.flex_1().min_w_0().truncate())
        .child(value.w(px(76.)).flex_shrink_0().text_right().pr(px(5.)))
        .child(actions.w(px(132.)).flex_shrink_0())
}

fn address(p: DmxPatch) -> String {
    let coarse = p.coarse();
    let fine = if p.fine {
        format!("+{}", coarse + 1)
    } else {
        String::new()
    };
    format!("U{} · CH {coarse}{fine}", p.binding.universe)
}

impl Target {
    fn label(self) -> Text {
        match self {
            Self::Master => desk::DMX_MASTER,
            Self::Mix => crate::msg::mixer::CROSSFADER,
            Self::Layer => crate::msg::mixer::LAYER_OPACITY,
            Self::Speed => desk::DMX_SPEED,
            Self::Clip => shared::CLIP,
            Self::Column => desk::DMX_COLUMN,
            Self::Intensity => desk::DMX_INTENSITY,
            Self::Parameter => desk::DMX_PARAMETER,
        }
    }
}

pub(super) fn target_name(t: DmxTarget, english: bool) -> String {
    let label = crate::msg::get(english, Target::from_target(t).label());
    match t {
        DmxTarget::LayerOpacity(l) => format!("{label} · L{}", l + 1),
        DmxTarget::ClipTrigger(l, c) => format!("{label} · L{} / C{}", l + 1, c + 1),
        DmxTarget::ColumnTrigger(c) => format!("{label} · C{}", c + 1),
        DmxTarget::FxOpacity(s) | DmxTarget::FxParameter(s) => format!("{label} · #{}", s + 1),
        _ => label.to_owned(),
    }
}

impl VoidCastStudioView {
    fn dmx_label(&self, t: DmxTarget) -> String {
        target_name(t, self.prefs.english)
    }
    fn dmx_ip(&self, ip: Option<IpAddr>) -> String {
        ip.map(|address| address.to_string())
            .unwrap_or_else(|| self.tr(desk::DMX_AUTO).into())
    }

    fn dmx_click(
        &self,
        action: Action,
        cx: &mut Context<Self>,
        button: gpui::Stateful<Div>,
    ) -> gpui::Stateful<Div> {
        button.checked_press(
            (action, self.lighting_stamp()),
            cx,
            |view, &(action, stamp), window, cx| {
                if !view.lighting_visible() || stamp != view.lighting_stamp() {
                    return;
                }
                if !view.lighting_open()
                    && !matches!(action, Action::Visit(_) | Action::Manual | Action::Cancel)
                {
                    return;
                }
                if view.lighting.busy
                    && !matches!(action, Action::Manual | Action::Discovery(false, _))
                {
                    return;
                }
                view.dmx_action(action, window, cx);
            },
        )
    }

    fn dmx_button(
        &self,
        action: Action,
        label: impl Into<SharedString>,
        active: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let label: SharedString = label.into();
        let button = self
            .keycap(format!("lighting-{action:?}-{label}"), label, active)
            .rounded(px(5.))
            .h(px(27.))
            .px(px(8.))
            .whitespace_nowrap();
        if !self.lighting_open()
            && !matches!(action, Action::Visit(_) | Action::Manual | Action::Cancel)
        {
            return button.opacity(0.5).cursor_default();
        }
        self.dmx_click(action, cx, button)
    }

    fn dmx_field(&self, field: Field, label: &'static str, cx: &App) -> Div {
        let p = self.theme.palette;
        let valid = match field {
            Field::Universe => self.lighting.universe(cx).is_some(),
            Field::Column => self.lighting.resolved(cx).is_some(),
            _ => self
                .lighting
                .read(field, cx)
                .is_some_and(|n| (1..=512).contains(&n)),
        };
        h_flex()
            .gap(px(6.))
            .items_center()
            .flex_shrink_0()
            .child(self.body_text(label).text_size(compact_px(12.)))
            .child(
                div()
                    .w(px(if matches!(field, Field::Universe) {
                        76.
                    } else {
                        59.
                    }))
                    .h(px(27.))
                    .rounded(px(5.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .border_1()
                    .border_color(to_gpui_rgb(if valid {
                        p.arena_seam()
                    } else {
                        p.arena_amber()
                    }))
                    .child(
                        Input::new(&self.lighting.fields[field as usize])
                            .small()
                            .appearance(false)
                            .font_family(crate::theme::mono_family())
                            .w_full()
                            .h(px(25.))
                            .px(px(7.)),
                    ),
            )
    }

    // Uses exactly the existing DMX light's compact allotment. Unlike the
    // surrounding draggable indicators this is an interactive hit target.
    pub(in crate::gpui_app) fn dmx_takeover(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let tip = self.tr(desk::DMX_MANUAL_TIP);
        let color = if self
            .dmx
            .patches()
            .iter()
            .all(|p| self.dmx.raw_value(*p).is_some())
        {
            p.arena_teal_bright()
        } else {
            p.arena_amber_text()
        };
        h_flex()
            .id("dmx-manual-takeover")
            .h(px(24.))
            .w(px(if compact { 12. } else { 36. }))
            .flex_shrink_0()
            .justify_center()
            .items_center()
            .rounded(px(3.))
            .cursor_pointer()
            .bg(to_gpui_hsla_alpha(color, 0.16))
            .hover(move |s| s.bg(to_gpui_hsla_alpha(color, 0.32)))
            .child(icon_svg("icons/pause.svg", px(12.), color))
            .when(!compact, |el| {
                el.child(
                    div()
                        .text_size(compact_px(9.5))
                        .text_color(to_gpui_rgb(color))
                        .child("DMX"),
                )
            })
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
            .checked_press(self.lighting_stamp(), cx, |view, stamp, _, cx| {
                if *stamp == view.lighting_stamp() && !view.dmx.manual() {
                    view.dmx.set_manual(true);
                    view.flash(view.tr(desk::DMX_MANUAL));
                    cx.notify();
                }
            })
    }

    fn dmx_listener_port(&self) -> Option<u16> {
        self.net_sync.as_ref()?;
        self.net_snapshot.ports.artnet_6454.bound_port()
    }

    fn dmx_lock_hint(&self) -> Text {
        if !self.lighting_open() {
            desk::DMX_READ_ONLY
        } else if self.dmx_listener_port().is_none() {
            desk::DMX_PATCH_OFFLINE
        } else {
            self.lighting_blocked_message(desk::DMX_ARM_BLOCKED)
        }
    }

    // A label, not a dimmed keycap: no hover, pointer or action handler.
    fn dmx_locked(&self, label: &'static str) -> Div {
        let muted = self.theme.palette.arena_muted();
        h_flex()
            .items_center()
            .gap(px(5.))
            .h(px(27.))
            .px(px(6.))
            .flex_shrink_0()
            .text_size(compact_px(12.))
            .text_color(to_gpui_rgb(muted))
            .child(icon_svg("icons/lock.svg", px(12.), muted))
            .child(label)
    }

    fn dmx_status(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let manual = self.dmx.manual();
        let port = self.dmx_listener_port();
        let code = port
            .map(|n| format!("UDP {n}"))
            .unwrap_or_else(|| self.tr(desk::NOT_LISTENING).into());
        let routes = self.dmx.patches();
        let receiving = routes
            .iter()
            .filter(|r| self.dmx.raw_value(**r).is_some())
            .count();
        let health = if !manual && receiving < routes.len() {
            desk::DMX_HOLD
        } else if manual {
            desk::DMX_MANUAL
        } else {
            desk::DMX_ARMED
        };
        let tint = if manual {
            p.arena_muted()
        } else if receiving < routes.len() {
            p.arena_amber_text()
        } else {
            p.arena_teal_bright()
        };
        let mut bar = line()
            .child(self.heading("Art-Net"))
            .child(self.body_text(code))
            .child(self.dmx_button(Action::Adapters, self.tr(shared::INTERFACES), false, cx))
            .child(gap())
            .child(
                div()
                    .text_size(compact_px(12.))
                    .text_color(to_gpui_rgb(tint))
                    .child(format!("{}  {receiving}/{}", self.tr(health), routes.len())),
            );
        if self.dmx_discovery_enabled()
            && (self.lighting.tab != Tab::Devices
                || self.lighting.review.is_some()
                || self.lighting.busy)
        {
            bar = bar.child(self.dmx_button(
                Action::Discovery(false, self.prefs.network.control),
                self.tr(desk::DMX_DISCOVER_OFF),
                true,
                cx,
            ));
        }
        if !manual {
            bar = bar.child(self.dmx_button(Action::Manual, self.tr(desk::DMX_TAKEOVER), true, cx));
        } else if self.lighting.review.is_none()
            && !routes.is_empty()
            && !self.lighting.busy
            && self.lighting.editing.is_none()
            && self.dmx.learning().is_none()
            && self.dmx.learned().is_none()
        {
            if self.lighting_can_arm() {
                bar = bar.child(self.dmx_button(Action::Arm, self.tr(desk::DMX_ARM), false, cx));
            } else {
                bar = bar.child(self.dmx_locked(self.tr(desk::DMX_ARM)));
                // Patch & Learn shows this next to Learn. Practice has its own notice.
                if self.lighting_open() && self.lighting.tab != Tab::Patch {
                    return stack().gap(px(3.)).child(bar).child(
                        self.body_text(self.tr(self.dmx_lock_hint())).whitespace_normal(),
                    );
                }
            }
        }
        bar
    }

    fn dmx_review(&self, review: &Review, cx: &mut Context<Self>) -> Div {
        let mut count = self.dmx.patches().len();
        let mut ip = self.dmx.preferred_source();
        let arm_blocked = matches!(&review.change, Change::Arm) && !self.lighting_can_arm();
        let (title, detail) = match &review.change {
            Change::Arm if arm_blocked => (desk::DMX_ARM, self.tr(self.dmx_lock_hint()).to_owned()),
            Change::Arm => (desk::DMX_ARM, self.tr(desk::DMX_ARM_HINT).to_owned()),
            Change::Replace(old, p) => (
                desk::DMX_REPLACE,
                format!(
                    "{} · {}   →   {} · {}",
                    address(*old),
                    self.dmx_label(old.binding.target),
                    address(*p),
                    self.dmx_label(p.binding.target)
                ),
            ),
            Change::Preset(preset, u, start) => {
                let layout = match preset {
                    DmxPreset::Faders | DmxPreset::FineFaders => desk::DMX_FADERS,
                    DmxPreset::Playback => desk::DMX_PLAYBACK,
                };
                (
                    desk::DMX_APPLY_PRESET,
                    format!(
                        "U{u} · CH {start}–{}  ·  {} · {} bit",
                        start + preset_width(*preset) - 1,
                        self.tr(layout),
                        preset_width(*preset)
                    ),
                )
            }
            Change::Clear => (desk::DMX_CLEAR, self.tr(desk::DMX_CLEAR_HINT).to_owned()),
            Change::Import {
                count: n,
                preferred,
                ..
            } => {
                count = *n;
                ip = *preferred;
                (desk::DMX_IMPORT, self.tr(desk::DMX_IMPORT_HINT).to_owned())
            }
        };
        stack()
            .pt(px(8.))
            .child(self.heading(self.tr(title)))
            .child(
                self.body_text(detail)
                    .whitespace_normal()
                    .line_height(px(21.)),
            )
            .child(self.body_text(format!(
                "{}: {}    ·    {}: {count}",
                self.tr(desk::DMX_SOURCE),
                self.dmx_ip(ip),
                self.tr(desk::DMX_MAPPINGS)
            )))
            .child(
                line()
                    .child(self.dmx_button(Action::Cancel, self.tr(shared::CANCEL), false, cx))
                    .when(arm_blocked, |r| r.child(self.dmx_locked(self.tr(title))))
                    .when(!arm_blocked, |r| {
                        r.child(self.dmx_button(Action::Confirm, self.tr(title), true, cx))
                    }),
            )
    }

    fn dmx_mappings(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.dmx.patches();
        if rows.is_empty() {
            return stack().child(self.body_text(self.tr(desk::DMX_EMPTY)));
        }
        let pages = rows.len().div_ceil(PAGE);
        let page = self.lighting.page.min(pages - 1);
        let controls = row()
            .child(self.heading(self.tr(desk::DMX_MAPPINGS)))
            .child(gap())
            .child(self.dmx_button(Action::PatchSheet, self.tr(desk::DMX_CSV_BUTTON), false, cx))
            .child(self.dmx_button(Action::Clear, self.tr(shared::CLEAR), false, cx))
            .when(pages > 1, |bar| {
                bar.child(self.dmx_button(Action::Page((page + pages - 1) % pages), "‹", false, cx))
                    .child(self.body_text(format!("{} / {pages}", page + 1)))
                    .child(self.dmx_button(Action::Page((page + 1) % pages), "›", false, cx))
            });
        let heading = |key| {
            self.body_text(self.tr(key))
                .font_weight(FontWeight::MEDIUM)
                .text_size(compact_px(12.))
        };
        let header = patch_columns(
            heading(desk::DMX_TABLE_ADDRESS),
            heading(desk::DMX_TABLE_FIXTURE),
            heading(desk::DMX_CSV_TARGET),
            heading(desk::DMX_TABLE_VALUE),
            div(),
        );
        let mut list = stack().gap(px(4.)).child(controls).child(header);
        for &patch in rows.iter().skip(page * PAGE).take(PAGE) {
            let start = patch.binding.channel;
            let end = start + patch.footprint - 1;
            let level = self.dmx.raw_value(patch);
            let value = level.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
            let color = if level.is_some() {
                self.theme.palette.arena_teal_bright()
            } else {
                self.theme.palette.arena_muted()
            };
            let actions = h_flex()
                .justify_end()
                .gap(px(7.))
                .child(self.dmx_button(
                    Action::Edit(patch),
                    self.tr(crate::msg::inputs::EDIT),
                    false,
                    cx,
                ))
                .child(self.dmx_button(
                    Action::Remove(patch),
                    self.tr(shared::REMOVE),
                    false,
                    cx,
                ));
            list = list.child(
                patch_columns(
                    div().text_size(compact_px(12.)).child(address(patch)),
                    self.body_text(format!("[{start}–{end}]"))
                        .text_size(compact_px(12.)),
                    div().child(self.dmx_label(patch.binding.target)),
                    div()
                        .font_family(crate::theme::mono_family())
                        .text_size(compact_px(12.))
                        .text_color(to_gpui_rgb(color))
                        .child(value),
                    actions,
                )
                .py(px(3.))
                .border_t_1()
                .border_color(to_gpui_rgb(self.theme.palette.arena_seam())),
            );
        }
        list
    }

    fn dmx_devices(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.dmx.preferred_source();
        let mut peers = self.dmx.sources();
        if let Some(ip) = selected.filter(|ip| !peers.contains(ip)) {
            peers.push(ip);
        }
        let mut sources =
            line()
                .child(self.heading(self.tr(desk::DMX_DOMAIN)))
                .child(self.dmx_button(
                    Action::Source(None),
                    self.tr(desk::DMX_AUTO),
                    selected.is_none(),
                    cx,
                ));
        for ip in peers {
            sources = sources.child(self.dmx_button(
                Action::Source(Some(ip)),
                ip.to_string(),
                Some(ip) == selected,
                cx,
            ));
        }
        stack()
            .child(self.dmx_receiver(cx))
            .child(sources)
            .child(
                self.body_text(self.tr(desk::DMX_SOURCE_HINT))
                    .whitespace_normal(),
            )
            .child(
                line()
                    .pt(px(7.))
                    .child(self.heading(self.tr(desk::DMX_PRESETS)))
                    .child(self.dmx_field(Field::Start, self.tr(desk::DMX_START), cx)),
            )
            .child(
                line()
                    .child(self.dmx_button(
                        Action::Preset(DmxPreset::Faders),
                        format!("{} · 8 bit", self.tr(desk::DMX_FADERS)),
                        false,
                        cx,
                    ))
                    .child(self.dmx_button(
                        Action::Preset(DmxPreset::FineFaders),
                        format!("{} · 16 bit", self.tr(desk::DMX_FADERS)),
                        false,
                        cx,
                    ))
                    .child(self.body_text(self.tr(desk::DMX_FADERS_HINT))),
            )
            .child(
                line()
                    .child(self.dmx_button(
                        Action::Preset(DmxPreset::Playback),
                        self.tr(desk::DMX_PLAYBACK),
                        false,
                        cx,
                    ))
                    .child(self.body_text(self.tr(desk::DMX_PLAYBACK_HINT))),
            )
            .child(
                self.body_text(self.tr(desk::DMX_PRESET_HINT))
                    .whitespace_normal(),
            )
            .child(
                line()
                    .pt(px(8.))
                    .child(self.heading("VoidCast · .voiddmx.json"))
                    .child(self.dmx_button(Action::Import, self.tr(desk::DMX_IMPORT), false, cx))
                    .child(self.dmx_button(Action::Export, self.tr(desk::DMX_EXPORT), false, cx)),
            )
            .child(
                self.body_text(self.tr(desk::DMX_FILES_HINT))
                    .whitespace_normal(),
            )
    }

    pub(in crate::gpui_app) fn render_lighting(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut pane = stack().pt(px(4.)).child(self.dmx_status(cx));
        if self.lighting.busy {
            return pane.child(self.body_text(self.tr(desk::DMX_IO)));
        }
        if let Some(review) = &self.lighting.review {
            return pane.child(self.dmx_review(review, cx));
        }
        let mut tabs = line()
            .pb(px(9.))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()));
        for (tab, text) in [
            (Tab::Patch, desk::DMX_PATCH),
            (Tab::Mappings, desk::DMX_MAPPINGS),
            (Tab::Devices, desk::DMX_DEVICES),
            (Tab::Timecode, desk::DMX_CLOCK),
        ] {
            tabs = tabs.child(self.dmx_button(
                Action::Visit(tab),
                self.tr(text),
                self.lighting.tab == tab,
                cx,
            ));
        }
        if self.lighting.previous.is_some() {
            tabs = tabs.child(gap()).child(self.dmx_button(
                Action::Undo,
                self.tr(shared::UNDO),
                false,
                cx,
            ));
        }
        pane = pane.child(tabs);
        if !self.lighting_open() && self.capture_path.is_none() {
            pane = pane.child(self.body_text(self.tr(desk::DMX_READ_ONLY))
                .text_color(to_gpui_rgb(p.arena_amber_text())));
        }
        if let Some((text, warning)) = self.lighting.notice {
            let color = if warning {
                p.arena_amber_text()
            } else {
                p.arena_teal_bright()
            };
            pane = pane.child(
                self.body_text(self.tr(text))
                    .text_color(to_gpui_rgb(color))
                    .whitespace_normal(),
            );
        }
        pane.child(match self.lighting.tab {
            Tab::Patch => self.dmx_patch_panel(cx),
            Tab::Mappings => self.dmx_mappings(cx),
            Tab::Devices => self.dmx_devices(cx),
            Tab::Timecode => self.render_timecode_sync(cx),
        })
    }
}
