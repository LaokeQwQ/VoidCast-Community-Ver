use super::*;

#[test]
fn scan_metadata_prioritizes_default_and_disambiguates_without_showing_ids() {
    let records = [
        Some(("{0.0.0}.A".into(), "USB DAC".into())),
        Some(("{0.0.0}.C".into(), " Stage 1 ".into())),
        Some(("{0.0.0}.B".into(), "USB DAC".into())),
        None,
        Some(("bad\nid".into(), "Monitor".into())),
        Some(("x".repeat(513), "Monitor".into())),
    ];
    let result = arrange(
        AudioInputBackend::SystemOutput,
        Some("{0.0.0}.B"),
        records.into_iter(),
    );
    assert_eq!(result.skipped, 3);
    assert_eq!(result.entries.len(), 3);
    assert_eq!(result.entries[0].name, "{0.0.0}.B");
    assert_eq!(result.entries[0].host, "USB DAC");
    assert_eq!(result.entries[1].label, "Stage 1");
    assert_ne!(result.entries[0].label, result.entries[2].label);
    assert!(result.entries.iter().all(|d| !d.label.contains("{0.")));
}

#[test]
fn endpoint_flow_never_substitutes_an_input_for_an_output() {
    assert_eq!(flow(AudioInputBackend::Microphone).unwrap(), eCapture);
    assert_eq!(flow(AudioInputBackend::SystemOutput).unwrap(), eRender);
    assert!(scan(AudioInputBackend::DirectShow).is_err());
}

#[test]
fn input_samples_use_the_open_engine_clock_and_zero_requests_native() {
    let mut source: AudioInputSource = serde_json::from_str(
        r#"{"backend":"microphone","host":"Deck","device":"USB","sample_rate_hz":48000,"buffer_ms":20}"#,
    ).unwrap();
    assert_eq!(duration(&source, 44_100), 200_000);
    source.set_buffer_samples(441);
    assert!(source.valid());
    assert_eq!(duration(&source, 44_100), 100_000);
    assert_eq!(duration(&source, 48_000), 91_875);
    source.set_buffer_samples(0);
    assert_eq!(duration(&source, 96_000), 0);
}

#[test]
fn cancelled_requests_never_reach_com_or_the_audio_service() {
    for backend in [
        AudioInputBackend::SystemOutput,
        AudioInputBackend::Microphone,
    ] {
        let mut source = AudioInputSource {
            backend,
            device: "{0.0.0.00000000}.{12345678-1234-4321-8345-000000000000}".into(),
            host: "Studio".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        };
        let mailbox = Mailbox::default();
        mailbox.stop.store(true, Ordering::Release);
        let selection = AtomicU32::new(0);
        assert_eq!(capture(&source, &mailbox, &selection), Ok(()));
        assert!(mailbox.latest.lock().unwrap().is_none());
        assert_eq!(mailbox.format.load(Ordering::Acquire), 0);
        source.channel_pair = 1;
        assert!(capture(&source, &mailbox, &selection).is_err());
        source.channel_pair = 0;
        source.buffer_frames = 64;
        assert!(capture(&source, &mailbox, &selection).is_err());
    }
}
