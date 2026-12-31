use super::*;
use crate::theme::compact_px;
use routing::network_row;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Disabled,
    Edit,
    Selected,
    View,
    Cancel,
}

impl VoidCastStudioView {
    pub(super) fn audio_copy_key(
        &self,
        id: impl Into<String>,
        label: impl Into<SharedString>,
        key: Key,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<Div> {
        let id = format!("audio-copy-{}", id.into());
        let active = key == Key::Selected;
        let edit = matches!(key, Key::Edit | Key::Selected);
        let disabled = key == Key::Disabled
            || (edit && (!self.audio_copy_safe() || self.audio_processing.busy()));
        let receipt = (id.clone(), self.audio_processing.epoch);
        self.keycap(id, label, active)
            .h(px(30.))
            .flex_shrink_0()
            .text_size(compact_px(12.))
            .when(disabled, |b| b.opacity(0.5).cursor_default())
            .when(!disabled, |b| {
                b.checked_press(receipt, cx, move |v, (_, epoch), window, cx| {
                    if !window.is_window_active()
                        || !v.audio_copy_page()
                        || v.audio_processing.epoch != *epoch
                        || (edit && (!v.audio_copy_safe() || v.audio_processing.busy()))
                    {
                        return;
                    }
                    v.audio_processing.changed();
                    act(v, cx);
                })
            })
    }

    fn copy_name(&self, id: String, p: &Path) -> gpui::Stateful<Div> {
        let path = p.to_string_lossy().into_owned();
        div()
            .id(SharedString::from(id))
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(compact_px(13.))
            .child(basename(p))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(path.clone()).build(w, cx))
    }

    fn copy_status(&self) -> String {
        let state = &self.audio_processing;
        if let Some(worker) = &state.worker {
            if worker.stop.is_some() {
                return self.tr(crate::msg::audio::CANCELLING).into();
            }
            match worker.kind {
                Kind::Copy(i) => {
                    if let (Some(batch), Some(item)) = (&state.batch, state.items.get(i)) {
                        return format!(
                            "{}/{}  ·  {}",
                            batch.done + 1,
                            batch.total,
                            basename(&item.source)
                        );
                    }
                }
            }
        }
        if state.picking.is_some() {
            return self.tr(crate::msg::audio::CHOOSING_FILES).into();
        }
        if state.items.is_empty() {
            return self.tr(crate::msg::audio::OFFLINE_COPIES).into();
        }
        let mut counts = [0usize; 4];
        for row in &state.items {
            let index = match row.status {
                Status::Ready | Status::Running => 0,
                Status::Complete { .. } => 1,
                Status::Failed(_) => 2,
                Status::Cancelled => 3,
            };
            counts[index] += 1;
        }
        counts
            .into_iter()
            .zip([
                self.tr(crate::msg::shared::QUEUED_UI),
                self.tr(crate::msg::shared::DONE),
                self.tr(crate::msg::shared::FAILED),
                self.tr(crate::msg::shared::CANCELLED),
            ])
            .filter(|(n, _)| *n != 0)
            .map(|(n, label)| format!("{label} {n}"))
            .collect::<Vec<_>>()
            .join("  ·  ")
    }

