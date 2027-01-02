use super::*;

impl VoidCastStudioView {
    pub(super) fn pick_auto_source(&mut self, folder: bool, cx: &mut Context<Self>) {
        if folder && !self.auto_pool_safe() {
            self.auto_editor.error = Some(self.tr(m::POOL_LOCKED).into());
            return;
        }
        let token = Arc::new(());
        self.auto_editor.job = Some(Job::Picking(token.clone(), folder));
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(
                self.tr(if folder {
                    m::AUTO_PICK_FOLDER
                } else {
                    m::AUTO_PICK_SONG
                })
                .into(),
            ),
        });
        cx.spawn(async move |owner, cx| {
            let picked = picker
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut files| files.pop());
            let _ = owner.update(cx, |view, cx| {
                if !view.auto_here()
                    || !matches!(&view.auto_editor.job,
                    Some(Job::Picking(active, _)) if Arc::ptr_eq(active, &token))
                {
                    return;
                }
                view.auto_editor.abandon();
                cx.notify();
                let Some(path) = picked else {
                    return;
                };
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                if folder {
                    view.start_auto_folder(path, name);
                } else {
                    let source_id = crate::smart_assist::materials::material_id(path.to_str(), None);
                    match FileAnalysis::start(path) {
                        Ok(job) => view.auto_editor.job = Some(Job::File(job, name, source_id)),
                        Err(e) => view.auto_editor.error = Some(e.label(view.prefs.english).into()),
                    }
                }
            });
        })
        .detach();
    }

    fn finish_auto_source(
        &mut self,
        report: Result<Report, AnalysisError>,
        name: String,
        source_id: Option<u64>,
    ) {
        self.auto_editor.abandon();
        match report {
            Ok(report) => {
                self.auto_editor.fixed = None;
                self.auto_editor.song_file_id = source_id;
                self.auto_editor.audio_name = name;
                self.auto_editor.adjusted = None;
                self.auto_editor.grid_focus_ms = None;
                self.auto_editor.audio = Some(report);
            }
            Err(e) => self.auto_editor.error = Some(e.label(self.prefs.english).into()),
        }
    }

    pub(super) fn poll_auto_source(&mut self) {
        match self.auto_editor.job.as_mut() {
            Some(Job::File(job, name, source_id)) => {
                if let Some(result) = job.poll() {
                    let label = std::mem::take(name);
                    let source_id = *source_id;
                    self.finish_auto_source(result, label, source_id);
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            Some(Job::Live(live, source)) => {
                let host = &self.network_panel.audio;
                let sample = host
                    .metronome_sample()
                    .filter(|_| host.source() == Some(source));
                let Some((sample, _)) = sample else {
                    self.auto_editor.abandon();
                    self.auto_editor.error = Some(self.tr(m::AUTO_INPUT_LOST).into());
                    return;
                };
                if let Err(error) = live.push(sample) {
                    self.auto_editor.abandon();
                    self.auto_editor.error = Some(error.label(self.prefs.english).into());
                }
            }
            _ => {}
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn listen_auto_source(&mut self, cx: &mut Context<Self>) {
        let host = &self.network_panel.audio;
        if let Some(Job::Live(_, source)) = &self.auto_editor.job {
            if host.source() != Some(source) || host.metronome_sample().is_none() {
                self.auto_editor.abandon();
                self.auto_editor.error = Some(self.tr(m::AUTO_INPUT_LOST).into());
                return;
            }
            let Some(Job::Live(live, _)) = self.auto_editor.job.take() else {
                return;
            };
            let token = Arc::new(());
            self.auto_editor.job = Some(Job::Finishing(token.clone()));
            cx.spawn(async move |owner, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { (*live).finish() })
                    .await;
                let _ = owner.update(cx, |view, cx| {
                    if view.auto_here()
                        && matches!(&view.auto_editor.job,
                        Some(Job::Finishing(active)) if Arc::ptr_eq(active, &token))
                    {
                        view.finish_auto_source(result, view.tr(m::AUTO_INPUT).to_owned(), None);
                        cx.notify();
                    }
                });
            })
            .detach();
        } else if self.auto_editor.job.is_none() {
            let Some(source) = host.source().filter(|_| host.metronome_sample().is_some()) else {
                self.auto_editor.error = Some(self.tr(m::AUTO_INPUT_REQUIRED).into());
                return;
            };
            self.auto_editor.job = Some(Job::Live(Box::default(), source.clone()));
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub(super) fn listen_auto_source(&mut self, _: &mut Context<Self>) {
        self.auto_editor.error = Some(self.tr(m::AUTO_INPUT_REQUIRED).into());
    }

    pub(super) fn auto_job_label(&self) -> Option<(String, bool)> {
        let label = match self.auto_editor.job.as_ref()? {
            Job::Picking(_, folder) => self
                .tr(if *folder {
                    m::AUTO_SCAN
                } else {
                    m::AUTO_PICK_SONG
                })
                .to_owned(),
            Job::Folder(scan) => format!("{}{}", self.tr(m::AUTO_SCAN), scan.progress()),
            Job::File(job, _, _) => format!(
                "{}  {}",
                self.tr(m::AUTO_ANALYZE),
                timeline::stamp(job.duration_ms())
            ),
            #[cfg(any(windows, target_os = "macos"))]
            Job::Live(live, _) => {
                return Some((
                    format!(
                        "{}  {}",
                        self.tr(m::AUTO_LISTENING),
                        timeline::stamp(live.duration_ms())
                    ),
                    true,
                ));
            }
            #[cfg(any(windows, target_os = "macos"))]
            Job::Finishing(_) => self.tr(m::AUTO_ANALYZE).to_owned(),
        };
        Some((label, false))
    }
}
