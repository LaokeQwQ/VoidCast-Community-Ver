use super::*;

fn profile(device: &str) -> Profile {
    Profile {
        backend: Backend::DirectShow,
        device: device.into(),
        host: String::new(),
        sample_rate_hz: 48000,
        buffer_ms: 50,
        buffer_frames: 0,
        channel_pair: 0,
        auto_gain: false,
        continuous: true,
    }
}

#[test]
fn an_audio_pad_never_displaces_a_picture_or_an_existing_binding() {
    let mut ws = StudioWorkspace::new();
    assert_eq!(audio_destination(&ws), None);
    ws.select_deck(1);
    ws.set_track_role(3, TrackRole::Audio).unwrap();
    assert!(!picture_layer(&ws, 3));
    ws.select_clip_for_preview(3, 15).unwrap();
    assert_eq!(audio_destination(&ws), Some((3, 15)));
    let input = profile("Desk send");
    ws.assign_slot_audio(3, 15, input.clone()).unwrap();
    assert_eq!(audio_destination(&ws), Some((3, 10)));
    assert!(ws.active_audio_input().is_none());
    ws.unbind_audio_source(&input);
    assert_eq!(audio_destination(&ws), Some((3, 15)));
    ws.toggle_slot_persistent(3, 15).unwrap();
    assert_eq!(audio_destination(&ws), Some((3, 10)));
}

#[test]
fn rebind_requires_selecting_a_placeholder_in_this_deck() {
    let mut ws = StudioWorkspace::new();
    ws.select_deck(1);
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    let input = profile("Microphone");
    ws.assign_slot_audio(1, 10, input.clone()).unwrap();
    ws.unbind_audio_source(&input);
    ws.select_clip_for_preview(0, 10).unwrap();
    assert_eq!(audio_destination(&ws), Some((1, 11)));
    ws.select_deck(0);
    assert!(audio_destination(&ws).is_none_or(|(_, c)| c < DECK_COLUMNS));
}

#[cfg(target_os = "macos")]
#[test]
fn core_audio_shows_the_local_name_and_analysis_settings() {
    let mut source = profile("private:uid");
    source.backend = Backend::CoreAudio;
    source.host = "Booth".into();
    assert_eq!(source.display_name(), "Booth");
    for rate in [44_100, 48_000, 96_000] {
        source.sample_rate_hz = rate;
        for ms in [10, 20, 50, 100, 250, 500] {
            source.buffer_ms = ms;
            assert!(source.valid());
            let details = source_details(&source, true);
            let samples = rate * u32::from(ms) / 1000;
            assert!(
                details.contains("CoreAudio") && details.contains(&format!("{samples} samples"))
            );
            assert!(!details.contains(&source.device));
        }
    }
    source.continuous = false;
    assert!(source_details(&source, false).contains("按需"));
}

#[test]
fn shelf_and_inspector_reflect_enabled_gain_in_both_languages() {
    let mut source = profile("Booth");
    for (english, label) in [(false, "自动增益"), (true, "Auto gain")] {
        source.auto_gain = false;
        let plain = source_details(&source, english);
        source.auto_gain = true;
        assert_eq!(
            source_details(&source, english),
            format!("{plain} · {label}")
        );
    }
}

#[test]
fn audio_text_distinguishes_driver_periods_and_server_owned_formats() {
    let mut source = profile("USB");
    let label = source_details(&source, false);
    assert!(label.contains("2400 samples") && label.contains("48 kHz"));
    source.backend = Backend::Jack;
    let label = source_details(&source, true);
    assert!(label.contains("JACK") && !label.contains("kHz") && !label.contains("ms"));
    source.backend = Backend::Asio;
    source.channel_pair = 3;
    source.buffer_frames = 256;
    source.continuous = false;
    let label = source_details(&source, false);
    assert!(label.contains("7/8") && label.contains("256 samples") && label.contains("按需"));
}

#[test]
fn input_samples_show_auto_or_a_real_clock_not_a_placeholder() {
    let mut source = profile("Booth");
    source.set_buffer_samples(0);
    source.set_input_rate(0);
    for english in [false, true] {
        let label = source_details(&source, english);
        assert!(label.contains(if english { "Auto" } else { "自动" }));
        assert!(!label.contains("0 kHz") && !label.contains(" ms"));
    }
    #[cfg(windows)]
    {
        source.backend = Backend::Microphone;
        source.buffer_ms = 20;
        source.sample_rate_hz = 48_000;
        assert_eq!(requested_samples(&source, None), None);
        assert_eq!(requested_samples(&source, Some(44_100)), Some(882));
        assert!(draft_format(&source, true, Some(44_100)).contains("882 samples"));
        assert!(!draft_format(&source, true, Some(44_100)).contains("pending"));
        assert_eq!(requested_samples(&source, Some(96_000)), Some(1920));
        source.set_buffer_samples(256);
        assert_eq!(requested_samples(&source, Some(96_000)), Some(256));
    }
}

#[test]
fn active_stream_shows_only_the_observed_format_and_never_advertises_zero_samples() {
    let mut source = profile("Mixer");
    #[cfg(windows)]
    {
        source.backend = Backend::Microphone;
    }
    source.buffer_ms = 20;
    source.sample_rate_hz = 48_000;
    let active = source_details_at(&source, true, Some((44_100, 1024)));
    assert!(active.contains("44100 Hz") && active.contains("1024 samples"));
    assert!(
        !active.contains("48 kHz")
            && !active.contains("pending")
            && !active.contains("882 samples")
    );
    let unknown = source_details_at(&source, true, Some((44_100, 0)));
    assert!(unknown.contains("44100 Hz") && !unknown.contains("samples"));
    assert_eq!(
        source_details_at(&source, true, Some((0, 0))),
        source_details(&source, true)
    );
}
