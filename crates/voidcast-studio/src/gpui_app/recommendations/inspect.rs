//! Local deck-audio controls. The most expensive operation on the UI thread
//! is collecting at most four by ten already-loaded slot references.
use super::{
    audio::{Analysis, Source},
    *,
};
use crate::smart_assist::AssetKind;

impl VoidCastStudioView {
    pub(super) fn analysis_allowed(&self) -> bool {
        self.suggestion_allowed() && !self.has_outputs() && !self.workspace.arena.show_test_card
    }

    fn audio_candidates(&self) -> impl Iterator<Item = (Pad, u64, &str)> + '_ {
        let ws = &self.workspace;
        let start = ws.deck_start();
        STAGE_LAYERS
            .into_iter()
            .flat_map(move |l| (start..start + DECK_COLUMNS).map(move |c| (l, c)))
            .filter_map(move |(l, c)| {
                let slot = ws.clip_matrix.slot(l, c)?;
                let path = slot.media_path.as_ref()?;
                if slot.offline_path.is_some()
                    || !ws.slot_role_compatible(l, c)
                    || ws.slot_kind(l, c) != Some(AssetKind::Video)
                {
                    return None;
                }
                Some(((l, c), slot.transport.media_epoch, path.as_str()))
            })
    }

    pub(super) fn measured_bpm_used(&self, (l, c): Pad) -> bool {
        let Some(slot) = self.workspace.clip_matrix.slot(l, c) else {
            return false;
        };
        let Some(name) = slot
            .media_path
            .as_deref()
            .and_then(|s| s.rsplit(['/', '\\']).next())
        else {
            return false;
        };
        self.recommendations
            .scan
            .measured((l, c), slot.transport.media_epoch)
            .is_some_and(|measurement| measurement.bpm().is_some())
            && named_bpm(&format!("{} {name}", slot.label)).is_none()
    }

    fn analysis_summary(&self, n: usize, total: usize) -> String {
        let scan = &self.recommendations.scan;
        let selected = self.workspace.arena.selected_clip.and_then(|(l, c)| {
            let slot = self.workspace.clip_matrix.slot(l, c)?;
            scan.measured((l, c), slot.transport.media_epoch)
        });
        if let Some(result) = selected {
            let description = match result {
                Analysis::Tempo(v, character) => {
                    let mood = match character {
                        Some(MoodTag::Driving) => self.tr(crate::msg::companion::DRIVING),
                        Some(MoodTag::Calm) => self.tr(crate::msg::companion::CALM),
                        _ => "",
                    };
                    return format!("{} ≈{v} BPM{mood}", self.tr(crate::msg::companion::SELECTED_AUDIO));
                }
                Analysis::Uncertain => self.tr(crate::msg::companion::TOO_SHORT_IRREGULAR),
                Analysis::Silent => self.tr(crate::msg::companion::SILENT),
                Analysis::NotLocal => self.tr(crate::msg::companion::NOT_PLAIN_LOCAL_FILE),
                Analysis::Unreadable => self.tr(crate::msg::companion::NO_AUDIO_CANNOT_DECODE),
                Analysis::Timeout => self.tr(crate::msg::companion::TIMED_OUT),
                Analysis::Unavailable => self.tr(crate::msg::companion::CHECK_FFMPEG),
            };
            return format!("{} · {description}", self.tr(crate::msg::companion::SELECTED_AUDIO));
        }
        if n == 0 {
            self.tr(crate::msg::companion::NO_TEMPO_CLICK_CLIP_NAME_DETAILS)
            .into()
        } else {
            format!(
                "{n}/{total} · {}",
                self.tr(crate::msg::companion::CLICK_CLIP_NAME_ESTIMATE)
            )
        }
    }

    pub(super) fn render_analysis(&self, cx: &mut Context<Self>) -> Option<Div> {
        let scan = &self.recommendations.scan;
        if !self.analysis_allowed() {
            return None;
        }
        let mut bar = h_flex().w_full().items_center().flex_wrap().gap(px(4.));
        let small = |id: &'static str, label: &'static str| {
            self.keycap(id, label, false)
                .h(px(20.))
                .px(px(6.))
                .text_size(px(10.))
        };
        if let Some((done, total)) = scan.progress() {
            return Some(
                bar.child(
                    small("assist-cancel", self.tr(crate::msg::companion::CANCEL_SCAN)).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.recommendations.scan.clear();
                            this.recommendations.invalidate();
                            cx.notify();
                        }),
                    ),
                )
                .child(format!("{done} / {total}")),
            );
        }
        self.audio_candidates().next()?;
        let page = self.workspace.deck_start();
        bar = bar.child(
            small("assist-scan", self.tr(crate::msg::companion::SCAN_PAGE_AUDIO)).on_click(cx.listener(
                move |this, _, _, cx| {
                    if !this.analysis_allowed() || this.workspace.deck_start() != page {
                        return;
                    }
                    let inputs = this
                        .audio_candidates()
                        .map(|(pad, epoch, path)| Source {
                            pad,
                            epoch,
                            path: path.to_owned(),
                        })
                        .collect();
                    if this.recommendations.scan.start(page, inputs) {
                        this.recommendations.invalidate();
                    } else {
                        this.flash(this.tr(crate::msg::companion::COULD_NOT_START_CHECK_PAGES_VIDEOS));
                    }
                    cx.notify();
                },
            )),
        );
        let mut found = 0;
        let mut measured = 0;
        if scan.has_results() {
            for (pad, epoch, _) in self.audio_candidates() {
                if let Some(result) = scan.measured(pad, epoch) {
                    found += 1;
                    measured += usize::from(result.bpm().is_some());
                }
            }
        }
        let note = if found == 0 {
            self.tr(crate::msg::companion::LOCAL_FIRST_12_S_NOT_SAVED)
            .to_owned()
        } else {
            bar = bar.child(
                small("assist-forget", self.tr(crate::msg::companion::FORGET)).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.recommendations.scan.clear();
                        this.recommendations.invalidate();
                        cx.notify();
                    },
                )),
            );
            self.analysis_summary(measured, found)
        };
        Some(
            bar.child(
                div()
                    .text_color(to_gpui_rgb(self.theme.palette.arena_muted()))
                    .child(note),
            ),
        )
    }
}
