//! An output-only AUHAL, pinned to one UID even when that device is also
//! the system default. Never create a DefaultOutput unit or change a device's
//! rate, clock, gain or buffer size. All HAL queries run on the monitor worker.

use super::{waves, Channel, Device, Tone, Waves};
use std::{
    ffi::c_void,
    mem::{self, size_of, MaybeUninit},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
};

type Handle = *mut c_void;
type Status = i32;
const GLOBAL: u32 = 0;
const INPUT: u32 = 1;
const OUTPUT: u32 = 2;
const FORMAT: u32 = 8;
const RENDER_CALLBACK: u32 = 23;
const CURRENT_DEVICE: u32 = 2000;
const RUNNING: u32 = 2001;
const ENABLE_IO: u32 = 2003;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Format {
    rate: f64,
    format: u32,
    flags: u32,
    packet_bytes: u32,
    packet_frames: u32,
    frame_bytes: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut MaybeUninit<f32>,
}

#[repr(C)]
struct BufferList {
    count: u32,
    first: Buffer,
}

#[repr(C)]
struct Callback {
    render:
        unsafe extern "C" fn(Handle, *mut u32, *const c_void, u32, u32, *mut BufferList) -> Status,
    context: Handle,
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(
        id: u32,
        address: *const [u32; 3],
        size: u32,
        qualifier: *const c_void,
        bytes: *mut u32,
    ) -> Status;
    fn AudioObjectGetPropertyData(
        id: u32,
        address: *const [u32; 3],
        size: u32,
        qualifier: *const c_void,
        bytes: *mut u32,
        data: Handle,
    ) -> Status;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringGetLength(value: Handle) -> isize;
    fn CFStringGetCharacters(value: Handle, range: Range, text: *mut u16);
    fn CFRelease(value: *const c_void);
}

#[repr(C)]
struct Range {
    start: isize,
    len: isize,
}

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioComponentFindNext(prev: Handle, description: *const [u32; 5]) -> Handle;
    fn AudioComponentInstanceNew(component: Handle, unit: *mut Handle) -> Status;
    fn AudioComponentInstanceDispose(unit: Handle) -> Status;
    fn AudioUnitSetProperty(
        unit: Handle,
        key: u32,
        scope: u32,
        bus: u32,
        value: *const c_void,
        bytes: u32,
    ) -> Status;
    fn AudioUnitGetProperty(
        unit: Handle,
        key: u32,
        scope: u32,
        bus: u32,
        value: Handle,
        bytes: *mut u32,
    ) -> Status;
    fn AudioUnitInitialize(unit: Handle) -> Status;
    fn AudioUnitUninitialize(unit: Handle) -> Status;
    fn AudioOutputUnitStart(unit: Handle) -> Status;
    fn AudioOutputUnitStop(unit: Handle) -> Status;
}

fn ok(status: Status) -> Result<(), ()> {
    (status == 0).then_some(()).ok_or(())
}

// AudioObjectPropertyAddress = selector, scope, main element.
fn size(id: u32, selector: &[u8; 4], scope: &[u8; 4]) -> Result<u32, ()> {
    let address = [u32::from_be_bytes(*selector), u32::from_be_bytes(*scope), 0];
    let mut bytes = 0;
    ok(unsafe { AudioObjectGetPropertyDataSize(id, &address, 0, ptr::null(), &mut bytes) })?;
    Ok(bytes)
}

fn read<T: Copy>(id: u32, selector: &[u8; 4], scope: &[u8; 4], dst: &mut [T]) -> Result<(), ()> {
    let len = mem::size_of_val(dst) as u32;
    let address = [u32::from_be_bytes(*selector), u32::from_be_bytes(*scope), 0];
    let mut bytes = len;
    ok(unsafe {
        AudioObjectGetPropertyData(
            id,
            &address,
            0,
            ptr::null(),
            &mut bytes,
            dst.as_mut_ptr().cast(),
        )
    })?;
    (bytes == len).then_some(()).ok_or(())
}

fn label(id: u32, selector: &[u8; 4]) -> Result<String, ()> {
    let mut value: Handle = ptr::null_mut();
    read(id, selector, b"glob", std::slice::from_mut(&mut value))?;
    if value.is_null() {
        return Err(());
    }
    // Name and UID are retained CFStrings. Preserve the UID exactly, including
    // whitespace, and reject invalid data rather than matching a truncated ID.
    let mut text = [0u16; 512];
    let len = unsafe { CFStringGetLength(value) };
    let valid = (1..=text.len() as isize).contains(&len);
    unsafe {
        if valid {
            CFStringGetCharacters(value, Range { start: 0, len }, text.as_mut_ptr());
        }
        CFRelease(value);
    }
    if !valid {
        return Err(());
    }
    let text = String::from_utf16(&text[..len as usize]).map_err(|_| ())?;
    if text.contains(char::is_control) || text.trim().is_empty() {
        return Err(());
    }
    Ok(text)
}

