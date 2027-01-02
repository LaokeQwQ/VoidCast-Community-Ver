//! Studio browser: offline creation tools and live inputs never share a result list.
use super::*;
use crate::source_catalog::{
    SourceCapability, SourceDirection, SourceGroup, SourceMaturity, SOURCE_CAPABILITIES,
};

// Window capture includes externally rendered slide shows (Document).
// Do not reintroduce files, generators or unimplemented protocols via search.
fn live_input(source: SourceCapability) -> bool {
    source.direction == SourceDirection::Input
        && source.maturity != SourceMaturity::NotIntegrated
        && matches!(
            source.group,
            SourceGroup::Audio
                | SourceGroup::Network
                | SourceGroup::Capture
                | SourceGroup::Desktop
                | SourceGroup::Mobile
                | SourceGroup::Document
        )
}

fn lyric_match(query: &str) -> bool {
    "歌词视效 歌词层 叠加层 字幕 lrc lyric visual lyrics overlay subtitles".contains(query)
}

fn source_status_color(source: SourceCapability, p: StudioPalette) -> Color {
    match source.maturity {
        SourceMaturity::Available => p.arena_teal_bright(),
        SourceMaturity::Experimental => p.arena_amber(),
        SourceMaturity::NotIntegrated => p.arena_muted(),
    }
}

impl VoidCastStudioView {
    pub(super) fn browser_filter(&self) -> Div {
        self.browser_filter_for(&self.search_input)
    }

