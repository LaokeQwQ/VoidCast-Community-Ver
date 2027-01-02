//! A fixed WASAPI render endpoint on the metronome worker. No loopback, no
//! exclusive access, no default endpoint fallback or automatic re-routing.

use super::{waves, Channel, Device, Tone, Waves};
use std::{marker::PhantomData, rc::Rc};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use windows::{
    core::{Interface, HSTRING, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            StructuredStorage::PropVariantToStringAlloc, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED, STGM_READ,
        },
    },
};

const RATE: u32 = 48_000;
const FRAME_BYTES: u16 = 4; // left and right signed PCM16

// Never balance a successful CoInitializeEx on a different thread.
struct Apartment(PhantomData<Rc<()>>);

impl Apartment {
    fn enter() -> Result<Self, ()> {
        // SAFETY: called only on a dedicated enumeration or playback worker.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|_| ())?;
        Ok(Self(PhantomData))
    }

    fn enumerator(&self) -> Result<IMMDeviceEnumerator, ()> {
        // SAFETY: the apartment guard outlives the enumerator.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }.map_err(|_| ())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: the guard is thread-bound and only created on success.
        unsafe { CoUninitialize() }
    }
}

/// SAFETY: consume one task-allocated, null-terminated string returned by COM.
unsafe fn take_string(raw: PWSTR) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: the caller transfers ownership, including on decoding failure.
    unsafe {
        let result = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        result
    }
}

fn describe(device: &IMMDevice) -> Option<Device> {
    // SAFETY: metadata only. Both string allocations are transferred to us.
    unsafe {
        let id = take_string(device.GetId().ok()?)?;
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let name = take_string(PropVariantToStringAlloc(&value).ok()?)?;
        Some(Device { id, name })
    }
}

pub(super) fn devices() -> Result<Vec<Device>, ()> {
    let com = Apartment::enter()?;
    let enumerator = com.enumerator()?;
    // SAFETY: live COM apartment and collection. An endpoint unplugged during
    // enumeration may fail individually and is omitted from the results.
    unsafe {
        let list = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|_| ())?;
        let count = list.GetCount().map_err(|_| ())?;
        Ok((0..count)
            .filter_map(|i| describe(&list.Item(i).ok()?))
            .collect())
    }
}

// A WASAPI packet need not be aligned to a Rust array of i16. Write one
// frame at a time as bytes; the buffer may be uninitialized on entry.
type Frame = std::mem::MaybeUninit<[u8; FRAME_BYTES as usize]>;

fn interleave(dst: &mut [Frame], wave: &[f32], volume: u8, channel: Channel) {
    debug_assert_eq!(dst.len(), wave.len());
    let gain = f32::from(volume.min(100)) * f32::from(i16::MAX) / 100.;
    for (frame, sample) in dst.iter_mut().zip(wave) {
        let [lo, hi] = ((sample * gain).round() as i16).to_le_bytes();
        frame.write(match channel {
            Channel::Stereo => [lo, hi, lo, hi],
            Channel::Left => [lo, hi, 0, 0],
            Channel::Right => [0, 0, lo, hi],
        });
    }
}

pub(super) struct Output {
    // Drop all COM interfaces before the apartment.
    render: IAudioRenderClient,
    client: IAudioClient,
    endpoint: IMMDevice,
    _com: Apartment,
    mix_channels: u32,
    capacity: usize,
    media_enabled: Option<Arc<AtomicBool>>,
    waves: Waves,
    started: bool,
}

