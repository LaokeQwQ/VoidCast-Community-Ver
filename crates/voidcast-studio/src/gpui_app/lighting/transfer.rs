//! Portable maps are opt-in, never a startup script. The picker and disk I/O
//! never own a live router. Reopening settings cannot accept an old result.
use super::*;
use std::{
    fs,
    io::{self, ErrorKind, Read, Write},
};
use tempfile::NamedTempFile;

mod csv;

const LIMIT: u64 = 256 * 1024;

fn load(path: &Path) -> io::Result<Change> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut raw = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut raw)?;
    let mut scratch = DmxRouter::default();
    if raw.len() as u64 > LIMIT || !scratch.import_json(&raw) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Change::Import {
        json: scratch.export_json(),
        count: scratch.patches().len(),
        preferred: scratch.preferred_source(),
    })
}

fn save(mut path: PathBuf, json: &str, sheet: Option<bool>) -> io::Result<()> {
    let mut router = DmxRouter::default();
    if json.len() as u64 > LIMIT || !router.import_json(json) {
        return Err(ErrorKind::InvalidData.into());
    }
    if let Some(english) = sheet {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
        {
            path.as_mut_os_string().push(".csv");
        }
        return publish(&path, &csv::sheet(router.patches(), english));
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("voiddmx"))
        {
            path.as_mut_os_string().push(".json");
        } else {
            path.as_mut_os_string().push(".voiddmx.json");
        }
    }
    publish(&path, json)
}

fn publish(path: &Path, data: &str) -> io::Result<()> {
    if user_files::protected(path) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let mut file = NamedTempFile::new_in(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
    file.write_all(data.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

impl VoidCastStudioView {
    fn finish_dmx_io(&mut self, stamp: Stamp, cx: &mut Context<Self>) -> bool {
        self.lighting.busy = false;
        cx.notify();
        self.lighting_stamp() == stamp && self.lighting_open()
    }

    pub(super) fn import_dmx_map(&mut self, cx: &mut Context<Self>) {
        self.lighting.busy = true;
        let stamp = self.lighting_stamp();
        let choice = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: Some(self.tr(desk::DMX_IMPORT).into()),
        });
        cx.spawn(async move |view, cx| {
            let result = match choice.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    cx.background_executor()
                        .spawn(async move { load(&paths[0]).map(Some) })
                        .await
                }
                Ok(Ok(_)) => Ok(None),
                _ => Err(io::Error::from(ErrorKind::Other)),
            };
            let _ = view.update(cx, |this, cx| {
                if !this.finish_dmx_io(stamp, cx) {
                    return;
                }
                match result {
                    Ok(Some(change)) => this.preview_dmx(change),
                    Ok(None) => (),
                    Err(_) => this.lighting.notice = Some((desk::DMX_READ_ERROR, true)),
                }
            });
        })
        .detach();
    }

    pub(super) fn export_dmx_map(&mut self, csv: bool, cx: &mut Context<Self>) {
        self.lighting.busy = true;
        let stamp = self.lighting_stamp();
        let json = self.dmx.export_json();
        let sheet = csv.then_some(self.prefs.english);
        let filename = if csv {
            "VoidCast-DMX.csv"
        } else {
            "VoidCast.voiddmx.json"
        };
        let choice = cx.prompt_for_new_path(&self.export_folder(), Some(filename));
        cx.spawn(async move |view, cx| {
            let result = match choice.await {
                Ok(Ok(Some(path))) => {
                    let current = view.update(cx, |this, _| {
                        this.lighting_stamp() == stamp
                            && this.lighting_open()
                            && this.dmx.export_json() == json
                    });
                    if matches!(current, Ok(true)) {
                        cx.background_executor()
                            .spawn(async move { save(path, &json, sheet).map(Some) })
                            .await
                    } else {
                        Ok(None)
                    }
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(io::Error::from(ErrorKind::Other)),
            };
            let _ = view.update(cx, |this, cx| {
                if !this.finish_dmx_io(stamp, cx) {
                    return;
                }
                this.lighting.notice = match result {
                    Ok(Some(())) => Some((
                        if csv {
                            desk::DMX_CSV_SAVED
                        } else {
                            desk::DMX_EXPORTED
                        },
                        false,
                    )),
                    Ok(None) => None,
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                        Some((crate::msg::effects::ALREADY_EXISTS_CHOOSE_NEW_NAME, true))
                    }
                    Err(_) => Some((desk::DMX_WRITE_ERROR, true)),
                };
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_only_stage_a_review_and_exports_never_replace_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.voiddmx.json");
        let mut router = DmxRouter::default();
        assert!(router.preset(DmxPreset::Playback, 7, 151));
        let raw = router.export_json();
        save(dir.path().join("stage"), &raw, None).unwrap();
        save(dir.path().join("stage"), &raw, Some(true)).unwrap();
        let csv = dir.path().join("stage.csv");
        assert!(save(csv.clone(), &raw, Some(false)).is_err());
        assert_eq!(
            fs::read_to_string(&csv).unwrap(),
            csv::sheet(router.patches(), true)
        );
        assert!(load(&csv).is_err());
        let Change::Import { count, json, .. } = load(&path).unwrap() else {
            panic!("not an import")
        };
        assert_eq!(count, 8);
        assert_eq!(json, raw);
        assert!(save(path.clone(), &DmxRouter::default().export_json(), None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    }

    #[test]
    fn malformed_or_oversized_maps_are_not_reviewable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map.json");
        for data in [vec![0xff], b"{".to_vec(), vec![b' '; LIMIT as usize + 1]] {
            fs::write(&path, data).unwrap();
            assert!(load(&path).is_err());
        }
    }
}
