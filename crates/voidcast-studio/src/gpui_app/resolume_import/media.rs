//! F9 background work: resolve all remaining references, then optionally
//! verify or proxy the selected pages. None of these callbacks edits a show.
use super::*;
use crate::msg::resolume_import as m;
use crate::resolume::{allowed_file, is_link, plain_path, Proxy};
use std::io::Write;
use voidcast_native::media::convert::{self, Options, Profile};

type Jobs = BTreeMap<PathBuf, Vec<(usize, (u16, u16))>>;

pub(super) fn video(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mov"
            | "mp4"
            | "m4v"
            | "mkv"
            | "webm"
            | "avi"
            | "hap"
            | "dxv"
            | "mpg"
            | "mpeg"
            | "mxf"
            | "wmv"
    )
}

fn jobs_for(project: &Composition, pages: &[Selection], proxy: bool) -> Jobs {
    let mut jobs = Jobs::new();
    for &s in pages {
        let Ok(page) = project.page(s) else {
            continue;
        };
        for (slot, clip) in page.clips() {
            if let Some(path) = clip
                .source
                .path()
                .filter(|p| clip.proxy().is_none() && (!proxy || video(p)))
            {
                jobs.entry(path.to_owned())
                    .or_default()
                    .push((s.deck, slot));
            }
        }
    }
    jobs
}

fn local_folder(folder: &Path) -> Result<(), String> {
    if !folder.is_absolute()
        || folder.to_str().is_none()
        || !plain_path(folder)
        || !folder.is_dir()
        || folder.as_os_str().len() > 4000
        || user_files::protected(folder)
    {
        return Err("Select a local folder outside the app, without links".into());
    }
    Ok(())
}