    pub(super) fn browser_filter_for(&self, input: &Entity<InputState>) -> Div {
        let p = self.theme.palette;
        h_flex()
            .w_full()
            .min_w_0()
            .h(px(28.))
            .flex_shrink_0()
            .items_center()
            .px(px(10.))
            .bg(to_gpui_rgb(p.arena_well()))
            .rounded(px(4.))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .cleanable(true)
                    .flex_1()
                    .min_w_0(),
            )
    }

    pub(super) fn render_input_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let english = self.prefs.english;
        let query = self.search_input.read(cx).value().trim().to_lowercase();
        let mut capabilities = v_flex().w_full().gap(px(3.0));
        let mut video_link = false;
        let mut audio_link = false;
        for source in SOURCE_CAPABILITIES.iter().copied() {
            if !live_input(source) || !source.matches_search(english, &query) {
                continue;
            }
            audio_link |= source.group == SourceGroup::Audio;
            video_link |= source.group != SourceGroup::Audio;
            let tone = source_status_color(source, p);
            capabilities = capabilities.child(
                v_flex()
                    .id(SharedString::from(format!(
                        "source-capability-{}",
                        source.id
                    )))
                    .w_full()
                    .px(px(7.0))
                    .py(px(5.0))
                    .gap(px(4.0))
                    .whitespace_normal()
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(6.0))
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(crate::theme::ui_px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.arena_text()))
                                    .whitespace_normal()
                                    .child(source.name(english)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(to_gpui_rgb(p.arena_well()))
                                    .text_size(crate::theme::ui_px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(tone))
                                    .child(source.status(english)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::ui_px(10.5))
                            .text_color(to_gpui_rgb(tone))
                            .child(source.backend(english)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::ui_px(10.5))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(source.detail(english)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::ui_px(10.0))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(format!(
                                "{} · {}",
                                crate::msg::get(english, crate::msg::shared::LATENCY),
                                if english {
                                    source.latency_en
                                } else {
                                    source.latency_zh
                                }
                            )),
                    ),
            );
        }

        let mut body = v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(5.0))
            .child(self.browser_filter());
        // Only navigate: the operator still picks the source, previews it
        // and confirms a take in F8. Never start I/O from a search result.
        if video_link && !self.beginner_practice && self.workspace.mode == StudioMode::Authoring {
            let name = self.tr(crate::msg::inputs::VIDEO_INPUT);
            let active = self.gpu.live_input_layer().is_some()
                || self.network_panel.ndi_input.routed_layer().is_some()
                || self.network_panel.spout.reserved_layer().is_some();
            body = body.child(
                self.keycap("source-video-settings", name, active)
                    .w_full()
                    .h(px(30.))
                    .px(px(6.))
                    .text_size(crate::theme::ui_px(11.5))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.beginner_practice {
                            this.open_routes_at(routing::Section::Video, window, cx);
                        }
                    })),
            );
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            body = body.child(self.render_live_audio_shelf(&query, cx));
        }
        body = body
            .child(
                h_flex()
                    .w_full()
                    .pt(px(6.0))
                    .flex_wrap()
                    .gap(px(5.0))
                    .items_center()
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(crate::theme::ui_px(9.5))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(crate::msg::get(english, crate::msg::inputs::LIVE_SIGNALS)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(crate::theme::ui_px(8.0))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(crate::msg::get(
                                english,
                                crate::msg::inputs::CHECK_DEVICES_F8,
                            )),
                    ),
            )
            .when(
                audio_link && cfg!(any(windows, target_os = "macos")),
                |pane| {
                    pane.child(
                        self.keycap(
                            "source-live-settings",
                            self.tr(crate::msg::inputs::F8_AUDIO_INPUTS),
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_routes_at(routing::Section::Audio, window, cx);
                        })),
                    )
                },
            )
            .child(capabilities)
            .when(!audio_link && !video_link && !query.is_empty(), |pane| {
                pane.child(
                    self.body_text(self.tr(crate::msg::inputs::NO_SIGNAL_MATCHES))
                        .p(px(7.)),
                )
            });
        // The browser dock owns vertical scrolling. A second scroll view
        // collapses the search field to its intrinsic width on small screens.
        body.into_any_element()
    }

    pub(super) fn render_browser_generators(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let english = self.prefs.english;
        if self.coach.ready(Spot::ImportLyrics) || self.lyric_editor.pending() {
            return div()
                .w_full()
                .p(px(5.))
                .child(self.render_lyric_generator(cx))
                .into_any_element();
        }
        let guide_generator = self.coach.ready(Spot::Generator);
        let query = if guide_generator {
            String::new()
        } else {
            self.generator_search.read(cx).value().trim().to_lowercase()
        };

        let include_lyrics = lyric_match(&query);
        let all_visuals = matches!(
            query.as_str(),
            "" | "画面"
                | "生成"
                | "生成器"
                | "内置"
                | "内置生成画面"
                | "built-in"
                | "generator"
                | "generators"
                | "gpu"
                | "shader"
                | "shaders"
        );
        let mut generators = v_flex().w_full().gap(px(2.0));
        let mut generator_count = 0;
        for (shader_id, (name, category, _cat_id, desc)) in s.browser_sources.iter().enumerate() {
            if !all_visuals
                && !format!("{name} {category} {desc}")
                    .to_lowercase()
                    .contains(&query)
            {
                continue;
            }
            generator_count += 1;
            generators = generators.child(
                h_flex()
                    .id(SharedString::from(format!("source-generator-{shader_id}")))
                    .when(generator_count == 1, |item| {
                        item.relative().children(self.guide_pin(Spot::Generator))
                    })
                    .w_full()
                    .min_h(px(38.0))
                    .py(px(4.))
                    .px(px(7.0))
                    .gap(px(8.0))
                    .bg(to_gpui_rgb(if shader_id % 2 == 0 {
                        p.arena_well()
                    } else {
                        p.arena_panel()
                    }))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |style| {
                        style
                            .bg(to_gpui_rgb(p.arena_control_hover()))
                            .border_color(to_gpui_rgb(p.arena_teal()))
                    })
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(*desc).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mount_source_to_slot(shader_id as u8, name);
                        cx.notify();
                    }))
                    .studio_menu(cx, {
                        let view = cx.weak_entity();
                        move |menu, _, cx| {
                            let Some(owner) = view.upgrade() else {
                                return menu;
                            };
                            Self::generator_menu(menu, &owner, shader_id as u8, name, cx)
                        }
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(crate::theme::ui_px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(p.arena_text()))
                                    .truncate()
                                    .child(*name),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::ui_px(10.0))
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .truncate()
                                    .child(*desc),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(crate::theme::mono_family())
                            .text_size(crate::theme::ui_px(10.0))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(*category),
                    ),
            );
        }

        // A guided step or a pending import must not disappear behind
        // a previous search. The normal list keeps its own query and scroll.
        if guide_generator {
            return div()
                .w_full()
                .p(px(5.))
                .child(generators)
                .into_any_element();
        }
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .p(px(5.))
            .gap(px(6.))
            .child(self.browser_filter_for(&self.generator_search))
            .when(include_lyrics, |pane| {
                pane.child(self.render_lyric_generator(cx))
            });
        if generator_count != 0 {
            body = body
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(5.))
                        .px(px(4.))
                        .items_center()
                        .flex_wrap()
                        .child(icon_svg(
                            "icons/generate.svg",
                            px(15.),
                            p.arena_teal_bright(),
                        ))
                        .child(
                            self.heading(self.tr(crate::msg::inputs::BUILT_GENERATORS))
                                .text_size(crate::theme::ui_px(11.)),
                        )
                        .child(
                            self.body_text(crate::msg::inputs::GPU_SOURCES_CLICK_LOAD!(
                                english,
                                generator_count = generator_count
                            ))
                            .text_size(crate::theme::ui_px(10.)),
                        ),
                )
                .child(generators);
        } else if !include_lyrics {
            body = body.child(
                self.body_text(self.tr(crate::msg::inputs::NO_BUILT_SOURCE_MATCHES_SEARCH))
                    .p(px(7.)),
            );
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_search_cannot_surface_creative_tools_files_or_outputs() {
        for source in SOURCE_CAPABILITIES.iter().copied() {
            if source.direction == SourceDirection::Output
                || source.maturity == SourceMaturity::NotIntegrated
                || matches!(source.id, "local-media" | "generators" | "lyrics" | "text")
            {
                assert!(!live_input(source), "{}", source.id);
            }
        }
        let ndi = SOURCE_CAPABILITIES
            .iter()
            .find(|s| s.id == "ndi-receive")
            .unwrap();
        assert_eq!(
            live_input(*ndi),
            ndi.maturity != SourceMaturity::NotIntegrated
        );
    }

    #[test]
    fn lyric_import_is_visible_by_default_and_for_both_languages() {
        for query in ["", "歌词", "字幕", "lrc", "lyric", "lyrics", "subtitles"] {
            assert!(lyric_match(query));
        }
        for query in ["ndi", "音频", "ripple"] {
            assert!(!lyric_match(query));
        }
    }
}
