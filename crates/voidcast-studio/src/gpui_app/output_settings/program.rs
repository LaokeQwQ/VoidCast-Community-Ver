use super::*;

mod presets;

const DELAYS_MS: [u16; 6] = [0, 250, 500, 1_000, 2_000, 4_000];

fn delay_fits(current: [u32; 2], saved: [u32; 2], ms: u16) -> bool {
    DELAYS_MS.contains(&ms)
        && [current, saved]
            .into_iter()
            .all(|size| delay_memory(size, ms) <= MAX_DELAY_BYTES)
}

// The choice under the pointer is NOT necessarily the running format.
// In particular, a failed UHD allocation may have left a smaller Program
// running while UHD stays saved for the next boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edit {
    current: [u32; 2],
    saved: [u32; 2],
    current_ms: u16,
    draft: [u32; 2],
    ms: u16,
}

impl Edit {
    fn dirty(self) -> bool {
        self.draft != self.current || self.ms != self.current_ms
    }

    fn delay_only(self) -> bool {
        self.current == self.draft && self.ms != self.current_ms
    }

    fn size_to_save(self, ms: u16) -> [u32; 2] {
        if self.current == self.draft && ms != self.current_ms {
            self.saved
        } else {
            self.draft
        }
    }

    fn fits(self, ms: u16) -> bool {
        valid_program_size(self.draft) && delay_fits(self.draft, self.size_to_save(ms), ms)
    }

    // A delay-only edit after GPU fallback must also fit the saved size at
    // next boot. Show the limiting buffer instead of a misleading small one.
    fn buffer_estimate(self) -> (u64, bool) {
        let selected = delay_memory(self.draft, self.ms);
        let saved = delay_memory(self.size_to_save(self.ms), self.ms);
        (selected.max(saved).div_ceil(1024 * 1024), saved > selected)
    }

    fn can_save(self) -> bool {
        (self.dirty() || self.saved != self.current) && self.fits(self.ms)
    }
}

fn aspect([mut a, mut b]: [u32; 2]) -> String {
    let (w, h) = (a, b);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let gcd = a.max(1);
    format!("{}:{}", w / gcd, h / gcd)
}

