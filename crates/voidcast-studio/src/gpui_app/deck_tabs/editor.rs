use super::*;
use gpui_component::input::InputEvent;

pub(in crate::gpui_app) struct Editor {
    page: Page,
    field: Entity<InputState>,
    tint: Option<u8>,
    _events: gpui::Subscription,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Press {
    Tint(Page, Option<u8>),
    Restore(Page),
    Save(Page, Option<u8>, String),
    Close,
}

// An empty field restores the inherited name. Trimming a pasted line break
// or a bidi control silently would make preview and saved names disagree.
fn clean_name(raw: &str) -> Result<Option<&str>, ()> {
    let name = raw.trim_matches(' ');
    if name.is_empty() {
        Ok(None)
    } else if valid_deck_name(name) {
        Ok(Some(name))
    } else {
        Err(())
    }
}

impl VoidCastStudioView {
    pub(super) fn open_deck_editor(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.deck_edit_allowed(false)
            || !page.current(&self.workspace)
            || self.workspace.arena.drum.manual_active()
        {
            return;
        }
        let hint = self.inherited_deck_title(page.index);
        let original = page.custom.clone().unwrap_or_default();
        self.show_drawer(Some(Drawer::Deck), window, cx);
        if self.drawer != Some(Drawer::Deck) {
            return;
        }
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(original.clone())
        });
        let subscription = cx.subscribe_in(
            &field,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if this.deck_editor.as_ref().is_none_or(|e| &e.field != input) {
                    return;
                }
                match event {
                    InputEvent::PressEnter { secondary: false } => {
                        this.save_deck_editor(window, cx)
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            },
        );
        self.deck_editor = Some(Editor {
            tint: page.color,
            page,
            field: field.clone(),
            _events: subscription,
        });
        field.update(cx, |input, cx| input.focus(window, cx));
        let owner = cx.weak_entity();
        // A popup can return focus to the workspace during dismissal.
        window.on_next_frame(move |w, cx| {
            let Some(view) = owner.upgrade() else {
                return;
            };
            if view
                .read(cx)
                .deck_editor
                .as_ref()
                .is_none_or(|e| e.field != field)
                || !w.is_window_active()
                || field.read(cx).value().as_ref() != original.as_str()
            {
                return;
            }
            field.update(cx, |field, cx| field.focus(w, cx));
            if !original.is_empty() {
                w.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
            }
        });
        cx.notify();
    }

