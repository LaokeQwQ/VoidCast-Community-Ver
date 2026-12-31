//! Explicit preparation only: no persistence or implicit background file reads.
use super::*;
use crate::playback::still_bank::{Notice, Status};

fn labels(status: Status, current: usize, en: bool) -> (String, Option<String>) {
    let pick = |zh: &str, english: &str| {
        if en {
            english.to_owned()
        } else {
            zh.to_owned()
        }
    };
    if status.loading {
        return (
            crate::msg::with(crate::msg::still_bank::WARMING_PICTURES, pick),
            Some(crate::msg::with(crate::msg::still_bank::CANCEL_CLEAR, pick)),
        );
    }
    if status.pictures == 0 {
        return (crate::msg::with(crate::msg::still_bank::WARM_PAGE_IMAGES, pick), None);
    }
    let amount = status.bytes.div_ceil(1024 * 1024);
    let name = if current == status.page {
        crate::msg::with(crate::msg::still_bank::REFRESH_PAGE_IMAGES, pick)
    } else {
        crate::msg::with(crate::msg::still_bank::WARM_PAGE_INSTEAD, pick)
    };
    let deck = if status.page == 0 { "A" } else { "B" };
    let release = crate::msg::still_bank::CLEAR_IMAGES_MIB!(en, status.pictures, amount = amount, deck = deck);
    (name, Some(release))
}

impl VoidCastStudioView {
    pub(super) fn offer_page_posters(&self) -> bool {
        if !self.can_prepare_stills() || self.gpu.reading_posters() {
            return false;
        }
        let start = self.workspace.deck_start();
        (start..start + DECK_COLUMNS).any(|column| STAGE_LAYERS.iter().any(|&layer| {
            self.workspace.clip_matrix.slot(layer, column).is_some_and(|s| s.media_path.is_some())
                && !self.gpu.custom_thumbs.contains_key(&(layer, column))
                && self.workspace.slot_role_compatible(layer, column)
        }))
    }

    pub(super) fn page_posters(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window);
        if cancel {
            self.gpu.cancel_posters();
            self.flash(self.tr(crate::msg::still_bank::THUMBNAIL_GENERATION_STOPPED));
        } else if !self.can_prepare_stills() {
            self.flash(self.tr(crate::msg::still_bank::RETURN_EDITING_STOP_EXTERNAL_OUTPUTS));
        } else {
            let start = self.workspace.deck_start();
            let mut count = 0;
            for column in start..start + crate::workspace::DECK_COLUMNS {
                for layer in crate::workspace::STAGE_LAYERS {
                    let key = (layer, column);
                    if !self.gpu.custom_thumbs.contains_key(&key) && self.gpu.queue_poster(&self.workspace, key) {
                        count += 1;
                    }
                }
            }
            if count == 0 {
                self.flash(self.tr(crate::msg::still_bank::NO_MISSING_FILE_THUMBNAILS_PAGE));
            } else {
                self.flash(format!("{} {count}", self.tr(crate::msg::still_bank::MAKING_THUMBNAILS)));
            }
        }
        cx.notify();
    }

    pub(super) fn warm_stills_menu(&self) -> (String, Option<String>) {
        labels(
            self.gpu.still_status(),
            self.workspace.arena.active_deck,
            self.prefs.english,
        )
    }

    fn can_prepare_stills(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && !self.has_outputs()
            && self.preflight.is_none()
            && !self.emergency_cut_latched
            && !self.workspace.arena.show_midi_map
            && !self.workspace.arena.take_active
            && self.workspace.arena.audition.draft.is_none()
            && !self.show_splash
            && !self.show_panel.busy()
            && !self.show_guard.reviewing()
            && self.drawer.is_none()
    }

    pub(super) fn warm_current_stills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window);
        let note = if !self.can_prepare_stills() {
            self.tr(crate::msg::still_bank::FINISH_EDITS_UNLOCK_STOP_EXTERNAL_OUTPUTS)
        } else {
            match self.gpu.warm_stills(&self.workspace) {
                Ok(_) => self.tr(crate::msg::still_bank::WARMING_STILLS_UP_8_IMAGES_64),
                Err("empty") => self.tr(crate::msg::still_bank::NO_ELIGIBLE_STILLS_HERE_VIDEO_ANIMATION),
                Err("busy") => self.tr(crate::msg::still_bank::IMAGE_WORKER_STILL_BUSY_TRY_AGAIN),
                Err(_) => self.tr(crate::msg::still_bank::IMAGE_WARM_UP_UNAVAILABLE_NORMAL_PLAYBACK),
            }
        };
        self.flash(note);
        cx.notify();
    }
    pub(super) fn release_warm_stills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window);
        if self.can_prepare_stills() {
            self.gpu.release_warm_stills();
            self.flash(self.tr(crate::msg::still_bank::WARM_UP_CLEARED_PREVIEW_PROGRAM_UNCHANGED));
        } else {
            self.flash(self.tr(crate::msg::still_bank::STOP_EXTERNAL_OUTPUTS_RETURN_STUDIO_CLEAR));
        }
        cx.notify();
    }

    /// A worker may have sent its result before the next render consumes it.
    /// Drop that receiver now; never evict an already published snapshot.
    pub(super) fn cancel_pending_warm_stills(&mut self) {
        if self.gpu.still_status().loading {
            self.gpu.release_warm_stills();
        }
        // A queued success message must not displace a safety notice.
        let _ = self.gpu.still_notice();
    }

    pub(super) fn poll_warm_stills(&mut self) {
        // A completed snapshot stays usable on stage. Preparing a new one
        // must not start competing with live output or preflight for IO.
        if self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.has_outputs()
            || self.emergency_cut_latched
        {
            self.cancel_pending_warm_stills();
            return;
        }
        let Some(result) = self.gpu.still_notice() else {
            return;
        };
        match result {
            Notice::Done { loaded: 0, .. } | Notice::Failed => self.flash(self.tr(crate::msg::still_bank::NO_STILLS_WARMED_CHECK_PATH_FORMAT)),
            Notice::Done { loaded, requested } => {
                let note = crate::msg::still_bank::WARMED_APPLIES_NEXT_TAP_PREVIEW_PROGRAM!(self.prefs.english, loaded = loaded, requested = requested);
                self.flash(note);
            }
            Notice::Resized => self.flash(self.tr(crate::msg::still_bank::PROGRAM_SIZE_CHANGED_WARM_UP_CLEARED)),
            Notice::Cancelled => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_discloses_snapshot_scope_and_never_suggests_an_empty_bank_is_ready() {
        assert_eq!(
            labels(Status::default(), 0, false),
            ("预热本页静图".into(), None)
        );
        let mut s = Status {
            pictures: 3,
            bytes: 24 * 1024 * 1024,
            page: 0,
            loading: false,
        };
        let (warm, clear) = labels(s, 1, true);
        assert_eq!(warm, "Warm this page instead");
        assert_eq!(clear.as_deref(), Some("Clear A · 3 images / 24 MiB"));
        assert_eq!(labels(s, 0, false).0, "刷新本页静图");
        s.loading = true;
        assert_eq!(labels(s, 1, false).1.as_deref(), Some("取消并清空预热"));
    }
}
