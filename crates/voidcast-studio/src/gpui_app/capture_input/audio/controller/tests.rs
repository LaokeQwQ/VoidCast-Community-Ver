//! Exercise the real controller, status channel and analysis mailbox without
//! opening an audio device, spawning FFmpeg or depending on wall-clock sleeps.
use super::*;

type Pad<'a> = Option<(u16, u16, &'a AudioInputSource)>;

fn input(name: &str, continuous: bool) -> AudioInputSource {
    // The DirectShow discovery fixture below must keep its own backend.
    #[cfg(windows)]
    let backend = AudioInputBackend::DirectShow;
    #[cfg(not(windows))]
    let backend = AudioInputBackend::default();
    AudioInputSource {
        device: name.into(),
        continuous,
        ..blank(backend)
    }
}

fn no_start(source: &AudioInputSource) -> Result<Session, Issue> {
    panic!("unexpected stream open: {source:?}")
}

fn advance(
    panel: &mut Panel,
    visible: bool,
    pad: Pad<'_>,
    start: impl FnOnce(&AudioInputSource) -> Result<Session, Issue>,
) -> Option<Issue> {
    if let Err(issue) = panel.sync_pad(pad, false) {
        return Some(issue);
    }
    panel.poll_with(visible, start)
}

fn tick(panel: &mut Panel, visible: bool, pad: Pad<'_>) {
    assert_eq!(advance(panel, visible, pad, no_start), None);
}

#[test]
fn gain_follows_an_endpoint_and_only_applies_on_request_without_reopening() {
    let mut panel = Panel::default();
    let mut a = input("Desk A", true);
    a.auto_gain = true;
    let b = input("Desk B", true);
    panel.edit(&a);
    panel.enable(&a, false);
    let worker = Worker::start(&mut panel, true, None, &a);
    assert!(worker.mailbox.auto_gain.load(Ordering::Acquire));
    panel.edit(&b);
    panel.restore_profile(std::slice::from_ref(&a), false);
    assert!(!panel.draft.auto_gain);
    panel.edit(&a);
    panel.draft.auto_gain = false;
    panel.restore_profile(std::slice::from_ref(&a), false);
    assert!(panel.draft.auto_gain);
    panel.draft.auto_gain = false;
    assert!(worker.mailbox.auto_gain.load(Ordering::Acquire));
    let mut off = a.clone();
    off.auto_gain = false;
    panel.enable(&off, false);
    tick(&mut panel, true, None);
    assert!(!worker.stopped());
    assert!(!worker.mailbox.auto_gain.load(Ordering::Acquire));
    assert_eq!(panel.source(), Some(&off));
    tick(&mut panel, true, Some((2, 7, &a)));
    assert!(worker.mailbox.auto_gain.load(Ordering::Acquire));
    assert!(!worker.stopped());
    panel.enable(&b, false);
    assert!(worker.stopped());
    assert!(panel.features().is_none());
}

struct Worker {
    mailbox: Arc<Mailbox>,
    band: Arc<AtomicU32>,
    status: mpsc::SyncSender<Result<(), Issue>>,
}

impl Worker {
    fn start(panel: &mut Panel, visible: bool, pad: Pad<'_>, expected: &AudioInputSource) -> Self {
        let (tx, status) = mpsc::sync_channel(1);
        let worker = Self {
            mailbox: Arc::default(),
            band: Arc::default(),
            status: tx,
        };
        let fault = advance(panel, visible, pad, |source| {
            assert_eq!(source, expected);
            Ok(Session {
                backend: source.backend,
                mailbox: Arc::clone(&worker.mailbox),
                selection: Arc::clone(&worker.band),
                status,
            })
        });
        assert_eq!(fault, None);
        assert!(Arc::ptr_eq(
            &panel.active.as_ref().unwrap().mailbox,
            &worker.mailbox
        ));
        assert!(!panel.releasing());
        assert_eq!(panel.source(), Some(expected));
        assert_eq!(panel.features(), None, "opening is not proof of PCM");
        worker
    }

    fn stopped(&self) -> bool {
        self.mailbox.stop.load(Ordering::Acquire)
    }

    fn publish(&self, level: f32) -> AudioFeatures {
        let frame = AudioFeatures {
            selected_level: level,
            ..AudioFeatures::default()
        };
        self.mailbox.publish(frame).unwrap();
        frame
    }
}

#[test]
fn closing_f8_only_ends_an_on_demand_monitor() {
    for (shelf, continuous) in [(true, false), (true, true), (false, true), (false, false)] {
        let mut panel = Panel::default();
        let source = input("Line In", continuous);
        panel.enable(&source, shelf);
        let worker = Worker::start(&mut panel, true, None, &source);
        let frame = worker.publish(0.5);
        tick(&mut panel, false, None);
        if shelf || continuous {
            assert!(!worker.stopped());
            assert_eq!(panel.modulation(), Some(frame));
            panel.stop();
        }
        assert!(worker.stopped());
        assert!(panel.releasing());
        assert_eq!(panel.modulation(), None);
        assert_eq!(panel.source(), None);
        worker.status.send(Ok(())).unwrap();
        tick(&mut panel, true, None);
        assert!(!panel.releasing());
    }
}

#[test]
fn cancelled_preview_never_opens_a_device() {
    let mut panel = Panel::default();
    panel.enable(&input("Mic", false), false);
    tick(&mut panel, false, None);
    tick(&mut panel, true, None);
    assert_eq!(panel.source(), None);
}

#[test]
fn continuous_pad_stays_warm_and_reuses_the_stream_without_modulating_when_off() {
    let mut panel = Panel::default();
    let source = input("Mixer", true);
    let pad = Some((3, 1, &source));
    let worker = Worker::start(&mut panel, false, pad, &source);
    let first = worker.publish(0.9);
    tick(&mut panel, false, pad);
    assert_eq!(panel.modulation(), Some(first));
    tick(&mut panel, false, None);
    assert!(panel.warm());
    let next = worker.publish(0.2);
    tick(&mut panel, false, None);
    assert_eq!(panel.features(), Some(next));
    assert_eq!(panel.modulation(), None);
    tick(&mut panel, false, pad);
    assert!(!worker.stopped());
    assert!(!panel.warm());
    assert_eq!(panel.modulation(), Some(next));
}

