//! Operator-selected app output. Resolve from active audio sessions only. The device
//! key is local and stable across relaunches; no PID or full path is persisted.
//! Never substitute desktop loopback, another instance or the default microphone.
use super::{wasapi, AudioDevice, AudioInputBackend, AudioInputSource, Devices, Issue, Mailbox};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::mem::{size_of, ManuallyDrop};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::core::{implement, ComObject, Interface, Owned, Ref, HRESULT, PWSTR};
use windows::Win32::{
    Foundation::{HANDLE, S_FALSE, S_OK, WAIT_TIMEOUT},
    Media::Audio::*,
    System::{
        Com::{CoCreateInstance, StructuredStorage::*, BLOB, CLSCTX_ALL},
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CreateEventW, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
        Variant::VT_BLOB,
    },
};

const UNSUPPORTED: Issue = Issue::translated(crate::msg::inputs::WINDOWS_VERSION_DOES_NOT_SUPPORT_APP);
const LIST_FAILED: Issue = Issue::translated(crate::msg::inputs::CANNOT_LIST_PLAYING_APPS_CHECK_WINDOWS);
const NO_APP: Issue = Issue::translated(crate::msg::inputs::PLAY_AUDIO_TARGET_APP_THEN_SCAN);
const AMBIGUOUS: Issue = Issue::translated(crate::msg::inputs::MULTIPLE_PROCESSES_APP_ARE_PLAYING_KEEP);
const LOST: Issue = Issue::translated(crate::msg::inputs::APP_CLOSED_STOPPED_PLAYING_RESUME_PLAYBACK);
const FAILED: Issue = Issue::translated(crate::msg::inputs::COULD_NOT_OPEN_APP_AUDIO_CHECK);
const TIMEOUT: Issue = Issue::translated(crate::msg::inputs::TIMED_OUT_WAITING_APP_AUDIO_RECONNECT);

fn check_build() -> Result<(), Issue> {
    // sysinfo returns CurrentBuildNumber on Windows. If unavailable, rely on
    // activation of the process-specific virtual endpoint (not a default one).
    if sysinfo::System::kernel_version()
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|n| n < 20348)
    {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

fn device(path: &str) -> Option<AudioDevice> {
    let (_, name) = path.rsplit_once('\\')?;
    let backend = AudioInputBackend::AppOutput;
    if !AudioInputBackend::valid_audio_name(name) {
        return None;
    }
    let id = Sha256::new()
        .chain_update(b"VoidCast/AppAudio/v1\0")
        .chain_update(path.as_bytes())
        .finalize();
    Some(AudioDevice {
        backend,
        name: format!("app:{id:x}"),
        host: name.into(),
        label: name.into(),
    })
}

struct Target {
    device: AudioDevice,
    pid: u32,
    // Holds the process object through activation and capture. A stale PID
    // is never reopened when the chosen process exits.
    process: Owned<HANDLE>,
}

impl Target {
    fn check(&self) -> Result<(), Issue> {
        // SAFETY: owned process handle with SYNCHRONIZE, zero-timeout poll.
        if unsafe { WaitForSingleObject(*self.process, 0) } == WAIT_TIMEOUT {
            Ok(())
        } else {
            Err(LOST)
        }
    }
}

fn session_id(pid: u32) -> Option<u32> {
    let mut id = 0;
    // SAFETY: the OS writes one u32 into this local.
    unsafe { ProcessIdToSessionId(pid, &mut id) }.ok()?;
    (id != 0).then_some(id)
}

fn session_pid(session: &IAudioSessionControl2) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: the audio-session interface is live on this MTA. The high-level
    // GetProcessId drops the distinction between S_OK and AUDCLNT_S_NO_SINGLE_PROCESS.
    // The latter is ambiguous: its PID merely identifies the session creator.
    unsafe {
        if session.IsSystemSoundsSession() != S_FALSE
            || session.GetState().ok()? != AudioSessionStateActive
            || (session.vtable().GetProcessId)(session.as_raw(), &mut pid) != S_OK
        {
            return None;
        }
    }
    (pid != 0 && pid != std::process::id()).then_some(pid)
}

