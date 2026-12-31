//! Operator-local audio sources. Persisting a device never starts it or puts it in a show.
use super::Preferences;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::{io, path::Path};

pub const MAX_AUDIO_INPUTS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioInputBackend {
    #[cfg_attr(not(any(windows, target_os = "macos")), default)]
    DirectShow,
    #[cfg(windows)]
    #[default]
    Microphone,
    SystemOutput,
    AppOutput,
    Asio,
    Jack,
    #[cfg(target_os = "macos")]
    #[default]
    CoreAudio,
}

impl AudioInputBackend {
    pub const fn host(self) -> &'static str {
        match self {
            Self::DirectShow => "",
            #[cfg(windows)]
            Self::Microphone => "WASAPI",
            Self::SystemOutput => "System",
            Self::AppOutput => "App",
            Self::Asio => "ASIO",
            Self::Jack => "JACK",
            #[cfg(target_os = "macos")]
            Self::CoreAudio => "CoreAudio",
        }
    }

    pub const fn label(self, english: bool) -> &'static str {
        match self {
            Self::DirectShow => "DirectShow",
            #[cfg(windows)]
            Self::Microphone => crate::msg::get(english, crate::msg::shared::MICROPHONE),
            Self::SystemOutput => crate::msg::get(english, crate::msg::shared::SYSTEM_AUDIO),
            Self::AppOutput => crate::msg::get(english, crate::msg::shared::APP_AUDIO),
            Self::Asio | Self::Jack => self.host(),
            #[cfg(target_os = "macos")]
            Self::CoreAudio => crate::msg::get(english, crate::msg::shared::MICROPHONE),
        }
    }

    /// Native endpoints route by an opaque stable ID. Their host field is
    /// a display name only and must never be used to pick a different route.
    pub const fn uses_display_name(self) -> bool {
        match self {
            Self::SystemOutput | Self::AppOutput => true,
            #[cfg(windows)]
            Self::Microphone => true,
            #[cfg(target_os = "macos")]
            Self::CoreAudio => true,
            _ => false,
        }
    }

    /// Keep validation identical at discovery, persistence, and stream startup.
    pub fn valid_audio_name(name: &str) -> bool {
        !(name.is_empty()
            || name.len() > 512
            || name.trim() != name
            || name.chars().any(|c| {
                c.is_control()
                    || matches!(
                        c,
                        '\u{fffd}' | '\u{061c}' | '\u{200e}' | '\u{200f}'
                            | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    )
            }))
    }

    pub fn valid_device(self, name: &str) -> bool {
        if !Self::valid_audio_name(name) {
            return false;
        }
        match self {
            #[cfg(windows)]
            Self::Microphone => true,
            #[cfg(target_os = "macos")]
            Self::SystemOutput => name == "macos:system",
            #[cfg(not(target_os = "macos"))]
            Self::SystemOutput => true,
            #[cfg(target_os = "macos")]
            Self::AppOutput => name.strip_prefix("macos:app:").is_some_and(Self::valid_audio_name),
            #[cfg(not(target_os = "macos"))]
            Self::AppOutput => name.strip_prefix("app:").is_some_and(|id| {
                id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            }),
            // DirectShow parses separators in audio=<device> even without a shell.
            Self::DirectShow => !name.contains([':', '=', '"']),
            Self::Asio => true,
            #[cfg(target_os = "macos")]
            Self::CoreAudio => true,
            Self::Jack => name
                .split_once(':')
                .is_some_and(|(client, port)| !client.trim().is_empty() && !port.trim().is_empty()),
        }
    }
}

fn gain_disabled(enabled: &bool) -> bool {
    !*enabled
}

const fn continuous_by_default() -> bool {
    true
}

