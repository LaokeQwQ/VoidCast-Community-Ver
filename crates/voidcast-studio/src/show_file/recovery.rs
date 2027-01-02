//! Autosaves have no parent show. Keep the exact show schema but use local
//! absolute paths, so moving either the source show or the recovery directory
//! cannot redirect relative media references.
use super::*;

impl EditKey {
    /// Background only: checks media locations and performs a full round trip.
    pub(crate) fn recovery_bytes(&self) -> Result<Vec<u8>, String> {
        let mut show = self.0.clone();
        for file in show.clips.iter_mut().filter_map(|clip| clip.file.as_mut()) {
            let absolute = std::path::absolute(&*file).map_err(|e| e.to_string())?;
            if !plain_path(&absolute) {
                return Err("Linked media cannot be autosaved".into());
            }
            *file = absolute
                .to_str()
                .ok_or("Expected UTF-8 path")?
                .replace('\\', "/");
        }
        show.encode()
    }
}

impl LoadedShow {
    /// Startup validation never probes the media paths or attaches a project.
    pub(crate) fn inspect_recovery(bytes: &[u8]) -> Result<(u16, usize), String> {
        let show = Show::parse(bytes)?;
        if show
            .clips
            .iter()
            .filter_map(|pad| pad.file.as_deref())
            .any(|file| !Path::new(file).is_absolute())
        {
            return Err("Unexpected relative media path".into());
        }
        Ok((show.version, show.clips.len()))
    }

    /// Use the same resolver and validation as a deliberate Open, but never
    /// attach the returned value to ShowPanel or the recent project list.
    pub(crate) fn from_recovery(dir: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        Self::inspect_recovery(&bytes)?;
        Self::from_bytes(dir.join("recovered.voidshow"), bytes, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_reuses_show_validation_and_never_ejects_a_live_show() {
        let folder = tempfile::tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        let media = folder.path().join("lost.mov");
        ws.assign_slot_media(
            3,
            15,
            media.to_string_lossy().into_owned(),
            "Opening".into(),
            "MOV".into(),
            (1920, 1080),
        )
        .unwrap();
        ws.trigger_clip_live(3, 15).unwrap();
        ws.arena.bpm = 129.;
        let bytes = edit_key(&ws).unwrap().recovery_bytes().unwrap();
        let recovered = LoadedShow::from_recovery(folder.path(), bytes).unwrap();
        assert_eq!(recovered.version(), write_version(&ws));
        assert_eq!(recovered.missing(), 1);
        assert!(folder.path().read_dir().unwrap().next().is_none());
        ws.arena.bpm = 114.;
        ws.mode = StudioMode::OnAir;
        assert!(recovered.apply(&mut ws, true).is_err());
        assert_eq!(ws.arena.bpm, 114.);
        ws.mode = StudioMode::Authoring;
        ws.arena.blackout = true;
        assert!(recovered.apply(&mut ws, false).is_err());
        let before = ws.arena.project_generation;
        recovered.apply(&mut ws, true).unwrap();
        assert_ne!(ws.arena.project_generation, before);
        assert_eq!(ws.arena.bpm, 129.);
        assert!(ws.arena.blackout);
        assert!(ws
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
        let offline = ws
            .clip_matrix
            .slot(3, 15)
            .unwrap()
            .offline_path
            .as_deref()
            .unwrap();
        assert_eq!(Path::new(offline), media);
        assert!(!ws.arena.take_active && ws.arena.take_target.is_none());
        assert!(!ws.arena.show_test_card);
        assert!(LoadedShow::inspect_recovery(br#"{"version":999}"#).is_err());
    }
}