fn resolve(pid: u32, login: u32) -> Option<Target> {
    // SAFETY: query-only process identity and exit notifications for this audio
    // session; no process memory, audio device or application is opened for writing.
    let process = unsafe {
        Owned::new(
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
            .ok()?,
        )
    };
    if session_id(pid)? != login {
        return None;
    }
    let mut image = vec![0u16; 32768];
    let mut len = image.len() as u32;
    // SAFETY: the buffer has len initialized UTF-16 code units; len excludes NUL on success.
    unsafe {
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let path = String::from_utf16(image.get(..len as usize)?).ok()?;
    let target = Target {
        device: device(&path)?,
        pid,
        process,
    };
    target.check().ok()?;
    Some(target)
}

#[derive(Default)]
struct Catalog {
    targets: Vec<Target>,
    ambiguous: HashSet<String>,
    skipped: usize,
}

impl Catalog {
    fn finish(&mut self) {
        let mut seen = HashSet::new();
        let mut labels = HashSet::new();
        let mut duplicate = HashSet::new();
        for target in &self.targets {
            let app = &target.device;
            if !seen.insert(app.name.clone()) {
                self.ambiguous.insert(app.name.clone());
            }
            let label = app.host.to_lowercase();
            if !labels.insert(label.clone()) {
                duplicate.insert(label);
            }
        }
        // Multiple sessions on one PID were already coalesced. Multiple active
        // instances of the same executable must never resolve by enumeration order.
        self.targets.retain_mut(|t| {
            if self.ambiguous.contains(&t.device.name) {
                self.skipped += 1;
                return false;
            }
            if duplicate.contains(&t.device.host.to_lowercase()) {
                t.device.label = format!("{} · {}", t.device.host, &t.device.name[4..10]);
            }
            true
        });
        self.targets
            .sort_by_cached_key(|t| t.device.label.to_lowercase());
    }

    fn select(self, key: &str, host: &str) -> Result<Target, Issue> {
        if self.ambiguous.contains(key) {
            return Err(AMBIGUOUS);
        }
        self.targets
            .into_iter()
            .find(|t| t.device.name == key && t.device.host == host)
            .ok_or(LOST)
    }
}

fn discover(stop: impl Fn() -> bool) -> Result<Catalog, Issue> {
    let login = session_id(std::process::id()).ok_or(LIST_FAILED)?;
    let mut catalog = Catalog::default();
    let mut seen = HashSet::new();
    let mut enumerated = false;
    // SAFETY: called only by the MTA scan/capture worker. All COM enumerators,
    // sessions and device references stay on this thread and end before uninit.
    unsafe {
        let audio: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|_| LIST_FAILED)?;
        let outputs = audio
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|_| LIST_FAILED)?;
        let count = outputs.GetCount().map_err(|_| LIST_FAILED)?;
        for index in 0..count {
            if stop() {
                return Err(LOST);
            }
            let list = outputs
                .Item(index)
                .and_then(|e| e.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                .and_then(|m| m.GetSessionEnumerator());
            let Ok(list) = list else {
                catalog.skipped += 1;
                continue;
            };
            let Ok(size) = list.GetCount() else {
                catalog.skipped += 1;
                continue;
            };
            enumerated = true;
            for i in 0..size {
                if stop() {
                    return Err(LOST);
                }
                let Ok(session) = list
                    .GetSession(i)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let Some(pid) = session_pid(&session) else {
                    continue;
                };
                if seen.contains(&pid) {
                    continue;
                }
                if let Some(target) =
                    resolve(pid, login).filter(|_| session_pid(&session) == Some(pid))
                {
                    seen.insert(pid);
                    catalog.targets.push(target);
                } else {
                    catalog.skipped += 1;
                }
            }
        }
    }
    if !enumerated {
        return Err(LIST_FAILED);
    }
    catalog.finish();
    Ok(catalog)
}

pub(super) fn scan() -> Result<Devices, Issue> {
    check_build()?;
    let _com = wasapi::com()?;
    let catalog = discover(|| false)?;
    if catalog.targets.is_empty() {
        return Err(if catalog.ambiguous.is_empty() {
            NO_APP
        } else {
            AMBIGUOUS
        });
    }
    Ok(Devices {
        skipped: catalog.skipped,
        entries: catalog.targets.into_iter().map(|t| t.device).collect(),
    })
}