    fn save_deck_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_window_active()
            || !self.deck_edit_allowed(true)
            || !self.show_action_allowed(false, cx)
        {
            return;
        }
        let Some(editor) = self.deck_editor.as_ref() else {
            return;
        };
        let text = editor.field.read(cx).value();
        let Ok(name) = clean_name(text.as_ref()) else {
            editor.field.update(cx, |field, cx| field.focus(w, cx));
            return;
        };
        if editor.page.update(&mut self.workspace, name, editor.tint) {
            self.show_drawer(None, w, cx);
        }
    }

    fn deck_editor_press(&mut self, button: &Press, w: &mut Window, cx: &mut Context<Self>) {
        if self.drawer != Some(Drawer::Deck) {
            return;
        }
        if *button == Press::Close {
            self.show_drawer(None, w, cx);
            return;
        }
        let Some(editor) = self.deck_editor.as_mut() else {
            return;
        };
        match button {
            Press::Tint(page, tint) if &editor.page == page => editor.tint = *tint,
            Press::Restore(page) if &editor.page == page => {
                editor.tint = None;
                editor.field.update(cx, |field, cx| {
                    field.set_value("", w, cx);
                    field.focus(w, cx);
                });
            }
            Press::Save(page, tint, name)
                if &editor.page == page
                    && editor.tint == *tint
                    && editor.field.read(cx).value().as_ref() == name.as_str() =>
            {
                self.save_deck_editor(w, cx);
            }
            _ => {}
        }
    }

    pub(in crate::gpui_app) fn render_deck_editor(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let overlay = h_flex()
            .id("deck-editor")
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(to_gpui_hsla_alpha(Color::hex(0x050708), 0.64));
        let close = self
            .keycap("deck-edit-close", self.tr(crate::msg::shared::CANCEL_ESC), false)
            .checked_press(Press::Close, cx, Self::deck_editor_press);
        let Some(edit) = self.deck_editor.as_ref() else {
            return overlay.child(close);
        };
        let page = &edit.page;
        let raw = edit.field.read(cx).value().to_string();
        let name = clean_name(&raw);
        let stale = !page.current(&self.workspace);
        let locked = !self.deck_edit_allowed(true);
        let enabled = name.is_ok() && !stale && !locked;
        let title = name
            .ok()
            .flatten()
            .map(str::to_owned)
            .unwrap_or_else(|| self.inherited_deck_title(page.index));
        let status = if stale {
            self.tr(crate::msg::desk::DECK_CHANGED_CLOSE_REOPEN_EDITOR)
        } else if locked {
            self.tr(crate::msg::desk::FINISH_CURRENT_OPERATION_BEFORE_SAVING)
        } else if name.is_err() {
            self.tr(crate::msg::desk::USE_UP_32_CHARACTERS_WITHOUT_LINE)
        } else {
            self.tr(crate::msg::desk::LEAVE_BLANK_USE_ORIGINAL_NAME)
        };
        let default = self.tr(crate::msg::shared::DEFAULT);
        let mut swatches = h_flex().items_center().w_full().gap(px(7.)).child(
            self.keycap("deck-color-default", default, edit.tint.is_none())
                .checked_press(Press::Tint(page.clone(), None), cx, Self::deck_editor_press),
        );
        for (i, (zh, en)) in SWATCHES.iter().copied().enumerate() {
            let tint = Some(i as u8);
            let name = self.t(zh, en);
            let swatch = arena_square_btn(
                format!("deck-swatch-{i}"),
                29.,
                p.arena_well(),
                if tint == edit.tint {
                    p.arena_teal_bright()
                } else {
                    p.arena_control_hover()
                },
            )
            .rounded(px(7.))
            .hover(move |el| el.border_color(to_gpui_rgb(p.arena_text())))
            .child(
                h_flex()
                    .items_center()
                    .justify_center()
                    .size(px(21.))
                    .rounded(px(5.))
                    .bg(to_gpui_rgb(Color::hex(TRACK_COLOR_PALETTE[i])))
                    .when(tint == edit.tint, |tile| {
                        tile.child(icon_svg("icons/check.svg", px(16.), Color::hex(0x111921)))
                    }),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(name).build(window, cx)
            })
            .checked_press(
                Press::Tint(page.clone(), tint),
                cx,
                Self::deck_editor_press,
            );
            swatches = swatches.child(swatch);
        }
        let save = self.keycap("deck-edit-save", self.tr(crate::msg::desk::SAVE_ENTER), true);
        let save = if enabled {
            save.checked_press(
                Press::Save(page.clone(), edit.tint, raw.clone()),
                cx,
                Self::deck_editor_press,
            )
        } else {
            save.cursor_default().opacity(0.42)
        };
        let tally = Tally::read(&self.workspace, page.index).label(self.locale == Locale::EnUs);
        let tint = tab_tint(edit.tint, self.theme);
        let card = v_flex()
            .w(px(440.))
            .max_w(px((self.window_size.0 - 32.).max(260.)))
            .p(px(20.))
            .gap(px(13.))
            .rounded(px(14.))
            .shadow_lg()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_control_hover()))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .child(icon_svg("icons/grid.svg", px(18.), p.arena_teal_bright()))
                    .child(self.heading(self.deck_page_label(page.index)))
                    .child(div().flex_1())
                    .child(self.body_text(tally)),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .h(px(48.))
                    .gap(px(10.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .bg(to_gpui_hsla_alpha(
                        tint,
                        tab_fill(page.active == page.index, false),
                    ))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(5.))
                            .h(px(23.))
                            .rounded(px(3.))
                            .bg(to_gpui_rgb(tint)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(crate::theme::ui_px(15.))
                            .child(title),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(self.body_text(self.tr(crate::msg::desk::NAME)))
                            .child(self.body_text(format!(
                                "{} / 32",
                                raw.trim_matches(' ').chars().count()
                            ))),
                    )
                    .child(Input::new(&edit.field).w_full())
                    .child(self.body_text(status).when(!enabled, |el| {
                        el.text_color(to_gpui_rgb(p.arena_amber_text()))
                    })),
            )
            .child(
                v_flex()
                    .gap(px(7.))
                    .child(self.body_text(self.tr(crate::msg::desk::TAB_COLOR)))
                    .child(swatches),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt(px(9.))
                    .items_center()
                    .gap(px(8.))
                    .child(
                        self.keycap("deck-restore", self.tr(crate::msg::shared::RESET_EDITOR), false)
                            .checked_press(
                                Press::Restore(page.clone()),
                                cx,
                                Self::deck_editor_press,
                            ),
                    )
                    .child(div().flex_1())
                    .child(close)
                    .child(save),
            );
        overlay.child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deck_editor_preserves_original_name_when_blank_and_rejects_invalid_titles() {
        assert_eq!(clean_name("   "), Ok(None));
        assert_eq!(clean_name("  情绪 01  "), Ok(Some("情绪 01")));
        assert!(clean_name(&"舞".repeat(32)).is_ok());
        for v in ["A\n", "\t", "abc\u{202e}def", &"舞".repeat(33)] {
            assert!(clean_name(v).is_err());
        }
    }
}