impl Output {
    pub(super) fn open(device: &Device) -> Result<Self, ()> {
        let com = Apartment::enter()?;
        let enumerator = com.enumerator()?;
        let id = HSTRING::from(device.id.as_str());
        // SAFETY: explicit endpoint ID obtained by enumeration. Check again
        // after selection; an invalidated endpoint must never hit speakers.
        let endpoint = unsafe { enumerator.GetDevice(&id) }.map_err(|_| ())?;
        let direction: IMMEndpoint = endpoint.cast().map_err(|_| ())?;
        // SAFETY: the endpoint and all its interfaces live on this worker.
        let active = unsafe {
            endpoint.GetState().ok() == Some(DEVICE_STATE_ACTIVE)
                && direction.GetDataFlow().ok() == Some(eRender)
                && take_string(endpoint.GetId().map_err(|_| ())?).as_ref() == Some(&device.id)
        };
        if !active {
            return Err(());
        }
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(FRAME_BYTES),
            nBlockAlign: FRAME_BYTES,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: shared mode converts this fixed stereo format to the device
        // mix without changing system settings. Request room for a whole hit.
        let (render, client, mix_channels, capacity) = unsafe {
            let client: IAudioClient = endpoint
                .Activate(CLSCTX_INPROC_SERVER, None)
                .map_err(|_| ())?;
            let mix = client.GetMixFormat().map_err(|_| ())?;
            if mix.is_null() {
                return Err(());
            }
            // SAFETY: read the channel count before releasing this task-
            // allocated WAVEFORMATEX, including on unsupported layouts.
            let mix_channels = u32::from((*mix).nChannels);
            CoTaskMemFree(Some(mix.cast()));
            if mix_channels == 0 {
                return Err(());
            }
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    400_000,
                    0,
                    &format,
                    None,
                )
                .map_err(|_| ())?;
            let capacity = client.GetBufferSize().map_err(|_| ())? as usize;
            let render: IAudioRenderClient = client.GetService().map_err(|_| ())?;
            (render, client, mix_channels, capacity)
        };
        let waves = waves(RATE, capacity)?;
        Ok(Self {
            render,
            client,
            endpoint,
            _com: com,
            mix_channels,
            capacity,
            media_enabled: None,
            waves,
            started: false,
        })
    }

    fn padding(&self) -> Result<u32, ()> {
        // SAFETY: same fixed device, client and COM apartment as open().
        // An invalidated stream is not replaced, even if its ID reappears.
        unsafe {
            if self.endpoint.GetState().map_err(|_| ())? != DEVICE_STATE_ACTIVE {
                return Err(());
            }
            self.client.GetCurrentPadding().map_err(|_| ())
        }
    }

    pub(super) fn check_route(&self) -> Result<(), ()> {
        self.padding().map(|_| ())
    }

    pub(super) fn open_media(device: &Device, enabled: Arc<AtomicBool>) -> Result<Self, ()> {
        let mut output = Self::open(device)?;
        // Do not downmix a private left/right channel onto a mono speaker.
        if output.mix_channels < 2 { return Err(()); }
        output.media_enabled = Some(enabled);
        Ok(output)
    }

    pub(super) fn room(&self) -> Result<(u32, usize, usize), ()> {
        let queued = self.padding()? as usize;
        let target = self.capacity.min(RATE as usize * 32 / 1000);
        Ok((RATE, target.saturating_sub(queued), queued))
    }

    pub(super) fn write_media(&mut self, pcm: &[f32]) -> Result<(), ()> {
        let enabled = self.media_enabled.as_ref().ok_or(())?;
        let frames = pcm.len() / 2;
        if !enabled.load(Ordering::Acquire) || frames == 0 || frames > self.capacity
            || pcm.len() % 2 != 0 { return Err(()); }
        // SAFETY: this stream is exclusive to a single worker. We fill all
        // requested stereo frames, then release on that same COM apartment.
        unsafe {
            let dst = self.render.GetBuffer(frames as u32).map_err(|_| ())?;
            if dst.is_null() {
                let _ = self.render.ReleaseBuffer(0, 0);
                return Err(());
            }
            let packet = std::slice::from_raw_parts_mut(dst.cast::<Frame>(), frames);
            for (dest, pair) in packet.iter_mut().zip(pcm.chunks_exact(2)) {
                let bytes = |s: f32| ((s * f32::from(i16::MAX)).round() as i16).to_le_bytes();
                let [a, b] = bytes(pair[0]);
                let [c, d] = bytes(pair[1]);
                dest.write([a, b, c, d]);
            }
            if !enabled.load(Ordering::Acquire) {
                let _ = self.render.ReleaseBuffer(0, 0);
                return Err(());
            }
            self.render.ReleaseBuffer(frames as u32, 0).map_err(|_| ())?;
            if !self.started {
                self.client.Start().map_err(|_| ())?;
                self.started = true;
            }
        }
        Ok(())
    }

    pub(super) fn click(
        &mut self,
        accent: bool,
        volume: u8,
        tone: Tone,
        channel: Channel,
    ) -> Result<(), ()> {
        if !channel.supported(self.mix_channels) {
            return Err(());
        }
        if self.padding()? > 0 {
            return Ok(());
        }
        let wave = &self.waves[tone.index(accent)];
        let frames = wave.len() as u32;
        // SAFETY: only one producer. Do not stack a second hit behind a
        // pending one after a clock change. Between hits the shared engine
        // supplies silence; no polling loop or application timer is needed.
        unsafe {
            let dst = self.render.GetBuffer(frames).map_err(|_| ())?;
            if dst.is_null() {
                let _ = self.render.ReleaseBuffer(0, 0);
                return Err(());
            }
            // SAFETY: requested exactly this many 4-byte, interleaved frames.
            // Every sample is written before releasing on the same thread.
            let packet = std::slice::from_raw_parts_mut(dst.cast::<Frame>(), wave.len());
            interleave(packet, wave, volume, channel);
            self.render.ReleaseBuffer(frames, 0).map_err(|_| ())?;
            if !self.started {
                self.client.Start().map_err(|_| ())?;
                self.started = true;
            }
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: the worker is done writing, no buffer is held, and the
            // apartment is still alive. Shutdown tolerates device removal.
            unsafe {
                let _ = self.client.Stop();
                let _ = self.client.Reset();
            }
        }
    }
}