#[test]
fn on_demand_pad_releases_on_eject_even_with_f8_visible() {
    let mut panel = Panel::default();
    let source = input("Mixer", false);
    let pad = Some((3, 1, &source));
    let worker = Worker::start(&mut panel, true, pad, &source);
    worker.publish(0.7);
    tick(&mut panel, true, None);
    assert!(worker.stopped());
    assert_eq!(panel.source(), None);
    assert_eq!(panel.modulation(), None);
    assert!(!panel.warm());
}

#[test]
fn rapid_switch_waits_for_teardown_and_only_opens_the_last_requested_source() {
    let mut panel = Panel::default();
    let a = input("A", true);
    let b = input("B", false);
    let c = input("C", false);
    let first = Some((1, 0, &a));
    let last = Some((1, 2, &c));
    let old = Worker::start(&mut panel, false, first, &a);
    old.publish(0.7);
    tick(&mut panel, false, first);
    tick(&mut panel, false, Some((1, 1, &b)));
    assert!(old.stopped());
    assert_eq!(panel.modulation(), None);
    tick(&mut panel, false, last);
    assert_eq!(panel.source(), Some(&c));
    assert!(panel.releasing());
    assert_eq!(
        old.mailbox.publish(AudioFeatures::default()),
        Err(DEVICE_FAILED)
    );
    // A retiring worker's error must not eject the replacement pad.
    old.status.send(Err(DEVICE_FAILED)).unwrap();
    let current = Worker::start(&mut panel, false, last, &c);
    let frame = current.publish(0.3);
    tick(&mut panel, false, last);
    assert_eq!(panel.modulation(), Some(frame));
}

#[test]
fn stop_during_a_switch_cancels_the_pending_open_and_suppresses_the_held_pad() {
    let mut panel = Panel::default();
    let a = input("A", true);
    let b = input("B", true);
    let next = Some((1, 1, &b));
    let old = Worker::start(&mut panel, false, Some((1, 0, &a)), &a);
    tick(&mut panel, false, next);
    panel.stop();
    old.status.send(Ok(())).unwrap();
    tick(&mut panel, false, next);
    assert!(!panel.releasing());
    assert_eq!(panel.source(), None);
    tick(&mut panel, false, None);
    let _retry = Worker::start(&mut panel, false, next, &b);
}

#[test]
fn eject_before_a_pending_continuous_pad_opens_never_starts_it_in_the_background() {
    let mut panel = Panel::default();
    let first = input("A", false);
    let next = input("B", true);
    let worker = Worker::start(&mut panel, false, Some((1, 0, &first)), &first);
    tick(&mut panel, false, Some((1, 1, &next)));
    tick(&mut panel, false, None);
    worker.status.send(Ok(())).unwrap();
    tick(&mut panel, false, None);
    assert_eq!(panel.source(), None);
    assert!(!panel.releasing());
    assert!(!panel.warm());
}

#[test]
fn startup_failure_and_worker_disconnect_are_each_reported_once_per_pad_edge() {
    let mut panel = Panel::default();
    let source = input("Mixer", false);
    let pad = Some((1, 0, &source));
    assert_eq!(
        advance(&mut panel, false, pad, |_| Err(UNAVAILABLE)),
        Some(UNAVAILABLE)
    );
    assert_eq!(panel.issue, Some(UNAVAILABLE));
    tick(&mut panel, false, pad);
    tick(&mut panel, false, None);
    let worker = Worker::start(&mut panel, false, pad, &source);
    assert_eq!(panel.issue, None);
    worker.publish(1.0);
    tick(&mut panel, false, pad);
    drop(worker);
    assert_eq!(
        advance(&mut panel, false, pad, no_start),
        Some(DEVICE_FAILED)
    );
    assert_eq!(panel.modulation(), None);
    assert_eq!(panel.source(), None);
    tick(&mut panel, false, pad);
}

#[test]
fn invalid_pad_cannot_leave_a_previous_input_modulating() {
    let mut panel = Panel::default();
    let source = input("Mixer", true);
    let pad = Some((1, 0, &source));
    let worker = Worker::start(&mut panel, false, pad, &source);
    worker.publish(1.0);
    tick(&mut panel, false, pad);
    let invalid = input("Bad\nName", true);
    let bad = Some((1, 1, &invalid));
    assert_eq!(
        advance(&mut panel, false, bad, no_start),
        Some(DEVICE_FAILED)
    );
    assert!(worker.stopped());
    assert_eq!(panel.modulation(), None);
    assert_eq!(panel.source(), None);
    worker.status.send(Ok(())).unwrap();
    tick(&mut panel, false, bad);
}

#[test]
fn stream_format_and_frequency_updates_do_not_require_a_restart() {
    let mut panel = Panel::default();
    let source = input("Mic", true);
    panel.set_band(BandSelection::High);
    panel.enable(&source, true);
    let worker = Worker::start(&mut panel, false, None, &source);
    assert_eq!(panel.driver_format(), None);
    assert_eq!(
        band_from_code(worker.band.load(Ordering::Acquire)),
        BandSelection::High
    );
    panel.set_band(BandSelection::Low);
    assert_eq!(
        band_from_code(worker.band.load(Ordering::Acquire)),
        BandSelection::Low
    );
    for band in [
        BandSelection::custom(45, 110),
        BandSelection::custom(1_250, 1_720),
        BandSelection::custom(20, 16_000),
        BandSelection::Mid,
        BandSelection::Auto,
    ] {
        panel.set_band(band);
        assert_eq!(band_from_code(worker.band.load(Ordering::Acquire)), band);
    }
    for (hz, frames) in [(44_100, 0), (96_000, 1024), (48_000, 256)] {
        worker.mailbox.set_stream_format(hz, frames);
        assert_eq!(panel.driver_format(), Some((hz, frames)));
    }
    panel.stop();
    assert_eq!(panel.driver_format(), None);
}

