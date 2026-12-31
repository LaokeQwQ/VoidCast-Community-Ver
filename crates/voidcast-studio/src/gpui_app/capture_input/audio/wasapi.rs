//! Shared-mode Windows endpoint analysis. Scan reads metadata; only capture
//! activates an endpoint. The caller owns the worker thread, never a UI callback.
mod pcm;
#[cfg(test)]
mod tests;

use super::{
    band_from_code, InputAnalyzer, AudioDevice, AudioInputBackend, AudioInputSource, Devices,
    Issue, Mailbox, DEVICE_FAILED, SIGNAL_TTL,
};
use pcm::{Analysis, Format, Packet};
use std::{
    collections::HashMap,
    marker::PhantomData,
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{Error, Interface, HSTRING, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{E_ACCESSDENIED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::Audio::*,
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                StructuredStorage::PropVariantToStringAlloc, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED, STGM_READ,
            },
            Threading::WaitForSingleObject,
        },
    },
};

const LOST: Issue = Issue::translated(crate::msg::inputs::AUDIO_DEVICE_DISCONNECTED_DISABLED_SCAN_SELECT);
const UNAVAILABLE: Issue = Issue::translated(crate::msg::inputs::WINDOWS_AUDIO_UNAVAILABLE_CHECK_AUDIO_SERVICE);
const BAD_FORMAT: Issue = Issue::translated(crate::msg::inputs::UNSUPPORTED_MIX_FORMAT_SELECT_48_KHZ);

fn issue(error: Error) -> Issue {
    match error.code() {
        AUDCLNT_E_DEVICE_INVALIDATED | AUDCLNT_E_RESOURCES_INVALIDATED => LOST,
        AUDCLNT_E_UNSUPPORTED_FORMAT => BAD_FORMAT,
        AUDCLNT_E_SERVICE_NOT_RUNNING => UNAVAILABLE,
        AUDCLNT_E_DEVICE_IN_USE => Issue::translated(crate::msg::inputs::DEVICE_EXCLUSIVE_USE_DISABLE_EXCLUSIVE_MODE),
        E_ACCESSDENIED => Issue::translated(crate::msg::inputs::AUDIO_ACCESS_DENIED_CHECK_WINDOWS_PERMISSIONS),
        _ => DEVICE_FAILED,
    }
}

// Never move a COM apartment or balance another thread's initialization.
pub(super) struct Apartment(PhantomData<Rc<()>>);

pub(super) fn com() -> Result<Apartment, Issue> {
    // SAFETY: dedicated capture/scan worker; balance both S_OK and S_FALSE.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| UNAVAILABLE)?;
    Ok(Apartment(PhantomData))
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this guard was created on the same thread by a successful init.
        unsafe { CoUninitialize() };
    }
}

struct TaskMem<T>(*mut T);