fn export(folder: &Path, report: &MigrationReport) -> Result<PathBuf, String> {
    local_folder(folder)?;
    let mut out = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
    let data = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    out.write_all(&data)
        .and_then(|_| out.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = folder.join(format!("VoidCast-Migration-{stamp}.json"));
    out.persist_noclobber(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

fn transcode(input: &Path, dest: &Path, cancel: &AtomicBool) -> Result<Proxy, String> {
    local_folder(dest.parent().ok_or("Missing proxy folder")?)?;
    let options = Options {
        profile: Profile::H264,
        max_height: Some(720),
        fps: None,
        audio: false,
        trim_in_sec: None,
        trim_out_sec: None,
    };
    // Native converter verifies metadata AND a decoded frame, then publishes
    // with persist_noclobber. It never invokes the in-place conversion path.
    let meta = convert::transcode(input, dest, options, cancel, |_| {})?;
    Ok(Proxy {
        path: dest.to_owned(),
        size: (meta.width, meta.height),
    })
}

enum Product {
    Codec(String),
    Proxy(Proxy),
}

fn process(path: &Path, dest: Option<&Path>, cancel: &AtomicBool) -> Result<Product, String> {
    if !allowed_file(path)
        || !plain_path(path)
        || !path
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file() && !is_link(&meta))
    {
        return Err("Media file missing or no longer a local file".into());
    }
    match dest {
        Some(dest) => transcode(path, dest, cancel).map(Product::Proxy),
        None => check_media(path, cancel).map(Product::Codec),
    }
}

impl VoidCastStudioView {
    fn import_current(&self, serial: u64, generation: u64) -> bool {
        self.drawer == Some(Drawer::Resolume)
            && self.resolume_import.serial == serial
            && self.workspace.arena.project_generation == generation
    }

    pub(super) fn relink_resolume(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let generation = self.workspace.arena.project_generation;
        let panel = &mut self.resolume_import;
        let Some(project) = &panel.project else {
            return;
        };
        let pending = project.pending_files();
        let source = project.path.clone();
        panel.reset_confirmation();
        panel.busy = true;
        panel.error = None;
        panel.outcome = None;
        panel.report_open = false;
        let serial = panel.serial;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = Composition::find_files(&source, &folder, pending);
                    (folder, result)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.resolume_import.serial != serial {
                    return;
                }
                this.resolume_import.busy = false;
                cx.notify();
                if !this.import_current(serial, generation) {
                    return;
                }
                let reconnected = this.tr(m::RELINKED);
                let panel = &mut this.resolume_import;
                match result {
                    (folder, Ok(files)) => {
                        let Some(project) = panel.project.as_mut() else {
                            return;
                        };
                        let count = project.relink(&files);
                        panel.root = Some(folder);
                        panel.outcome = Some(format!("{reconnected} · {count}"));
                        panel.refresh_tiles();
                    }
                    (_, Err(err)) => panel.outcome = Some(err),
                }
            });
        })
        .detach();
    }

    pub(super) fn prompt_resolume_output(&mut self, report: bool, cx: &mut Context<Self>) {
        if self.resolume_import.busy || self.resolume_import.checking.is_some() {
            return;
        }
        self.resolume_import.reset_confirmation();
        let serial = self.resolume_import.serial;
        let generation = self.workspace.arena.project_generation;
        let pages = self.resolume_import.pages(&self.workspace);
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                self.tr(if report {
                    m::EXPORT_REPORT
                } else {
                    m::MAKE_PROXIES
                })
                .into(),
            ),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = view.update(cx, |this, cx| {
                if !this.import_current(serial, generation)
                    || this.resolume_import.reporting(generation) != report
                {
                    return;
                }
                if report {
                    let Some(snapshot) = this.resolume_import.report.clone() else {
                        return;
                    };
                    this.resolume_import.outcome = None;
                    cx.spawn(async move |view, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move { export(&folder, &snapshot) })
                            .await;
                        let _ = view.update(cx, |this, cx| {
                            if this.import_current(serial, generation) {
                                this.resolume_import.outcome = Some(match result {
                                    Ok(path) => path.display().to_string(),
                                    Err(err) => err,
                                });
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                } else if pages == this.resolume_import.pages(&this.workspace) {
                    this.resolume_media(Some(folder), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn resolume_media(&mut self, destination: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.resolume_import.checking.is_some()
            || self.resolume_import.busy
            || self.drawer != Some(Drawer::Resolume)
        {
            return;
        }
        let proxy = destination.is_some();
        if proxy && !self.show_action_allowed(true, cx) {
            return;
        }
        let generation = self.workspace.arena.project_generation;
        let none = self.tr(m::NO_MEDIA_JOB);
        let panel = &mut self.resolume_import;
        let Some(project) = &panel.project else {
            return;
        };
        let jobs = jobs_for(project, &panel.pages(&self.workspace), proxy);
        panel.reset_confirmation();
        if jobs.is_empty() {
            panel.outcome = Some(none.into());
            cx.notify();
            return;
        }
        let serial = panel.serial;
        let cancel = Arc::new(AtomicBool::new(false));
        panel.checking = Some(cancel.clone());
        panel.proxy_job = proxy;
        panel.checked = 0;
        panel.jobs = jobs.len();
        panel.outcome = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let folder = if let Some(dest) = destination {
                let stop = cancel.clone();
                let folder = cx
                    .background_executor()
                    .spawn(async move {
                        local_folder(&dest)?;
                        if stop.load(Ordering::Acquire) {
                            return Err("Cancelled".to_string());
                        }
                        tempfile::Builder::new()
                            .prefix("VoidCast-Proxy-")
                            .tempdir_in(dest)
                            .map(|dir| dir.keep())
                            .map_err(|e| e.to_string())
                    })
                    .await;
                match folder {
                    Ok(path) => Some(path),
                    Err(err) => {
                        let _ = view.update(cx, |this, cx| {
                            if this.import_current(serial, generation) {
                                this.resolume_import.reset_confirmation();
                                this.resolume_import.outcome = Some(err);
                                cx.notify();
                            }
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let mut failures = 0usize;
            let mut first_failure = None;
            for (i, (path, slots)) in jobs.into_iter().enumerate() {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let dest = folder
                    .as_ref()
                    .map(|root| root.join(format!("vc-{:04}.mp4", i + 1)));
                let stop = cancel.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        std::panic::catch_unwind(|| process(&path, dest.as_deref(), &stop))
                            .unwrap_or_else(|_| Err("Decoder error".into()))
                            .map_err(|err| err.chars().take(350).collect::<String>())
                    })
                    .await;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                if let Err(message) = &result {
                    failures += 1;
                    first_failure.get_or_insert(message.clone());
                }
                let active = view.update(cx, |this, cx| {
                    if !this.import_current(serial, generation) {
                        if this.resolume_import.serial == serial {
                            this.resolume_import.reset_confirmation();
                        }
                        return false;
                    }
                    let pass = this.tr(if proxy { m::PROXY_READY } else { m::VERIFIED });
                    let fail = this.tr(if proxy { m::PROXY_FAILED } else { m::FAILED });
                    let panel = &mut this.resolume_import;
                    if !panel
                        .checking
                        .as_ref()
                        .is_some_and(|token| Arc::ptr_eq(token, &cancel))
                    {
                        return false;
                    }
                    let Some(project) = &mut panel.project else {
                        return false;
                    };
                    for (index, slot) in slots {
                        let Some(clip) = project
                            .decks
                            .get_mut(index)
                            .and_then(|d| d.clips.get_mut(&slot))
                        else {
                            continue;
                        };
                        match &result {
                            Ok(Product::Codec(codec)) => clip.check = Some(Ok(codec.clone())),
                            Ok(Product::Proxy(file)) => clip.proxy = Some(Ok(file.clone())),
                            Err(err) if proxy => clip.proxy = Some(Err(err.clone())),
                            Err(err) => clip.check = Some(Err(err.clone())),
                        }
                    }
                    if proxy {
                        panel.proxy_folder = folder.clone();
                    }
                    panel.checked += 1;
                    if panel.checked == panel.jobs {
                        panel.checking = None;
                        panel.refresh_tiles();
                        panel.outcome = Some(format!(
                            "{pass} {} · {fail} {failures}  {}",
                            panel.jobs - failures,
                            first_failure.as_deref().unwrap_or_default()
                        ));
                    }
                    cx.notify();
                    true
                });
                if !matches!(active, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;
    #[test]
    fn resolume_prep_deduplicates_across_decks_and_roundtrips_fx_without_autoplay() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("asset.avc");
        let fixture = include_str!("../../resolume/fixtures/multi-deck.xml");
        fs::write(&file, fixture).unwrap();
        fs::write(dir.path().join("local.mov"), b"placeholder").unwrap();
        let project = Composition::open(&file, None).unwrap();
        let mut workspace = StudioWorkspace::new();
        // Pending inspector edits on the unrelated first deck must survive
        // the import, save and cold reload. Live playheads are not serialized.
        workspace.arena.clip_speed = 1.5;
        workspace.arena.clip_opacity = 0.75;
        let before = workspace.clip_transport((0, 0)).unwrap();
        let plan = BatchPlan::new(&project.tiles(), &workspace, 0, true);
        for proxy in [true, false] {
            let jobs = jobs_for(&project, &plan.pages, proxy);
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs.values().next().unwrap().len(), 2);
        }
        assert!(!video(Path::new("poster.png")));
        let report = plan.apply(&project, &mut workspace).unwrap();
        let path = export(dir.path(), &report).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(json["pages"][0]["slots"][0]["label"], "Beam");
        assert_eq!(json["animated_instances"], 1);
        assert_eq!(json["committed"], true);
        assert_eq!(json["source_issues"].as_array().unwrap().len(), 4);
        assert_eq!(workspace.clip_transport((0, 0)), Some(before));
        let dest = dir.path().join("New.voidshow");
        crate::show_file::save(&workspace, &dest, None).unwrap();
        let stored = crate::show_file::LoadedShow::open(&dest, None).unwrap();
        assert_eq!(stored.missing(), 2);
        let mut restored = StudioWorkspace::new();
        stored.apply(&mut restored, true).unwrap();
        assert_eq!(restored.deck_count(), workspace.deck_count());
        let kept = restored.clip_transport((0, 0)).unwrap();
        assert_eq!(kept.speed, before.speed);
        assert_eq!(kept.opacity, before.opacity);
        assert_eq!(
            restored.arena.imported_names,
            workspace.arena.imported_names
        );
        assert_eq!(
            restored.arena.imported_layers,
            workspace.arena.imported_layers
        );
        assert_eq!(restored.arena.column_names, workspace.arena.column_names);
        for layer in STAGE_LAYERS {
            for column in DECK_COLUMNS..workspace.stage_columns() {
                let old = workspace.clip_matrix.slot(layer, column).unwrap();
                let new = restored.clip_matrix.slot(layer, column).unwrap();
                assert_eq!(new.label, old.label);
                assert_eq!(new.has_media, old.has_media);
                assert_eq!(
                    new.offline_path.as_ref().map(Path::new),
                    old.offline_path.as_ref().map(Path::new)
                );
                assert_eq!(
                    new.media_path.as_ref().map(Path::new),
                    old.media_path.as_ref().map(Path::new)
                );
                assert_eq!(new.clip_effects, old.clip_effects);
                assert!(!new.active);
            }
        }
        assert_eq!(
            restored.clip_matrix.slot(0, 10).unwrap().clip_effects,
            workspace.clip_matrix.slot(0, 10).unwrap().clip_effects
        );
        assert_eq!(
            restored.clip_matrix.slot(3, 20).unwrap().clip_effects,
            workspace.clip_matrix.slot(3, 20).unwrap().clip_effects
        );
        assert!(restored
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
        assert_eq!(fs::read_to_string(file).unwrap(), fixture);
        assert!(crate::show_file::save(&workspace, &dest, None).is_err());
    }

    #[test]
    fn proxy_failure_or_cancel_does_not_replace_files_or_redirect_jobs() {
        let dir = tempdir().unwrap();
        let input = dir.path().join("a.mov");
        let dest = dir.path().join("b.mp4");
        fs::write(&input, b"not video").unwrap();
        fs::write(&dest, b"keep").unwrap();
        assert!(process(&input, Some(&dest), &AtomicBool::new(false)).is_err());
        assert!(process(
            &input,
            Some(&dir.path().join("new.mp4")),
            &AtomicBool::new(true)
        )
        .is_err());
        assert!(!dir.path().join("new.mp4").exists());
        assert_eq!(fs::read(&input).unwrap(), b"not video");
        assert_eq!(fs::read(&dest).unwrap(), b"keep");
        let mut panel = ImportPanel::default();
        let old = Arc::new(AtomicBool::new(false));
        panel.checking = Some(old.clone());
        let serial = panel.serial;
        panel.reset_confirmation();
        assert!(old.load(Ordering::Acquire));
        assert!(panel.checking.is_none());
        assert_ne!(serial, panel.serial);
    }

    #[test]
    #[ignore = "needs local generated test video and FFmpeg with libx264"]
    fn resolume_bakes_and_decodes_a_real_proxy() {
        let dir = tempdir().unwrap();
        let path = std::env::var_os("VOIDCAST_PROXY_FIXTURE")
            .map(PathBuf::from)
            .expect("Set VOIDCAST_PROXY_FIXTURE to a short local test video");
        let output = dir.path().join("demo.mp4");
        let stop = AtomicBool::new(false);
        let proxy = transcode(&path, &output, &stop).unwrap();
        assert!(proxy.size.1 > 0 && proxy.size.1 <= 720);
        assert_eq!(
            check_media(&output, &stop).unwrap().to_ascii_lowercase(),
            "h264"
        );
        assert!(transcode(&path, &output, &stop).is_err());
    }
}
