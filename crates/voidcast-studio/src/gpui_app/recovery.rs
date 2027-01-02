//! Crash recovery is independent of Open/Save As and the recent-project list.
//! Never serialize, scan directories or resolve media in the transport tick.
use super::*;
use crate::msg::projects as copy;
use crate::show_file::{edit_key, EditKey};
use show_guard::Confirmation;

mod disk;
mod panel;
mod record;
#[cfg(test)]
mod tests;

fn root() -> PathBuf {
    studio_dir()
        .join("recovery-v1")
        .join("community")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Restore(usize),
    Discard(usize),
}

#[derive(Default)]
pub(super) struct Recovery {
    active: Arc<disk::Session>,
    retired: Vec<PathBuf>,
    reverted: Option<Arc<disk::Session>>,
    verified: Option<EditKey>,
    stamp: Option<u64>,
    title: String,
    failed: bool,
    pub(super) enabled: bool,
    open: bool,
    busy: bool,
    index: disk::Index,
    page_generation: u64,
    issue: Option<crate::msg::Text>,
    confirm: Option<Confirmation<Choice>>,
}

impl Recovery {
    // Only call for explicit saves, consensual replacement or a reviewed quit.
    // Dropping the view after an unexpected shutdown must not dismiss a copy.
    pub(super) fn retire(&mut self) {
        if let Some(dir) = self.take_session().retire() {
            self.retired.push(dir);
        }
    }

    fn take_session(&mut self) -> Arc<disk::Session> {
        self.verified = None;
        self.stamp = None;
        self.failed = false;
        self.confirm = None;
        self.title.clear();
        std::mem::take(&mut self.active)
    }
}

struct Job {
    active: Arc<disk::Session>,
    title: String,
    key: EditKey,
}

impl Job {
    fn save(&self) -> Option<u64> {
        let bytes = self.key.recovery_bytes().ok()?;
        self.active.save(&root(), &self.title, &bytes).ok()
    }
}

