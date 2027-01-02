//! Apply only the two existing desk preview preferences. Never touch
//! Program size, outputs, devices, maps, network settings or show content.
use super::*;
use gpui_component::tooltip::Tooltip;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
pub(super) struct Preview {
    pub quality: u8,
    pub hover: bool,
}

const LOW: Preview = Preview {
    quality: 1,
    hover: false,
};
const BALANCED: Preview = Preview {
    quality: 0,
    hover: true,
};
const HIGH: Preview = Preview {
    quality: 2,
    hover: true,
};

impl Preview {
    pub(super) fn current(prefs: &Preferences) -> Self {
        Self {
            quality: prefs.monitor_quality,
            hover: prefs.hover_preview,
        }
    }

    fn apply(self, prefs: &mut Preferences) {
        prefs.monitor_quality = self.quality;
        prefs.hover_preview = self.hover;
    }

    pub(super) fn label(self) -> crate::msg::Text {
        match self {
            LOW => crate::msg::desk::PERF_LOW,
            BALANCED => crate::msg::desk::PERF_BALANCED,
            HIGH => crate::msg::desk::PERF_HIGH,
            _ => crate::msg::desk::PERF_CUSTOM,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Undo {
    baseline: Preview,
    applied: Preview,
}

impl Undo {
    // Several A/B choices should still restore the original custom settings.
    // A manual edit in Preferences invalidates the pending restore.
    fn after(before: Preview, after: Preview, undo: Option<Self>) -> Option<Self> {
        let baseline = undo
            .filter(|u| u.applied == before)
            .map_or(before, |u| u.baseline);
        (baseline != after).then_some(Self {
            baseline,
            applied: after,
        })
    }

    pub(super) fn valid_for(self, preview: Preview) -> bool {
        self.applied == preview
    }
}

impl VoidCastStudioView {
    fn choose_preview(
        &mut self,
        id: RunId,
        before: Preview,
        undo: Option<Undo>,
        after: Preview,
        cx: &mut Context<Self>,
    ) {
        if !self.report_click_valid(id)
            || !self.report_profiles_allowed()
            || before != Preview::current(&self.prefs)
            || self.performance_report.undo != undo
            || before == after
        {
            return;
        }

        after.apply(&mut self.prefs);
        if self.try_save_preferences() {
            self.gpu.set_monitor_quality(after.quality);
            self.performance_report.undo = Undo::after(before, after, undo);
            // Start a clean authoring sample for the selected profile.
            // The most recent On-Air report is never overwritten by a preset.
            self.performance_report.show_desk = true;
            let scope = self.report_scope();
            self.performance_report.observe(scope, Instant::now());
        } else {
            before.apply(&mut self.prefs);
        }
        cx.notify();
    }

    pub(super) fn performance_profiles(&self, id: RunId, cx: &mut Context<Self>) -> Div {
        let before = Preview::current(&self.prefs);
        let allowed = self.report_profiles_allowed();
        let undo = self
            .performance_report
            .undo
            .filter(|undo| undo.valid_for(before));
        let mut choices = h_flex().w_full().flex_wrap().items_center().gap(px(6.));
        for (key, profile, tooltip) in [
            ("preview-economy", LOW, crate::msg::desk::PERF_LOW_TIP),
            (
                "preview-balanced",
                BALANCED,
                crate::msg::desk::PERF_BALANCED_TIP,
            ),
            ("preview-high", HIGH, crate::msg::desk::PERF_HIGH_TIP),
        ] {
            let hint = self.tr(tooltip);
            let selected = before == profile;
            let button = self
                .keycap(key, self.tr(profile.label()), selected)
                .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                .when(!allowed, |button| button.opacity(0.48).cursor_default())
                .when(allowed && !selected, |button| {
                    button.on_click(cx.listener(move |v, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() <= 1 {
                            v.choose_preview(id, before, undo, profile, cx);
                        }
                    }))
                });
            choices = choices.child(button);
        }
        if let Some(saved) = undo {
            choices = choices.child(
                self.keycap(
                    "preview-restore",
                    self.tr(crate::msg::desk::PERF_RESTORE),
                    false,
                )
                .when(!allowed, |button| button.opacity(0.48).cursor_default())
                .when(allowed, |button| {
                    button.on_click(cx.listener(move |v, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() <= 1 {
                            v.choose_preview(id, before, undo, saved.baseline, cx);
                        }
                    }))
                }),
            );
        }
        let note = if self.prefs_warning.is_some() {
            crate::msg::desk::PREFERENCES_READ_ONLY
        } else if allowed {
            crate::msg::desk::PERF_PREVIEW_NOTE
        } else {
            crate::msg::desk::PERF_PREVIEW_LOCKED
        };
        v_flex()
            .gap(px(7.))
            .w_full()
            .child(self.heading(self.tr(crate::msg::desk::PERF_PREVIEW_PRESETS)))
            .child(choices)
            .child(self.body_text(self.tr(note)).whitespace_normal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_restore_the_original_custom_preview_without_editing_program() {
        let mut p = Preferences::default();
        p.program_size = [4096, 1080];
        p.output_delay_ms = 120;
        p.hover_preview = false;
        let original = Preview::current(&p);
        let saved = serde_json::to_value(&p).unwrap();
        let mut undo = None;
        for selected in [LOW, HIGH, BALANCED] {
            let before = Preview::current(&p);
            selected.apply(&mut p);
            undo = Undo::after(before, selected, undo);
            assert_eq!(Preview::current(&p), selected);
            assert_eq!(p.program_size, [4096, 1080]);
            assert_eq!(p.output_delay_ms, 120);
            assert_eq!(undo.unwrap().baseline, original);
        }
        original.apply(&mut p);
        assert_eq!(saved, serde_json::to_value(&p).unwrap());
        assert!(Undo::after(BALANCED, original, undo).is_none());
        assert!(!undo.unwrap().valid_for(HIGH));
        assert_eq!(Undo::after(HIGH, LOW, undo).unwrap().baseline, HIGH);
    }
}
