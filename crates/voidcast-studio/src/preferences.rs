//! Operator preferences are deliberately independent of the show and of the live buses.
use crate::i18n::Locale;
use crate::theme::{Accent, StudioTheme, ThemeMode};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

mod audio;
mod desk;
pub use audio::{AudioInputBackend, AudioInputSource, MAX_AUDIO_INPUTS};

// Room for 16 devices with 512-byte, JSON-escaped labels and the rest of Studio.
// A successful atomic write must always fit through the same bounded reader.
const MAX_PREFERENCES_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Studio,
    Beginner,
    Perform,
    Browse,
    Custom,
}

impl Layout {
    pub const ALL: [Self; 5] = [
        Self::Beginner,
        Self::Studio,
        Self::Perform,
        Self::Browse,
        Self::Custom,
    ];

    pub fn parse(input: &str) -> Option<Self> {
        match input {
            "beginner" => Some(Self::Beginner),
            "studio" => Some(Self::Studio),
            "perform" => Some(Self::Perform),
            "browse" => Some(Self::Browse),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    Monitors,
    Mixer,
    Clip,
    Browser,
}

impl Panel {
    pub const ALL: [Self; 4] = [Self::Monitors, Self::Mixer, Self::Clip, Self::Browser];
    pub fn min_width(self) -> f32 {
        match self {
            Self::Monitors => 200.,
            Self::Mixer => 240.,
            Self::Clip => 240.,
            Self::Browser => 260.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Regular,
    Large,
}

/// Both authoring toolbars including their border and outside padding.
pub(crate) const DESK_HEADER: f32 = 90.;

impl Density {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Regular, Self::Large];

    pub fn matrix_height(self, height: f32, strip_height: f32, on_air: bool) -> f32 {
        if on_air {
            // 72 px title, 48 px tally and the four DJ cards. Keep two distinct
            // 48 px actions even at 960×600; never shrink the pad hit regions.
            let chrome = 72. + 48. + if height >= 720. { 112. } else { 76. };
            let monitors = (height * 0.26).min(height - chrome - 300.);
            return (height - chrome - monitors).clamp(300., 514.);
        }
        // Keep one complete browser card, including the title and buttons,
        // in view at 720p. The matrix keeps its four-row touch minimum.
        let reserved = DESK_HEADER + 210. + strip_height;
        let preferred: f32 = match self {
            Self::Compact => 322.,
            Self::Regular => 406.,
            Self::Large => 494.,
        };
        preferred.min(height - reserved).max(304.)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrangement {
    pub order: [Panel; 4],
    pub visible: [bool; 4],
    pub widths: [u16; 4],
    pub density: Density,
    pub booth: bool,
}

impl Default for Arrangement {
    fn default() -> Self {
        Self {
            order: Panel::ALL,
            visible: [true; 4],
            widths: [700, 375, 375, 440],
            density: Density::Large,
            booth: true,
        }
    }
}

impl Arrangement {
    pub fn panels(self) -> impl Iterator<Item = Panel> {
        self.order
            .into_iter()
            .filter(move |panel| self.visible[*panel as usize])
    }

    pub fn toggle(&mut self, panel: Panel) -> bool {
        let i = panel as usize;
        if self.visible[i] && self.panels().count() == 1 {
            return false;
        }
        self.visible[i] = !self.visible[i];
        true
    }

    /// Split persisted weights across the current display, respecting useful minimums.
    pub fn sizes(&self, width: f32) -> Vec<(Panel, f32)> {
        let mut free = width;
        let panels: Vec<_> = self.panels().collect();
        let mut sizes = vec![0.; panels.len()];
        let mut weights: f32 = panels.iter().map(|p| self.widths[*p as usize] as f32).sum();
        loop {
            let mut clamped = false;
            for (i, &panel) in panels.iter().enumerate() {
                let weight = self.widths[panel as usize] as f32;
                if sizes[i] == 0. && free * weight / weights < panel.min_width() {
                    sizes[i] = panel.min_width();
                    free -= panel.min_width();
                    weights -= weight;
                    clamped = true;
                }
            }
            if !clamped || weights <= 0. {
                break;
            }
        }
        panels
            .into_iter()
            .zip(sizes)
            .map(|(panel, size)| {
                let value = if size > 0. {
                    size
                } else {
                    free * self.widths[panel as usize] as f32 / weights
                };
                (panel, value)
            })
            .collect()
    }

    fn valid(&self) -> bool {
        self.visible.iter().any(|v| *v)
            && self.widths.iter().all(|w| (1..=32768).contains(w))
            && Panel::ALL.iter().all(|p| self.order.contains(p))
    }
}

/// Both desktop editions share the local display preferences. Keep the
/// wire format lossless even when a build does not use this choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomoContext {
    #[default]
    Auto,
    Notes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    version: u8,
    pub layout: Layout,
    pub network: crate::network::NetworkSettings,
    /// Program output delay shared by Stage, NDI and Spout. 0 disables buffering.
    #[serde(default)]
    pub output_delay_ms: u16,
    pub program_size: [u32; 2],
    pub text_density: crate::theme::TextDensity,
    pub monitor_quality: u8,
    pub domo_rate: u8,
    /// Operator-only preferences. Neither switch grants an external model access.
    pub domo_tips: bool,
    pub domo_project_history: bool,
    pub custom: Arrangement,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_origin: Option<Layout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    laptop_widths: Option<[u16; 4]>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub split_narrow: bool,
    /// Operator display choices only; never export these to the show.
    pub hover_preview: bool,
    #[serde(default = "default_file_cards")]
    pub file_library_cards: bool,
    pub fx_library_cards: bool,
    pub hardware_meter: bool,
    pub domo_context: DomoContext,
    pub accent: Accent,
    pub light: bool,
    pub english: bool,
    /// Once the first-run introduction has been dismissed, keep it available only on request.
    #[serde(default)]
    pub beginner_dismissed: bool,
    /// Operator-local live sources, kept out of show files and exports.
    #[serde(default, deserialize_with = "audio::read_sources")]
    pub audio_inputs: Vec<AudioInputSource>,
}

fn default_file_cards() -> bool {
    true
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: 1,
            layout: Layout::Studio,
            network: crate::network::NetworkSettings::default(),
            output_delay_ms: 0,
            program_size: crate::workspace::PROGRAM_SIZES[0],
            text_density: Default::default(),
            monitor_quality: 0,
            domo_rate: 1,
            domo_tips: true,
            domo_project_history: false,
            custom: Arrangement::default(),
            custom_origin: None,
            laptop_widths: None,
            split_narrow: false,
            hover_preview: true,
            file_library_cards: true,
            fx_library_cards: false,
            hardware_meter: false,
            domo_context: DomoContext::default(),
            accent: Accent::default(),
            light: false,
            english: false,
            beginner_dismissed: false,
            audio_inputs: Vec::new(),
        }
    }
}

impl Preferences {
    pub fn arrangement(&self) -> Arrangement {
        match self.layout {
            Layout::Beginner => Arrangement {
                // One tabbed inspector instead of two competing parameter trees.
                // Leave enough width for Program and Preview side by side on a laptop.
                order: [Panel::Monitors, Panel::Mixer, Panel::Clip, Panel::Browser],
                visible: [true, false, true, true],
                widths: [836, 464, 446, 472],
                density: Density::Regular,
                booth: false,
            },
            Layout::Studio => Arrangement::default(),
            Layout::Perform => Arrangement {
                visible: [true, true, false, false],
                widths: [940, 660, 432, 416],
                density: Density::Large,
                ..Arrangement::default()
            },
            Layout::Browse => Arrangement {
                order: [Panel::Browser, Panel::Monitors, Panel::Clip, Panel::Mixer],
                visible: [true, false, true, true],
                widths: [480, 416, 480, 640],
                density: Density::Compact,
                booth: false,
            },
            Layout::Custom => self.custom,
        }
    }

    pub fn customize(&mut self, f: impl FnOnce(&mut Arrangement)) {
        let mut layout = self.arrangement();
        f(&mut layout);
        if layout.valid() {
            if self.layout != Layout::Custom {
                self.laptop_widths = None;
            }
            self.custom_origin = Some(self.desk_kind());
            self.custom = layout;
            self.layout = Layout::Custom;
        }
    }

    pub fn theme(&self) -> StudioTheme {
        let mut theme = StudioTheme::new(if self.light {
            ThemeMode::WarmLight
        } else {
            ThemeMode::DarkStudio
        });
        theme.palette.accent = self.accent;
        theme
    }

    pub fn locale(&self) -> Locale {
        if self.english {
            Locale::EnUs
        } else {
            Locale::ZhCn
        }
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(Self::load_existing(path)?.unwrap_or_default())
    }

    /// A genuinely new installation can pick a GPU-dependent default.
    /// An older file missing program_size must keep its original 768 × 432.
    pub(crate) fn load_existing(path: &Path) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let mut data = Vec::new();
        file.take((MAX_PREFERENCES_BYTES + 1) as u64)
            .read_to_end(&mut data)?;
        if data.len() > MAX_PREFERENCES_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Studio preferences too large",
            ));
        }
        let prefs: Self = serde_json::from_slice(&data)?;
        prefs.validate()?;
        Ok(Some(prefs))
    }

    fn validate(&self) -> io::Result<()> {
        if self.version != 1
            || !self.custom.valid()
            || self.custom_origin == Some(Layout::Custom)
            || self.laptop_widths.is_some_and(|w| w.iter().any(|n| !(1..=32768).contains(n)))
            || !self.network.valid()
            || !crate::workspace::valid_program_size(self.program_size)
            || crate::workspace::delay_memory(self.program_size, self.output_delay_ms)
                > crate::workspace::MAX_DELAY_BYTES
            || !matches!(self.output_delay_ms, 0 | 250 | 500 | 1_000 | 2_000 | 4_000)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unknown or damaged Studio layout",
            ));
        }
        if !audio::valid_sources(&self.audio_inputs) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid or duplicate audio input",
            ));
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        let data = serde_json::to_vec_pretty(self)?;
        if data.len() > MAX_PREFERENCES_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Studio preferences too large",
            ));
        }
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut pending = tempfile::NamedTempFile::new_in(parent)?;
        pending.write_all(&data)?;
        pending.flush()?;
        pending.as_file().sync_all()?;
        pending.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
}

