//! An otherwise unique filename hit can still be wrong: several distinct
//! originals may all point to it. Defer only newly inferred links, never
//! direct files or previously confirmed links. No extra filesystem I/O.
use super::{HashMap, Path, Source};

#[derive(Default)]
pub(crate) struct Claims(HashMap<String, Option<String>>);

fn key(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        value.to_lowercase()
    } else {
        value
    }
}

impl Claims {
    pub(crate) fn observe(&mut self, raw: &str, source: &Source) {
        let Some(path) = source.path() else { return };
        // Preserve source case: the files may have originated on a
        // case-sensitive volume even when this machine is Windows.
        let original = raw.replace('\\', "/");
        self.0
            .entry(key(path))
            .and_modify(|owner| {
                if owner.as_ref() != Some(&original) {
                    *owner = None;
                }
            })
            .or_insert(Some(original));
    }

    pub(crate) fn defer(&self, source: &mut Source) {
        if let Source::Relinked(path) = source {
            if matches!(self.0.get(&key(path)), Some(None)) {
                *source = Source::Shared(std::mem::take(path));
            }
        }
    }
}

impl Source {
    pub(crate) fn pending(&self) -> bool {
        matches!(self, Self::Missing | Self::Ambiguous | Self::Shared(_))
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn accept_shared(&mut self, expected: &Path) -> bool {
        let Self::Shared(path) = self else {
            return false;
        };
        if path.as_path() != expected {
            return false;
        }
        *self = Self::Relinked(std::mem::take(path));
        true
    }
}