#[test]
fn polling_late_cannot_revive_a_stale_beat() {
    let mut panel = Panel::default();
    let source = input("Mic", true);
    panel.enable(&source, true);
    let worker = Worker::start(&mut panel, false, None, &source);
    worker.publish(1.0);
    // Simulate a suspended UI thread without pausing the test runner.
    let latest = &worker.mailbox.latest;
    latest.lock().unwrap().as_mut().unwrap().captured -= Duration::from_secs(2);
    tick(&mut panel, false, None);
    assert_eq!(panel.features(), None);
    assert_eq!(panel.modulation(), None);
    let fresh = worker.publish(0.2);
    tick(&mut panel, false, None);
    assert_eq!(panel.modulation(), Some(fresh));
}

#[cfg(target_os = "macos")]
#[test]
fn core_audio_scan_tracks_uids_and_only_manual_controls_may_prompt() {
    let mut panel = Panel::default();
    panel.discovered(Ok(Devices {
        entries: [("usb:1", "Booth"), ("usb:2", "Line")]
            .into_iter()
            .map(|(uid, label)| AudioDevice {
                backend: AudioInputBackend::CoreAudio,
                host: label.into(),
                name: uid.into(),
                label: label.into(),
            })
            .collect(),
        skipped: 0,
    }));
    assert_eq!(panel.profile().unwrap().display_name(), "Booth");
    panel.select(1);
    let profile = panel.profile().unwrap().clone();
    assert_eq!(profile.display_name(), "Line");
    assert_eq!(profile.device, "usb:2");
    assert!(!panel.may_prompt());
    panel.sync_pad(Some((3, 4, &profile)), false).unwrap();
    assert!(!panel.may_prompt());
    panel.enable(&profile, true);
    assert!(panel.may_prompt());
    panel.stop();
    assert!(!panel.may_prompt());
}

#[test]
fn rescan_does_not_substitute_another_device_for_a_missing_source() {
    let mut panel = Panel::default();
    let mixer = input("USB-Mixer", true);
    let list = |names: &[&str]| Devices {
        entries: names
            .iter()
            .map(|&name| AudioDevice {
                backend: mixer.backend,
                host: mixer.host.clone(),
                name: name.into(),
                label: name.into(),
            })
            .collect(),
        skipped: 0,
    };
    panel.edit(&mixer);
    panel.discovered(Err(UNAVAILABLE));
    assert!(panel.profile().is_none());
    panel.discovered(Ok(list(&[])));
    assert!(panel.profile().is_none());
    panel.discovered(Ok(list(&["Built-in"])));
    assert!(panel.issue.is_some() && panel.profile().is_none());
    assert_eq!(panel.draft.device, mixer.device);
    panel.discovered(Ok(list(&["Built-in", "USB-Mixer"])));
    assert_eq!(panel.selected, 1);
    assert_eq!(panel.profile(), Some(&mixer));
    panel.discovered(Ok(list(&["Built-in"])));
    assert!(panel.profile().is_none());
    panel.select(0);
    assert_eq!(panel.profile().unwrap().device, "Built-in");
    assert!(panel.issue.is_none() && panel.source().is_none());
}

#[cfg(windows)]
#[test]
fn scanning_and_editing_never_retarget_or_start_a_stream() {
    let mut panel = Panel::default();
    assert!(panel.draft.continuous);
    assert_eq!(panel.profile(), None);
    let mixer = input("Mixer", true);
    let mic = input("Mic", false);
    let (tx, result) = mpsc::sync_channel(1);
    panel.scanner = Some(Scanner { result, deadline: Instant::now() + Duration::from_secs(10) });
    panel.edit(&mixer);
    assert!(
        tx.send(Err(SCAN_TIMEOUT)).is_err(),
        "stale scanner was not discarded"
    );
    tick(&mut panel, true, None);
    assert_eq!(panel.profile(), Some(&mixer));
    panel.enable(&mixer, true);
    let worker = Worker::start(&mut panel, false, None, &mixer);
    panel.edit(&mic);
    panel.discovered(parse_devices(
        b"[dshow @ 1] \"Mixer\" (audio)\n[dshow @ 2] \"Mic\" (audio)",
    ));
    assert_eq!(panel.selected, 1);
    assert_eq!(panel.profile(), Some(&mic));
    panel.select(0);
    assert_eq!(panel.profile().unwrap().device, "Mixer");
    assert!(!panel.profile().unwrap().continuous);
    panel.draft.sample_rate_hz = 96_000;
    tick(&mut panel, true, None);
    assert_eq!(panel.source(), Some(&mixer));
    assert!(!worker.stopped());
}

#[test]
fn legacy_audio_profiles_cannot_open_an_unavailable_device() {
    let mut panel = Panel::default();
    for (backend, name, compiled) in [
        (
            AudioInputBackend::Asio,
            "USB",
            false,
        ),
        (
            AudioInputBackend::Jack,
            "server:port",
            false,
        ),
    ] {
        let mut source = blank(backend);
        source.device = name.into();
        panel.edit(&source);
        assert_eq!(panel.profile().is_some(), compiled);
        assert_eq!(panel.issue, (!compiled).then_some(BACKEND_UNAVAILABLE));
        if !compiled {
            let pad = Some((3, 5, &source));
            assert_eq!(
                advance(&mut panel, false, pad, no_start),
                Some(BACKEND_UNAVAILABLE)
            );
            tick(&mut panel, false, pad);
            tick(&mut panel, false, None);
        }
    }
    let mut asio = blank(AudioInputBackend::Asio);
    assert_eq!(
        (asio.sample_rate_hz, asio.buffer_ms, asio.buffer_frames),
        (0, 0, 0)
    );
    asio.sample_rate_hz = 96_000;
    asio.device = "USB".into();
    asio.channel_pair = 3;
    asio.buffer_frames = 128;
    panel.edit(&asio);
    panel.discovered(Ok(Devices {
        entries: ["Stereo", "USB"]
            .into_iter()
            .map(|name| AudioDevice {
                backend: asio.backend,
                host: asio.host.clone(),
                name: name.into(),
                label: name.into(),
            })
            .collect(),
        skipped: 0,
    }));
    assert_eq!(panel.selected, 1);
    assert_eq!(panel.draft, asio);
    panel.select(0);
    assert_eq!(panel.draft.channel_pair, 0);
    assert_eq!(panel.draft.sample_rate_hz, 0);
    assert_eq!(panel.draft.buffer_frames, 0);
    assert_eq!(panel.draft.buffer_ms, 0);
    assert_eq!(panel.draft.device, "Stereo");
    assert_eq!(panel.source(), None);
}

