use super::*;

fn bank_for(channel: u16) -> u16 {
    1 + (channel.clamp(1, 512) - 1) / BANK * BANK
}

fn fixture(p: DmxPatch) -> std::ops::Range<u16> {
    p.binding.channel..p.binding.channel + p.footprint
}

impl VoidCastStudioView {
    fn dmx_meter(
        &self,
        u: Option<u16>,
        channel: u16,
        current: Option<DmxPatch>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let raw = u.and_then(|u| self.dmx.value(u, channel));
        let selected =
            current.is_some_and(|r| r.coarse() == channel || r.fine && r.coarse() + 1 == channel);
        let inside = current.is_some_and(|r| fixture(r).contains(&channel));
        let mapped = self.dmx.patches().iter().find(|r| {
            Some(r.binding.universe) == u
                && (r.coarse() == channel || r.fine && r.coarse() + 1 == channel)
        });
        let edge = if selected {
            p.arena_teal_bright()
        } else if inside {
            p.arena_teal()
        } else {
            p.arena_seam()
        };
        let ink = if selected {
            p.arena_teal_bright()
        } else if mapped.is_some() {
            p.arena_amber_text()
        } else {
            p.arena_muted()
        };
        let cell = v_flex()
            .id(SharedString::from(format!("dmx-channel-{channel}")))
            .flex_1()
            .min_w_0()
            .h(px(81.))
            .items_center()
            .justify_center()
            .gap(px(3.))
            .cursor_pointer()
            .border_1()
            .rounded(px(4.))
            .border_color(to_gpui_rgb(edge))
            .bg(to_gpui_rgb(if selected {
                p.arena_control_hover()
            } else {
                p.arena_well()
            }))
            .font_family(crate::theme::mono_family())
            .text_size(compact_px(11.5))
            .hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
            .child(
                div()
                    .text_color(to_gpui_rgb(ink))
                    .child(format!("{channel:03}")),
            )
            .child(
                div()
                    .w(px(11.))
                    .h(px(32.))
                    .flex()
                    .items_end()
                    .rounded(px(2.))
                    .bg(to_gpui_rgb(p.arena_control()))
                    .child(
                        div()
                            .w_full()
                            .rounded(px(2.))
                            .h(px(32. * f32::from(raw.unwrap_or(0)) / 255.))
                            .bg(to_gpui_rgb(p.arena_teal())),
                    ),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgb(if raw.is_some() {
                        p.arena_text()
                    } else {
                        p.arena_muted()
                    }))
                    .child(raw.map(|n| n.to_string()).unwrap_or_else(|| "—".into())),
            )
            .when_some(mapped, |cell, r| {
                let label = self.dmx_label(r.binding.target);
                cell.tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                })
            });
        self.dmx_click(Action::Channel(channel), cx, cell)
    }

    fn dmx_channel_bank(&self, cx: &mut Context<Self>) -> Div {
        let ui = &self.lighting;
        let draft = ui.draft(cx);
        let u = ui.universe(cx);
        let candidate = self.dmx.learned();
        let coarse = candidate
            .map(|b| b.channel)
            .or_else(|| draft.map(DmxPatch::coarse))
            .or_else(|| ui.read(Field::Start, cx))
            .unwrap_or(1);
        let start = bank_for(coarse);
        let end = start + BANK - 1;
        let p = self.theme.palette;
        let online = u.is_some_and(|n| self.dmx.online(n) && !self.dmx.source_conflict(n));
        let source = self.dmx_summary(u);
        let mut head = row()
            .child(self.heading(format!("CH {start:03}–{end:03}")))
            .child(
                self.body_text(source)
                    .min_w_0()
                    .truncate()
                    .text_color(to_gpui_rgb(if online {
                        p.arena_teal_bright()
                    } else {
                        p.arena_amber_text()
                    })),
            )
            .child(gap())
            .child(self.dmx_button(
                Action::Channel(if start == 1 { 513 - BANK } else { start - BANK }),
                "‹",
                false,
                cx,
            ))
            .child(self.body_text(format!("{} / {}", end / BANK, 512 / BANK)))
            .child(self.dmx_button(
                Action::Channel(if end == 512 { 1 } else { end + 1 }),
                "›",
                false,
                cx,
            ));
        if let Some(b) = candidate {
            head = head.child(self.dmx_button(
                Action::Capture(b),
                format!("{} CH {}", self.tr(desk::DMX_USE), b.channel),
                true,
                cx,
            ));
        }
        let mut meters = row().gap(px(4.));
        for channel in start..=end {
            meters = meters.child(self.dmx_meter(u, channel, draft, cx));
        }
        stack().gap(px(5.)).child(head).child(meters)
    }

    fn dmx_controls(&self, cx: &mut Context<Self>) -> Div {
        use Target::*;
        let ui = &self.lighting;
        let mut targets = line().gap(px(4.));
        for t in [
            Master, Mix, Layer, Speed, Clip, Column, Intensity, Parameter,
        ] {
            targets = targets.child(self.dmx_button(
                Action::Target(t),
                self.tr(t.label()),
                t == ui.target,
                cx,
            ));
        }
        let mut params = line().gap(px(5.));
        if matches!(ui.target, Layer | Clip) {
            for n in 0..4 {
                params = params.child(self.dmx_button(
                    Action::Layer(n),
                    format!("L{}", n + 1),
                    ui.layer == n,
                    cx,
                ));
            }
        }
        if matches!(ui.target, Column | Clip) {
            params = params.child(self.dmx_field(Field::Column, self.tr(shared::COLUMN), cx));
            let n = ui.read(Field::Column, cx).unwrap_or(0);
            if n == 0 || n > MAX_STAGE_COLUMNS {
                params = params.child(self.body_text(format!("1–{MAX_STAGE_COLUMNS}")));
            } else if n > self.workspace.stage_columns() {
                params = params.child(
                    self.body_text(self.tr(desk::DMX_ABSENT_COLUMN))
                        .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
                );
            } else {
                let d = DECK_COLUMNS;
                params = params.child(self.body_text(format!(
                    "{} {} · C{}",
                    self.tr(shared::DECK),
                    (n - 1) / d + 1,
                    (n - 1) % d + 1
                )));
            }
        }
        if matches!(ui.target, Intensity | Parameter) {
            params = params.child(self.body_text(self.tr(desk::DMX_PROGRAM_FX)));
            for n in 0..8 {
                params = params.child(self.dmx_button(
                    Action::Slot(n),
                    (n + 1).to_string(),
                    ui.slot == n,
                    cx,
                ));
            }
        }
        let mut group = stack().gap(px(6.)).child(targets);
        if !matches!(ui.target, Master | Mix | Speed) {
            group = group.child(params);
        }
        let hint = match ui.target {
            Column | Clip => desk::DMX_EDGE_HINT,
            Intensity | Parameter => desk::DMX_FX_HINT,
            Speed => desk::DMX_SPEED_HINT,
            _ => desk::DMX_FADER_HINT,
        };
        group.child(self.body_text(self.tr(hint)).whitespace_normal())
    }

    fn dmx_assignment(&self, cx: &mut Context<Self>) -> Div {
        let ui = &self.lighting;
        let p = self.theme.palette;
        let learn = self.dmx.learning().is_some() || self.dmx.learned().is_some();
        if learn {
            let hint = if self.dmx.learned().is_some() {
                desk::DMX_LEARN_REVIEW
            } else if ui.fine {
                desk::DMX_LEARNING_PAIR
            } else {
                desk::DMX_LEARNING
            };
            let text = match ui.draft(cx).filter(|patch| patch.fine) {
                Some(patch) => format!("{} · {}", address(patch), self.tr(hint)),
                None => self.tr(hint).to_string(),
            };
            return row()
                .child(
                    self.body_text(text)
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal(),
                )
                .child(self.dmx_button(Action::Cancel, self.tr(shared::CANCEL), false, cx));
        }
        let mut bar = row();
        let Some(patch) = ui.draft(cx) else {
            return bar.child(
                self.body_text(self.tr(desk::DMX_RANGE))
                    .whitespace_normal()
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        };
        let target = patch.binding.target;
        let plan = patch_plan(&self.dmx, ui.editing, patch);
        let mut group = stack().gap(px(5.));
        let value = self
            .dmx
            .raw_value(patch)
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".into());
        let caption = format!(
            "{} = {value}   →   {}",
            address(patch),
            self.dmx_label(target)
        );
        bar = bar.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(caption),
        );
        if self.lighting_open()
            && self.dmx_listener_port().is_some()
            && self.midi_routing() == MidiRouting::Perform
        {
            bar = bar.child(self.dmx_button(Action::Learn, "DMX Learn", false, cx));
        } else {
            bar = bar.child(self.dmx_locked("DMX Learn"));
            if self.lighting_open() {
                group = group.child(
                    self.body_text(self.tr(self.dmx_lock_hint())).whitespace_normal(),
                );
            }
        }
        if plan.is_err() {
            group = group.child(
                self.body_text(self.tr(desk::DMX_CONFLICT))
                    .text_color(to_gpui_rgb(p.arena_amber_text()))
                    .whitespace_normal(),
            );
        } else if plan == Ok(Some(patch)) {
            bar = bar.child(
                self.body_text(self.tr(desk::DMX_MAPPED))
                    .text_color(to_gpui_rgb(p.arena_teal_bright())),
            );
        } else {
            let label = if matches!(plan, Ok(Some(_))) {
                desk::DMX_REPLACE
            } else {
                desk::DMX_BIND
            };
            bar = bar.child(self.dmx_button(Action::Bind, self.tr(label), true, cx));
        }
        group.child(bar)
    }

    pub(super) fn dmx_patch_panel(&self, cx: &mut Context<Self>) -> Div {
        let ui = &self.lighting;
        let width = ui.read(Field::Width, cx);
        let fields = line()
            .child(self.dmx_field(Field::Universe, "Universe", cx))
            .child(self.dmx_field(Field::Start, self.tr(desk::DMX_START), cx))
            .child(self.dmx_field(Field::Width, self.tr(desk::DMX_WIDTH), cx))
            .child(self.dmx_field(Field::Attribute, self.tr(desk::DMX_ATTRIBUTE), cx));
        let mut sizes = line()
            .gap(px(4.))
            .child(self.body_text(self.tr(desk::DMX_FIXTURE)));
        for n in [1, 2, 3, 4, 8, 16, 32] {
            sizes =
                sizes.child(self.dmx_button(Action::Width(n), n.to_string(), width == Some(n), cx));
        }
        sizes = sizes
            .child(gap())
            .child(self.dmx_button(Action::Fine(false), "8 bit", !ui.fine, cx))
            .child(self.dmx_button(Action::Fine(true), "16 bit", ui.fine, cx));
        stack()
            .when_some(ui.editing, |pane, old| {
                pane.child(
                    row()
                        .child(self.body_text(format!(
                            "{} · {} · {}",
                            self.tr(crate::msg::inputs::EDIT),
                            address(old),
                            self.dmx_label(old.binding.target)
                        )))
                        .child(gap())
                        .child(self.dmx_button(
                            Action::Visit(Tab::Mappings),
                            self.tr(shared::CANCEL),
                            false,
                            cx,
                        )),
                )
            })
            .child(fields)
            .child(sizes)
            .child(self.dmx_channel_bank(cx))
            .child(self.dmx_controls(cx))
            .child(self.dmx_assignment(cx))
            .child(
                self.body_text(self.tr(desk::DMX_FIXTURE_HINT))
                    .whitespace_normal(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_meter_bank_stops_at_512_and_links_to_the_first() {
        assert_eq!(bank_for(0), 1);
        assert_eq!(bank_for(16), 1);
        assert_eq!(bank_for(17), 17);
        assert_eq!(bank_for(511), 497);
        assert_eq!(bank_for(512), 497);
        for ch in 1..=512 {
            let start = bank_for(ch);
            assert!((start..start + BANK).contains(&ch));
            assert!(start + BANK <= 513);
        }
    }
}