fn no_legacy_buffer(ms: &u16) -> bool {
    *ms == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioInputSource {
    pub backend: AudioInputBackend,
    #[serde(default)]
    pub host: String,
    pub device: String,
    /// Zero follows the input. DirectShow only resamples the analysis stream.
    #[serde(default)]
    pub sample_rate_hz: u32,
    /// Old profiles store a duration. Keep it until the operator explicitly
    /// edits the format: a WASAPI endpoint's clock isn't known at load time.
    #[serde(default, skip_serializing_if = "no_legacy_buffer")]
    pub buffer_ms: u16,
    /// Samples per channel (one sample frame), never interleaved sample count.
    /// Zero without a legacy duration follows the device.
    #[serde(default, alias = "buffer_samples")]
    pub buffer_frames: u32,
    /// Zero-based ASIO pair. Pair 0 is the first two inputs or the mono input.
    #[serde(default)]
    pub channel_pair: u16,
    /// Keep an explicitly enabled source open between uses. Not an auto-start flag.
    #[serde(default = "continuous_by_default")]
    pub continuous: bool,
    /// Per-endpoint trim for local visual analysis only. Absent in legacy profiles.
    #[serde(default, skip_serializing_if = "gain_disabled")]
    pub auto_gain: bool,
}

impl AudioInputSource {
    pub const fn valid_rate(rate: u32) -> bool {
        matches!(rate, 44_100 | 48_000 | 96_000)
    }

    pub const fn valid_buffer_ms(ms: u16) -> bool {
        matches!(ms, 10 | 20 | 50 | 100 | 250 | 500)
    }

    pub const fn valid_buffer_frames(frames: u32) -> bool {
        matches!(frames, 0 | 64 | 128 | 256 | 512 | 1024 | 2048)
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn buffer_samples(&self, rate_hz: u32) -> u32 {
        if self.backend == AudioInputBackend::Asio || self.buffer_ms == 0 {
            return self.buffer_frames;
        }
        if self.backend == AudioInputBackend::Jack {
            return 0;
        }
        ((u64::from(self.buffer_ms) * u64::from(rate_hz) + 500) / 1000) as u32
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn set_buffer_samples(&mut self, samples: u32) {
        self.buffer_ms = 0;
        self.buffer_frames = samples;
    }

    /// A legacy duration was displayed at the previous clock. Freeze the
    /// displayed count exactly once, not the duration at the new rate.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn set_input_rate(&mut self, hz: u32) {
        if hz != self.sample_rate_hz && self.sample_rate_hz != 0 && self.buffer_ms != 0 {
            self.set_buffer_samples(self.buffer_samples(self.sample_rate_hz));
        }
        self.sample_rate_hz = hz;
    }

    /// Do not expose hardware identifiers or application route keys.
    pub fn display_name(&self) -> &str {
        if self.backend.uses_display_name() && !self.device.is_empty() {
            return &self.host;
        }
        &self.device
    }

    fn valid_host(&self) -> bool {
        if self.backend.uses_display_name() {
            return AudioInputBackend::valid_audio_name(&self.host);
        }
        self.host == self.backend.host()
    }

    fn valid_clock(&self) -> bool {
        if self.sample_rate_hz != 0 {
            return Self::valid_rate(self.sample_rate_hz);
        }
        // Zero is a native clock, not a way to repair a damaged legacy
        // profile. The old duration-based format always stored an explicit
        // rate. ASIO and JACK never used the legacy duration.
        match self.backend {
            AudioInputBackend::Asio | AudioInputBackend::Jack => true,
            // DirectShow needs the buffer duration *before* opening the
            // stream, and only reports its native clock *after* opening.
            AudioInputBackend::DirectShow => self.buffer_ms == 0 && self.buffer_frames == 0,
            // Other clients can resolve samples at the negotiated clock.
            _ => self.buffer_ms == 0,
        }
    }

    pub fn valid(&self) -> bool {
        self.valid_host()
            && self.backend.valid_device(&self.device)
            && self.valid_clock()
            && (self.buffer_ms == 0 || Self::valid_buffer_ms(self.buffer_ms))
            && match self.backend {
                AudioInputBackend::Asio => {
                    self.channel_pair <= 15 && Self::valid_buffer_frames(self.buffer_frames)
                }
                AudioInputBackend::Jack => self.channel_pair == 0 && self.buffer_frames == 0,
                #[cfg(target_os = "macos")]
                AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput => {
                    self.channel_pair == 0 && self.buffer_frames == 0
                }
                _ => {
                    self.channel_pair == 0
                        && (self.buffer_frames == 0
                            || (self.buffer_ms == 0 && (64..=48_000).contains(&self.buffer_frames)))
                }
            }
    }

    pub fn same_endpoint(&self, other: &Self) -> bool {
        if self.backend.uses_display_name() {
            return self.backend == other.backend && self.device == other.device;
        }
        self.backend == other.backend
            && self.host == other.host
            && self.channel_pair == other.channel_pair
            && (self.device == other.device
                || (self.backend == AudioInputBackend::DirectShow
                    && self.device.to_lowercase() == other.device.to_lowercase()))
    }
}

pub(super) fn valid_sources(inputs: &[AudioInputSource]) -> bool {
    inputs.len() <= MAX_AUDIO_INPUTS
        && inputs.iter().enumerate().all(|(i, source)| {
            source.valid() && !inputs[..i].iter().any(|prior| source.same_endpoint(prior))
        })
}

/// Isolate a damaged device record from the operator's layout and output routes.
/// Decode each JSON object directly so duplicate fields still fail for that entry.
/// Unknown or malformed settings outside the shelf remain errors.
pub(super) fn read_sources<'de, D>(de: D) -> Result<Vec<AudioInputSource>, D::Error>
where
    D: Deserializer<'de>,
{
    let shelf = Box::<RawValue>::deserialize(de)?;
    let entries = serde_json::from_str::<Vec<&RawValue>>(shelf.get()).unwrap_or_default();
    let mut inputs = Vec::new();
    for raw in entries {
        let Ok(source) = serde_json::from_str::<AudioInputSource>(raw.get()) else {
            continue;
        };
        if raw.get().starts_with('{')
            && source.valid()
            && !inputs.iter().any(|prior| source.same_endpoint(prior))
        {
            inputs.push(source);
            if inputs.len() == MAX_AUDIO_INPUTS {
                break;
            }
        }
    }
    Ok(inputs)
}

impl Preferences {
    /// Insert or update in place. Commit the in-memory shelf only after atomic save.
    pub fn save_audio_source(&mut self, path: &Path, source: AudioInputSource) -> io::Result<()> {
        let mut next = self.clone();
        if let Some(slot) = next
            .audio_inputs
            .iter_mut()
            .find(|s| s.same_endpoint(&source))
        {
            *slot = source;
        } else if next.audio_inputs.len() < MAX_AUDIO_INPUTS {
            next.audio_inputs.push(source);
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Audio source shelf full",
            ));
        }
        next.save(path)?;
        *self = next;
        Ok(())
    }

    pub fn remove_audio_source(
        &mut self,
        path: &Path,
        source: &AudioInputSource,
    ) -> io::Result<()> {
        let Some(index) = self
            .audio_inputs
            .iter()
            .position(|s| s.same_endpoint(source))
        else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Unknown audio source",
            ));
        };
        let mut next = self.clone();
        next.audio_inputs.remove(index);
        next.save(path)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::AudioInputBackend::{Asio, DirectShow, Jack};
    use super::*;
    use crate::preferences::{Layout, MAX_PREFERENCES_BYTES};
    use std::fs;

    fn profile(backend: AudioInputBackend, device: &str) -> AudioInputSource {
        AudioInputSource {
            backend,
            host: backend.host().into(),
            device: device.into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        }
    }

    #[test]
    fn input_samples_keep_legacy_durations_until_an_explicit_edit() {
        let legacy =
            r#"{"backend":"direct_show","device":"Mixer","sample_rate_hz":44100,"buffer_ms":10}"#;
        let mut input: AudioInputSource = serde_json::from_str(legacy).unwrap();
        assert!(input.valid());
        assert_eq!(input.buffer_samples(44_100), 441);
        assert_eq!(input.buffer_samples(48_000), 480);
        input.set_input_rate(96_000);
        assert_eq!(input.buffer_samples(96_000), 441);
        input.set_input_rate(0);
        assert_eq!(input.buffer_samples(48_000), 441);
        let saved = serde_json::to_string(&input).unwrap();
        assert!(!saved.contains("buffer_ms"));
        assert_eq!(
            serde_json::from_str::<AudioInputSource>(&saved).unwrap(),
            input
        );
        input.buffer_ms = 10;
        assert!(!input.valid(), "two buffer units must not compete");
        input.set_buffer_samples(48_001);
        assert!(!input.valid());
        input.set_buffer_samples(0);
        assert!(input.valid());
        assert_eq!(input.buffer_samples(48_000), 0);
    }

    #[test]
    fn input_samples_default_to_native_and_preserve_asio_profiles() {
        let mut input: AudioInputSource =
            serde_json::from_str(r#"{"backend":"asio","host":"ASIO","device":"Deck"}"#).unwrap();
        assert!(input.valid());
        assert_eq!((input.sample_rate_hz, input.buffer_samples(48_000)), (0, 0));
        input.buffer_ms = 100;
        input.buffer_frames = 256;
        assert!(input.valid());
        assert_eq!(input.buffer_samples(96_000), 256);
        input.set_input_rate(44_100);
        assert_eq!(input.buffer_samples(44_100), 256);
        input.set_buffer_samples(480);
        assert!(!input.valid());
    }

    #[test]
    fn native_clock_does_not_rescue_malformed_legacy_buffers_or_shadow_valid_profiles() {
        let prefs: Preferences = serde_json::from_str(
            r#"{"audio_inputs":[
            {"backend":"direct_show","device":"Deck","sample_rate_hz":0,"buffer_ms":50},
            {"backend":"direct_show","device":"Deck","sample_rate_hz":0,"buffer_frames":512},
            {"backend":"direct_show","device":"Deck","sample_rate_hz":44100,"buffer_ms":50},
            {"backend":"direct_show","device":"Mixer"},
            {"backend":"direct_show","device":"Booth","sample_rate_hz":48000,"buffer_samples":512}
        ]}"#,
        )
        .unwrap();
        let inputs = &prefs.audio_inputs;
        assert_eq!(inputs.len(), 3);
        assert_eq!(inputs[0].sample_rate_hz, 44_100);
        assert_eq!(inputs[0].buffer_samples(44_100), 2205);
        assert_eq!(inputs[1].sample_rate_hz, 0);
        assert_eq!(inputs[1].buffer_samples(48_000), 0);
        assert_eq!(inputs[2].buffer_frames, 512);
        let saved = serde_json::to_string(&prefs).unwrap();
        let restored: Preferences = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.audio_inputs, *inputs);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn native_microphone_can_use_manual_samples_at_its_own_clock() {
        let mut input = profile(AudioInputBackend::default(), "mic");
        input.host = "Mixer".into();
        input.sample_rate_hz = 0;
        input.set_buffer_samples(256);
        assert!(input.valid());
        assert_eq!(input.buffer_samples(44_100), 256);
        assert_eq!(input.buffer_samples(96_000), 256);
    }

    #[test]
    fn auto_gain_is_opt_in_and_not_part_of_the_endpoint_identity() {
        let off = profile(DirectShow, "Desk");
        let legacy = serde_json::to_string(&off).unwrap();
        assert!(!legacy.contains("auto_gain"));
        let mut on = serde_json::from_str::<AudioInputSource>(&legacy).unwrap();
        assert!(!on.auto_gain);
        on.auto_gain = true;
        let enabled = serde_json::to_string(&on).unwrap();
        let restored: AudioInputSource = serde_json::from_str(&enabled).unwrap();
        assert_eq!(restored, on);
        assert_ne!(restored, off);
        assert!(restored.same_endpoint(&off));
        assert!(!valid_sources(&[off, restored]));
        assert!(serde_json::from_str::<AudioInputSource>(&enabled.replace("\"auto_gain\":true", "\"auto_gain\":42")).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn core_audio_uses_the_uid_after_a_rename_and_rejects_invalid_names() {
        let mut input = profile(AudioInputBackend::CoreAudio, "");
        assert!(input.display_name().is_empty());
        assert!(!input.valid());
        input.device = "USB:input=1".into();
        input.host = "Booth".into();
        assert_eq!(input.display_name(), "Booth");
        assert!(input.valid());
        let mut renamed = input.clone();
        renamed.host = "Mixer".into();
        assert!(input.same_endpoint(&renamed));
        assert!(!valid_sources(&[input.clone(), renamed.clone()]));
        renamed.device = "USB:input=2".into();
        renamed.host = input.host.clone();
        assert!(!input.same_endpoint(&renamed));
        for bad in ["", " Mic", "Mic\n1", "UID\u{202e}", &"x".repeat(513)] {
            let mut broken = input.clone();
            broken.host = bad.into();
            assert!(!broken.valid());
            let mut broken = input.clone();
            broken.device = bad.into();
            assert!(!broken.valid());
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("studio.json");
        let mut prefs = Preferences::default();
        prefs.save_audio_source(&file, input.clone()).unwrap();
        input.host = "New name".into();
        input.sample_rate_hz = 96_000;
        input.buffer_ms = 20;
        input.continuous = false;
        prefs.save_audio_source(&file, input.clone()).unwrap();
        assert_eq!(Preferences::load(&file).unwrap().audio_inputs, [input]);
    }

    #[test]
    fn app_audio_uses_a_stable_key_and_never_an_arbitrary_process_or_empty_name() {
        let device = if cfg!(target_os = "macos") {
            "macos:app:com.voidcast.test".to_owned()
        } else {
            format!("app:{}", "b7".repeat(32))
        };
        let mut a = profile(AudioInputBackend::AppOutput, &device);
        a.host = "Player".into();
        assert!(a.valid());
        assert_eq!(a.display_name(), "Player");
        let mut b = a.clone();
        b.host = "Player New".into();
        assert!(a.same_endpoint(&b));
        assert!(!valid_sources(&[a.clone(), b.clone()]));
        b.host.clear();
        assert!(!b.valid());
        for bad in ["234", "app:12", "macos:app:", "macos:system", "Speaker"] {
            a.device = bad.to_owned();
            assert!(!a.valid());
        }
    }

    #[test]
    fn backend_names_hosts_and_buffer_units_cannot_cross_over() {
        for (backend, name) in [
            (DirectShow, "麦克风"),
            (Asio, "Mix: A=B"),
            (Jack, "Mixer:out:L"),
        ] {
            let mut source = profile(backend, name);
            assert!(source.valid());
            for host in ["", "ASIO", "JACK", "WASAPI"] {
                source.host = host.into();
                assert_eq!(source.valid(), host == backend.host());
            }
            source.host = backend.host().into();
            for bad in [
                "",
                " Mic",
                "Mic\n1",
                "Foo\u{202e}Bar",
                "USB\u{fffd}",
                &"x".repeat(513),
            ] {
                assert!(!backend.valid_device(bad));
            }
            for frames in [64, 128, 256, 512, 1024, 2048] {
                source.buffer_frames = frames;
                assert_eq!(source.valid(), backend == Asio);
            }
            source.buffer_frames = 480;
            assert!(!source.valid());
            source.buffer_frames = 0;
            source.channel_pair = 15;
            assert_eq!(source.valid(), backend == Asio);
            source.channel_pair = 16;
            assert!(!source.valid());
        }
        for bad in ["Mic:in", "Mic=1", "Mic\"A"] {
            assert!(!DirectShow.valid_device(bad));
        }
        for bad in ["Mic", ":in", "Mic:", "Mix:  "] {
            assert!(!Jack.valid_device(bad));
        }
    }

    #[test]
    fn damaged_or_duplicate_entries_do_not_reset_the_layout_or_allow_bad_routes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("studio.json");
        fs::write(&path, r#"{
            "layout":"perform", "network":{"workers":7}, "audio_inputs":[
                {"backend":"direct_show","device":"Mixer","sample_rate_hz":48000,"buffer_ms":100},
                {"backend":"direct_show","device":"MIXER","sample_rate_hz":96000,"buffer_ms":20},
                {"backend":"jack","host":"ASIO","device":"dj:out","sample_rate_hz":48000,"buffer_ms":100},
                {"backend":"direct_show","device":"A","device":"B","sample_rate_hz":48000,"buffer_ms":100},
                {"backend":"direct_show","device":"C","extra":1,"sample_rate_hz":48000,"buffer_ms":100},
                null, "?", {"backend":"future"},
                {"backend":"asio","host":"ASIO","device":"Desk","sample_rate_hz":48000,"buffer_ms":100}
            ]}"#).unwrap();
        let restored = Preferences::load(&path).unwrap();
        assert_eq!(restored.layout, Layout::Perform);
        assert_eq!(restored.network.workers, 7);
        assert_eq!(
            restored.audio_inputs,
            [profile(DirectShow, "Mixer"), profile(Asio, "Desk")]
        );
        fs::write(&path, r#"{"english":true,"audio_inputs":"broken"}"#).unwrap();
        let prefs = Preferences::load(&path).unwrap();
        assert!(prefs.english && prefs.audio_inputs.is_empty());
        for bad in [
            r#"{"audio_inputs":null,"network":{"workers":0}}"#,
            r#"{"audio_inputs":[],"network":{"unknown":true}}"#,
            r#"{"audio_inputs":[],"audio_inputs":[]}"#,
            r#"{"audio_inputs":true,"extra":1}"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert!(Preferences::load(&path).is_err());
        }
    }

    #[test]
    fn full_shelf_with_escaped_names_reopens_and_can_still_update() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("studio.json");
        let mut prefs = Preferences::default();
        for n in 0..MAX_AUDIO_INPUTS {
            let name = format!("{n:02}{}", "\\".repeat(510));
            prefs.audio_inputs.push(profile(DirectShow, &name));
        }
        prefs.save(&path).unwrap();
        assert!(fs::metadata(&path).unwrap().len() > 8192);
        assert_eq!(Preferences::load(&path).unwrap(), prefs);

        let mut edited = prefs.audio_inputs[0].clone();
        edited.continuous = false;
        prefs.save_audio_source(&path, edited.clone()).unwrap();
        assert_eq!(prefs.audio_inputs[0], edited);
        assert!(prefs
            .save_audio_source(&path, profile(Asio, "More"))
            .is_err());
        assert_eq!(prefs.audio_inputs.len(), MAX_AUDIO_INPUTS);
        assert_eq!(Preferences::load(&path).unwrap(), prefs);

        let mut padded = fs::read(&path).unwrap();
        padded.resize(MAX_PREFERENCES_BYTES, b' ');
        fs::write(&path, &padded).unwrap();
        assert_eq!(Preferences::load(&path).unwrap(), prefs);
        padded.push(b' ');
        fs::write(&path, padded).unwrap();
        assert_eq!(
            Preferences::load(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn asio_pair_identity_and_atomic_edits_survive_failures() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("studio.json");
        let mut prefs = Preferences::default();
        let first = profile(Asio, "USB Desk");
        let mut second = first.clone();
        second.channel_pair = 1;
        second.buffer_frames = 256;
        prefs.save_audio_source(&file, first.clone()).unwrap();
        prefs.save_audio_source(&file, second.clone()).unwrap();
        assert_eq!(prefs.audio_inputs.len(), 2);
        let before = prefs.clone();
        let bad_path = file.join("not-a-directory");
        assert!(prefs.remove_audio_source(&bad_path, &first).is_err());
        assert!(prefs
            .save_audio_source(&bad_path, profile(DirectShow, "Mic"))
            .is_err());
        let mut bad_edit = first.clone();
        bad_edit.sample_rate_hz = 1;
        assert!(prefs.save_audio_source(&file, bad_edit).is_err());
        assert_eq!(prefs, before);
        assert_eq!(Preferences::load(&file).unwrap(), before);
        prefs.remove_audio_source(&file, &first).unwrap();
        assert_eq!(prefs.audio_inputs, [second]);
        assert_eq!(Preferences::load(&file).unwrap(), prefs);
    }
}
