//! Same controller package as F7, with preview and explicit apply in Learn.
//! No remembered paths, device selection or active pad state in the payload.
use super::*;
use crate::voidpkg::{self, Kind};
use std::io::{Read, Write};

fn extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("voidpkg"))
}

fn payload(json: &str) -> Result<String, MemoryError> {
    let (canonical, _) = midi_memory::checked_json(json)?;
    let mut router = UserMidiRouter::new();
    router
        .import_json(&canonical)
        .map_err(|_| MemoryError::Invalid)?;
    if router.bindings().is_empty() {
        return Err(MemoryError::Invalid);
    }
    Ok(canonical)
}

fn read_map(path: &Path) -> Result<(String, String), MemoryError> {
    const LIMIT: u64 = voidpkg::MAX_PACKAGE_BYTES as u64;
    let meta = std::fs::symlink_metadata(path).map_err(|_| MemoryError::Io)?;
    if !extension(path) || !meta.is_file() || meta.len() > LIMIT {
        return Err(MemoryError::Invalid);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| MemoryError::Io)?;
    if bytes.len() as u64 > LIMIT {
        return Err(MemoryError::Invalid);
    }
    let pack = voidpkg::decode(&bytes).map_err(|_| MemoryError::Invalid)?;
    if pack.kind != Kind::ControllerMap {
        return Err(MemoryError::Invalid);
    }
    let json = std::str::from_utf8(&pack.payload).map_err(|_| MemoryError::Invalid)?;
    Ok((pack.name, payload(json)?))
}

fn write_map(path: &Path, json: &str) -> Result<(), MemoryError> {
    let path = if path.extension().is_none() {
        path.with_extension("voidpkg")
    } else {
        path.to_owned()
    };
    if !extension(&path) || user_files::protected(&path) {
        return Err(MemoryError::Io);
    }
    let json = payload(json)?;
    let bytes = voidpkg::encode(Kind::ControllerMap, "VoidCast MIDI", json.as_bytes())
        .map_err(|_| MemoryError::Invalid)?;
    voidpkg::decode(&bytes).map_err(|_| MemoryError::Invalid)?;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(MemoryError::Io)?)
        .map_err(|_| MemoryError::Io)?;
    file.write_all(&bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| MemoryError::Io)?;
    file.persist_noclobber(path).map_err(|_| MemoryError::Io)?;
    Ok(())
}

#[derive(Clone, Copy)]
struct Session {
    revision: u64,
    project: u64,
    page: u16,
    width: u16,
}

impl Session {
    fn new(view: &VoidCastStudioView) -> Self {
        Self {
            revision: view.midi_banks.revision,
            project: view.workspace.arena.project_generation,
            page: view.workspace.deck_start(),
            width: view.workspace.stage_columns(),
        }
    }
    fn active(self, view: &VoidCastStudioView) -> bool {
        view.midi_banks.busy
            && view.midi_banks.revision == self.revision
            && self.project == view.workspace.arena.project_generation
            && self.page == view.workspace.deck_start()
            && self.width == view.workspace.stage_columns()
            && view.workspace.arena.browser_tab == ArenaBrowserTab::MidiMap
            && view.midi_routing() == MidiRouting::LearnOnly
            && view.drawer.is_none()
    }
}

impl VoidCastStudioView {
    // Caller has checked the revision, drained the input and cancelled Learn
    // for individual controls. Native file dialogs can outlive the entire tab.
    pub(super) fn share_controller_map(&mut self, export: bool, cx: &mut Context<Self>) {
        if export && self.midi_router.bindings().is_empty() {
            self.flash(self.tr(crate::msg::exchange::MAP_EMPTY));
            return;
        }
        self.midi_banks.busy = true;
        let session = Session::new(self);
        let current = self.midi_router.export_json();
        let save = export
            .then(|| cx.prompt_for_new_path(&self.export_folder(), Some("VoidCast-MIDI.voidpkg")));
        let load = (!export).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                directories: false,
                files: true,
                multiple: false,
                prompt: Some(self.tr(mp::MP_OPEN).into()),
            })
        });
        cx.spawn(async move |view, cx| {
            let picked = match (save, load) {
                (Some(choose), _) => match choose.await {
                    Ok(Ok(path)) => Ok(path),
                    _ => Err(()),
                },
                (_, Some(choose)) => match choose.await {
                    Ok(Ok(Some(mut files))) if files.len() == 1 => Ok(files.pop()),
                    Ok(Ok(None)) => Ok(None),
                    _ => Err(()),
                },
                _ => Err(()),
            };
            let path = view.update(cx, |v, cx| {
                if session.active(v) && current == v.midi_router.export_json() {
                    match picked {
                        Ok(Some(path)) => return Some(path),
                        Ok(None) => {}
                        Err(()) => v.flash(v.tr(mp::MP_DIALOG_FAILED)),
                    }
                }
                v.midi_banks.busy = false;
                cx.notify();
                None
            });
            let Ok(Some(path)) = path else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    if export {
                        write_map(&path, &current).map(|_| None)
                    } else {
                        read_map(&path).map(Some)
                    }
                })
                .await;
            let _ = view.update(cx, |v, cx| {
                let active = session.active(v);
                v.midi_banks.busy = false;
                cx.notify();
                if !active {
                    return;
                }
                match result {
                    Ok(Some((title, json))) => v.preview_controller_map(title, json),
                    Ok(None) => v.flash(v.tr(mp::MP_SAVED)),
                    Err(_) => v.flash(v.tr(if export {
                        mp::MP_SAVE_FAILED
                    } else {
                        mp::MP_LOAD_FAILED
                    })),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_file_round_trips_is_bounded_and_never_overwrites() {
        let temp = tempfile::tempdir().unwrap();
        let bare = temp.path().join("mapping");
        let file = bare.with_extension("voidpkg");
        let json = default_user_midi_router().export_json();
        write_map(&bare, &json).unwrap();
        let saved = std::fs::read(&file).unwrap();
        assert_eq!(read_map(&file).unwrap().1, json);
        assert!(write_map(&file, &json).is_err());
        assert_eq!(saved, std::fs::read(&file).unwrap());
        let broken = temp.path().join("partial.voidpkg");
        std::fs::write(&broken, &saved[..saved.len() - 2]).unwrap();
        assert!(read_map(&broken).is_err());
        let large = temp.path().join("large.voidpkg");
        std::fs::File::create(&large)
            .unwrap()
            .set_len(voidpkg::MAX_PACKAGE_BYTES as u64 + 1)
            .unwrap();
        assert!(read_map(&large).is_err());
        assert!(write_map(
            &temp.path().join("empty.voidpkg"),
            &UserMidiRouter::new().export_json()
        )
        .is_err());
    }
}