fn uid(id: u32) -> Result<String, ()> {
    let mut alive = 0u32;
    read(id, b"livn", b"glob", std::slice::from_mut(&mut alive))?;
    if alive == 0 || size(id, b"stm#", b"outp")? < 4 {
        return Err(());
    }
    let uid = label(id, b"uid ")?;
    if uid.starts_with("io.voidcast.output.") {
        return Err(());
    }
    Ok(uid)
}

// A combined headphone/speaker interface may switch its physical port while
// retaining the same UID. Stop when its selector or jack state changes. Some
// USB devices have neither property; their fixed route is identified by UID.
fn port(id: u32) -> [Option<u32>; 2] {
    [b"ssrc", b"jack"].map(|key| {
        let mut value = 0u32;
        read(id, key, b"outp", std::slice::from_mut(&mut value))
            .ok()
            .map(|_| value)
    })
}

fn scan() -> Result<Vec<(u32, Device)>, ()> {
    let bytes = size(1, b"dev#", b"glob")?;
    if bytes == 0 {
        return Ok(Vec::new());
    }
    if bytes > 256 * 4 || bytes % 4 != 0 {
        return Err(());
    }
    let mut ids = vec![0u32; bytes as usize / 4];
    read(1, b"dev#", b"glob", &mut ids)?;
    Ok(ids
        .into_iter()
        .filter_map(|raw| {
            Some((
                raw,
                Device {
                    id: uid(raw).ok()?,
                    name: label(raw, b"lnam").ok()?,
                },
            ))
        })
        .collect())
}

pub(super) fn devices() -> Result<Vec<Device>, ()> {
    Ok(scan()?.into_iter().map(|(_, device)| device).collect())
}

/// Only used on the dedicated media AUHAL, never by the click unit.
struct MediaRing {
    ring: voidcast_native::audio::AudioClockRing,
    enabled: Arc<AtomicBool>,
    consumed: AtomicU64,
    capacity: usize,
}

// Immutable pulses. Publish in a single word: generation (32 bits), channel
// (upper 5 bits of the next byte), voice incl. accent (3 bits), gain (8 bits)
// and frame offset (16 bits). An older callback cannot advance a new beat.
struct Render {
    waves: Waves,
    rate: u32,
    channels: u32,
    playhead: AtomicU64,
    failed: AtomicBool,
    media: Option<MediaRing>,
}

impl Render {
    fn new(rate: u32, channels: u32) -> Result<Self, ()> {
        if !(1..=2).contains(&channels) {
            return Err(());
        }
        Ok(Self {
            waves: waves(rate, u16::MAX as usize)?,
            rate,
            channels,
            playhead: AtomicU64::new(0),
            failed: AtomicBool::new(false),
            media: None,
        })
    }

    fn trigger(
        &self,
        serial: u32,
        accent: bool,
        volume: u8,
        tone: Tone,
        channel: Channel,
    ) -> Result<(), ()> {
        if !channel.supported(self.channels) {
            return Err(());
        }
        let word = (u64::from(serial) << 32)
            | ((channel as u64) << 27)
            | ((tone.index(accent) as u64) << 24)
            | (u64::from(volume.min(100)) << 16);
        self.playhead.store(word, Ordering::Release);
        Ok(())
    }