    fn copy_line(&self, index: usize, row: &Entry, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let q = &self.audio_processing;
        let mut bar = network_row()
            .items_center()
            .child(
                self.body_text(format!("{:02}", index + 1))
                    .w(px(23.))
                    .flex_shrink_0(),
            )
            .child(self.copy_name(format!("copy-source-{index}"), &row.source));
        let mut detail = None;
        match &row.status {
            Status::Ready => bar = bar.child(self.body_text(self.tr(crate::msg::shared::QUEUED_UI))),
            Status::Running => {
                bar = bar.child(
                    self.body_text(self.tr(crate::msg::audio::WORKING))
                        .text_color(to_gpui_rgb(p.arena_teal_bright())),
                )
            }
            Status::Cancelled => bar = bar.child(self.body_text(self.tr(crate::msg::shared::CANCELLED))),
            Status::Failed(issue) => {
                bar = bar.child(
                    self.body_text(self.tr(crate::msg::shared::FAILED))
                        .text_color(to_gpui_rgb(p.arena_amber_text())),
                );
                detail = Some(
                    self.body_text(issue.clone())
                        .w_full()
                        .whitespace_normal()
                        .text_color(to_gpui_rgb(p.arena_amber_text())),
                );
            }
            Status::Complete { output, meter } => {
                let dest = output.clone();
                bar = bar
                    .child(self.body_text("→"))
                    .child(self.copy_name(format!("copy-ready-{index}"), output))
                    .child(self.audio_copy_key(
                        format!("reveal-{index}"),
                        self.tr(crate::msg::audio::SHOW_FOLDER),
                        Key::View,
                        cx,
                        move |_, cx| cx.reveal_path(&dest),
                    ));
                if !meter.is_empty() {
                    detail = Some(
                        self.body_text(meter.clone())
                            .text_color(to_gpui_rgb(p.arena_teal_bright())),
                    )
                }
            }
        }
        if !q.busy() {
            bar = bar.child(self.audio_copy_key(
                format!("remove-{index}"),
                self.tr(crate::msg::shared::REMOVE),
                Key::Edit,
                cx,
                move |v, _| {
                    if index < v.audio_processing.items.len() {
                        v.audio_processing.items.remove(index);
                        v.audio_processing.note = None;
                    }
                },
            ));
        }
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(4.))
            .pt(px(6.))
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(bar)
            .children(detail)
    }

    fn copy_loudness(&self, cx: &mut Context<Self>) -> Div {
        let q = &self.audio_processing;
        let mut row = network_row()
            .items_center()
            .flex_wrap()
            .child(self.audio_copy_key(
                "gain",
                if q.gain {
                    self.tr(crate::msg::audio::TARGET_LUFS)
                } else {
                    self.tr(crate::msg::audio::TARGET_LUFS_OFF)
                },
                if q.gain { Key::Selected } else { Key::Edit },
                cx,
                |v, _| v.audio_processing.gain = !v.audio_processing.gain,
            ));
        if q.gain {
            for value in TARGETS {
                row = row.child(self.audio_copy_key(
                    format!("gain-{value}"),
                    format!("{value} LUFS"),
                    if value == q.target {
                        Key::Selected
                    } else {
                        Key::Edit
                    },
                    cx,
                    move |v, _| v.audio_processing.target = value,
                ));
            }
            row = row.child(self.body_text(self.tr(crate::msg::audio::PEAK_1_DBTP)));
        }
        row
    }

    fn copy_queue_bar(&self, cx: &mut Context<Self>) -> Div {
        let q = &self.audio_processing;
        let full = q.items.len() >= LIMIT;
        let current = Selection::capture(&self.workspace);
        let can_add = current
            .as_ref()
            .is_some_and(|s| !full && !q.items.iter().any(|it| same_source(&it.source, &s.source)));
        let tip = current
            .as_ref()
            .map(|s| basename(&s.source))
            .unwrap_or_else(|| {
                self.tr(crate::msg::audio::SELECT_LOCAL_VIDEO_FIRST)
                    .into()
            });
        let pending = q.pending();
        let can_start = pending > 0 && q.requirement(self.locale == Locale::EnUs).is_none();
        network_row()
            .items_center()
            .flex_wrap()
            .child(self.audio_copy_key(
                "choose",
                self.tr(crate::msg::shared::ADD_FILES),
                if full { Key::Disabled } else { Key::Edit },
                cx,
                Self::pick_audio_copies,
            ))
            .child(
                self.audio_copy_key(
                    "current",
                    self.tr(crate::msg::audio::ADD_SELECTED_VIDEO),
                    if can_add { Key::Edit } else { Key::Disabled },
                    cx,
                    move |v, _| {
                        let Some(expected) = current.as_ref() else {
                            return;
                        };
                        if Selection::capture(&v.workspace).as_ref() == Some(expected) {
                            v.audio_processing
                                .add(vec![expected.source.clone()], v.locale == Locale::EnUs);
                        }
                    },
                )
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                }),
            )
            .when(!q.items.is_empty(), |bar| {
                bar.child(self.audio_copy_key(
                    "clear",
                    self.tr(crate::msg::audio::CLEAR_LIST),
                    Key::Edit,
                    cx,
                    |v, _| {
                        v.audio_processing.items.clear();
                        v.audio_processing.note = None;
                    },
                ))
            })
            .child(div().flex_1())
            .child(self.audio_copy_key(
                "start",
                if pending > 0 {
                    format!("{}  ·  {pending}", self.tr(crate::msg::audio::MAKE_COPIES))
                } else {
                    self.tr(crate::msg::audio::MAKE_COPIES).into()
                },
                if can_start {
                    Key::Selected
                } else {
                    Key::Disabled
                },
                cx,
                |v, _| {
                    if v.audio_processing.begin() {
                        v.audio_processing.next(v.locale == Locale::EnUs);
                    }
                },
            ))
    }

    pub(in crate::gpui_app) fn render_audio_processing(&self, cx: &mut Context<Self>) -> Div {
        let q = &self.audio_processing;
        let p = self.theme.palette;
        let mut title = network_row()
            .items_center()
            .child(
                self.heading(self.tr(crate::msg::audio::MEDIA_AUDIO))
                    .flex_shrink_0(),
            )
            .child(
                self.body_text(self.copy_status())
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            );
        if let Some(worker) = &q.worker {
            title = title.child(self.audio_copy_key(
                "cancel",
                self.tr(crate::msg::shared::CANCEL),
                if worker.stop.is_none() {
                    Key::Cancel
                } else {
                    Key::Disabled
                },
                cx,
                |v, _| {
                    if let Some(worker) = v.audio_processing.worker.as_mut() {
                        worker.cancel(Stop::User)
                    }
                },
            ));
        }
        title = title.child(self.audio_copy_key(
            "expand",
            if q.expanded {
                self.tr(crate::msg::audio::COLLAPSE)
            } else {
                self.tr(crate::msg::audio::EXPAND)
            },
            Key::View,
            cx,
            |v, _| v.audio_processing.expanded = !v.audio_processing.expanded,
        ));
        let mut card = self.network_card().child(title);
        if let Some(batch) = &q.batch {
            card = card.child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded(px(2.))
                    .overflow_hidden()
                    .bg(to_gpui_rgb(p.arena_control()))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(batch.done as f32 / batch.total as f32))
                            .bg(to_gpui_rgb(p.arena_teal())),
                    ),
            );
        }
        if !q.expanded {
            return card;
        }
        if !cfg!(any(windows, target_os = "macos")) {
            return card.child(self.body_text(self.tr(crate::msg::audio::MEDIA_AUDIO_UNAVAILABLE_PLATFORM)));
        }
        if let Some(worker) = q
            .worker
            .as_ref()
            .filter(|w| w.stop.is_none() && !w.step.is_empty())
        {
            card = card.child(
                self.body_text(worker.step.clone())
                    .text_color(to_gpui_rgb(p.arena_teal_bright())),
            );
        }
        if let Some(reason) = self.audio_copy_lock() {
            card = card.child(
                self.body_text(reason)
                    .whitespace_normal()
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        let hint = self.tr(crate::msg::audio::FULL_LENGTH_COPIES_GO_NEXT_ORIGINALS);
        card = card
            .child(self.body_text(hint).whitespace_normal())
            .child(self.copy_loudness(cx));
        if let Some(requirement) = q
            .requirement(self.locale == Locale::EnUs)
            .filter(|_| !q.busy() && q.note.is_none() && q.pending() != 0)
        {
            card = card.child(self.body_text(requirement).whitespace_normal());
        }
        card = card.child(self.copy_queue_bar(cx));
        if let Some((note, warning)) = &q.note {
            card = card.child(
                self.body_text(note.clone())
                    .w_full()
                    .whitespace_normal()
                    .text_color(to_gpui_rgb(if *warning {
                        p.arena_amber_text()
                    } else {
                        p.arena_teal_bright()
                    })),
            );
        }
        for (i, item) in q.items.iter().enumerate() {
            card = card.child(self.copy_line(i, item, cx));
        }
        card
    }
}