// Windows may complete asynchronously after a stop or timeout. The agile
// callback owns its immutable arguments and only posts a non-blocking signal.
// GetActivateResult and every use of IAudioClient stay on the capture thread.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completion {
    done: mpsc::SyncSender<()>,
    _params: Arc<AUDIOCLIENT_ACTIVATION_PARAMS>,
    // This input blob borrows the Arc's bytes. PropVariantClear would try
    // to CoTaskMemFree them; only the Arc should free its own allocation.
    variant: ManuallyDrop<PROPVARIANT>,
}

impl Completion {
    fn new(pid: u32, done: mpsc::SyncSender<()>) -> Self {
        let params = Arc::new(AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        });
        let blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: Arc::as_ptr(&params).cast::<u8>().cast_mut(),
        };
        let variant = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    Anonymous: PROPVARIANT_0_0_0 { blob },
                    ..Default::default()
                }),
            },
        });
        Self {
            done,
            _params: params,
            variant,
        }
    }
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.done.try_send(());
        Ok(())
    }
}

fn activate(target: &Target, mailbox: &Mailbox) -> Result<Option<IAudioClient>, Issue> {
    let (done, ready) = mpsc::sync_channel(1);
    let callback = ComObject::new(Completion::new(target.pid, done));
    let notify: IActivateAudioInterfaceCompletionHandler = callback.to_interface();
    target.check()?;
    // SAFETY: the activation operation retains the callback, whose input
    // VARIANT and process parameters remain at stable addresses.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*callback.variant),
            &notify,
        )
    }
    .map_err(|_| FAILED)?;
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if mailbox.stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        target.check()?;
        match ready.recv_timeout(Duration::from_millis(25)) {
            Ok(()) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(FAILED),
            Err(_) if Instant::now() >= deadline => return Err(TIMEOUT),
            Err(_) => {}
        }
    }
    let mut status = HRESULT::default();
    let mut object = None;
    // SAFETY: the completion signal arrived; both out-parameters are valid
    // locals. Check both HRESULTs and the interface before using the result.
    unsafe { operation.GetActivateResult(&mut status, &mut object) }.map_err(|_| FAILED)?;
    status.ok().map_err(|_| FAILED)?;
    let client = object
        .ok_or(FAILED)?
        .cast::<IAudioClient>()
        .map_err(|_| FAILED)?;
    Ok(Some(client))
}

fn format(rate: u32) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

