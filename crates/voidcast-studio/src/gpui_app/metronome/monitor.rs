//! The click and local media audition can share a selected endpoint ID.
//! They never share a stream, start permission, level or system default route.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod wasapi;
#[cfg(target_os = "macos")]
use mac as platform;
#[cfg(windows)]
use wasapi as platform;

#[derive(Copy, Debug, Clone, PartialEq, Eq, Default)]
#[repr(u8)]
pub(super) enum Tone {
    #[default]
    Click,
    Wood,
    Bell,
    Kick,
}

#[derive(Copy, Debug, Clone, PartialEq, Eq, Default)]
#[repr(u8)]
pub(super) enum Channel {
    #[default]
    Stereo,
    Left,
    Right,
}

#[cfg(any(windows, target_os = "macos", test))]
impl Channel {
    fn supported(self, channels: u32) -> bool {
        // Never let an OS downmix turn a one-sided cue into a shared signal.
        channels >= 2 || (channels == 1 && self == Self::Stereo)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Device {
    id: String,
    pub(super) name: String,
}

impl Device {
    /// Compare the selected capture route against this fixed output, not its
    /// display label. The macOS global tap can hear every playback device.
    pub(super) fn matches_id(&self, id: &str) -> bool {
        #[cfg(target_os = "macos")]
        if id == "macos:system" {
            return true;
        }
        #[cfg(windows)]
        {
            self.id.eq_ignore_ascii_case(id)
        }
        #[cfg(not(windows))]
        {
            self.id == id
        }
    }
}

// Keep the endpoint ID private. Labels can change or be identical even for
// physically distinct interfaces. They must never be used as a routing key.
fn choices(mut devices: Vec<Device>) -> Vec<Device> {
    let mut ids = std::collections::HashSet::new();
    devices.retain_mut(|device| {
        device.name = device.name.trim().to_owned();
        !device.id.trim().is_empty()
            && !device.id.contains(char::is_control)
            && !device.name.is_empty()
            && !device.name.contains(char::is_control)
            && ids.insert(device.id.clone())
    });
    devices.sort_unstable_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    for group in devices.chunk_by_mut(|a, b| a.name == b.name) {
        if group.len() > 1 {
            for (index, device) in group.iter_mut().enumerate() {
                device.name.push_str(&format!(" · #{}", index + 1));
            }
        }
    }
    devices
}

pub(super) fn devices() -> Result<Vec<Device>, ()> {
    platform::devices().map(choices)
}

pub(super) struct Output(platform::Output);

/// A separate shared-mode stream, never a click or an audio capture input.
#[cfg(any(windows, target_os = "macos"))]
pub(super) struct MediaOutput(platform::Output);

#[cfg(any(windows, target_os = "macos"))]
impl MediaOutput {
    pub(super) fn open(
        device: &Device, enabled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self, ()> {
        platform::Output::open_media(device, enabled).map(Self)
    }

    pub(super) fn check(&self) -> Result<(), ()> {
        self.0.check_route()
    }

    /// Endpoint rate, available frames and frames ahead of the DAC.
    pub(super) fn room(&self) -> Result<(u32, usize, usize), ()> {
        self.0.room()
    }

    pub(super) fn write(&mut self, stereo: &[f32]) -> Result<(), ()> {
        self.0.write_media(stereo)
    }
}

impl Output {
    pub(super) fn open(device: &Device) -> Result<Self, ()> {
        platform::Output::open(device).map(Self)
    }

    pub(super) fn check_route(&self) -> Result<(), ()> {
        self.0.check_route()
    }

    pub(super) fn click(
        &mut self,
        accent: bool,
        volume: u8,
        tone: Tone,
        channel: Channel,
    ) -> Result<(), ()> {
        if volume == 0 {
            return Ok(());
        }
        self.0.click(accent, volume.min(100), tone, channel)
    }
}

#[cfg(any(windows, target_os = "macos", test))]
const TONES: [Tone; 4] = [Tone::Click, Tone::Wood, Tone::Bell, Tone::Kick];
#[cfg(any(windows, target_os = "macos", test))]
type Waves = [Vec<f32>; TONES.len() * 2];

#[cfg(any(windows, target_os = "macos", test))]
impl Tone {
    fn index(self, accent: bool) -> usize {
        self as usize * 2 + usize::from(accent)
    }
}

/// Cache each timbre and its accented counterpart before playback. On a
/// shorter endpoint buffer taper the tail instead of truncating the packet.
#[cfg(any(windows, target_os = "macos", test))]
fn waves(rate: u32, capacity: usize) -> Result<Waves, ()> {
    if !(8_000..=768_000).contains(&rate) || capacity < (rate * 18 / 1000) as usize {
        return Err(());
    }
    Ok(std::array::from_fn(|index| {
        let accent = index % 2 == 1;
        let peak = if accent { 0.20 } else { 0.15 };
        // Duration (ms), fundamental, partial ratio/mix, decay and downward
        // pitch sweep (Hz/s). Even a low-rate endpoint stays below Nyquist.
        let (ms, hz, ratio, mix, decay, sweep) = match TONES[index / 2] {
            Tone::Click => (18, if accent { 1490. } else { 930. }, 2., 0.20, 180., 0.),
            Tone::Wood => (22, if accent { 750. } else { 570. }, 2.53, 0.30, 135., 0.),
            Tone::Bell => (32, if accent { 1220. } else { 845. }, 2.71, 0.23, 78., 0.),
            Tone::Kick => (
                32,
                if accent { 205. } else { 145. },
                2.,
                0.10,
                95.,
                if accent { 3900. } else { 2800. },
            ),
        };
        let frames = ((rate * ms / 1000) as usize).min(capacity);
        (0..frames)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let tail = (frames - 1 - i) as f32 / rate as f32;
                let ramp = (t / 0.0008).min(tail / 0.004).min(1.);
                let envelope = ramp * ramp * (3. - 2. * ramp) * (-decay * t).exp();
                let phase = std::f32::consts::TAU * (hz - sweep * t * 0.5) * t;
                peak * envelope * ((1. - mix) * phase.sin() + mix * (phase * ratio).sin())
            })
            .collect()
    }))
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::{Channel, Device, Tone};
    pub(super) fn devices() -> Result<Vec<Device>, ()> {
        Err(())
    }
    pub(super) struct Output;
    impl Output {
        pub(super) fn open(_: &Device) -> Result<Self, ()> {
            Err(())
        }
        pub(super) fn check_route(&self) -> Result<(), ()> {
            Err(())
        }
        pub(super) fn click(&mut self, _: bool, _: u8, _: Tone, _: Channel) -> Result<(), ()> {
            Err(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_labels_are_unique_but_ids_stay_exact() {
        let device = |id: &str, name: &str| Device {
            id: id.into(),
            name: name.into(),
        };
        let found = choices(vec![
            device("b", "Phones "),
            device("a", "Phones"),
            device("a", "Duplicate"),
            device("", "Default"),
            device("c\0d", "Invalid"),
            device("d", " "),
        ]);
        assert_eq!(
            found,
            [device("a", "Phones · #1"), device("b", "Phones · #2")]
        );
        assert!(found[0].matches_id("a"));
        assert!(!found[0].matches_id("b"));
        assert!(!found[0].matches_id("Phones · #1"));
        #[cfg(target_os = "macos")]
        assert!(found.iter().all(|d| d.matches_id("macos:system")));
        #[cfg(windows)]
        assert!(found[0].matches_id("A"));
    }

    #[test]
    fn all_timbres_are_distinct_tapered_and_peak_limited() {
        for rate in [8_000, 44_100, 48_000, 96_000, 192_000, 768_000] {
            let bank = waves(rate, usize::MAX).unwrap();
            let short = (rate * 18 / 1000) as usize;
            assert_eq!(bank[Tone::Click.index(false)].len(), short);
            for (i, wave) in bank.iter().enumerate() {
                assert!(wave.len() >= short && wave.len() <= (rate * 32 / 1000) as usize);
                assert!(wave.len() <= u16::MAX as usize);
                assert_eq!(wave[0], 0.);
                assert_eq!(wave[wave.len() - 1], 0.);
                assert!(wave.iter().all(|v| v.abs() <= 0.20));
                assert!(wave.iter().any(|v| v.abs() > 0.06));
                for other in &bank[..i] {
                    assert_ne!(wave[..short], other[..short]);
                }
            }
            for wave in waves(rate, short).unwrap() {
                assert_eq!(wave.len(), short);
                assert_eq!(wave[short - 1], 0.);
            }
            assert!(waves(rate, short - 1).is_err());
        }
        assert!(waves(0, 1000).is_err());
        assert!(waves(u32::MAX, 1000).is_err());
    }

    #[test]
    fn downbeat_is_brighter_and_stronger() {
        let bank = waves(48_000, usize::MAX).unwrap();
        let crossings = |wave: &[f32]| wave.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
        let energy = |wave: &[f32]| wave.iter().map(|v| v * v).sum::<f32>();
        for tone in TONES {
            let normal = &bank[tone.index(false)];
            let accent = &bank[tone.index(true)];
            assert!(crossings(accent) > crossings(normal));
            assert!(energy(accent) > energy(normal) * 1.3);
        }
    }

    #[test]
    fn one_sided_routing_requires_two_channels() {
        assert!(Channel::Stereo.supported(1));
        for channel in [Channel::Stereo, Channel::Left, Channel::Right] {
            assert!(!channel.supported(0));
            assert!(channel.supported(2));
            assert_eq!(channel.supported(1), channel == Channel::Stereo);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) struct PrivateRoute(platform::PrivateRoute);

#[cfg(any(windows, target_os = "macos"))]
impl PrivateRoute {
    pub(super) fn new(device: &Device) -> Result<Self, ()> {
        platform::PrivateRoute::new(device).map(Self)
    }
    pub(super) fn check(&self) -> Result<(), ()> {
        self.0.check()
    }
}