/// A shortcut-launched lesson has its own local settings and libraries for
/// the whole process. "End practice" unlocks the desk, never the live profile.
pub fn studio_dir() -> PathBuf {
    static PRACTICE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let isolated = *PRACTICE.get_or_init(|| {
        std::env::args_os().skip(1).any(|a| {
            a.to_str().is_some_and(practice_argument)
        })
    });
    profile_directory(normal_directory(), isolated)
}

pub(crate) fn practice_argument(arg: &str) -> bool {
    arg == "--practice" || arg.starts_with("--practice=")
}

fn profile_directory(home: PathBuf, practice: bool) -> PathBuf {
    if practice { home.join("Practice") } else { home }
}

pub(crate) fn normal_directory() -> PathBuf {
    let dir = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = dir("VOIDCAST_STUDIO_HOME") {
        return std::path::absolute(&path).unwrap_or(path);
    }
    let base = if cfg!(windows) {
        dir("APPDATA").or_else(|| dir("USERPROFILE"))
    } else if cfg!(target_os = "macos") {
        dir("HOME").map(|p| p.join("Library/Application Support"))
    } else {
        dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|p| p.join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("VoidCast")
        .join("Studio")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shortcut_lesson_cannot_write_the_live_profile_even_with_a_custom_home() {
        let home = std::path::PathBuf::from("My shows/本机");
        assert!(super::practice_argument("--practice"));
        assert!(super::practice_argument("--practice=测试.voidshow"));
        assert!(!super::practice_argument("--beginner"));
        assert!(!super::practice_argument("--practice-help"));
        assert_eq!(super::profile_directory(home.clone(), true), home.join("Practice"));
        assert_eq!(super::profile_directory(home.clone(), false), home);
    }

    #[test]
    fn live_desk_fits_four_touch_rows_and_two_actions() {
        for height in 600..=2160 {
            let h = height as f32;
            let matrix = super::Density::Large.matrix_height(h, 76., true);
            let monitor = h - 120. - if h >= 720. { 112. } else { 76. } - matrix;
            assert!(matrix >= 49. + 4. * 49. + 52. + 2., "matrix at {height}");
            assert!(monitor >= 100., "controls at {height}");
        }
    }

    use super::*;

    #[test]
    fn custom_layout_survives_preset_switch_and_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Studio/ui.json");
        let mut p = Preferences::load(&file).unwrap();
        p.layout = Layout::Browse;
        p.customize(|a| {
            a.order.swap(0, 2);
            a.toggle(Panel::Mixer);
            a.widths[3] = 502;
        });
        p.english = true;
        p.accent = Accent::Ice;
        let original = p.arrangement();
        p.save(&file).unwrap();
        p.layout = Layout::Perform;
        p.save(&file).unwrap();
        let mut reopened = Preferences::load(&file).unwrap();
        assert_eq!(reopened, p);
        reopened.layout = Layout::Custom;
        assert_eq!(reopened.arrangement(), original);
        assert_eq!(reopened.locale(), Locale::EnUs);
        assert_eq!(reopened.theme().palette.accent, Accent::Ice);
    }

    #[test]
    fn invalid_settings_do_not_replace_the_last_readable_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui.json");
        let good = Preferences {
            output_delay_ms: 250,
            ..Preferences::default()
        };
        good.save(&path).unwrap();
        let original = fs::read(&path).unwrap();
        let mut layout = good.clone();
        layout.custom.visible.fill(false);
        let mut network = good.clone();
        network.network.workers = 0;
        let delay = Preferences {
            output_delay_ms: 1,
            ..good.clone()
        };
        let malformed = Preferences {
            program_size: [8192, 1081],
            ..good.clone()
        };
        let oversized = Preferences {
            program_size: [3840, 2160],
            output_delay_ms: 500,
            ..good.clone()
        };
        for invalid in [layout, network, delay, malformed, oversized] {
            assert_eq!(
                invalid.save(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(fs::read(&path).unwrap(), original);
        }
        assert_eq!(Preferences::load(&path).unwrap(), good);
    }

    #[test]
    fn local_program_size_distinguishes_first_run_legacy_and_saved_custom_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("studio.json");
        assert!(Preferences::load_existing(&path).unwrap().is_none());
        fs::write(&path, r#"{"version":1}"#).unwrap();
        let mut prefs = Preferences::load_existing(&path).unwrap().unwrap();
        assert_eq!(prefs.program_size, [768, 432]);
        for size in [[1080, 1920], [1365, 767], [5760, 1080], [8192, 1080]] {
            prefs.program_size = size;
            prefs.save(&path).unwrap();
            assert_eq!(Preferences::load(&path).unwrap(), prefs);
        }
        // This delay would consume more than 512 MiB on the custom canvas.
        prefs.output_delay_ms = 250;
        assert!(prefs.save(&path).is_err());
        assert_eq!(Preferences::load(&path).unwrap().output_delay_ms, 0);
    }

    #[test]
    fn both_desktops_preserve_local_preferences_across_updates() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("studio.json");
        let raw = br#"{"version":1,"domo_context":"notes","domo_project_history":true}"#;
        std::fs::write(&path, raw).unwrap();
        let mut prefs = Preferences::load(&path).unwrap();
        assert_eq!(prefs.domo_context, super::DomoContext::Notes);
        assert!(prefs.domo_project_history);
        prefs.english = true;
        prefs.save(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["domo_context"], "notes");
        assert_eq!(saved["domo_project_history"], true);
        assert_eq!(saved["english"], true);
        assert_eq!(Preferences::load(&path).unwrap(), prefs);
        let old: Preferences = serde_json::from_str(r#"{"version":1}"#).unwrap();
        assert_eq!(old.domo_context, super::DomoContext::Auto);
        assert!(!old.domo_project_history);
        assert!(serde_json::from_str::<Preferences>(r#"{"version":1,"unknown":true}"#).is_err());
    }

    #[test]
    fn program_preferences_accept_legacy_files_and_bounded_presets() {
        let legacy: Preferences =
            serde_json::from_str(r#"{"version":1,"output_delay_ms":4000}"#).unwrap();
        assert_eq!(legacy.program_size, [768, 432]);
        legacy.validate().unwrap();
        for (size, max_ms) in crate::workspace::PROGRAM_SIZES
            .into_iter()
            .zip([4000, 2000, 1000, 250])
        {
            let prefs = Preferences {
                program_size: size,
                output_delay_ms: max_ms,
                ..Preferences::default()
            };
            prefs.validate().unwrap();
            let serialized = serde_json::to_vec(&prefs).unwrap();
            assert_eq!(
                serde_json::from_slice::<Preferences>(&serialized).unwrap(),
                prefs
            );
        }
    }

    #[test]
    fn live_audio_profiles_are_local_persisted_and_strictly_bounded() {
        let source = AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            host: String::new(),
            device: "DJ Mixer Line In".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        };
        assert!(source.valid());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("studio.json");
        let mut prefs = Preferences::default();
        prefs.audio_inputs.push(source.clone());
        prefs.save(&file).unwrap();
        let reopened = Preferences::load(&file).unwrap();
        assert_eq!(reopened.audio_inputs, std::slice::from_ref(&source));

        // Old operator settings had no audio_inputs field and remain readable.
        let legacy: Preferences = serde_json::from_str(r#"{"version":1}"#).unwrap();
        assert!(legacy.audio_inputs.is_empty());
        legacy.validate().unwrap();

        let mut bad_rate = source.clone();
        bad_rate.sample_rate_hz = 44_000;
        let mut bad_buffer = source.clone();
        bad_buffer.buffer_ms = 99;
        let mut bad_endpoint = source.clone();
        bad_endpoint.device = "bad\ninput".into();
        let duplicate = Preferences { audio_inputs: vec![source.clone(), source], ..Default::default() };
        let too_many = Preferences { audio_inputs: (0..17)
            .map(|i| AudioInputSource {
                backend: AudioInputBackend::DirectShow,
                host: String::new(),
                device: format!("Device {i}"),
                sample_rate_hz: 48_000,
                buffer_ms: 100,
                buffer_frames: 0,
                channel_pair: 0,
                auto_gain: false,
                continuous: true,
            })
            .collect(), ..Default::default() };
        for invalid_source in [bad_rate, bad_buffer, bad_endpoint] {
            let bad = Preferences {
                audio_inputs: vec![invalid_source],
                ..Preferences::default()
            };
            assert_eq!(
                bad.validate().unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        for bad in [duplicate, too_many] {
            assert_eq!(
                bad.validate().unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn no_dead_end_or_truncated_layout() {
        let mut a = Arrangement::default();
        for panel in Panel::ALL.into_iter().take(3) {
            assert!(a.toggle(panel));
        }
        assert!(!a.toggle(Panel::Browser));
        assert_eq!(a.panels().count(), 1);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("studio.json");
        for bad in [r#"{"version":2}"#, "{", &" ".repeat(9000)] {
            fs::write(&file, bad).unwrap();
            assert!(Preferences::load(&file).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), bad);
        }
    }

    #[test]
    fn panels_fit_a_laptop_and_ultrawide_in_every_preset() {
        for layout in Layout::ALL {
            let mut a = Preferences {
                layout,
                ..Preferences::default()
            }
            .arrangement();
            for widths in [[1, 1500, 600, 240], a.widths] {
                a.widths = widths;
                for width in [960., 1280., 3440.] {
                    let sizes = a.sizes(width);
                    assert!(sizes.iter().all(|(panel, w)| *w >= panel.min_width()));
                    assert!((sizes.iter().map(|(_, w)| w).sum::<f32>() - width).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn beginner_layout_and_first_run_preference_are_backward_compatible() {
        let legacy: Preferences =
            serde_json::from_str(r#"{"version":1,"layout":"studio"}"#).unwrap();
        assert!(!legacy.beginner_dismissed);
        let beginner = Preferences {
            layout: Layout::Beginner,
            ..Preferences::default()
        };
        let arrangement = beginner.arrangement();
        assert_eq!(
            arrangement.order,
            [Panel::Monitors, Panel::Mixer, Panel::Clip, Panel::Browser]
        );
        assert_eq!(arrangement.visible, [true, false, true, true]);
        assert!(!arrangement.booth);
        for width in [960., 1280., 1440., 1920.] {
            let panes = arrangement.sizes(width);
            assert_eq!(panes.len(), 3);
            assert!(panes[0].0 == Panel::Monitors && panes[0].1 >= 450.);
            assert_eq!(panes[1].0, Panel::Clip);
            assert_eq!(panes[2].0, Panel::Browser);
        }
        assert_eq!(Layout::parse("beginner"), Some(Layout::Beginner));

        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("studio.json");
        let dismissed = Preferences {
            beginner_dismissed: true,
            ..beginner
        };
        dismissed.save(&file).unwrap();
        assert_eq!(Preferences::load(&file).unwrap(), dismissed);
    }
}