#[test]
fn confirmed_eject_allows_a_same_pad_retrigger_before_an_idle_tick() {
    let mut panel = Panel::default();
    let a = input("Desk", false);
    let pad = Some((3, 2, &a));
    let old = Worker::start(&mut panel, true, pad, &a);
    panel.acknowledge_eject();
    panel.stop();
    tick(&mut panel, true, pad);
    assert_eq!(panel.source(), Some(&a));
    assert!(old.stopped());
    old.status.send(Ok(())).unwrap();
    let current = Worker::start(&mut panel, true, pad, &a);
    drop(current);
    assert_eq!(
        advance(&mut panel, true, pad, no_start),
        Some(DEVICE_FAILED)
    );
    panel.acknowledge_eject();
    let _retry = Worker::start(&mut panel, true, pad, &a);
}

#[test]
fn a_pad_can_take_back_ownership_after_shelf_takeover_in_the_same_tick() {
    for changing_device in [false, true] {
        let mut panel = Panel::default();
        let a = input("Mixer", false);
        let b = input("Mic", true);
        let pad = Some((3, 2, &a));
        let first = Worker::start(&mut panel, true, pad, &a);
        panel.acknowledge_eject();
        panel.enable(if changing_device { &b } else { &a }, true);
        panel.sync_pad(pad, false).unwrap();
        assert_eq!(panel.source(), Some(&a));
        let active = if changing_device {
            assert!(first.stopped());
            first.status.send(Ok(())).unwrap();
            Worker::start(&mut panel, true, pad, &a)
        } else {
            tick(&mut panel, true, pad);
            first
        };
        panel.sync_pad(None, false).unwrap();
        assert!(active.stopped());
        assert_eq!(panel.source(), None);
    }
}

#[test]
fn double_hit_before_poll_silences_old_shelf_and_cancels_new_request() {
    let mut panel = Panel::default();
    let a = input("Mic", true);
    let b = input("Deck", true);
    panel.enable(&a, true);
    let old = Worker::start(&mut panel, true, None, &a);
    old.publish(0.8);
    tick(&mut panel, true, None);
    assert!(panel.modulation().is_some());
    panel.sync_pad(Some((4, 2, &b)), false).unwrap();
    assert!(old.stopped());
    assert_eq!(panel.modulation(), None);
    panel.sync_pad(None, false).unwrap();
    old.status.send(Ok(())).unwrap();
    tick(&mut panel, true, None);
    assert_eq!(panel.source(), None);
}

#[test]
fn soft_bypass_mutes_a_warm_pad_but_releases_an_on_demand_pad() {
    for continuous in [true, false] {
        let mut panel = Panel::default();
        let source = input("Deck", continuous);
        let pad = Some((3, 5, &source));
        let worker = Worker::start(&mut panel, false, pad, &source);
        worker.publish(1.0);
        tick(&mut panel, false, pad);
        for _ in 0..2 {
            panel.sync_pad(pad, true).unwrap();
            assert_eq!(panel.poll_with(false, no_start), None);
            assert_eq!(panel.modulation(), None);
            assert_eq!(worker.stopped(), !continuous);
            assert_eq!(panel.warm(), continuous);
        }
        if continuous {
            let fresh = worker.publish(0.1);
            tick(&mut panel, false, pad);
            assert_eq!(panel.modulation(), Some(fresh));
            assert!(!panel.warm());
        } else {
            worker.status.send(Ok(())).unwrap();
            let _resumed = Worker::start(&mut panel, false, pad, &source);
        }
    }
}

#[test]
fn a_bypassed_pad_supersedes_an_unrelated_shelf_without_opening() {
    for already_open in [true, false] {
        let mut panel = Panel::default();
        let shelf = input("Mic", true);
        let pad_source = input("Deck", false);
        let pad = Some((3, 1, &pad_source));
        panel.enable(&shelf, true);
        let previous = already_open.then(|| Worker::start(&mut panel, false, None, &shelf));
        panel.sync_pad(pad, true).unwrap();
        if let Some(previous) = previous {
            assert!(previous.stopped());
            previous.status.send(Ok(())).unwrap();
        }
        assert_eq!(panel.poll_with(false, no_start), None);
        assert_eq!(panel.source(), None);
        assert_eq!(panel.modulation(), None);
        let _resumed = Worker::start(&mut panel, false, pad, &pad_source);
    }
}

#[test]
fn hard_stop_or_device_fault_during_bypass_never_restarts_on_unbypass() {
    for fail in [false, true] {
        let mut panel = Panel::default();
        let a = input("Deck", true);
        let pad = Some((1, 0, &a));
        let worker = Worker::start(&mut panel, false, pad, &a);
        panel.sync_pad(pad, true).unwrap();
        if fail {
            drop(worker);
            assert_eq!(panel.poll_with(false, no_start), Some(DEVICE_FAILED));
        } else {
            panel.stop();
            assert!(worker.stopped());
            worker.status.send(Ok(())).unwrap();
        }
        panel.sync_pad(pad, true).unwrap();
        tick(&mut panel, false, pad);
        assert_eq!(panel.source(), None);
        panel.sync_pad(None, false).unwrap();
        let _retry = Worker::start(&mut panel, false, pad, &a);
    }
}

