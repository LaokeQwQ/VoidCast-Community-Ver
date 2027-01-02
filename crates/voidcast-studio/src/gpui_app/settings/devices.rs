//! Devices use the settings sheet, not a second drawer. Keep the same
//! Network controller as F8: device guards resolve against its real section.
use super::*;
use crate::gpui_app::routing::Section;

#[derive(Default)]
pub(super) struct DevicePages {
    // F6 temporarily covers the sheet. Back must not land on the old
    // non-device tab or restore a previous send confirmation.
    from_layout: Option<Section>,
    scroll: [ScrollHandle; 4],
}

impl Destination {
    pub(super) fn route(self) -> Option<Section> {
        match self {
            Self::Audio => Some(Section::Audio),
            Self::Video => Some(Section::Video),
            Self::Network => Some(Section::Adapters),
            Self::Sharing => Some(Section::Sharing),
            _ => None,
        }
    }

    fn device(section: Section) -> Self {
        match section {
            Section::Audio | Section::All => Self::Audio,
            Section::Video => Self::Video,
            Section::Adapters => Self::Network,
            Section::Sharing => Self::Sharing,
        }
    }

    pub(super) fn scroll_slot(self) -> Option<usize> {
        match self {
            Self::Audio => Some(0),
            Self::Video => Some(1),
            Self::Network => Some(2),
            Self::Sharing => Some(3),
            _ => None,
        }
    }

    pub(super) fn scope(self, v: &VoidCastStudioView) -> &'static str {
        match self {
            Self::Audio => v.tr(crate::msg::settings::MONITORING_TEMPO),
            Self::Video => v.tr(crate::msg::settings::PREVIEW_BEFORE_ROUTING),
            Self::Network if v.network_panel.draft != v.prefs.network => {
                v.tr(crate::msg::settings::PENDING_ROUTE_CHANGES)
            }
            Self::Network => v.tr(crate::msg::settings::APPLY_AFTER_EDITING),
            Self::Sharing => v.tr(crate::msg::settings::LOCAL_SHARING_FILES),
            _ => "",
        }
    }
}

fn sheet_route(
    drawer: Option<Drawer>,
    child: bool,
    section: Section,
    offline: bool,
) -> Option<Destination> {
    (child && drawer == Some(Drawer::Network))
        .then(|| Destination::device(if offline { Section::Audio } else { section }))
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn settings_visible(&self) -> bool {
        self.drawer == Some(Drawer::Preferences) || self.inline_device().is_some()
    }

    pub(super) fn inline_device(&self) -> Option<Destination> {
        sheet_route(
            self.drawer,
            self.settings_tool,
            self.network_panel.section,
            self.settings_offline(),
        )
    }

    pub(super) fn current_setting(&self) -> Destination {
        self.inline_device()
            .unwrap_or(Destination::Tab(self.settings_page))
    }

    pub(super) fn settings_scroll(&self) -> &ScrollHandle {
        if let Some(index) = self.inline_device().and_then(Destination::scroll_slot) {
            &self.settings_ui.devices.scroll[index]
        } else {
            &self.settings_ui.scroll[self.settings_page as usize]
        }
    }

    pub(in crate::gpui_app) fn cancel_settings_actions(&mut self) {
        self.cancel_lighting();
        self.output_settings.cancel();
        self.network_panel.cancel_ndi_actions();
        self.network_panel.link_arm = Default::default();
        self.button_press = Default::default();
    }

    pub(in crate::gpui_app) fn settings_layout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_visible() {
            return;
        }
        let previous = self.inline_device().and_then(Destination::route);
        self.show_drawer(Some(Drawer::Layout), window, cx);
        if self.settings_tool && self.drawer == Some(Drawer::Layout) {
            self.settings_ui.devices.from_layout = previous;
        }
    }

    pub(in crate::gpui_app) fn take_settings_return(&mut self) -> Option<Section> {
        let previous = self.settings_ui.devices.from_layout.take()?;
        (self.settings_tool
            && self.drawer == Some(Drawer::Layout)
            && (!self.settings_offline() || previous == Section::Audio))
            .then_some(previous)
    }

    pub(in crate::gpui_app) fn mark_setting_change(&mut self) {
        self.settings_ui.changed_at = Some(Instant::now());
    }

    pub(super) fn device_back(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let dest = self.current_setting();
        let title = self.settings_page.title(self.locale);
        let label = format!("{}  ·  {title}", self.tr(crate::msg::shared::BACK));
        self.keycap("settings-device-back", self.tr(crate::msg::settings::BACK), false)
            .flex_shrink_0()
            .h(px(30.))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx))
            .on_click(
                cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                    if event.click_count() == 1 && view.inline_device() == Some(dest) {
                        view.leave_tool(window, cx);
                    }
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_cards_share_the_settings_body_rail_even_with_short_windows() {
        for (width, height, body) in [
            (960., 600., 688.),
            (1024., 768., 752.),
            (1366., 768., 862.),
            (1920., 1080., 862.),
        ] {
            let geometry = Geometry::new(width, height);
            assert_eq!(geometry.body_width(width), body);
            assert!(body - 2. * 12. >= 664.);
        }
    }

    #[test]
    fn integrated_device_routes_never_take_over_standalone_f8() {
        let mut slots = Vec::new();
        for (tab, section) in [
            (Destination::Audio, Section::Audio),
            (Destination::Video, Section::Video),
            (Destination::Network, Section::Adapters),
            (Destination::Sharing, Section::Sharing),
        ] {
            let state = Some(Drawer::Network);
            assert_eq!(tab.route(), Some(section));
            assert_eq!(sheet_route(state, true, section, false), Some(tab));
            assert_eq!(sheet_route(state, false, section, false), None);
            assert_eq!(
                sheet_route(Some(Drawer::Layout), true, section, false),
                None
            );
            assert_eq!(
                sheet_route(state, true, section, true),
                Some(Destination::Audio)
            );
            slots.push(tab.scroll_slot().unwrap());
        }
        slots.sort_unstable();
        assert_eq!(slots, [0, 1, 2, 3]);
        assert_eq!(
            sheet_route(Some(Drawer::Network), false, Section::All, false),
            None
        );
        assert_eq!(Destination::Layout.route(), None);
        assert_eq!(Destination::Tab(Page::Outputs).scroll_slot(), None);
    }
}
