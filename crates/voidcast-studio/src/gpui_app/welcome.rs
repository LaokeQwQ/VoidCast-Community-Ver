//! First run never opens media. Discovery returns only a hint; the same
//! explicit file picker, analysis and replacement checks as F9 handle import.
use super::*;
use crate::theme::{compact_px, ui_px};
mod detect;
mod greeting;
use detect::Hint;
pub(super) use greeting::greeting;

#[derive(Default, Debug, Clone, Copy, Eq, PartialEq)]
enum Page {
    #[default]
    Closed,
    Looking,
    Ask(Hint),
    Import,
    Mode,
    Templates,
}
#[derive(Default)]
pub(super) struct Welcome {
    page: Page,
    serial: u64,
}

impl Welcome {
    pub(super) fn importing(&self) -> bool {
        self.page == Page::Import
    }
    fn start(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.page = Page::Looking;
        self.serial
    }
    fn detected(&mut self, session: u64, result: Hint) -> bool {
        if self.serial != session || self.page != Page::Looking {
            return false;
        }
        self.page = if result == Hint::None {
            Page::Mode
        } else {
            Page::Ask(result)
        };
        true
    }
}

pub(super) fn normal_launch(args: &[String]) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-splash" | "--splash" => (),
            "--lang" | "--title" => {
                if it.next().is_none() {
                    return false;
                }
            }
            _ if a.starts_with("--lang=")
                || a.starts_with("--title=")
                || a.starts_with("-psn_") =>
            {}
            _ => return false,
        }
    }
    true
}
#[derive(Clone, Copy)]
enum Choice {
    File,
    Continue,
    Practice,
    Templates,
    Simple,
    Studio,
    Skip,
}
impl VoidCastStudioView {
    pub(super) fn begin_welcome(&mut self, cx: &mut Context<Self>) {
        let session = self.welcome.start();
        self.domo.hello();
        cx.spawn(async move |view, cx| {
            let hint = cx
                .background_executor()
                .spawn(async { detect::local_hint() })
                .await;
            let _ = view.update(cx, |v, cx| {
                if v.drawer == Some(Drawer::Welcome) && v.welcome.detected(session, hint) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn reopen_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.beginner_practice
            || self.practice_blocker().is_some()
            || self.show_splash
            || self.capture_path.is_some()
        {
            self.flash(self.tr(crate::msg::practice::RETURN_EDITING_DESK_FIRST));
            cx.notify();
            return;
        }
        self.show_drawer(Some(Drawer::Welcome), window, cx);
        if self.drawer == Some(Drawer::Welcome) {
            self.begin_welcome(cx);
        }
    }
    fn end_welcome(&mut self) {
        self.welcome.page = Page::Closed;
        if !self.prefs.beginner_dismissed {
            self.prefs.beginner_dismissed = true;
            self.persist_preferences();
        }
    }
    pub(super) fn welcome_transition(
        &mut self,
        mode: Option<Drawer>,
        _cx: &mut Context<Self>,
    ) -> Option<Drawer> {
        if self.welcome.page == Page::Closed {
            return mode;
        }
        if self.welcome.importing() {
            if self.drawer == Some(Drawer::Resolume) && mode.is_none() {
                self.welcome.page = Page::Mode;
                self.domo.thanks();
                return Some(Drawer::Welcome);
            }
            if mode == Some(Drawer::Resolume) {
                return mode;
            }
        }
        if mode != Some(Drawer::Welcome) {
            self.end_welcome();
        }
        mode
    }
    fn choose_welcome(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.page == Page::Closed
            || (self.drawer != Some(Drawer::Welcome) && !self.welcome.importing())
        {
            return;
        }
        match choice {
            Choice::Skip => {
                self.end_welcome();
                self.show_drawer(None, window, cx);
            }
            Choice::Continue => {
                self.welcome.page = Page::Mode;
                if self.drawer != Some(Drawer::Welcome) {
                    self.show_drawer(Some(Drawer::Welcome), window, cx);
                }
                self.domo.hello();
            }
            Choice::File if self.drawer == Some(Drawer::Welcome) => {
                if let Some(reason) = self.practice_blocker() {
                    self.flash(reason);
                    cx.notify();
                    return;
                }
                self.welcome.page = Page::Import;
                self.show_drawer(Some(Drawer::Resolume), window, cx);
                if self.drawer == Some(Drawer::Resolume) {
                    self.prompt_resolume(false, cx);
                }
            }
            Choice::Templates if self.welcome.page == Page::Mode => {
                self.open_starter_styles(window, cx);
            }
            Choice::Simple if self.welcome.page == Page::Templates => {
                self.show_drawer(None, window, cx);
                self.layout(Layout::Beginner);
            }
            Choice::Studio if self.welcome.page == Page::Mode => {
                self.show_drawer(None, window, cx);
                self.layout(Layout::Studio);
                self.domo.thanks();
            }
            Choice::Practice if self.welcome.page == Page::Mode => {
                if self.practice_blocker().is_none() {
                    self.beginner_step = 0;
                }
                self.begin_safe_practice(window, cx);
                if self.beginner_practice && self.coach.active {
                    self.coach.course.first_mix();
                }
            }
            _ => return,
        }
        cx.notify();
    }
    pub(super) fn welcome_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.welcome.page == Page::Closed
            || (self.drawer != Some(Drawer::Welcome) && !self.welcome.importing())
        {
            return false;
        }
        if self.show_splash {
            if matches!(event.keystroke.key.as_str(), "enter" | "escape" | "space") {
                self.dismiss_splash(cx);
            }
        } else if event.keystroke.key == "escape" {
            self.choose_welcome(Choice::Skip, window, cx);
        } else if self.welcome.importing() {
            return false;
        }
        cx.stop_propagation();
        true
    }
    fn welcome_option(
        &self,
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        hint: &'static str,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let accent = p.arena_teal_bright();
        h_flex()
            .id(id)
            .gap(px(13.))
            .w_full()
            .h(px(77.))
            .px(px(17.))
            .rounded(px(12.))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_header()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .items_center()
            .cursor_pointer()
            .hover(move |b| {
                b.bg(to_gpui_rgb(p.arena_control()))
                    .border_color(to_gpui_rgb(accent))
            })
            .on_click(cx.listener(move |v, _, window, cx| v.choose_welcome(choice, window, cx)))
            .child(icon_svg(icon, px(23.), accent))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(self.heading(label).text_size(ui_px(16.)))
                    .child(
                        self.body_text(hint)
                            .text_size(ui_px(13.))
                            .line_height(px(18.)),
                    ),
            )
            .child(icon_svg(
                "icons/chevron-right.svg",
                px(17.),
                p.arena_muted(),
            ))
    }
    fn welcome_link(
        &self,
        id: &'static str,
        label: &'static str,
        step: Choice,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        h_flex()
            .id(id)
            .items_center()
            .gap(px(6.))
            .h(px(36.))
            .px(px(12.))
            .text_size(compact_px(14.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(to_gpui_rgb(p.arena_text()))
            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            .on_click(cx.listener(move |v, _, window, cx| v.choose_welcome(step, window, cx)))
            .child(label)
            .child(icon_svg(
                "icons/chevron-right.svg",
                px(16.),
                p.arena_teal_bright(),
            ))
    }
    fn welcome_shade(&self) -> gpui::Stateful<Div> {
        v_flex()
            .id("domo-first-run")
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .p(px(16.))
            .bg(to_gpui_hsla_alpha(Color::hex(0x040915), 0.78))
    }
    pub(super) fn open_starter_styles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer != Some(Drawer::Welcome) {
            self.show_drawer(Some(Drawer::Welcome), window, cx);
        }
        if self.drawer == Some(Drawer::Welcome) {
            self.welcome.serial = self.welcome.serial.wrapping_add(1);
            self.welcome.page = Page::Templates;
            cx.notify();
        }
    }

    pub(super) fn starter_styles_current(&self, session: u64) -> bool {
        self.drawer == Some(Drawer::Welcome)
            && self.welcome.page == Page::Templates && self.welcome.serial == session
    }

    pub(super) fn render_welcome(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        if self.welcome.page == Page::Templates {
            let p = self.theme.palette;
            let buttons = h_flex().w_full().items_center().flex_shrink_0()
                .child(self.welcome_link("starter-back", self.tr(crate::msg::practice::TEMPLATE_BACK), Choice::Continue, cx))
                .child(div().flex_1())
                .child(self.welcome_link("starter-simple", self.tr(crate::msg::practice::TEMPLATE_EXIT), Choice::Simple, cx))
                .child(self.welcome_link("starter-close", self.tr(crate::msg::shared::CLOSE_ESC), Choice::Skip, cx));
            return self.welcome_shade().child(v_flex()
                .id("starter-templates").overflow_y_scroll()
                .w(px(652.)).max_w_full().max_h_full()
                .gap(px(16.)).p(px(22.)).rounded(px(14.))
                .bg(to_gpui_rgb(p.arena_panel())).border_1().border_color(to_gpui_rgb(p.hairline()))
                .child(self.render_starter_styles(self.welcome.serial, cx))
                .child(buttons));
        }
        let p = self.theme.palette;
        let question = match self.welcome.page {
            Page::Ask(Hint::Installed) => self.tr(crate::msg::practice::I_FOUND_RESOLUME_BRING_COMPOSITION_OVER),
            Page::Ask(Hint::Saved) => self.tr(crate::msg::practice::I_FOUND_RESOLUME_COMPOSITIONS_IMPORT_ONE),
            Page::Ask(_) => self.tr(crate::msg::practice::USED_RESOLUME_BEFORE_IMPORT_COMPOSITION),
            Page::Looking => self.tr(crate::msg::practice::HAVE_RESOLUME_COMPOSITION_IMPORT),
            _ => self.tr(crate::msg::practice::WHERE_WOULD_YOU_LIKE_START),
        };
        let ask = matches!(self.welcome.page, Page::Looking | Page::Ask(_));
        let mut choices = v_flex().w_full().gap(px(10.)).flex_shrink_0();
        if ask {
            choices = choices
                .child(self.welcome_option(
                    "welcome-import",
                    "icons/folder.svg",
                    self.tr(crate::msg::practice::CHOOSE_COMPOSITION),
                    self.tr(crate::msg::practice::REVIEW_MEDIA_MISSING_FILES_ORIGINAL_STAYS),
                    Choice::File,
                    cx,
                ))
                .child(self.welcome_option(
                    "welcome-continue",
                    "icons/layers.svg",
                    self.tr(crate::msg::practice::USE_INCLUDED_CLIPS),
                    self.tr(crate::msg::practice::YOU_CAN_IMPORT_LATER_F9),
                    Choice::Continue,
                    cx,
                ));
        } else {
            choices = choices
                .child(self.welcome_option(
                    "welcome-start-template",
                    "icons/generate.svg",
                    self.tr(crate::msg::practice::START_TEMPLATE),
                    self.tr(crate::msg::practice::TEMPLATE_WELCOME),
                    Choice::Templates,
                    cx,
                ))
                .child(self.welcome_option(
                    "welcome-practice",
                    "icons/play.svg",
                    self.tr(crate::msg::practice::SHOW_ME_BASICS),
                    self.tr(crate::msg::practice::FOUR_LOCAL_STEPS_PLAY_PREVIEW_SWITCH),
                    Choice::Practice,
                    cx,
                ))
                .child(self.welcome_option(
                    "welcome-studio",
                    "icons/sliders.svg",
                    self.tr(crate::msg::practice::PROFESSIONAL),
                    self.tr(crate::msg::practice::STARTER_EXPERT_WELCOME),
                    Choice::Studio,
                    cx,
                ));
        }
        let mut foot = h_flex().w_full().gap(px(6.)).items_center().flex_shrink_0();
        if !ask {
            foot = foot.child(self.welcome_link(
                "welcome-manual",
                self.tr(crate::msg::shared::IMPORT_RESOLUME),
                Choice::File,
                cx,
            ));
        }
        foot = foot
            .child(div().flex_1())
            .child(self.body_text("Esc").text_size(compact_px(12.)))
            .child(self.welcome_link(
                "welcome-skip",
                self.tr(crate::msg::practice::SKIP_NOW),
                Choice::Skip,
                cx,
            ));
        let header = console::title_region(h_flex().h(px(125.)).w_full())
            .items_center()
            .gap(px(17.))
            .flex_shrink_0()
            .child(self.domo_portrait(110.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        self.heading(greeting(self.locale))
                            .text_size(ui_px(24.))
                            .line_height(px(32.)),
                    )
                    .child(
                        self.body_text(question)
                            .text_size(ui_px(16.))
                            .line_height(px(23.)),
                    ),
            );
        let card = v_flex()
            .id("welcome-card")
            .overflow_y_scroll()
            .w(px(606.))
            .max_w_full()
            .max_h_full()
            .gap(px(16.))
            .px(px(26.))
            .py(px(19.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .rounded(px(18.))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .child(header)
            .child(choices)
            .child(foot);
        self.welcome_shade().child(card)
    }

    pub(super) fn render_welcome_import(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let caption = console::title_region(h_flex().h_full().items_center().flex_1().gap(px(9.)))
            .child(self.domo_portrait(45.))
            .child(
                self.heading(self.tr(crate::msg::shared::IMPORT_RESOLUME_CONSOLE))
                    .text_size(ui_px(16.)),
            );
        let header = h_flex()
            .w_full()
            .h(px(62.))
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .px(px(18.))
            .border_b_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .child(caption)
            .child(self.welcome_link(
                "welcome-skip-import",
                self.tr(crate::msg::practice::CONTINUE_WITHOUT_IMPORTING),
                Choice::Continue,
                cx,
            ))
            .child(self.welcome_link(
                "welcome-quit",
                self.tr(crate::msg::practice::SKIP_GUIDE),
                Choice::Skip,
                cx,
            ));
        self.welcome_shade().child(
            v_flex()
                .size_full()
                .max_w(px(820.))
                .max_h(px(715.))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(to_gpui_rgb(p.arena_panel()))
                .border_1()
                .border_color(to_gpui_rgb(p.hairline()))
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scrollbar()
                        .child(self.render_resolume_import(cx)),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_work_is_never_covered() {
        assert!(normal_launch(&[]));
        assert!(normal_launch(&["--lang=en".into(), "--no-splash".into()]));
        for a in [
            "--effects",
            "--practice",
            "--midi-map",
            "--show=demo",
            "--resolume=demo",
            "--beginner",
        ] {
            assert!(!normal_launch(&[a.into()]));
        }
    }
    #[test]
    fn discovery_cannot_interrupt_a_choice_or_a_new_session() {
        let mut welcome = Welcome::default();
        let first = welcome.start();
        welcome.page = Page::Mode;
        assert!(!welcome.detected(first, Hint::Installed));
        let second = welcome.start();
        assert!(!welcome.detected(first, Hint::Previous));
        assert!(welcome.detected(second, Hint::Saved));
        assert_eq!(welcome.page, Page::Ask(Hint::Saved));
        assert!(!welcome.importing());
        let third = welcome.start();
        assert!(welcome.detected(third, Hint::None));
        assert_eq!(welcome.page, Page::Mode);
    }
}
