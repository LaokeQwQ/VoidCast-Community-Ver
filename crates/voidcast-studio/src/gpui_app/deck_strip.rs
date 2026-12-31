//! Compact F3 monitor. A signal changes the readout, never the layout or routing.
use super::*;
use crate::real_net_sync::LiveDjDeck;

// Prefer a playing deck already in the mix. During a blend, keep the tempo
// master first and break ties by player number, not by the latest packet.
fn featured(decks: &[LiveDjDeck]) -> Option<&LiveDjDeck> {
    decks
        .iter()
        .filter(|d| d.online)
        .min_by_key(|d| (!d.playing, !d.on_air, !d.master, d.deck_number))
}

impl VoidCastStudioView {
    pub(super) fn compact_decks(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let snap = &self.net_snapshot;
        let online = snap.decks.iter().filter(|d| d.online).count();
        let count = crate::msg::deck_strip::ONLINE!(self.prefs.english, online = online);
        let mut row = h_flex()
            .w_full()
            .h(px(32.))
            .flex_shrink_0()
            .items_center()
            .overflow_hidden()
            .px(px(9.))
            .gap(px(9.))
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .bg(to_gpui_rgb(p.arena_panel()))
            .text_size(crate::theme::compact_px(12.))
            .text_color(to_gpui_rgb(p.arena_text()))
            .whitespace_nowrap()
            .child(led_dot(online > 0, p.arena_teal(), p))
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.tr(crate::msg::deck_strip::DJ_MONITOR)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(to_gpui_rgb(if online > 0 {
                        p.arena_teal_bright()
                    } else {
                        p.arena_muted()
                    }))
                    .child(count),
            )
            .child(div().w(px(1.)).h(px(15.)).bg(to_gpui_rgb(p.arena_seam())));

        if let Some(deck) = featured(&snap.decks) {
            let state = if deck.playing && deck.on_air {
                self.tr(crate::msg::deck_strip::MIX)
            } else if deck.playing {
                self.tr(crate::msg::shared::PLAYING)
            } else {
                self.tr(crate::msg::shared::IDLE)
            };
            let title = match deck.track_title.trim() {
                "" if deck.track_id != 0 => {
                    format!("{} {}", self.tr(crate::msg::shared::TRACK), deck.track_id)
                }
                "" => self.tr(crate::msg::deck_strip::WAITING_TRACK).to_owned(),
                name => name.replace(['\r', '\n', '\u{2028}', '\u{2029}'], " "),
            };
            let (tempo, _) = deck_timing(deck.playing, deck.effective_bpm, deck.beat_in_bar);
            row = row
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .child(format!("{:02}  {state}", deck.deck_number)),
                )
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(crate::theme::mono_family())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            tempo.map_or_else(|| "— BPM".to_owned(), |bpm| format!("{bpm:.1} BPM")),
                        ),
                );
        } else {
            let ports = &snap.ports;
            let listening = ports.prolink_50000.is_listening()
                || ports.prolink_50001.is_listening()
                || ports.prolink_50002.is_listening()
                || ports.stagelinq_51337.is_listening();
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(if listening {
                        self.tr(crate::msg::deck_strip::LISTENING_PLAYERS)
                    } else {
                        self.tr(crate::msg::deck_strip::NOT_LISTENING)
                    }),
            );
        }
        row.child(
            self.keycap("dj-network", self.tr(crate::msg::shared::CONNECT), false)
                .h(px(24.))
                .px(px(9.))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.context_editable() {
                        this.open_routes_at(routing::Section::Adapters, window, cx);
                    }
                })),
        )
        .child(
            self.keycap("dj-expand", self.tr(crate::msg::deck_strip::SHOW_DECKS), false)
                .h(px(24.))
                .px(px(9.))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.context_editable() {
                        this.perform_decks_expanded = true;
                        this.focus_handle.focus(window);
                        cx.notify();
                    }
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_ignores_disconnected_players_and_prefers_the_mix_over_cue() {
        let mut decks = LiveNetSyncSnapshot::offline().decks;
        decks[0].master = true;
        decks[0].playing = true;
        assert!(featured(&decks).is_none());
        decks[0].online = true;
        decks[1].online = true;
        decks[1].on_air = true;
        assert_eq!(featured(&decks).unwrap().deck_number, 1);
        decks[1].playing = true;
        assert_eq!(featured(&decks).unwrap().deck_number, 2);
        decks[0].on_air = true;
        decks.reverse();
        assert_eq!(featured(&decks).unwrap().deck_number, 1);
    }
}
