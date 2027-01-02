//! Native picker -> explicit file + endpoint confirmation -> one preview.
//! The picker completion can only expose a transient title; it never starts
//! the preview. None of these values is part of a score or a preference.
use super::*;
use metronome::check::{self, Route};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Pick,
    Confirm,
    Forget,
}

pub(super) struct Pending {
    path: PathBuf,
    route: Route,
    score: u64,
    cursor: u32,
    expires: Instant,
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn allow_song_check(&self) -> bool {
        self.auto_here()
            && self.desk_active
            && !self.workspace.tally.structural_locked
            && !self.workspace.tally.on_air
            && !self.has_outputs()
            && self.capture_path.is_none()
            && !self.auto_editor.building(&self.workspace)
            && self.auto_editor.job.is_none()
            && !self.auto_live()
            && !self.auto_live_armed()
            && self.command_surface.is_none()
            && !self.pad_editor_open()
            && !self.launch.pending()
            && !self.selecting()
            && self.midi_routing() == MidiRouting::Perform
            && !self.on_air_hold.armed()
            && !self.stage_disconnected
            && self.song_isolated()
    }

    fn may_prepare_song(&self) -> bool {
        self.allow_song_check() && !self.auto_previewing() && !check::device_busy()
    }

    fn pending_valid(&self, pending: &Pending) -> bool {
        self.may_prepare_song()
            && Instant::now() < pending.expires
            && self.song_route_matches(&pending.route)
            && self.auto_editor.cursor_ms == pending.cursor
            && self.workspace.auto_show.as_ref().map(AutoShow::revision) == Some(pending.score)
    }

    pub(super) fn expire_song_choice(&mut self) {
        if self
            .auto_editor
            .song_pick
            .as_ref()
            .is_some_and(|p| !self.pending_valid(p))
        {
            self.auto_editor.touch();
        }
    }

    pub(in crate::gpui_app) fn cancel_song_check(&mut self) {
        if self.auto_editor.song_pick.is_some() {
            self.auto_editor.touch();
        }
        if self.song_check_route().is_some() {
            self.auto_stop();
        }
    }

    // Never hold up a GPUI frame waiting for a driver. If a stream is still
    // closing, a fresh output request is required after its worker departs.
    pub(in crate::gpui_app) fn wait_for_phones(&mut self) -> bool {
        let had_session = self.song_check_route().is_some();
        self.cancel_song_check();
        if had_session || check::device_busy() {
            self.flash(self.tr(m::AUTO_CHECK_CLOSING));
            return true;
        }
        false
    }

    pub(super) fn song_action(&mut self, action: Choice, cx: &mut Context<Self>) {
        let picked = self.auto_editor.song_pick.take();
        self.auto_editor.touch();
        cx.notify();
        if matches!(action, Choice::Forget) {
            return;
        }
        if !self.may_prepare_song() || !self.show_action_allowed(false, cx) {
            self.flash(self.tr(m::AUTO_CHECK_BLOCKED));
            return;
        }
        if matches!(action, Choice::Confirm) {
            let Some(p) = picked.filter(|p| self.pending_valid(p)) else {
                return;
            };
            self.start_song_check(p.path, p.route, p.cursor);
            return;
        }
        let Some(route) = self.song_route() else {
            return;
        };
        let Some(score) = self.workspace.auto_show.as_ref().map(AutoShow::revision) else {
            return;
        };
        let project = self.auto_editor.project;
        let revision = self.auto_editor.revision;
        let cursor = self.auto_editor.cursor_ms;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.tr(m::AUTO_CHECK_PICK).into()),
        });
        cx.spawn(async move |owner, cx| {
            let Some(path) = picker
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .filter(|paths| paths.len() == 1)
                .and_then(|mut paths| paths.pop())
            else {
                return;
            };
            let _ = owner.update(cx, |view, cx| {
                if view.auto_editor.project != project || view.auto_editor.revision != revision {
                    return;
                }
                let pending = Pending {
                    path,
                    route,
                    score,
                    cursor,
                    expires: Instant::now() + Duration::from_secs(20),
                };
                if !view.pending_valid(&pending) {
                    return;
                }
                if !pending.path.is_absolute()
                    || pending
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_none_or(|s| s.trim().is_empty() || s.contains(char::is_control))
                {
                    view.flash(view.tr(m::AUTO_CHECK_FILE));
                    cx.notify();
                    return;
                }
                view.auto_editor.touch();
                view.auto_editor.song_pick = Some(pending);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn song_row(&self, cx: &mut Context<Self>) -> Div {
        let meter = self.song_check_route();
        if let Some(route) = meter {
            return panel::row()
                .child(self.auto_caption(m::AUTO_CHECK_RUNNING))
                .child(self.body_text(route.caption()));
        }
        let selected = self.song_route();
        let mut row = panel::row();
        let Some(route) = selected else {
            return row.child(self.auto_key(
                "phones-route",
                self.tr(m::AUTO_CHECK_SETTINGS),
                Action::AudioSettings,
                false,
                true,
                cx,
            ));
        };
        if !self.may_prepare_song() {
            return row.child(self.body_text(self.tr(m::AUTO_CHECK_BLOCKED)));
        }
        // Do not truncate the target to just a generic interface prefix.
        row = row.child(self.body_text(route.caption()));
        if let Some(pending) = self
            .auto_editor
            .song_pick
            .as_ref()
            .filter(|p| self.pending_valid(p))
        {
            let name = pending
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            row.child(self.body_text(name).flex_1().min_w(px(96.)).truncate())
                .child(self.auto_key(
                    "phones-yes",
                    self.tr(m::AUTO_CHECK_CONFIRM),
                    Action::SongListen(Choice::Confirm),
                    true,
                    true,
                    cx,
                ))
                .child(self.auto_key(
                    "phones-no",
                    self.tr(m::AUTO_CHECK_CANCEL),
                    Action::SongListen(Choice::Forget),
                    false,
                    true,
                    cx,
                ))
        } else {
            row.child(self.auto_key(
                "phones-file",
                self.tr(m::AUTO_CHECK_PICK),
                Action::SongListen(Choice::Pick),
                false,
                true,
                cx,
            ))
        }
    }
}