pub(super) fn capture(
    source: &AudioInputSource,
    mailbox: &Mailbox,
    selection: &AtomicU32,
) -> Result<(), Issue> {
    let stopped = || mailbox.stop.load(Ordering::Acquire);
    if stopped() {
        return Ok(());
    }
    if source.backend != AudioInputBackend::AppOutput || !source.valid() {
        return Err(FAILED);
    }
    check_build()?;
    let _com = wasapi::com()?;
    let catalog = discover(stopped);
    if stopped() {
        return Ok(());
    }
    let target = catalog?.select(&source.device, &source.host)?;
    // Declare before the client so the event outlives the initialized client.
    // SAFETY: this worker owns a new unnamed auto-reset event.
    let event = unsafe { Owned::new(CreateEventW(None, false, false, None).map_err(|_| FAILED)?) };
    let Some(client) = activate(&target, mailbox)? else {
        return Ok(());
    };
    if stopped() {
        return Ok(());
    }
    target.check()?;
    // Process loopback may not expose an engine mix format. In that case
    // request conversion for our analysis stream only, never touch a device.
    let rate = match source.sample_rate_hz {
        0 => wasapi::mix_rate(&client).unwrap_or(48_000),
        requested => requested,
    };
    let pcm = format(rate);
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
    // SAFETY: shared event-driven stereo PCM stream. Keep the event alive
    // through Stop and client release, including all early returns.
    let frames = unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                wasapi::duration(source, rate),
                0,
                &pcm,
                None,
            )
            .map_err(|_| FAILED)?;
        client.SetEventHandle(*event).map_err(|_| FAILED)?;
        client.GetBufferSize().unwrap_or(0)
    };
    wasapi::stream(
        &client,
        &pcm,
        frames,
        Some(*event),
        mailbox,
        selection,
        || target.check(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy(path: &str, pid: u32) -> Target {
        Target {
            pid,
            device: device(path).unwrap(),
            process: Owned::default(),
        }
    }

    #[test]
    fn selection_never_persists_a_path_or_process_id() {
        let a = dummy(r"C:\Users\Private\stage.exe", 124);
        let b = dummy(r"C:\Users\Private\stage.exe", 771);
        assert_eq!(a.device, b.device);
        assert_eq!(a.device.host, "stage.exe");
        assert_eq!(a.device.label, "stage.exe");
        let id = a.device.name.strip_prefix("app:").unwrap();
        assert_eq!(id.len(), 64);
        assert!(id.bytes().all(|c| c.is_ascii_hexdigit()));
        assert!(device("bad.exe").is_none());
        assert!(device("C:\\path\\bad\n.exe").is_none());
    }

    #[test]
    fn executable_identity_not_basename_or_first_matching_process() {
        let a = dummy(r"C:\A\dj.exe", 1);
        let b = dummy(r"D:\B\dj.exe", 2);
        let wanted = b.device.name.clone();
        let mut catalog = Catalog {
            targets: vec![a, b],
            ..Default::default()
        };
        catalog.finish();
        assert_ne!(
            catalog.targets[0].device.label,
            catalog.targets[1].device.label
        );
        assert_eq!(catalog.select(&wanted, "dj.exe").unwrap().pid, 2);
        assert!(matches!(
            Catalog::default().select(&wanted, "dj.exe"),
            Err(LOST)
        ));
        let stale = Catalog {
            targets: vec![dummy(r"D:\B\dj.exe", 3)],
            ..Default::default()
        };
        assert!(matches!(stale.select(&wanted, "other.exe"), Err(LOST)));
    }

    #[test]
    fn concurrent_instances_are_not_routed_by_order() {
        let a = dummy(r"C:\A\dj.exe", 1);
        let b = dummy(r"C:\A\dj.exe", 2);
        let c = dummy(r"C:\C\other.exe", 3);
        let wanted = a.device.name.clone();
        let mut catalog = Catalog {
            targets: vec![a, b, c],
            ..Default::default()
        };
        catalog.finish();
        assert_eq!(catalog.skipped, 2);
        assert_eq!(catalog.targets.len(), 1);
        assert_eq!(catalog.targets[0].pid, 3);
        assert!(matches!(catalog.select(&wanted, "dj.exe"), Err(AMBIGUOUS)));
    }

    #[test]
    fn callback_tolerates_duplicate_and_late_notifications_after_shutdown() {
        let (tx, rx) = mpsc::sync_channel(1);
        let callback: IActivateAudioInterfaceCompletionHandler = Completion::new(781, tx).into();
        // SAFETY: invoke only our own callback. It never dereferences the
        // operation; no COM server or real process is opened by this test.
        unsafe {
            callback.ActivateCompleted(None).unwrap();
            callback.ActivateCompleted(None).unwrap();
            rx.try_recv().unwrap();
            assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
            drop(rx);
            callback.ActivateCompleted(None).unwrap();
        }
    }

    #[test]
    fn loopback_uses_include_only_and_the_requested_sample_rate() {
        let (tx, rx) = mpsc::sync_channel(1);
        let callback = Completion::new(781, tx);
        drop(rx);
        // SAFETY: Completion::new initializes precisely these two union variants.
        unsafe {
            let prop = &callback.variant.Anonymous.Anonymous;
            assert_eq!(prop.vt, VT_BLOB);
            let blob = prop.Anonymous.blob;
            assert_eq!(
                blob.cbSize as usize,
                size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>()
            );
            assert_eq!(
                blob.pBlobData.cast_const(),
                Arc::as_ptr(&callback._params).cast()
            );
            let request = &*blob.pBlobData.cast::<AUDIOCLIENT_ACTIVATION_PARAMS>();
            assert_eq!(
                request.ActivationType,
                AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
            );
            let target = request.Anonymous.ProcessLoopbackParams;
            assert_eq!(target.TargetProcessId, 781);
            assert_eq!(
                target.ProcessLoopbackMode,
                PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
            );
        }
        for rate in [44_100, 48_000, 96_000] {
            let pcm = format(rate);
            assert_eq!(
                (pcm.wFormatTag, pcm.wBitsPerSample, pcm.nChannels),
                (1, 16, 2)
            );
            assert_eq!(
                (pcm.nSamplesPerSec, pcm.nBlockAlign, pcm.nAvgBytesPerSec),
                (rate, 4, rate * 4)
            );
        }
    }
}