    fn fill(&self, samples: &mut [MaybeUninit<f32>]) {
        samples.fill(MaybeUninit::new(0.0));
        if let Some(media) = &self.media {
            if !self.failed.load(Ordering::Acquire) && media.enabled.load(Ordering::Acquire) {
                // SAFETY: every f32 was initialized to zero above. If the
                // worker falls behind, the unwritten tail stays silent.
                let out = unsafe {
                    std::slice::from_raw_parts_mut(samples.as_mut_ptr().cast::<f32>(), samples.len())
                };
                let n = media.ring.pop_samples(out);
                media.consumed.fetch_add((n / 2) as u64, Ordering::Release);
            }
            return;
        }
        let word = self.playhead.load(Ordering::Acquire);
        if word == 0 {
            return;
        }
        let wave = &self.waves[((word >> 24) & 7) as usize];
        let route = (word as u32 >> 27) as u8;
        let offset = word as u16 as usize;
        let channels = self.channels as usize;
        let frames = samples.len() / channels;
        let next = if offset + frames >= wave.len() {
            0
        } else {
            word + frames as u64
        };
        if self
            .playhead
            .compare_exchange(word, next, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let gain = (word >> 16) as u8 as f32 / 100.;
        for (frame, value) in samples
            .chunks_exact_mut(channels)
            .zip(wave.iter().skip(offset))
        {
            let sample = MaybeUninit::new(*value * gain);
            if route == Channel::Stereo as u8 {
                frame.fill(sample);
            } else if route == Channel::Left as u8 {
                frame[0] = sample;
            } else if route == Channel::Right as u8 && channels == 2 {
                frame[1] = sample;
            }
        }
    }
}

// AUHAL calls this on its real-time thread. No locks, allocations, property
// queries or OS calls. We configured exactly one interleaved Float32 buffer.
unsafe extern "C" fn render(
    context: Handle,
    _: *mut u32,
    _: *const c_void,
    _: u32,
    frames: u32,
    buffers: *mut BufferList,
) -> Status {
    if frames == 0 {
        return 0;
    }
    let Some(render) = (unsafe { context.cast::<Render>().as_ref() }) else {
        return -50;
    };
    let count = frames as usize * render.channels as usize;
    if let Some(list) = unsafe { buffers.as_mut() } {
        let buffer = &mut list.first;
        if list.count == 1
            && buffer.channels == render.channels
            && !buffer.data.is_null()
            && buffer.data.is_aligned()
            && buffer.bytes as usize >= count * size_of::<f32>()
        {
            render.fill(unsafe { std::slice::from_raw_parts_mut(buffer.data, count) });
            return 0;
        }
    }
    render.failed.store(true, Ordering::Release);
    -50
}

pub(super) struct Output {
    unit: Handle,
    raw: u32,
    uid: String,
    port: [Option<u32>; 2],
    render: Option<Arc<Render>>,
    serial: u32,
    media_written: u64,
}

impl Output {
    fn set<T>(&self, key: u32, scope: u32, bus: u32, value: &T) -> Result<(), ()> {
        ok(unsafe {
            AudioUnitSetProperty(
                self.unit,
                key,
                scope,
                bus,
                ptr::from_ref(value).cast(),
                size_of::<T>() as u32,
            )
        })
    }

    fn get<T: Default + Copy>(&self, key: u32, scope: u32) -> Result<T, ()> {
        let mut value = T::default();
        let mut bytes = size_of::<T>() as u32;
        ok(unsafe {
            AudioUnitGetProperty(
                self.unit,
                key,
                scope,
                0,
                ptr::from_mut(&mut value).cast(),
                &mut bytes,
            )
        })?;
        (bytes == size_of::<T>() as u32).then_some(value).ok_or(())
    }

    fn verify_endpoint(&self) -> Result<(), ()> {
        if self.get::<u32>(CURRENT_DEVICE, GLOBAL)? != self.raw
            || uid(self.raw)? != self.uid
            || port(self.raw) != self.port
        {
            return Err(());
        }
        Ok(())
    }

    pub(super) fn open(device: &Device) -> Result<Self, ()> {
        Self::open_route(device, None)
    }

    pub(super) fn open_media(device: &Device, enabled: Arc<AtomicBool>) -> Result<Self, ()> {
        Self::open_route(device, Some(enabled))
    }