impl<T> Drop for TaskMem<T> {
    fn drop(&mut self) {
        // SAFETY: only constructed for COM-allocated strings and mix formats.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

fn take_text(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let _owner = TaskMem(text.0);
    // SAFETY: the endpoint/property APIs return a terminated UTF-16 allocation.
    unsafe { text.to_string() }.ok()
}

fn enumerator() -> Result<IMMDeviceEnumerator, Issue> {
    // SAFETY: this thread has initialized COM and uses no aggregation.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
        .map_err(|_| UNAVAILABLE)
}

fn flow(backend: AudioInputBackend) -> Result<EDataFlow, Issue> {
    match backend {
        AudioInputBackend::SystemOutput => Ok(eRender),
        AudioInputBackend::Microphone => Ok(eCapture),
        _ => Err(DEVICE_FAILED),
    }
}

fn endpoint_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: GetId transfers ownership of its result to the caller.
    take_text(unsafe { device.GetId() }.ok()?)
}

// Do not activate a client just to draw the list. This property is optional
// and a scan-time hint only: GetMixFormat wins when the user starts capture.
fn scanned_rate(device: &IMMDevice) -> Option<u32> {
    // SAFETY: the property store owns a VT_BLOB containing WAVEFORMATEX.
    // Keep the variant alive, check its tag and length and allow unaligned data.
    unsafe {
        let properties = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = properties.GetValue(&PKEY_AudioEngine_DeviceFormat).ok()?;
        let prop = &value.Anonymous.Anonymous;
        if prop.vt != windows::Win32::System::Variant::VT_BLOB {
            return None;
        }
        let blob = prop.Anonymous.blob;
        if blob.pBlobData.is_null() || (blob.cbSize as usize) < std::mem::size_of::<WAVEFORMATEX>()
        {
            return None;
        }
        let hz = blob
            .pBlobData
            .cast::<WAVEFORMATEX>()
            .read_unaligned()
            .nSamplesPerSec;
        (8_000..=192_000).contains(&hz).then_some(hz)
    }
}

pub(super) fn mix_rate(client: &IAudioClient) -> Option<u32> {
    // SAFETY: the app loopback client may not implement GetMixFormat. Never
    // use a different endpoint as a substitute for the selected process.
    let mix = TaskMem(unsafe { client.GetMixFormat() }.ok()?);
    if mix.0.is_null() {
        return None;
    }
    // SAFETY: the COM allocation is still held by TaskMem.
    let hz = unsafe { mix.0.read_unaligned().nSamplesPerSec };
    (8_000..=192_000).contains(&hz).then_some(hz)
}

// WASAPI wants 100 ns units. Zero explicitly requests the shared engine's
// default. Resolve a sample override only after reading this device's clock.
pub(super) fn duration(source: &AudioInputSource, rate: u32) -> i64 {
    if source.buffer_frames == 0 {
        return i64::from(source.buffer_ms) * 10_000;
    }
    let rate = i64::from(rate);
    (i64::from(source.buffer_frames) * 10_000_000 + rate / 2) / rate
}

fn friendly_name(device: &IMMDevice) -> Option<String> {
    // SAFETY: metadata only. windows 0.61 owns and clears the PROPVARIANT.
    unsafe {
        let properties = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = properties.GetValue(&PKEY_Device_FriendlyName).ok()?;
        take_text(PropVariantToStringAlloc(&value).ok()?)
    }
}

fn arrange(
    backend: AudioInputBackend,
    default_id: Option<&str>,
    endpoints: impl Iterator<Item = Option<(String, String)>>,
) -> Devices {
    let mut entries = Vec::new();
    let mut skipped = 0;
    let mut counts = HashMap::<String, usize>::new();
    for endpoint in endpoints {
        let Some((name, display)) = endpoint else {
            skipped += 1;
            continue;
        };
        let host = display.trim().to_owned();
        if !backend.valid_device(&name) || !backend.valid_device(&host) {
            skipped += 1;
            continue;
        }
        *counts.entry(host.clone()).or_default() += 1;
        entries.push(AudioDevice {
            backend,
            name,
            label: host.clone(),
            host,
        });
    }
    // Stable order for identical mixer labels. Never choose by label at open.
    entries.sort_by(|a, b| (&a.host, &a.name).cmp(&(&b.host, &b.name)));
    let mut ordinals = HashMap::new();
    for entry in &mut entries {
        if counts[&entry.host] > 1 {
            let ordinal = ordinals.entry(&entry.host).or_insert(0);
            *ordinal += 1;
            entry.label = format!("{} · #{ordinal}", entry.host);
        }
    }
    if let Some(index) = entries
        .iter()
        .position(|e| Some(e.name.as_str()) == default_id)
    {
        entries[..=index].rotate_right(1);
    }
    Devices { entries, skipped }
}

pub(super) fn scan(backend: AudioInputBackend) -> Result<Devices, Issue> {
    let direction = flow(backend)?;
    let _com = com()?;
    let devices = enumerator()?;
    // SAFETY: metadata enumeration on this worker, with the COM guard alive.
    let default = unsafe {
        devices
            .GetDefaultAudioEndpoint(direction, eMultimedia)
            .or_else(|_| devices.GetDefaultAudioEndpoint(direction, eConsole))
    }
    .ok()
    .and_then(|d| endpoint_id(&d));
    // SAFETY: only active endpoints of the requested direction are included.
    let list =
        unsafe { devices.EnumAudioEndpoints(direction, DEVICE_STATE_ACTIVE) }.map_err(issue)?;
    // SAFETY: the collection is kept alive until the scan is complete.
    let count = unsafe { list.GetCount() }.map_err(issue)?;
    let mut hints = HashMap::new();
    let endpoints = (0..count).map(|index| {
        // SAFETY: the collection owns its items. Hot removal is not fatal.
        let device = unsafe { list.Item(index) }.ok()?;
        let id = endpoint_id(&device)?;
        if let Some(rate) = scanned_rate(&device) {
            hints.insert(id.clone(), rate);
        }
        let label = friendly_name(&device)
            .filter(|s| backend.valid_device(s.trim()))
            .unwrap_or_else(|| format!("Windows Audio #{}", index + 1));
        Some((id, label))
    });
    let mut devices = arrange(backend, default.as_deref(), endpoints);
    for entry in &mut devices.entries {
        if let Some(rate) = hints.get(&entry.name) {
            entry.label.push_str(&format!("  ·  {rate} Hz"));
        }
    }
    Ok(devices)
}

pub(super) fn capture(
    source: &AudioInputSource,
    mailbox: &Mailbox,
    selection: &AtomicU32,
) -> Result<(), Issue> {
    let direction = flow(source.backend)?;
    if !source.valid() || source.channel_pair != 0 {
        return Err(DEVICE_FAILED);
    }
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let _com = com()?;
    let devices = enumerator()?;
    let id = HSTRING::from(source.device.as_str());
    // SAFETY: a validated, terminated endpoint ID. Never open a default
    // endpoint automatically if this particular device was unplugged.
    let device = unsafe { devices.GetDevice(&id) }.map_err(|_| LOST)?;
    let endpoint: IMMEndpoint = device.cast().map_err(|_| LOST)?;
    // SAFETY: both interfaces are alive on the worker's COM apartment.
    let active = unsafe {
        device.GetState().ok() == Some(DEVICE_STATE_ACTIVE)
            && endpoint.GetDataFlow().ok() == Some(direction)
    };
    if !active || endpoint_id(&device).as_ref() != Some(&source.device) {
        return Err(LOST);
    }
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    // SAFETY: user-selected endpoint, in-process activation on the same worker.
    let client: IAudioClient =
        unsafe { device.Activate(CLSCTX_INPROC_SERVER, None) }.map_err(issue)?;
    // SAFETY: the API returns a task-allocated WAVEFORMATEX plus cbSize bytes.
    let mix = TaskMem(unsafe { client.GetMixFormat() }.map_err(issue)?);
    if mix.0.is_null() {
        return Err(BAD_FORMAT);
    }
    // SAFETY: this is the original allocation, not a truncated format copy.
    let format = unsafe { Format::mix(mix.0) }?;
    let flags = if direction == eRender {
        AUDCLNT_STREAMFLAGS_LOOPBACK
    } else {
        0
    };
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    // Shared mode uses the engine's real clock. Never change system format
    // or exclusive-mode settings to satisfy a saved analysis preference.
    // SAFETY: mix stays valid throughout Initialize, periodicity must be zero.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            duration(source, format.rate),
            0,
            mix.0,
            None,
        )
    }
    .map_err(issue)?;
    // SAFETY: called after successful initialization and before Start.
    let frames = unsafe { client.GetBufferSize() }.map_err(issue)?;
    run(&client, format, frames, None, mailbox, selection, || Ok(()))
}

