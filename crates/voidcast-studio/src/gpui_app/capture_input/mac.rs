//! macOS shares the audio panel without loading Windows video capture.
use super::*;

pub(super) mod audio;
mod audio_ui;

mod issue;
use issue::Issue;