impl VoidCastStudioView {
    pub(super) fn fill_dimensions(
        &mut self,
        [w, h]: [u32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.output_settings.cancel();
        for (field, value) in [
            (&self.output_settings.width, w),
            (&self.output_settings.height, h),
        ] {
            field.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            });
        }
    }

    fn format_locked(&self) -> bool {
        !self.editing_outputs() || self.size_locked() || self.show_panel.busy()
    }

    pub(super) fn reset_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.output_settings.origin = Some(self.output_format_origin());
        self.output_settings.delay = self.prefs.output_delay_ms;
        self.fill_dimensions(self.workspace.arena.program_size(), window, cx);
    }

    fn format_edit(&self, cx: &App) -> Edit {
        Edit {
            current: self.workspace.arena.program_size(),
            saved: self.prefs.program_size,
            current_ms: self.prefs.output_delay_ms,
            draft: self.output_settings.draft(cx).unwrap_or([0, 0]),
            ms: self.output_settings.delay,
        }
    }

    pub(super) fn format_dirty(&self, cx: &App) -> bool {
        self.format_edit(cx).dirty()
    }

    fn apply_format(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.output_settings.cancel();
        if self.format_locked() || self.format_edit(cx) != edit || !edit.can_save() {
            return;
        }
        // choose_program_size does one synchronous GPU trial + preferences
        // write, with size rollback. Stage the delay for that SAME write;
        // never retime the queue before it succeeds.
        self.prefs.output_delay_ms = edit.ms;
        let saved = if edit.delay_only() {
            self.try_save_preferences()
        } else {
            self.choose_program_size(edit.draft)
        };
        if !saved {
            self.prefs.output_delay_ms = edit.current_ms;
            return;
        }
        self.output_delay.set_delay(edit.ms);
        self.reset_format(window, cx);
        self.focus_handle.focus(window);
    }

    fn dimension_field(&self, field: &Entity<InputState>, locked: bool, cx: &App) -> Div {
        let p = self.theme.palette;
        // Centre the actual run, not a fixed four-digit slot. Keep all of
        // the field clickable and reserve space for the caret on either edge.
        let face = crate::theme::mono_family();
        let text = cx.text_system();
        let size = ui_px(14.);
        let advance = text
            .advance(text.resolve_font(&gpui::font(face)), size, '0')
            .map_or(f32::from(size) * 0.6, |step| f32::from(step.width));
        let count = field.read(cx).value().chars().count() as f32;
        let inset = ((88. - advance * count) * 0.5).round().clamp(10., 43.);
        h_flex()
            .w(px(90.))
            .flex_shrink_0()
            .h(px(34.))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                Input::new(field)
                    .appearance(false)
                    .disabled(locked)
                    .w_full()
                    .font_family(face)
                    .pl(px(inset))
                    .pr(px(8.))
                    .py(px(0.))
                    .h(px(32.))
                    .text_size(ui_px(14.)),
            )
    }

    // Screen picks, preset choices and scale buttons share the same draft.
    // A queued click must not target a different show or change a running output.
    fn stage_dimensions(
        &mut self,
        origin: FormatOrigin,
        section: Channel,
        size: [u32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active()
            || self.format_locked()
            || self.output_settings.section != section
            || self.output_format_origin() != origin
            || !valid_program_size(size)
        {
            return;
        }
        self.fill_dimensions(size, window, cx);
        self.select_output_section(Channel::Program, window, cx);
    }

    fn fill_button(
        &self,
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        size: [u32; 2],
        highlight: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let enabled = !self.format_locked() && valid_program_size(size);
        self.output_button(id, title, highlight, enabled)
            .when(enabled, |b| {
                let key = (
                    self.output_format_origin(),
                    self.output_settings.section,
                    size,
                );
                b.checked_press(key, cx, |this, &(origin, section, size), window, cx| {
                    this.stage_dimensions(origin, section, size, window, cx);
                })
            })
    }

    pub(super) fn match_display_button(
        &self,
        display: &DisplayTarget,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let size = display.pixel_size().filter(|s| valid_program_size(*s))?;
        let label = self.tr(crate::msg::output_settings::USE_SIZE);
        Some(self.fill_button(
            format!("output-match-{}", display.index),
            label,
            size,
            false,
            cx,
        ))
    }

    fn delay_buttons(&self, edit: Edit, locked: bool, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .items_center()
            .flex_wrap();
        for ms in DELAYS_MS {
            let label = match ms {
                0 => self.tr(crate::msg::shared::OFF).to_owned(),
                250 | 500 => format!("{ms} ms"),
                _ => format!("{} s", ms / 1000),
            };
            let selected = edit.ms == ms;
            let enabled = !locked && edit.fits(ms);
            row = row.child(
                self.output_button(format!("output-delay-{ms}"), label, selected, enabled)
                    .flex_1()
                    .min_w(px(78.))
                    .when(enabled && !selected, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if !this.format_locked() && this.format_edit(cx) == edit {
                                this.output_settings.cancel();
                                this.output_settings.delay = ms;
                                cx.notify();
                            }
                        }))
                    }),
            );
        }
        row
    }

    fn format_hint(&self, edit: Edit, locked: bool) -> Option<&'static str> {
        if locked {
            return Some(if self.has_outputs() {
                self.tr(crate::msg::output_settings::STOP_ALL_OUTPUTS_CHANGE_SIZE_DELAY)
            } else if self.workspace.arena.freeze_hold {
                self.tr(crate::msg::output_settings::RELEASE_FREEZE_CHANGE_SIZE_DELAY)
            } else if self.workspace.arena.take_active {
                self.tr(crate::msg::output_settings::WAIT_TRANSITION_FINISH)
            } else {
                self.output_start_blocker()
                    .unwrap_or(self.tr(crate::msg::output_settings::PROGRAM_LOCKED))
            });
        }
        if !valid_program_size(edit.draft) {
            return Some(self.tr(crate::msg::shared::USE_648192_PER_SIDE_UP_40962160));
        }
        if edit.current != edit.draft && !self.gpu.supports_program_size(edit.draft) {
            return Some(self.tr(crate::msg::output_settings::SIZE_UNAVAILABLE_CURRENT_GPU));
        }
        if !edit.fits(edit.ms) {
            return Some(self.tr(crate::msg::output_settings::OVER_512_MIB_CHOOSE_SHORTER_DELAY));
        }
        None
    }

    pub(super) fn program_card(&self, cx: &mut Context<Self>) -> Div {
        let edit = self.format_edit(cx);
        let locked = self.format_locked();
        let valid = valid_program_size(edit.draft);
        let fallback = edit.current != edit.saved;
        let details = self.format_hint(edit, locked);
        let can_apply = !locked && edit.can_save() && details.is_none();
        let mut presets = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .items_center()
            .flex_wrap();
        for [x, y] in PROGRAM_SIZES {
            presets = presets.child(
                self.fill_button(
                    format!("output-size-{x}"),
                    format!("{x}×{y}"),
                    [x, y],
                    edit.draft == [x, y],
                    cx,
                )
                .flex_1()
                .min_w(px(116.)),
            );
        }
        let mut dims = h_flex().w_full().items_center().gap(px(10.)).flex_wrap();
        for (name, field) in [
            (self.tr(crate::msg::output_settings::WIDTH), &self.output_settings.width),
            (self.tr(crate::msg::output_settings::HEIGHT), &self.output_settings.height),
        ] {
            dims = dims.child(
                h_flex()
                    .gap(px(7.))
                    .flex_shrink_0()
                    .items_center()
                    .child(self.output_label(name, false))
                    .child(self.dimension_field(field, locked, cx)),
            );
        }
        dims = dims.child(self.size_shortcuts(edit, cx));
        let delay = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::shared::OUTPUT_DELAY)))
            .when(valid, |row| {
                let (used, saved) = edit.buffer_estimate();
                let label = if saved {
                    self.tr(crate::msg::output_settings::AT_SAVED_SIZE)
                } else {
                    self.tr(crate::msg::output_settings::EST_BUFFER)
                };
                row.child(
                    self.output_label(format!("{label}  {used} / 512 MiB"), !edit.fits(edit.ms)),
                )
            });
        let apply = if fallback && !edit.dirty() {
            self.tr(crate::msg::output_settings::SAVE_CURRENT_SIZE)
        } else {
            self.tr(crate::msg::shared::APPLY_PROGRAM)
        };
        let actions = h_flex()
            .w_full()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .flex_wrap()
            .child(
                self.output_button("output-reset", self.tr(crate::msg::output_settings::RESET), false, edit.dirty())
                    .when(edit.dirty(), |b| {
                        b.on_click(cx.listener(|this, _, window, cx| {
                            if this.editing_outputs() {
                                this.reset_format(window, cx);
                                this.focus_handle.focus(window);
                                cx.notify();
                            }
                        }))
                    }),
            )
            .child(
                self.output_button("output-apply", apply, can_apply, can_apply)
                    .when(can_apply, |b| {
                        b.checked_press(edit, cx, |this, edit, window, cx| {
                            this.apply_format(*edit, window, cx);
                            cx.notify();
                        })
                    }),
            );
        self.output_card()
            .child(self.program_title(edit, locked, cx))
            .child(presets)
            .child(dims)
            .child(delay)
            .child(self.delay_buttons(edit, locked, cx))
            .when_some(details, |card, text| {
                card.child(self.output_note(text, true))
            })
            .when(fallback && edit.current == edit.draft, |card| {
                let [sw, sh] = edit.saved;
                let hint = if edit.delay_only() {
                    self.tr(crate::msg::output_settings::CHANGING_DELAY_KEEPS_SAVED_SIZE)
                } else {
                    self.tr(crate::msg::output_settings::FALLBACK_USE_SAVING_CURRENT_SIZE_REPLACES)
                };
                card.child(self.output_note(
                    format!("{} {sw}×{sh}  ·  {hint}", self.tr(crate::msg::shared::SAVED)),
                    true,
                ))
            })
            .when(valid && !valid_ndi_size(edit.draft), |card| {
                card.child(self.output_note(
                    self.tr(crate::msg::output_settings::NDI_REQUIRES_EVEN_WIDTH),
                    true,
                ))
            })
            .when(
                spout::SUPPORTED && valid && !valid_spout_size(edit.draft),
                |card| {
                    card.child(self.output_note(
                        self.tr(crate::msg::output_settings::SPOUT_SUPPORTS_UP_4096_PX_PER),
                        true,
                    ))
                },
            )
            .when(details.is_none() && !fallback, |card| {
                card.child(self.output_note(
                    self.tr(crate::msg::output_settings::APPLY_SETS_SIZE_DELAY_ALL_OUTPUTS),
                    false,
                ))
            })
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_budget_checks_runtime_and_saved_size_after_gpu_fallback() {
        let laptop = [768, 432];
        let hd = [1920, 1080];
        let wall = [3840, 2160];
        assert!(delay_fits(laptop, laptop, 4000));
        assert!(delay_fits(hd, hd, 1000));
        assert!(!delay_fits(hd, hd, 2000));
        assert!(delay_fits(wall, wall, 250));
        assert!(!delay_fits(wall, laptop, 500));
        assert!(!delay_fits(laptop, wall, 500));
        assert!(!delay_fits(laptop, laptop, 1));
        assert!(delay_fits(wall, wall, 0));
    }
    #[test]
    fn format_commit_checks_the_proposed_pair_not_the_running_resolution() {
        let hd = [1920, 1080];
        let wall = [3840, 2160];
        let edit = Edit {
            current: wall,
            saved: wall,
            current_ms: 250,
            draft: hd,
            ms: 1000,
        };
        assert!(edit.can_save());
        assert!(!edit.delay_only());
        assert!(
            !Edit {
                draft: wall,
                ..edit
            }
            .can_save()
        );
        assert!(
            !Edit {
                draft: [0, 0],
                ms: 0,
                ..edit
            }
            .can_save()
        );
        assert!(
            !Edit {
                draft: hd,
                ms: 1,
                ..edit
            }
            .can_save()
        );
        assert!(
            !Edit {
                draft: wall,
                ms: 250,
                ..edit
            }
            .can_save()
        );
        let fallback = Edit {
            current: hd,
            ..edit
        };
        assert!(fallback.delay_only());
        assert!(fallback.buffer_estimate().1);
        assert!(fallback.buffer_estimate().0 > 512);
        assert!(!edit.buffer_estimate().1);
        assert!(edit.buffer_estimate().0 <= 512);
        assert!(!fallback.can_save()); // still saving UHD, 1000 ms would not fit
        assert!(Edit { ms: 0, ..fallback }.can_save());
        let adopt = Edit {
            ms: 250,
            ..fallback
        };
        assert!(!adopt.delay_only() && !adopt.dirty() && adopt.can_save());
        assert_eq!(aspect([1080, 1920]), "9:16");
        assert_eq!(aspect([1024, 1024]), "1:1");
    }
}
