//! Exercise the real input filters and routing together using generated PCM.
//! A latched sample timestamp must count exactly once across UI refreshes.
use super::*;
use std::f32::consts::TAU;
use voidcast_native::audio_analysis::AudioAnalyzer;

fn listen(
    hz: u32,
    secs: f32,
    band: BeatBand,
    mut sample: impl FnMut(f32) -> f32,
) -> Vec<MusicalHit> {
    let mut a = AudioAnalyzer::new(hz, 1);
    let control = BeatResponse {
        band,
        ..Default::default()
    };
    let mut hits = Vec::new();
    let mut last = 0;
    let mut start = 0;
    let frames = (secs * hz as f32) as usize;
    let mut buf = [0.; 1024];
    for n in [192, 512, 128, 384, 1024, 256].into_iter().cycle() {
        let size = n.min(frames - start);
        for (j, out) in buf[..size].iter_mut().enumerate() {
            *out = sample((start + j) as f32 / hz as f32);
        }
        let raw = a.process_mono(&buf[..size]);
        if let Some(hit) = control.hit(&raw).filter(|e| e.frame > last) {
            assert!(hit.frame <= raw.frames_processed && hit.power > 0.);
            let view = control.route(&raw);
            assert!(view.music.routed && view.beat && view.beat_pulse > 0.);
            last = hit.frame;
            hits.push(hit);
        }
        start += size;
        if start == frames {
            break;
        }
    }
    hits
}

fn kick(x: f32) -> f32 {
    let phase = 47. * x + 102. * 0.021 * (1. - (-x / 0.021).exp());
    (TAU * phase).sin() * (-x / 0.061).exp()
}

#[test]
fn kick_keeps_weak_backbeats_over_sustained_sub_and_varying_midrange() {
    for (hz, bpm) in [(44_100, 92.), (48_000, 200.), (96_000, 128.)] {
        let step = 60. / bpm;
        let hits = listen(hz, 1. + 7. * step + 0.26, BeatBand::Kick, |t| {
            let bed = 0.16 * (TAU * 59. * t).sin()
                + (0.045 + 0.045 * (TAU * 3.41 * t).sin()) * (TAU * 650. * t).sin();
            if t < 1. {
                return bed;
            }
            let x = t - 1.;
            let amp = if ((x / step) as usize).is_multiple_of(2) {
                0.50
            } else {
                0.05
            };
            bed + amp * kick(x % step)
        });
        let times = hits
            .iter()
            .map(|e| e.frame as f32 / hz as f32)
            .filter(|&s| s > 0.8)
            .collect::<Vec<_>>();
        assert_eq!(times.len(), 8, "{hz} Hz: {times:?}");
        for (i, stamp) in times.iter().enumerate() {
            let lag = stamp - (1. + i as f32 * step);
            assert!((-0.001..0.075).contains(&lag), "{hz} Hz: {times:?}");
        }
    }
}

#[test]
fn automatic_routing_leaves_space_for_the_kick_then_follows_the_new_phrase() {
    for lane in [BeatBand::Vocal, BeatBand::Bass] {
        let hits = listen(48_000, 5.45, BeatBand::Auto, |t| {
            if !(0.5..2.5).contains(&t) && t < 3.5 {
                return 0.;
            }
            let x = t % 0.5;
            if t < 2.5 {
                return 0.36 * kick(x);
            }
            if x > 0.3 {
                return 0.;
            }
            let v = if lane == BeatBand::Vocal {
                (TAU * 625. * x).sin() * 0.45
                    + (TAU * 1270. * x).sin() * 0.32
                    + (TAU * 2020. * x).sin() * 0.19
            } else {
                (TAU * 195. * x).sin()
            };
            v * 0.28 * (x / 0.042).min(1.) * (1. - x / 0.3)
        });
        let bands = hits.iter().map(|h| h.band).collect::<Vec<_>>();
        assert_eq!(bands, [[BeatBand::Kick; 4], [lane; 4]].concat());
    }
}

#[test]
fn steady_hiss_never_drives_a_train_of_kick_hits() {
    let mut seed = 37u32;
    let hits = listen(48_000, 4., BeatBand::Kick, |_| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32 as f32 / i32::MAX as f32) * 0.08
    });
    assert!(!hits.iter().any(|e| e.frame >= 48_000), "{hits:?}");
}

fn transient(lane: usize, attack: f32) -> AudioFeatures {
    let mut raw = AudioFeatures {
        frames_processed: 48_000,
        ..Default::default()
    };
    raw.music.sample_rate = 48_000;
    raw.music.events[lane] = 46_560;
    raw.music.levels[lane] = attack;
    raw.music.peaks[lane] = attack;
    raw.music.attacks[lane] = attack;
    raw.music.accents[lane] = 0.81;
    raw
}

