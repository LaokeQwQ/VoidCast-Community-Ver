//! Rehearse a controller layout without arming performance controls.
use super::*;
use profiles::{Family, Profile, Proposal};

fn strip() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap(px(4.))
        .items_center()
}

impl VoidCastStudioView {
    pub(super) fn preview_controller_map(&mut self, title: String, json: String) {
        match Proposal::new(&self.workspace, &self.midi_router, title, json) {
            Ok(plan) => self.midi_banks.pending = Some(Pending::Profile(Box::new(plan))),
            Err(_) => self.flash(self.tr(mp::MP_LOAD_FAILED)),
        }
    }

    fn family_title(&self, family: Family) -> &'static str {
        self.tr(match family {
            Family::Grid => mp::MP_GRID,
            Family::Pads => mp::MP_PADS,
            Family::Dials => mp::MP_DIALS,
            Family::Faders => mp::MP_FADERS,
        })
    }

    pub(super) fn make_controller_map(&mut self) {
        let profile = self.midi_banks.profile;
        match profile.bindings(self.workspace.deck_start()) {
            Ok(json) => {
                let mut title = format!(
                    "{} · CH{}",
                    self.family_title(profile.family),
                    profile.channel
                );
                if profile.family == Family::Grid {
                    title.push_str(" · ");
                    title.push_str(&self.deck_page_label(self.workspace.arena.active_deck));
                }
                self.preview_controller_map(title, json);
            }
            Err(_) => self.flash(self.tr(mp::MP_RANGE)),
        }
    }

    pub(super) fn read_first_controller(&mut self) {
        let profile = self.midi_banks.profile;
        if let Some((channel, first)) = self.midi_ports.signal.preset_anchor(profile.cc()) {
            if first <= profile.limit() {
                self.midi_banks.profile.channel = channel;
                self.midi_banks.profile.first = first;
                return;
            }
            self.flash(self.tr(mp::MP_RANGE));
        } else {
            self.flash(self.tr(if profile.cc() {
                mp::MP_TOUCH_CC
            } else {
                mp::MP_TOUCH_NOTE
            }));
        }
    }

    pub(super) fn midi_layout_card(&self, cx: &mut Context<Self>) -> Div {
        let open = self.midi_banks.profiles_open;
        let mut panel = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(6.))
            .child(
                strip()
                    .child(
                        self.map_key(
                            "mp-templates",
                            self.tr(mp::MP_PRESETS),
                            open,
                            Command::Profiles,
                            cx,
                        )
                        .flex_grow(),
                    )
                    .child(self.map_key(
                        "mp-import",
                        self.tr(mp::MP_IMPORT),
                        false,
                        Command::Import,
                        cx,
                    ))
                    .child(self.map_key(
                        "mp-export",
                        self.tr(mp::MP_EXPORT),
                        false,
                        Command::Export,
                        cx,
                    )),
            );
        if !open {
            return panel;
        }
        let current = self.midi_banks.profile;
        let mut kinds = strip();
        for family in [Family::Grid, Family::Pads, Family::Faders, Family::Dials] {
            let selected = current.family == family;
            kinds = kinds.child(
                self.map_key(
                    format!("mp-kind-{family:?}"),
                    self.family_title(family),
                    selected,
                    Command::Tune(if selected {
                        current
                    } else {
                        Profile::new(family)
                    }),
                    cx,
                )
                .flex_grow(),
            );
        }
        let desc = match current.family {
            Family::Grid => format!(
                "{} · {}",
                self.deck_page_label(self.workspace.arena.active_deck),
                self.tr(mp::MP_GRID_DESC)
            ),
            Family::Pads => self.tr(mp::MP_PADS_DESC).to_owned(),
            Family::Faders => self.tr(mp::MP_FADERS_DESC).to_owned(),
            Family::Dials => self.tr(mp::MP_DIALS_DESC).to_owned(),
        };
        panel = panel.child(kinds).child(self.body_text(desc));
        let channel = strip()
            .child(
                self.body_text(format!("CH {}", current.channel))
                    .flex_grow(),
            )
            .child(
                self.map_key(
                    "mp-channel-prev",
                    "−",
                    false,
                    Command::Tune(Profile {
                        channel: current.channel.saturating_sub(1).max(1),
                        ..current
                    }),
                    cx,
                )
                .w(px(28.)),
            )
            .child(
                self.map_key(
                    "mp-channel-next",
                    "+",
                    false,
                    Command::Tune(Profile {
                        channel: (current.channel + 1).min(16),
                        ..current
                    }),
                    cx,
                )
                .w(px(28.)),
            )
            .child(self.map_key(
                "mp-capture",
                self.tr(mp::MP_CAPTURE),
                false,
                Command::Calibrate,
                cx,
            ));
        let mut start = strip().child(
            self.body_text(format!(
                "{} {}",
                if current.cc() { "CC" } else { "Note" },
                current.first
            ))
            .flex_grow(),
        );
        for diff in [-8_i8, -1, 1, 8] {
            let first = current
                .first
                .saturating_add_signed(diff)
                .min(current.limit());
            start = start.child(
                self.map_key(
                    format!("mp-step-{diff}"),
                    format!("{diff:+}"),
                    false,
                    Command::Tune(Profile { first, ..current }),
                    cx,
                )
                .w(px(29.)),
            );
        }
        panel = panel.child(channel).child(start);
        if current.family == Family::Grid {
            let mut grid = strip().child(self.body_text(self.tr(mp::MP_STRIDE)));
            for stride in [8, 10, 16] {
                let mut profile = Profile { stride, ..current };
                profile.first = profile.first.min(profile.limit());
                grid = grid.child(self.map_key(
                    format!("mp-stride-{stride}"),
                    stride.to_string(),
                    current.stride == stride,
                    Command::Tune(profile),
                    cx,
                ));
            }
            panel = panel.child(grid.child(self.map_key(
                "mp-flip",
                self.tr(mp::MP_REVERSE),
                current.flip,
                Command::Tune(Profile {
                    flip: !current.flip,
                    ..current
                }),
                cx,
            )));
        }
        panel.child(
            self.map_key(
                "mp-preview",
                self.tr(mp::MP_PREVIEW),
                true,
                Command::Preview,
                cx,
            )
            .w_full(),
        )
    }

    pub(super) fn midi_proposal(&self, proposal: &Proposal, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut panel = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .flex_shrink_0()
            .child(
                self.heading(proposal.title.clone())
                    .text_size(crate::theme::ui_px(13.))
                    .truncate(),
            )
            .child(self.body_text(format!(
                "{} {}  ·  {} {}",
                self.tr(mp::MP_NEW),
                proposal.incoming.len(),
                self.tr(mp::MP_CONFLICTS),
                proposal.replaced
            )));
        let mut list = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(4.))
            .id("mp-review")
            .max_h(px(165.))
            .overflow_y_scrollbar();
        let mut unavailable = 0;
        let mut safety = false;
        for b in &proposal.incoming {
            let available = b.target.available_in(self.workspace.stage_columns());
            let guarded = matches!(b.target, MidiTarget::Blackout | MidiTarget::Freeze);
            if !available {
                unavailable += 1;
            }
            safety |= guarded;
            let control = match b.kind {
                MidiMsgKind::ControlChange => format!("CC {}", b.number),
                MidiMsgKind::NoteOn => format!("N {}", b.number),
                MidiMsgKind::PitchBend => "PB".to_string(),
            };
            let target = self.mapped_name(b.target);
            list = list.child(
                self.body_text(format!("CH{}  {control}  →  {target}", b.channel))
                    .text_color(to_gpui_rgb(if !available || guarded {
                        p.arena_amber_text()
                    } else {
                        p.arena_text()
                    }))
                    .flex_shrink_0(),
            );
        }
        panel = panel.child(list);
        if unavailable > 0 {
            panel = panel.child(
                self.body_text(format!("{unavailable}  ·  {}", self.tr(mp::MP_INACTIVE)))
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        if safety {
            panel = panel.child(
                self.body_text(self.tr(mp::MP_SAFETY))
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        let mut actions = strip().child(self.map_key(
            "mp-cancel",
            self.tr(crate::msg::shared::CANCEL),
            false,
            Command::Cancel,
            cx,
        ));
        if proposal.merged.is_some() {
            actions = actions.child(self.map_key(
                "mp-merge",
                self.tr(mp::MP_MERGE),
                true,
                Command::Merge,
                cx,
            ));
            panel = panel.child(self.body_text(format!(
                "{}  ·  {} {}",
                self.tr(mp::MP_MERGE_HINT),
                self.tr(mp::MP_KEEP),
                proposal.retained
            )));
        }
        panel
            .child(self.body_text(self.tr(mp::MP_REPLACE_HINT)))
            .child(actions.child(self.map_key(
                "mp-apply",
                self.tr(mp::MP_REPLACE),
                false,
                Command::Confirm,
                cx,
            )))
    }
}