    fn open_route(device: &Device, media: Option<Arc<AtomicBool>>) -> Result<Self, ()> {
        let mut routes = scan()?.into_iter().filter(|(_, d)| d.id == device.id);
        let (raw, _) = routes.next().ok_or(())?;
        if raw == 0 || routes.next().is_some() {
            return Err(());
        }

        // AudioComponentDescription = output / HAL output / Apple / flags / mask.
        let description = [
            u32::from_be_bytes(*b"auou"),
            u32::from_be_bytes(*b"ahal"),
            u32::from_be_bytes(*b"appl"),
            0,
            0,
        ];
        let component = unsafe { AudioComponentFindNext(ptr::null_mut(), &description) };
        if component.is_null() {
            return Err(());
        }
        let mut unit = ptr::null_mut();
        ok(unsafe { AudioComponentInstanceNew(component, &mut unit) })?;
        if unit.is_null() {
            return Err(());
        }
        let mut output = Self {
            unit,
            raw,
            uid: device.id.clone(),
            port: port(raw),
            render: None,
            serial: 0,
            media_written: 0,
        };
        output.set(ENABLE_IO, INPUT, 1, &0u32)?;
        output.set(ENABLE_IO, OUTPUT, 0, &1u32)?;
        output.set(CURRENT_DEVICE, GLOBAL, 0, &raw)?;
        output.verify_endpoint()?;

        let native: Format = output.get(FORMAT, OUTPUT)?;
        let channels = native.channels.min(2);
        if channels == 0 || !native.rate.is_finite() {
            return Err(());
        }
        let format = Format {
            rate: native.rate,
            format: u32::from_be_bytes(*b"lpcm"),
            flags: 1 | 8, // native, packed Float32
            packet_bytes: channels * 4,
            packet_frames: 1,
            frame_bytes: channels * 4,
            channels,
            bits: 32,
            reserved: 0,
        };
        output.set(FORMAT, INPUT, 0, &format)?;
        let mut state = Render::new(native.rate.round() as u32, channels)?;
        if let Some(enabled) = media {
            if channels != 2 || !(8_000..=192_000).contains(&state.rate) { return Err(()); }
            let capacity = state.rate as usize * 42 / 1000;
            state.media = Some(MediaRing {
                ring: voidcast_native::audio::AudioClockRing::try_new(capacity, 2, state.rate).ok_or(())?,
                enabled,
                consumed: AtomicU64::new(0),
                capacity,
            });
        }
        let state = Arc::new(state);
        let callback = Callback {
            render,
            context: Arc::as_ptr(&state).cast_mut().cast(),
        };
        output.render = Some(state);
        output.set(RENDER_CALLBACK, INPUT, 0, &callback)?;
        ok(unsafe { AudioUnitInitialize(unit) })?;
        output.verify_endpoint()?;
        ok(unsafe { AudioOutputUnitStart(unit) })?;
        output.verify_endpoint()?;
        Ok(output)
    }

    pub(super) fn check_route(&self) -> Result<(), ()> {
        self.verify_endpoint()?;
        let state = self.render.as_ref().ok_or(())?;
        let native: Format = self.get(FORMAT, OUTPUT)?;
        if state.failed.load(Ordering::Acquire)
            || self.get::<u32>(RUNNING, GLOBAL)? == 0
            || native.channels.min(2) != state.channels
            || native.rate.round() as u32 != state.rate
        {
            return Err(());
        }
        Ok(())
    }

    pub(super) fn room(&self) -> Result<(u32, usize, usize), ()> {
        let state = self.render.as_ref().ok_or(())?;
        let media = state.media.as_ref().ok_or(())?;
        let queued = self.media_written.wrapping_sub(media.consumed.load(Ordering::Acquire)) as usize;
        let room = media.capacity.checked_sub(queued).ok_or(())?;
        Ok((state.rate, room, queued))
    }

    pub(super) fn write_media(&mut self, pcm: &[f32]) -> Result<(), ()> {
        let state = self.render.as_ref().ok_or(())?;
        let media = state.media.as_ref().ok_or(())?;
        if !media.enabled.load(Ordering::Acquire) || media.ring.push_samples(pcm) != pcm.len() {
            return Err(());
        }
        self.media_written = self.media_written.wrapping_add((pcm.len() / 2) as u64);
        Ok(())
    }