#[test]
fn group_and_instrument_meters_route_only_their_own_onsets() {
    use BeatBand::*;
    let lanes = [
        (Drum, MusicFrame::DRUM, AudioBand::Low),
        (Inst, MusicFrame::INST, AudioBand::Mid),
        (Vocal, MusicFrame::VOCAL, AudioBand::Mid),
        (Bass, MusicFrame::BASS, AudioBand::Low),
    ];
    for (band, lane, audio_band) in lanes {
        let raw = transient(lane, 0.12);
        let control = BeatResponse {
            band,
            ..Default::default()
        };
        let routed = control.route(&raw);
        assert_eq!(routed.selected_band, audio_band);
        assert!(routed.music.routed && !raw.music.routed);
        assert!(routed.beat_pulse > 0.5 && routed.selected_level > 0.5);
        assert_eq!(routed.music.events, raw.music.events);
        for (other, index, _) in lanes {
            assert_eq!(routed.music.accents[index] > 0., index == lane);
            let other = BeatResponse {
                band: other,
                ..control
            };
            assert_eq!(other.hit(&raw).is_some(), index == lane);
        }
        let silent = BeatResponse {
            sensitivity: 0,
            ..control
        };
        assert_eq!(silent.hit(&raw), None);
        let muted = silent.route(&raw);
        assert_eq!(muted.music.accents, [0.; MusicFrame::COUNT]);
        assert_eq!((muted.selected_level, muted.beat_pulse), (0., 0.));
    }
}

#[test]
fn adaptive_trim_and_gate_are_independent_and_leave_room_for_quiet_attacks() {
    let i = MusicFrame::KICK;
    let adaptive = BeatResponse {
        band: BeatBand::Kick,
        ..Default::default()
    };
    let manual_gate = BeatResponse {
        auto_threshold: false,
        threshold: 30,
        ..adaptive
    };
    let quiet = transient(i, 0.018);
    let dry = BeatResponse {
        auto_sensitivity: false,
        ..manual_gate
    };
    assert_eq!(dry.measure(&quiet).gain, 1.);
    assert_eq!(dry.measure(&quiet).threshold, 0.30);
    assert_eq!(dry.hit(&quiet), None);
    assert!(manual_gate.hit(&quiet).is_some());
    assert!(BeatResponse {
        auto_threshold: true,
        ..dry
    }
    .hit(&quiet)
    .is_some());
    assert!(adaptive.hit(&quiet).is_some());
    // A small fluctuation following a loud strike is gated. The same
    // amplitude is a valid note once the local crest has settled.
    let mut ghost = quiet;
    ghost.music.peaks[i] = 0.6;
    assert_eq!(adaptive.hit(&ghost), None);
    let mut bed = transient(i, 0.1);
    bed.music.peaks[i] = 0.22;
    let open = adaptive.measure(&bed);
    bed.music.floors[i] = 0.095;
    assert!(adaptive.measure(&bed).threshold > open.threshold * 2.);
    assert!(adaptive.hit(&bed).is_some());
    for attack in [0.0, 0.0003, 0.002, f32::INFINITY, f32::NAN] {
        let hiss = transient(i, attack);
        assert_eq!(adaptive.hit(&hiss), None);
        assert_eq!(adaptive.route(&hiss).selected_level, 0.);
    }
}

#[test]
fn song_prefers_real_kicks_and_never_upgrades_a_hat_to_a_downbeat() {
    use MusicFrame as M;
    let control = BeatResponse::default();
    let kit = BeatResponse {
        band: BeatBand::Drum,
        ..control
    };
    let mut raw = transient(M::DRUM, 0.4);
    raw.music.events[M::HATS] = raw.music.events[M::DRUM];
    raw.music.attacks[M::HATS] = 0.4;
    raw.music.events[M::SNARE] = raw.music.events[M::HATS];
    raw.music.attacks[M::SNARE] = 0.08;
    assert_eq!(control.hit(&raw), None);
    assert_eq!(kit.hit(&raw).unwrap().band, BeatBand::Drum);
    raw.music.attacks[M::SNARE] = 0.38;
    assert_eq!(control.hit(&raw).unwrap().band, BeatBand::Drum);
    for (i, band) in [
        (M::INST, BeatBand::Inst),
        (M::VOCAL, BeatBand::Vocal),
        (M::KICK, BeatBand::Kick),
    ] {
        raw.music.events[i] = raw.music.events[M::DRUM];
        raw.music.attacks[i] = 0.12;
        raw.music.peaks[i] = 0.12;
        raw.music.accents[i] = 0.82;
        assert_eq!(control.hit(&raw).unwrap().band, band);
    }
    // A rejected kick cannot steal a valid phrase or reserve the next beat.
    raw.music.accents[M::KICK] = 0.;
    assert_eq!(control.hit(&raw).unwrap().band, BeatBand::Vocal);
}