#[test]
fn closing_then_reopening_f8_in_one_tick_cancels_only_on_demand_tests() {
    for (shelf, continuous) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut panel = Panel::default();
        let source = input("Mixer", continuous);
        panel.enable(&source, shelf);
        assert_eq!(panel.close_monitor(), !shelf && !continuous);
        if shelf || continuous {
            let _active = Worker::start(&mut panel, true, None, &source);
        } else {
            tick(&mut panel, true, None);
            assert_eq!(panel.source(), None);
        }
    }
}

#[test]
fn same_coordinates_never_keep_a_different_source_profile() {
    let mut panel = Panel::default();
    let a = input("Mixer", true);
    let b = AudioInputSource {
        sample_rate_hz: 96_000,
        ..a.clone()
    };
    let worker = Worker::start(&mut panel, false, Some((3, 2, &a)), &a);
    worker.publish(1.0);
    tick(&mut panel, false, Some((3, 2, &a)));
    let pad = Some((3, 2, &b));
    tick(&mut panel, false, pad);
    assert!(worker.stopped());
    assert_eq!(panel.modulation(), None);
    worker.status.send(Ok(())).unwrap();
    let _replacement = Worker::start(&mut panel, false, pad, &b);
}


#[test]
fn changing_visual_range_keeps_the_sample_clock_without_replaying_old_modulation() {
    let mut panel = Panel::default();
    let source = input("Mixer", true);
    panel.enable(&source, true);
    let worker = Worker::start(&mut panel, false, None, &source);
    let mut raw = AudioFeatures {
        frames_processed: 144_000,
        tempo_frame: Some(143_000),
        bpm: Some(120.),
        tempo_confidence: 0.96,
        ..Default::default()
    };
    raw.music.sample_rate = 48_000;
    worker.mailbox.publish(raw).unwrap();
    tick(&mut panel, false, None);
    let sample = panel.metronome_sample().unwrap();
    assert_eq!(sample.0, raw);
    panel.set_band(BandSelection::Low);
    tick(&mut panel, false, None);
    assert_eq!(panel.metronome_sample(), Some(sample));
    assert!(panel.phrase_sample().is_none() && panel.modulation().is_none());
    panel.set_band(BandSelection::Auto);
    assert!(panel.features().is_none(), "must not resurrect a stale range");
    panel.set_band(BandSelection::High);

    // A loss of lock on an in-flight block is still authoritative.
    raw.frames_processed += 512;
    raw.tempo_frame = Some(0);
    raw.bpm = None;
    worker.mailbox.publish(raw).unwrap();
    tick(&mut panel, false, None);
    assert_eq!(panel.metronome_sample().unwrap().0.tempo_frame, Some(0));
    assert!(panel.features().is_none());

    raw.selection = BandSelection::High;
    worker.mailbox.publish(raw).unwrap();
    tick(&mut panel, false, None);
    assert_eq!(panel.phrase_sample().unwrap().0, raw);
    panel.latest.as_mut().unwrap().captured -= Duration::from_secs(5);
    assert!(panel.metronome_sample().is_none());
    worker.mailbox.publish(raw).unwrap();
    tick(&mut panel, false, None);
    assert!(panel.metronome_sample().is_some());
    panel.enable(&input("Replacement", true), true);
    assert!(panel.metronome_sample().is_none());
}

#[test]
fn changing_ranges_discards_pending_frames_and_applies_gain_once() {
    let mut panel = Panel::default();
    let source = input("Mixer", true);
    panel.enable(&source, true);
    let worker = Worker::start(&mut panel, false, None, &source);
    let first = BandSelection::custom(30, 110);
    let second = BandSelection::custom(850, 1_100);
    let frame = AudioFeatures {
        selected_level: 0.4, beat_pulse: 0.8, low: 0.2, mid: 0.4, high: f32::NAN,
        selection: first, ..Default::default()
    };
    panel.set_band(first);
    worker.mailbox.publish(frame).unwrap();
    panel.set_band(second);
    tick(&mut panel, true, None);
    assert!(panel.modulation().is_none());
    worker.mailbox.publish(AudioFeatures { selection: second, ..frame }).unwrap();
    tick(&mut panel, true, None);
    panel.sensitivity = 150;
    for _ in 0..5 {
        let f = panel.modulation().unwrap();
        assert_eq!([f.low, f.mid, f.high, f.selected_level, f.beat_pulse], [0.3, 0.6, 0., 0.6, 1.]);
        assert_eq!(panel.features().unwrap().selected_level, 0.4);
    }
    panel.sensitivity = 0;
    let f = panel.modulation().unwrap();
    assert_eq!([f.low, f.mid, f.high, f.selected_level, f.beat_pulse], [0.; 5]);
    assert!(!worker.stopped());
}