// Defaults are rejection criteria only: none is ever opened as a route.
// Recheck all three roles on the same COM apartment before every packet.
pub(super) struct PrivateRoute {
    enumerator: IMMDeviceEnumerator,
    selected: String,
    _com: Apartment,
}
impl PrivateRoute {
    pub(super) fn new(device: &Device) -> Result<Self, ()> {
        let com = Apartment::enter()?;
        let route = Self {
            enumerator: com.enumerator()?,
            selected: device.id.clone(),
            _com: com,
        };
        route.check()?;
        Ok(route)
    }
    pub(super) fn check(&self) -> Result<(), ()> {
        for role in [eConsole, eMultimedia, eCommunications] {
            // SAFETY: the enumerator is bound to this playback worker. GetId
            // transfers a single task-allocated string to take_string.
            let id = unsafe {
                let endpoint = self
                    .enumerator
                    .GetDefaultAudioEndpoint(eRender, role)
                    .map_err(|_| ())?;
                take_string(endpoint.GetId().map_err(|_| ())?).ok_or(())?
            };
            if !separate(&self.selected, &id) {
                return Err(());
            }
        }
        Ok(())
    }
}

fn separate(selected: &str, default: &str) -> bool {
    !selected.trim().is_empty()
        && !default.trim().is_empty()
        && !selected.eq_ignore_ascii_case(default)
}
#[cfg(test)]
#[test]
fn a_default_device_is_never_a_private_output_even_if_its_id_changes_case() {
    assert!(!separate("render:012A", "RENDER:012a"));
    assert!(!separate("render:012A", ""));
    assert!(!separate("", "render:012A"));
    assert!(separate("render:012A", "render:012B"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_pcm_keeps_signed_amplitude_and_overwrites_the_entire_packet() {
        let bank = waves(RATE, usize::MAX).unwrap();
        let wave = &bank[Tone::Click.index(true)];
        let mut packet = vec![Frame::new([0xff; 4]); wave.len()];
        interleave(&mut packet, wave, 30, Channel::Stereo);
        let mut positive = false;
        let mut negative = false;
        for (frame, sample) in packet.into_iter().zip(wave) {
            // SAFETY: every element was initialized before the call.
            let [a, b, c, d] = unsafe { frame.assume_init() };
            assert_eq!([a, b], [c, d]);
            let left = i16::from_le_bytes([a, b]);
            let target = sample * f32::from(i16::MAX) * 0.30;
            assert!((f32::from(left) - target).abs() <= 0.501);
            positive |= left > 0;
            negative |= left < 0;
        }
        assert!(positive && negative);
    }

    #[test]
    fn channel_isolation_and_volume_apply_to_every_voice() {
        for wave in waves(RATE, usize::MAX).unwrap() {
            for channel in [Channel::Stereo, Channel::Left, Channel::Right] {
                for volume in [0, 30, 100, 255] {
                    let mut packet = vec![Frame::new([0xff; 4]); wave.len()];
                    interleave(&mut packet, &wave, volume, channel);
                    for (frame, sample) in packet.into_iter().zip(&wave) {
                        // SAFETY: initialized packet with a nonzero sentinel.
                        let [a, b, c, d] = unsafe { frame.assume_init() };
                        let l = i16::from_le_bytes([a, b]);
                        let r = i16::from_le_bytes([c, d]);
                        let target =
                            sample * f32::from(i16::MAX) * f32::from(volume.min(100)) / 100.;
                        let left = if channel == Channel::Right {
                            0.
                        } else {
                            target
                        };
                        let right = if channel == Channel::Left { 0. } else { target };
                        assert!((f32::from(l) - left).abs() <= 0.501);
                        assert!((f32::from(r) - right).abs() <= 0.501);
                    }
                }
            }
        }
    }
}