/// Process loopback owns its activation, plain PCM format and optional event.
/// Never treat a borrowed WAVEFORMATEX as an extended allocation.
pub(super) fn stream(
    client: &IAudioClient,
    format: &WAVEFORMATEX,
    actual_buffer_frames: u32,
    event: Option<HANDLE>,
    mailbox: &Mailbox,
    selection: &AtomicU32,
    guard: impl Fn() -> Result<(), Issue>,
) -> Result<(), Issue> {
    run(
        client,
        Format::plain(*format)?,
        actual_buffer_frames,
        event,
        mailbox,
        selection,
        guard,
    )
}

struct Started<'a>(&'a IAudioClient);

impl Drop for Started<'_> {
    fn drop(&mut self) {
        // SAFETY: the stream was started on this thread. Unplug may fail Stop.
        let _ = unsafe { self.0.Stop() };
    }
}

fn run(
    client: &IAudioClient,
    format: Format,
    frames: u32,
    event: Option<HANDLE>,
    mailbox: &Mailbox,
    selection: &AtomicU32,
    guard: impl Fn() -> Result<(), Issue>,
) -> Result<(), Issue> {
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    guard()?;
    // SAFETY: client was initialized for capture by the caller on this worker.
    let reader: IAudioCaptureClient = unsafe { client.GetService() }.map_err(issue)?;
    let mut analysis = Analysis::new(format)?;
    let mut packet = Packet::new(format, frames);
    let sleep_ms = (u64::from(frames) * 250 / u64::from(format.rate)).clamp(1, 5);
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    guard()?;
    // SAFETY: GetService succeeded; the RAII guard stops on all exit paths.
    unsafe { client.Start() }.map_err(issue)?;
    let _started = Started(client);
    mailbox.set_stream_format(format.rate, frames);
    while !mailbox.stop.load(Ordering::Acquire) {
        guard()?;
        if packet.read(&reader)? {
            guard()?;
            analysis.push(&packet, mailbox, selection)?;
            continue;
        }
        // An idle speaker or paused app legitimately delivers no packets.
        // The UI expires the last signal. Do not disconnect or invent beats.
        analysis.empty();
        if let Some(handle) = event {
            // SAFETY: event belongs to the caller and outlives this stream.
            match unsafe { WaitForSingleObject(handle, 20) } {
                WAIT_OBJECT_0 | WAIT_TIMEOUT => {}
                _ => return Err(DEVICE_FAILED),
            }
        } else {
            thread::sleep(Duration::from_millis(sleep_ms));
        }
    }
    Ok(())
}