#[cfg(windows)]
#[test]
fn native_input_switch_ignores_stale_lists_and_keeps_endpoint_id_separate() {
    let mut panel = Panel::default();
    assert_eq!(panel.draft.backend, AudioInputBackend::Microphone);
    let (tx, result) = mpsc::sync_channel(1);
    panel.scanner = Some(Scanner { result, deadline: Instant::now() + Duration::from_secs(10) });
    panel.set_backend(AudioInputBackend::SystemOutput);
    assert!(tx.send(Err(DEVICE_FAILED)).is_err());
    assert!(panel.source().is_none() && panel.profile().is_none());
    let backend = AudioInputBackend::SystemOutput;
    panel.discovered(Ok(Devices {
        entries: ["one", "two"].map(|name| AudioDevice {
            host: format!("DAC {name}"), label: name.into(), name: format!("id:{name}"), backend,
        }).to_vec(),
        skipped: 0,
    }));
    panel.select(1);
    assert_eq!(panel.profile().unwrap().display_name(), "DAC two");
    assert_eq!(panel.profile().unwrap().device, "id:two");
    panel.set_backend(AudioInputBackend::AppOutput);
    assert!(panel.devices.is_none() && panel.profile().is_none());
    tick(&mut panel, true, None);
    assert!(panel.source().is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn mac_output_renamed_pad_reuses_explicitly_opened_tap() {
    let mut source = blank(AudioInputBackend::AppOutput);
    source.device = "macos:app:com.example.dj".into();
    source.host = "DJ (com.example.dj)".into();
    let mut panel = Panel::default();
    panel.enable(&source, true);
    let worker = Worker::start(&mut panel, false, None, &source);
    let mut old = source.clone();
    old.host = "DJ".into();
    old.continuous = false;
    tick(&mut panel, false, Some((1, 0, &old)));
    assert!(!worker.stopped(), "a display name changed, not the route");
    assert_eq!(panel.source(), Some(&old));
    tick(&mut panel, false, None);
    assert!(worker.stopped(), "pad's on-demand mode now applies");
}

#[cfg(target_os = "macos")]
#[test]
fn mac_output_manual_start_attaches_only_to_the_same_pending_route() {
    let mut source = blank(AudioInputBackend::SystemOutput);
    source.device = "macos:system".into();
    source.host = "System output".into();
    let mut panel = Panel::default();
    panel.enable(&source, true);
    panel.sync_pad(Some((1, 0, &source)), false).unwrap();
    assert!(panel.may_prompt(), "explicit start lost before first poll");
    let mut other = blank(AudioInputBackend::AppOutput);
    other.device = "macos:app:com.example.dj".into();
    other.host = "DJ".into();
    assert!(panel.sync_pad(Some((1, 1, &other)), false).is_err());
    assert_eq!(panel.source(), Some(&source));
    assert!(panel.may_prompt(), "an unarmed tap displaced the explicit start");
    assert!(panel.blocked(&other, true).is_some());
    panel.sync_pad(Some((1, 0, &source)), false).unwrap();
    assert!(panel.may_prompt());
    panel.stop();
    assert!(panel.sync_pad(Some((1, 1, &other)), false).is_err());
    assert!(!panel.may_prompt());
}

fn overdue(panel: &mut Panel) {
    panel
        .retiring
        .as_mut()
        .expect("expected a pending stop")
        .deadline = Instant::now();
}

fn system_tap() -> AudioInputSource {
    let mut source = blank(AudioInputBackend::SystemOutput);
    source.device = "macos:system".into();
    source.host = "Test speakers".into();
    source
}

#[test]
fn dropped_scan_cannot_spawn_more_calls_to_the_same_driver() {
    let panel = Panel::default();
    let backend = panel.draft.backend;
    let first = ScanPermit::claim(&panel.scan_slots, backend).unwrap();
    // Discarding a receiver does not terminate a blocked native call.
    let canceled = Scanner {
        result: mpsc::sync_channel(1).1,
        deadline: Instant::now(),
    };
    drop(canceled);
    for _ in 0..50 {
        assert!(matches!(
            ScanPermit::claim(&panel.scan_slots, backend),
            Err(SCAN_BUSY)
        ));
    }
    let different = ScanPermit::claim(&panel.scan_slots, AudioInputBackend::AppOutput).unwrap();
    drop(first);
    assert!(ScanPermit::claim(&panel.scan_slots, backend).is_ok());
    assert!(matches!(
        ScanPermit::claim(&panel.scan_slots, AudioInputBackend::AppOutput),
        Err(SCAN_BUSY)
    ));
    drop(different);
}

#[test]
fn overdue_scan_discards_late_device_selection_and_cannot_stop_audio() {
    let mut panel = Panel::default();
    let source = input("Active", true);
    panel.enable(&source, true);
    let worker = Worker::start(&mut panel, true, None, &source);
    let (tx, result) = mpsc::sync_channel(1);
    panel.scanner = Some(Scanner {
        result,
        deadline: Instant::now(),
    });
    let signal = worker.publish(0.61);
    tick(&mut panel, true, None);
    assert_eq!(panel.issue, Some(SCAN_STALLED));
    assert!(!panel.scanning() && panel.profile().is_none());
    assert!(tx
        .send(Ok(Devices {
            entries: vec![],
            skipped: 0
        }))
        .is_err());
    assert_eq!(panel.features(), Some(signal));
    assert!(!worker.stopped());
    let (tx, result) = mpsc::sync_channel(1);
    panel.scanner = Some(Scanner {
        result,
        deadline: Instant::now() + Duration::from_secs(8),
    });
    panel.issue = Some(DEVICE_FAILED);
    tx.send(Ok(Devices {
        entries: vec![],
        skipped: 0,
    }))
    .unwrap();
    tick(&mut panel, true, None);
    assert_eq!(
        panel.issue,
        Some(DEVICE_FAILED),
        "a new capture fault was cleared by an older scan"
    );
}



#[test]
fn same_family_release_timeout_kills_the_request_not_the_worker() {
    let mut panel = Panel::default();
    let a = input("First", true);
    let b = input("Second", false);
    let old = Worker::start(&mut panel, false, Some((1, 0, &a)), &a);
    let held = Some((1, 1, &b));
    tick(&mut panel, false, held);
    assert!(old.stopped());
    overdue(&mut panel);
    assert_eq!(
        advance(&mut panel, false, held, no_start),
        Some(waits::BUSY)
    );
    assert!(panel.waiting_on_driver());
    assert_eq!(panel.source(), None);
    assert!(!panel.releasing());
    for _ in 0..5 {
        tick(&mut panel, false, held);
    }
    assert_eq!(panel.parked.len(), 1);
    assert_eq!(panel.blocked(&a, false), Some(waits::BUSY));
    panel.set_backend(a.backend);
    panel.scan();
    assert!(!panel.scanning());
    old.status.send(Ok(())).unwrap();
    tick(&mut panel, false, held);
    assert!(!panel.waiting_on_driver());
    assert!(panel.source().is_none(), "late ACK opened an old request");
    tick(&mut panel, false, None);
    let _next = Worker::start(&mut panel, false, held, &b);
}

#[test]
fn backup_tap_survives_a_stuck_input_and_its_late_fault() {
    let mut panel = Panel::default();
    let mic = input("Stalled", true);
    panel.enable(&mic, true);
    let old = Worker::start(&mut panel, true, None, &mic);
    old.publish(0.91);
    let tap = system_tap();
    panel.enable(&tap, true);
    tick(&mut panel, true, None);
    assert!(old.stopped() && panel.releasing());
    overdue(&mut panel);
    let backup = Worker::start(&mut panel, true, None, &tap);
    assert_eq!(panel.parked.len(), 1);
    assert_eq!(
        old.mailbox.publish(AudioFeatures::default()),
        Err(DEVICE_FAILED)
    );
    panel.enable(&mic, true);
    assert_eq!(panel.source(), Some(&tap));
    let frame = backup.publish(0.35);
    old.status.send(Err(DEVICE_FAILED)).unwrap();
    tick(&mut panel, true, None);
    assert!(panel.parked.is_empty());
    assert_eq!(panel.features(), Some(frame));
    assert!(!backup.stopped());
    assert_eq!(panel.blocked(&mic, false), None);
}

#[test]
fn stopping_during_a_stalled_switch_never_opens_the_backup() {
    let mut panel = Panel::default();
    let old_source = input("Stalled", true);
    panel.enable(&old_source, true);
    let old = Worker::start(&mut panel, true, None, &old_source);
    panel.enable(&system_tap(), true);
    panel.stop();
    overdue(&mut panel);
    tick(&mut panel, true, None);
    assert!(panel.waiting_on_driver());
    assert_eq!(panel.source(), None);
    assert_eq!(panel.features(), None);
    drop(old);
    tick(&mut panel, true, None);
    assert!(!panel.waiting_on_driver());
    assert!(panel.parked.is_empty());
    assert_eq!(panel.source(), None);
}

#[cfg(windows)]
#[test]
fn stalled_hardware_cannot_reopen_through_another_windows_driver() {
    let mut panel = Panel::default();
    let old_source = input("USB", true);
    panel.enable(&old_source, true);
    let _old = Worker::start(&mut panel, true, None, &old_source);
    panel.stop();
    overdue(&mut panel);
    tick(&mut panel, true, None);
    for backend in [
        AudioInputBackend::Microphone,
        AudioInputBackend::Asio,
        AudioInputBackend::DirectShow,
    ] {
        assert!(panel.driver_busy(backend));
    }
    assert!(!panel.driver_busy(AudioInputBackend::AppOutput));
}


#[cfg(target_os = "macos")]
#[test]
fn mac_output_on_demand_bypass_is_stable_and_never_grants_a_second_open() {
    for pending in [false, true] {
        let mut panel = Panel::default();
        let mut source = system_tap();
        source.continuous = false;
        let pad = Some((2, 4, &source));
        panel.enable(&source, true);
        let worker = (!pending).then(|| Worker::start(&mut panel, false, pad, &source));
        for _ in 0..64 {
            panel.sync_pad(pad, true).expect("a held bypass is not a new press");
            assert_eq!(panel.poll_with(false, no_start), None);
            assert_eq!(panel.observed_pad, Some((2, 4)));
            assert!(panel.resume_on_unbypass);
            assert!(panel.source().is_none() && !panel.may_prompt());
            assert!(panel.modulation().is_none());
        }
        if let Some(worker) = worker {
            assert!(worker.stopped());
            worker.status.send(Ok(())).unwrap();
        }
        assert!(panel.sync_pad(pad, false).is_err(), "unbypass cannot reopen an output");
        panel.acknowledge_eject();
        tick(&mut panel, false, None);
        assert!(!panel.may_prompt());
        panel.enable(&source, true);
        let restarted = Worker::start(&mut panel, false, pad, &source);
        assert!(!restarted.stopped());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_output_after_f8_close_requires_an_explicit_arm_for_on_demand_only() {
    for continuous in [false, true] {
        let mut panel = Panel::default();
        let mut source = system_tap();
        source.continuous = continuous;
        panel.enable(&source, false);
        let worker = Worker::start(&mut panel, true, None, &source);
        assert_eq!(panel.close_monitor(), !continuous);
        let problem = panel.blocked(&source, true);
        assert_eq!(problem.is_some(), !continuous);
        if let Some(issue) = problem {
            assert!(!issue.0.contains("F8") && !issue.1.contains("F8"));
            assert!(worker.stopped());
            worker.status.send(Ok(())).unwrap();
            panel.enable(&source, true);
            assert!(!panel.close_monitor());
            assert!(panel.blocked(&source, true).is_none());
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn unarmed_output_cannot_steal_mic_or_discard_a_renamed_warm_tap() {
    let mut panel = Panel::default();
    let mic = input("uid-12", true);
    panel.enable(&mic, true);
    let worker = Worker::start(&mut panel, true, None, &mic);
    let tap = system_tap();
    assert!(panel.blocked(&tap, true).is_some());
    assert!(panel.sync_pad(Some((3, 1, &tap)), false).is_err());
    assert!(!worker.stopped() && panel.source() == Some(&mic));
    assert!(panel.blocked(&tap, false).is_none());
    panel.enable(&tap, true);
    assert!(panel.blocked(&tap, true).is_none());
    worker.status.send(Ok(())).unwrap();
    let current = Worker::start(&mut panel, true, None, &tap);
    let mut renamed = tap.clone();
    renamed.host = "New name".into();
    let pad = Some((2, 0, &renamed));
    panel.sync_pad(pad, true).unwrap();
    assert!(panel.warm() && !current.stopped());
    panel.sync_pad(pad, false).unwrap();
    tick(&mut panel, true, pad);
    assert!(!current.stopped());
    assert_eq!(panel.source(), Some(&renamed));
    panel.stop();
    assert!(panel.blocked(&tap, true).is_some());
}

fn deferred(
    p: &mut Panel, target: &AudioInputSource, shelf: bool,
) -> mpsc::SyncSender<Result<Devices, Issue>> {
    let (tx, result) = mpsc::sync_channel(1);
    p.pending_switch = Some(switching::Check {
        input: target.clone(),
        from_shelf: shelf,
        scanner: Scanner { result, deadline: Instant::now() + Duration::from_secs(8) },
    });
    tx
}

fn listing(p: &AudioInputSource) -> Devices {
    Devices {
        entries: vec![AudioDevice { backend: p.backend, host: p.host.clone(),
            name: p.device.clone(), label: p.display_name().to_owned() }],
        skipped: 0,
    }
}

#[test]
fn missing_switch_target_preserves_active_worker_and_old_audio_pad() {
    let mut panel = Panel::default();
    let old = input("Mixer", true);
    let target = input("New input", false);
    let pad = Some((1, 2, &old));
    let worker = Worker::start(&mut panel, true, pad, &old);
    panel.edit(&target);
    let tx = deferred(&mut panel, &target, false);
    assert!(panel.poll_switch().is_none());
    tx.send(Ok(listing(&old))).unwrap();
    assert!(matches!(panel.poll_switch(), Some(Err(_))));
    assert_eq!(panel.source(), Some(&old));
    assert_eq!(panel.observed_pad, Some((1, 2)));
    assert!(!worker.stopped());
    assert!(panel.checking().is_none());
}

#[test]
fn cancel_or_close_test_invalidates_late_replies() {
    let mut panel = Panel::default();
    let old = input("Mixer", true);
    let target = input("New input", false);
    panel.enable(&old, true);
    let worker = Worker::start(&mut panel, true, None, &old);
    panel.edit(&target);
    let tx = deferred(&mut panel, &target, false);
    assert!(!panel.close_monitor());
    assert!(tx.send(Ok(listing(&target))).is_err());
    assert!(!worker.stopped());
    let tx = deferred(&mut panel, &target, true);
    assert!(!panel.close_monitor());
    tx.send(Ok(listing(&target))).unwrap();
    assert_eq!(panel.poll_switch(), Some(Ok((target.clone(), true))));
    assert!(!worker.stopped());
    let tx = deferred(&mut panel, &target, true);
    panel.stop();
    assert!(tx.send(Ok(listing(&target))).is_err());
    assert!(panel.poll_switch().is_none());
    assert!(worker.stopped());
}

#[test]
fn failed_open_offers_previous_input_without_auto_restart() {
    let mut panel = Panel::default();
    let old = input("Mixer", true);
    let target = input("Second", false);
    panel.enable(&old, true);
    let worker = Worker::start(&mut panel, true, None, &old);
    panel.enable(&target, false);
    worker.status.send(Ok(())).unwrap();
    assert_eq!(panel.poll_with(true, |_| Err(DEVICE_FAILED)), Some(DEVICE_FAILED));
    assert_eq!(panel.reconnect_option(), Some(&old));
    assert!(panel.source().is_none());
    assert_eq!(panel.poll_with(true, |_| panic!("unexpected restart")), None);
    panel.stop();
    assert!(panel.reconnect_option().is_none());
}

#[test]
fn browsing_audio_pages_never_selects_another_endpoint_or_resets_edits() {
    let source = input("One", true);
    let mut panel = Panel::default();
    // input() builds DirectShow fixtures on Windows; the live panel defaults
    // to WASAPI and correctly rejects late lists from a different backend.
    panel.set_backend(source.backend);
    panel.discovered(Ok(Devices {
        entries: ["One", "Two", "Three", "Four", "Five", "Six", "Seven"]
            .into_iter()
            .map(|name| AudioDevice {
                backend: source.backend,
                host: source.host.clone(),
                name: name.into(),
                label: name.into(),
            })
            .collect(),
        skipped: 0,
    }));
    assert_eq!(panel.profile(), Some(&source));
    panel.draft.sample_rate_hz = 96_000;
    panel.draft.set_buffer_samples(256);
    let edited = panel.draft.clone();
    panel.browse(3);
    assert_eq!(panel.page_start(), 3);
    panel.browse(6);
    assert_eq!(panel.page_start(), 6);
    panel.browse(42);
    assert_eq!(panel.page_start(), 6);
    assert_eq!(panel.profile(), Some(&edited));
    assert_eq!(panel.selected, 0);
    panel.select(6);
    assert_eq!(panel.profile().unwrap().device, "Seven");
}

#[test]
fn selecting_an_endpoint_restores_clock_buffer_mode_gain() {
    let mut a = input("A", false);
    a.auto_gain = true;
    a.sample_rate_hz = 96_000;
    a.set_buffer_samples(256);
    let mut panel = Panel::default();
    panel.edit(&input("A", true));
    panel.restore_profile(std::slice::from_ref(&a), false);
    assert_eq!(panel.draft, a);
}

#[test]
fn monitor_survives_visual_band_changes_but_expires_with_the_audio_sample() {
    let mut panel = Panel::default();
    let source = input("Mixer", false);
    panel.enable(&source, false);
    let worker = Worker::start(&mut panel, true, None, &source);
    let mut analyzer = InputAnalyzer::new(48_000, 1);
    let signal = analyzer.process(&mut [-0.5, 0.5], &worker.mailbox);
    worker.mailbox.publish(signal).unwrap();
    tick(&mut panel, true, None);
    assert!(panel.testing());
    let ttl = panel.metronome_with_ttl().unwrap().2;
    assert_eq!(ttl, SIGNAL_TTL);
    panel.set_band(BandSelection::Low);
    assert!(panel.modulation().is_none());
    assert_eq!(panel.input_levels(), Some((0.5, 0.5)));
    panel.latest.as_mut().unwrap().captured -= ttl;
    assert_eq!(panel.input_levels(), None);
}