impl VoidCastStudioView {
    pub(super) fn start_recovery(
        &mut self,
        normal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recovery.enabled = true;
        self.scan_recovery(normal, false, window, cx);
        // One outstanding snapshot at most. Slow local storage cannot enqueue
        // work every frame, race a second save or hold up an output deadline.
        cx.spawn(async move |view, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(15))
                .await;
            let Ok((mut retired, reverted, job)) = view.update(cx, |this, cx| {
                let job = this.recovery_job(cx);
                (
                    std::mem::take(&mut this.recovery.retired),
                    this.recovery.reverted.take(),
                    job,
                )
            }) else {
                break;
            };
            if retired.is_empty() && reverted.is_none() && job.is_none() {
                continue;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    // A fader can return to the saved value during a show.
                    // Even closing the marker stays off the transport thread.
                    if let Some(session) = reverted {
                        retired.extend(session.retire());
                    }
                    disk::cleanup(retired);
                    job.map(|job| (job.save(), job))
                })
                .await;
            if let Some((stamp, job)) = result {
                if view
                    .update(cx, |this, cx| {
                        if !Arc::ptr_eq(&this.recovery.active, &job.active) {
                            return;
                        }
                        if let Some(stamp) = stamp {
                            this.recovery.failed = false;
                            this.recovery.verified = Some(job.key);
                            this.recovery.stamp = Some(stamp);
                            this.recovery.title = job.title;
                        } else {
                            this.recovery_failed(cx);
                        }
                        if this.drawer == Some(Drawer::Shows) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn recovery_failed(&mut self, cx: &mut Context<Self>) {
        if !self.recovery.failed
            && !self.has_outputs()
            && self.workspace.mode == StudioMode::Authoring
        {
            self.flash(self.tr(copy::RECOVERY_WRITE_ERROR));
            cx.notify();
        }
        self.recovery.failed = true;
    }

    fn recovery_job(&mut self, cx: &mut Context<Self>) -> Option<Job> {
        if self.show_splash
            || self.workspace.arena.take_active
            || self.launch.pending()
            || self.beginner_practice
            || self.preflight.is_some()
            || self.show_guard.reviewing()
        {
            return None;
        }
        // This is the same bounded projection as the ordinary dirty check.
        // Local drafts and the audition rack are not committed show content.
        let Ok(key) = edit_key(&self.workspace) else {
            self.recovery_failed(cx);
            return None;
        };
        if self.show_guard.saved_key(&key) {
            if self.recovery.verified.is_some() || self.recovery.failed {
                self.recovery.reverted = Some(self.recovery.take_session());
            }
            return None;
        }
        let title = self
            .show_panel
            .recovery_title()
            .unwrap_or(&self.recovery.title);
        if self.recovery.verified.as_ref() == Some(&key) && title == self.recovery.title {
            self.recovery.failed = false;
            return None;
        }
        Some(Job {
            active: self.recovery.active.clone(),
            title: title.to_owned(),
            key,
        })
    }

    fn scan_recovery(
        &mut self,
        normal: bool,
        older: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recovery.busy || (older && self.recovery.index.next.is_none()) {
            return;
        }
        let pending = self.recovery.index.next.take();
        self.recovery.page_generation = self.recovery.page_generation.wrapping_add(1);
        self.recovery.busy = true;
        self.recovery.confirm = None;
        cx.notify();
        let project = self.workspace.arena.project_generation;
        let started = Instant::now();
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let (true, Some(next)) = (older, pending) {
                        disk::next_page(&root(), next)
                    } else {
                        disk::discover(&root())
                    }
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.recovery.busy = false;
                cx.notify();
                let Ok(index) = result else {
                    this.recovery.issue = Some(copy::RECOVERY_READ_ERROR);
                    return;
                };
                this.recovery.index = index;
                this.recovery.issue = None;
                if (this.recovery.index.entries.is_empty() && this.recovery.index.next.is_none())
                    || project != this.workspace.arena.project_generation
                    || this.workspace.mode != StudioMode::Authoring
                    || this.has_outputs()
                {
                    return;
                }
                this.recovery.open = true;
                if normal
                    && started.elapsed() < Duration::from_secs(4)
                    && this.drawer.is_none()
                    && !this.show_splash
                    && !this.show_panel.busy()
                    && !this.beginner_practice
                    && !this.workspace.arena.take_active
                    && !this.launch.pending()
                    && !this.show_guard.reviewing()
                    && this.preflight.is_none()
                    && edit_key(&this.workspace).is_ok_and(|key| this.show_guard.saved_key(&key))
                {
                    this.show_drawer(Some(Drawer::Shows), window, cx);
                } else if this.drawer != Some(Drawer::Shows)
                    && !this.recovery.index.entries.is_empty()
                {
                    this.flash(this.tr(copy::RECOVERY_FOUND));
                }
            });
        })
        .detach();
    }

    fn choose_recovery(
        &mut self,
        generation: u64,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.recovery.page_generation {
            return;
        }
        let (index, restore) = match choice {
            Choice::Restore(i) => (i, true),
            Choice::Discard(i) => (i, false),
        };
        if self.recovery.busy
            || !self.recovery.open
            || self.drawer != Some(Drawer::Shows)
            || !self.show_action_allowed(restore, cx)
            || (restore && (!self.can_replace_phrase_desk(cx) || self.show_panel.previewing()))
        {
            return;
        }
        let Some(entry) = self.recovery.index.entries.get(index).cloned() else {
            return;
        };
        cx.notify();
        let Ok(before) = edit_key(&self.workspace) else {
            self.recovery.issue = Some(copy::RECOVERY_CHANGED);
            return;
        };
        // Clean desk: a single deliberate click. Destructive actions require
        // fresh consent; the ordinary ten-second guard binds the exact edits.
        if (!restore || !self.show_guard.saved_key(&before))
            && !Confirmation::accept(&mut self.recovery.confirm, choice, &self.workspace)
        {
            return;
        }
        self.recovery.busy = true;
        self.recovery.issue = None;
        self.recovery.confirm = None;
        let generation = self.workspace.arena.project_generation;
        let active = self.recovery.active.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if restore {
                        disk::restore(&entry).map(Some)
                    } else {
                        disk::discard(&entry).map(|()| None)
                    }
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                cx.notify();
                this.recovery.busy = false;
                let Ok(result) = result else {
                    this.recovery.issue = Some(copy::RECOVERY_CHANGED);
                    return;
                };
                if let Some((session, show)) = result {
                    if !Arc::ptr_eq(&active, &this.recovery.active)
                        || generation != this.workspace.arena.project_generation
                        || !this.recovery.open
                        || this.drawer != Some(Drawer::Shows)
                        || this.show_panel.previewing()
                        || this.launch.pending()
                        || edit_key(&this.workspace).as_ref().ok() != Some(&before)
                    {
                        this.recovery.issue = Some(copy::RECOVERY_CHANGED);
                        return;
                    }
                    if !this.show_action_allowed(true, cx) || !this.can_replace_phrase_desk(cx) {
                        return;
                    }
                    if show.apply(&mut this.workspace, true).is_err() {
                        this.recovery.issue = Some(copy::RECOVERY_READ_ERROR);
                        return;
                    }
                    // Intentionally *not* an attached LoadedShow: Ctrl+S must
                    // ask for a new destination, even when the old file exists.
                    this.show_panel = Default::default();
                    this.show_guard.detached();
                    this.launch.clear();
                    this.reset_show_transients();
                    this.gpu.reset_media();
                    let selected = &this.recovery.index.entries[index].copies[0];
                    this.recovery.title = selected.title.clone();
                    this.recovery.stamp = Some(selected.stamp);
                    this.recovery.active = Arc::new(session);
                    this.recovery.verified = edit_key(&this.workspace).ok();
                    this.show_drawer(None, window, cx);
                    let mut status = this.tr(copy::RECOVERY_RESTORED).to_string();
                    if show.missing() != 0 {
                        status.push_str(&format!(
                            " · {} {}",
                            show.missing(),
                            this.tr(copy::OFFLINE)
                        ));
                    }
                    this.flash(status);
                }
                this.recovery.index.entries.remove(index);
                this.recovery.page_generation = this.recovery.page_generation.wrapping_add(1);
            });
        })
        .detach();
    }
}