    pub(super) fn click(
        &mut self,
        accent: bool,
        volume: u8,
        tone: Tone,
        channel: Channel,
    ) -> Result<(), ()> {
        self.check_route()?;
        self.serial = self.serial.wrapping_add(1);
        let state = self.render.as_ref().ok_or(())?;
        state.trigger(self.serial, accent, volume, tone, channel)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Some(state) = &self.render {
            state.failed.store(true, Ordering::Release);
            state.playhead.store(0, Ordering::Release);
        }
        unsafe {
            AudioOutputUnitStop(self.unit);
            AudioUnitUninitialize(self.unit);
            if AudioComponentInstanceDispose(self.unit) != 0 {
                // A failed disposal cannot prove the callback was detached.
                // Preserve a silent context instead of invalidating its pointer.
                mem::forget(self.render.take());
            }
        }
    }
}

// Defaults are rejection criteria only: neither default sound effects nor
// normal output can be used for private song audition. Pin the physical port
// before decoding, not only after the AUHAL has opened.
pub(super) struct PrivateRoute {
    raw: u32,
    uid: String,
    port: [Option<u32>; 2],
}
impl PrivateRoute {
    pub(super) fn new(device: &Device) -> Result<Self, ()> {
        let mut routes = scan()?.into_iter().filter(|(_, d)| d.id == device.id);
        let (raw, selected) = routes.next().ok_or(())?;
        if raw == 0 || routes.next().is_some() {
            return Err(());
        }
        let route = Self {
            raw,
            uid: selected.id,
            port: port(raw),
        };
        route.check()?;
        Ok(route)
    }
    pub(super) fn check(&self) -> Result<(), ()> {
        if uid(self.raw)? != self.uid || port(self.raw) != self.port {
            return Err(());
        }
        for selector in [b"dOut", b"sOut"] {
            let mut default_id = 0u32;
            read(1, selector, b"glob", std::slice::from_mut(&mut default_id))?;
            if !separate(self.raw, default_id) {
                return Err(());
            }
        }
        Ok(())
    }
}

fn separate(selected: u32, default: u32) -> bool {
    selected != 0 && default != 0 && selected != default
}
#[cfg(test)]
#[test]
fn a_changed_default_and_an_unknown_default_both_disallow_playback() {
    assert!(!separate(4, 4));
    assert!(!separate(4, 0));
    assert!(!separate(0, 4));
    assert!(separate(4, 5));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_resumes_across_buffers_then_leaves_silence() {
        let state = Render::new(48_000, 2).unwrap();
        let mut stereo = [0.7f32; 256];
        let mut buffers = BufferList {
            count: 1,
            first: Buffer {
                channels: 2,
                bytes: mem::size_of_val(&stereo) as u32,
                data: stereo.as_mut_ptr().cast(),
            },
        };
        let context = ptr::from_ref(&state).cast_mut().cast();
        let mut run =
            || unsafe { render(context, ptr::null_mut(), ptr::null(), 0, 128, &mut buffers) };
        assert_eq!(run(), 0);
        assert!(stereo.iter().all(|&v| v == 0.));
        state
            .trigger(1, false, 100, Tone::Click, Channel::Stereo)
            .unwrap();
        assert_eq!(run(), 0);
        assert_eq!(stereo[100], state.waves[0][50]);
        state
            .trigger(2, true, 50, Tone::Click, Channel::Stereo)
            .unwrap();
        let expected = &state.waves[1];
        for block in 0..8 {
            assert_eq!(run(), 0);
            for (i, frame) in stereo.chunks_exact(2).enumerate() {
                let sample = expected.get(block * 128 + i).copied().unwrap_or(0.) * 0.5;
                assert_eq!(frame, [sample, sample]);
            }
        }
        assert_eq!(state.playhead.load(Ordering::Acquire), 0);
        assert!(!state.failed.load(Ordering::Acquire));
    }

    #[test]
    fn routing_stays_pinned_across_buffers_and_new_hits() {
        let state = Render::new(44_100, 2).unwrap();
        for (index, tone) in super::super::TONES.iter().copied().enumerate() {
            let wave = &state.waves[tone.index(true)];
            for channel in [Channel::Left, Channel::Right] {
                state
                    .trigger(index as u32 + 31, true, 30, tone, channel)
                    .unwrap();
                for block in 0..3 {
                    let mut stereo = [MaybeUninit::new(0.7f32); 256];
                    state.fill(&mut stereo);
                    for (i, frame) in stereo.chunks_exact(2).enumerate() {
                        let sample = wave[block * 128 + i] * 0.3;
                        // SAFETY: preinitialized packet, including the muted side.
                        let [l, r] = unsafe { [frame[0].assume_init(), frame[1].assume_init()] };
                        if channel == Channel::Left {
                            assert_eq!([l, r], [sample, 0.]);
                        } else {
                            assert_eq!([l, r], [0., sample]);
                        }
                    }
                }
            }
        }
        let mono = Render::new(48_000, 1).unwrap();
        assert!(mono
            .trigger(1, true, 100, Tone::Bell, Channel::Right)
            .is_err());
        assert_eq!(mono.playhead.load(Ordering::Acquire), 0);
    }

    #[test]
    fn a_malformed_buffer_cannot_be_overwritten() {
        let state = Render::new(44_100, 1).unwrap();
        let mut mono = [0.25f32; 8];
        let mut buffers = BufferList {
            count: 1,
            first: Buffer {
                channels: 1,
                bytes: 32,
                data: mono.as_mut_ptr().cast(),
            },
        };
        let context = ptr::from_ref(&state).cast_mut().cast();
        let status = unsafe { render(context, ptr::null_mut(), ptr::null(), 0, 9, &mut buffers) };
        assert_ne!(status, 0);
        assert!(state.failed.load(Ordering::Acquire));
        assert_eq!(mono, [0.25; 8]);
    }
}