#[test]
fn stale_future_or_invalid_capture_stamps_are_not_replayed() {
    let mut raw = transient(MusicFrame::INST, 0.45);
    let control = BeatResponse {
        band: BeatBand::Inst,
        ..Default::default()
    };
    for stamp in [0, 48_001, 38_000, u64::MAX] {
        raw.music.events[MusicFrame::INST] = stamp;
        assert_eq!(control.hit(&raw), None);
    }
    raw.music.events[MusicFrame::INST] = 47_998;
    for rate in [0, 7_999, 192_001] {
        raw.music.sample_rate = rate;
        assert_eq!(control.hit(&raw), None);
    }
}

#[test]
fn old_show_names_keep_their_exact_filter_and_new_ones_round_trip() {
    for (name, band) in [
        ("kick", BeatBand::Kick),
        ("snare", BeatBand::Snare),
        ("hats", BeatBand::Hats),
        ("drum", BeatBand::Drum),
        ("inst", BeatBand::Inst),
    ] {
        let json = format!(r#"{{"band":"{name}","low_hz":45,"high_hz":140,"sensitivity":75}}"#);
        let settings: BeatResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(settings.band, band);
        assert!(settings.valid() && !settings.auto_sensitivity && settings.auto_threshold);
        assert_eq!(
            serde_json::to_string(&settings.band).unwrap(),
            format!("\"{name}\"")
        );
    }
}

#[test]
fn automatic_gain_does_not_turn_melodic_bleed_into_three_full_sends() {
    let control = BeatResponse::default();
    for lead in [MusicFrame::INST, MusicFrame::BASS, MusicFrame::VOCAL] {
        let mut raw = transient(lead, 0.42);
        for lane in [MusicFrame::INST, MusicFrame::BASS, MusicFrame::VOCAL] {
            if lane != lead {
                raw.music.peaks[lane] = 0.014;
                raw.music.levels[lane] = 0.014;
                raw.music.attacks[lane] = 0.014;
                raw.music.events[lane] = raw.music.events[lead];
                raw.music.accents[lane] = 0.79;
            }
        }
        assert_eq!(index(control.hit(&raw).unwrap().band), lead);
        let routed = control.route(&raw);
        for lane in [MusicFrame::INST, MusicFrame::BASS, MusicFrame::VOCAL] {
            assert_eq!(routed.music.accents[lane] > 0., lane == lead);
        }
    }
    // Conversely, the same small onset *is* valid when it is the lead.
    assert!(control.hit(&transient(MusicFrame::VOCAL, 0.014)).is_some());
}

#[test]
fn explicit_kit_can_follow_cymbal_rolls_without_forcing_song_mode_to_hit() {
    let hats = |t: f32| {
        if t < 0.375 {
            return 0.;
        }
        let x = t % 0.125;
        0.14 * ((TAU * 9210. * t).sin() + (TAU * 7040. * t).sin()) * (-110. * x).exp()
    };
    let kit = listen(48_000, 2.375, BeatBand::Drum, hats);
    let auto = listen(48_000, 2.375, BeatBand::Auto, hats);
    assert!((13..=16).contains(&kit.len()), "{kit:?}");
    assert!(auto.len() <= 1, "{auto:?}");
}

#[test]
fn quiet_line_in_and_dead_air_do_not_share_a_threshold() {
    for band in [BeatBand::Kick, BeatBand::Drum, BeatBand::Auto] {
        let hits = listen(48_000, 4., band, |t| {
            let gain = if t < 1. {
                0.0008
            } else if t < 3. {
                0.018
            } else {
                0.
            };
            gain * kick(t % 0.5)
        });
        assert_eq!(hits.len(), 4, "{band:?} {hits:?}");
        for (i, hit) in hits.iter().enumerate() {
            let error = hit.frame as f32 / 48_000. - (i as f32 * 0.5 + 1.);
            assert!((0.0..0.075).contains(&error), "{band:?} {hit:?}");
        }
    }
}

#[test]
fn capture_open_rejects_weak_line_steps_without_closing_the_first_loud_hit() {
    let mut seed = 0x30du32;
    let uniform = move |_: f32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        0.0208 * (seed as i32 as f32 / i32::MAX as f32)
    };
    for band in [
        BeatBand::Auto,
        BeatBand::Drum,
        BeatBand::Inst,
        BeatBand::Bass,
        BeatBand::Vocal,
    ] {
        let noise = listen(48_000, 1.25, band, uniform);
        assert!(noise.is_empty(), "{band:?} {noise:?}");
        let hum = listen(48_000, 1.25, band, |t| 0.004 * (TAU * 50. * t).sin());
        assert!(hum.is_empty(), "{band:?} {hum:?}");
    }
    let hits = listen(48_000, 0.5, BeatBand::Auto, |t| 0.36 * kick(t));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].band, BeatBand::Kick);
}
