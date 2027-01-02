use super::*;
use std::net::{IpAddr, Ipv4Addr};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn ntsc_omits_only_the_two_illegal_labels_and_round_trips_all_minute_boundaries() {
    let r = Rate::NtscDf;
    for minute in 0u16..1440 {
        let (h, m) = ((minute / 60) as u8, (minute % 60) as u8);
        for f in 0..=2 {
            let frame = Frame::new(r, h, m, 0, f);
            if minute % 10 != 0 && f < 2 {
                assert!(frame.is_none());
            } else {
                assert_eq!(frame.unwrap().label(), (h.into(), m.into(), 0, f.into()));
            }
        }
        let before = Frame::new(r, h, m, 59, 29).unwrap();
        let next = before.advance(1);
        let min = u32::from(minute + 1) % 1440;
        assert_eq!(
            next.label(),
            (min / 60, min % 60, 0, if min % 10 == 0 { 0 } else { 2 })
        );
    }
    assert_eq!(r.day(), 2_589_408);
    assert_eq!(r.millis(17_982), 599_999);
    assert_eq!(
        Frame::new(r, 0, 0, 59, 29).unwrap().advance(1).to_string(),
        "00:01:00;02"
    );
}

#[test]
fn lock_requires_timed_progress_freezes_on_loss_and_never_uses_local_clock() {
    let start = Instant::now();
    let mut follow = Follower::default();
    assert_eq!(follow.position(start), None);
    follow.select(Source::ArtNet, start);
    let mut clock = Clock::default();
    let zero = Frame::new(Rate::Pal, 0, 0, 0, 0).unwrap();
    for n in 1..=3 {
        let t = start + ms(u64::from(n) * 40);
        clock.observe(zero.advance(n), t, 1);
        follow.update(clock.last, t);
        assert_eq!(follow.position(t).is_some(), n == 3);
    }
    let (pos, id) = follow.position(start + ms(120)).unwrap();
    assert_eq!(pos, 120);
    assert_eq!(follow.position(start + ms(240)), Some((pos, id)));
    clock.observe(zero.advance(3), start + ms(300), 1);
    follow.update(clock.last, start + ms(300));
    assert_eq!(follow.status(start + ms(370)), Status::Lost);
    assert!(follow.position(start + ms(370)).is_none());
    assert_eq!(follow.frame(), Some(zero.advance(3)));
    for n in 4..=6 {
        let t = start + ms(350 + u64::from(n) * 40);
        clock.observe(zero.advance(n), t, 1);
        follow.update(clock.last, t);
        assert_eq!(follow.position(t).is_some(), n == 6);
    }
    assert_ne!(follow.position(start + ms(590)).unwrap().1, id);
    follow.update(None, start + ms(610));
    assert_eq!(follow.status(start + ms(610)), Status::Lost);
    follow.update(clock.last, start + ms(611));
    assert!(follow.position(start + ms(611)).is_none());
    follow.select(Source::Local, start + ms(620));
    assert!(follow.frame().is_none());
}

#[test]
fn discontinuities_cannot_dispatch_skipped_or_reversed_frames() {
    let mut clock = Clock::default();
    let start = Instant::now();
    let zero = Frame::new(Rate::Thirty, 0, 0, 0, 0).unwrap();
    use Status::*;
    for (i, (n, expected)) in [
        (1, Acquiring),
        (2, Acquiring),
        (3, Locked),
        (5, Jump),
        (6, Jump),
        (7, Locked),
        (6, Reverse),
        (5, Reverse),
        (4, Reverse),
        (5, Acquiring),
        (6, Acquiring),
        (7, Locked),
        (4000, Jump),
        (4001, Jump),
        (4002, Locked),
    ]
    .into_iter()
    .enumerate()
    {
        clock.observe(zero.advance(n), start + ms(i as u64 * 33), 1);
        assert_eq!(clock.last.unwrap().state, expected);
    }
    let late = start + ms(500);
    clock.observe(Frame::new(Rate::Pal, 0, 1, 1, 1).unwrap(), late, 1);
    assert_eq!(clock.last.unwrap().state, Jump);
    for n in 0..=20 {
        clock.observe(zero.advance(n), late, 1);
        assert_ne!(clock.last.unwrap().state, Locked);
    }
}

#[test]
fn midnight_is_continuous_but_manual_reacquire_rejects_cached_frames() {
    for r in [Rate::Film, Rate::Pal, Rate::NtscDf, Rate::Thirty] {
        let start = Instant::now();
        let mut follow = Follower::default();
        follow.select(Source::LtcLeft, start);
        let mut clock = Clock::default();
        let frame = Frame::new(r, 23, 59, 59, r.nominal() as u8 - 3).unwrap();
        let mut old_epoch = None;
        for n in 0..=6 {
            let t = start + ms(1 + r.millis(n.into()));
            clock.observe(frame.advance(n), t, 1);
            follow.update(clock.last, t);
            match n {
                2 => old_epoch = Some(follow.position(t).unwrap().1),
                3 => {
                    assert_eq!(follow.frame().unwrap().label(), (0, 0, 0, 0));
                    assert_eq!(
                        follow.position(t),
                        Some((r.millis(r.day().into()), old_epoch.unwrap()))
                    );
                    follow.select(Source::LtcLeft, t);
                    follow.update(clock.last, t);
                    assert_eq!(follow.status(t), Status::Waiting);
                }
                6 => {
                    let unlocked = follow.position(t).unwrap();
                    assert_ne!(unlocked.1, old_epoch.unwrap());
                    follow.set_delay_ms(150);
                    assert_ne!(follow.position(t).unwrap().1, unlocked.1);
                    assert_eq!(follow.apply_delay(80), 0);
                    assert_eq!(follow.apply_delay(155), 5);
                    follow.set_delay_ms(-3000);
                    assert_eq!(follow.apply_delay(100), 2100);
                }
                _ => assert_eq!(follow.position(t), None),
            }
        }
    }
}

#[test]
fn art_timecode_checks_opcode_version_rate_stream_and_sender_isolation() {
    let start = Instant::now();
    let a = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let b = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let mut packet = *b"Art-Net\0\0\x97\0\x0e\0\0\x06\x05\x04\x03\x01";
    let mut input = ArtInput::default();
    input.receive(&packet[..18], a, start);
    for (index, bad) in [
        (0, 0),
        (9, 0x50),
        (11, 13),
        (13, 1),
        (14, 25),
        (15, 60),
        (16, 60),
        (17, 24),
        (18, 4),
    ] {
        let mut invalid = packet;
        invalid[index] = bad;
        input.receive(&invalid, a, start);
    }
    assert!(input.snapshot().is_none());
    input.receive(&packet, a, start);
    assert_eq!(input.snapshot().unwrap().1.frame.to_string(), "03:04:05:06");
    packet[14] += 1;
    input.receive(&packet, b, start + ms(20));
    assert_eq!(input.snapshot().unwrap().0, a);
    input.receive(&packet, a, start + ms(40));
    packet[14] += 1;
    input.receive(&packet, a, start + ms(80));
    assert_eq!(input.snapshot().unwrap().1.state, Status::Locked);
    input.receive(&packet, b, start + ms(400));
    assert_eq!(input.snapshot().unwrap().0, b);
    assert_eq!(input.snapshot().unwrap().1.state, Status::Acquiring);
}

#[test]
fn quarter_frames_compensate_forward_latency_and_full_frame_only_locates() {
    let mut mtc = MidiReader::default();
    let out = Latest::default();
    let start = Instant::now();
    let full = [0xf0, 0x7f, 0x7f, 1, 1, 0x22, 25, 58, 10, 0xf7];
    mtc.receive(&full, start, &out);
    assert_eq!(out.read().unwrap().state, Status::Locate);
    assert_eq!(out.read().unwrap().frame.to_string(), "02:25:58:10");
    let mut ts = start;
    for n in 0..3 {
        for v in [10 + n * 2, 0x10, 0x2a, 0x33, 0x49, 0x51, 0x62, 0x72] {
            ts += ms(10);
            mtc.receive(&[0xf1, v], ts, &out);
            mtc.receive(&[0x90, 0x02, 0x7f], ts, &out);
        }
    }
    assert_eq!(out.read().unwrap().state, Status::Locked);
    assert_eq!(out.read().unwrap().frame.to_string(), "02:25:58:16");
    mtc.receive(&[0xf1, 0x60], ts + ms(10), &out);
    assert_eq!(out.read().unwrap().state, Status::Jump);
    for v in [0x72, 0x62, 0x51, 0x49, 0x33, 0x2a, 0x10, 10] {
        ts += ms(10);
        mtc.receive(&[0xf1, v], ts, &out);
    }
    assert_eq!(out.read().unwrap().state, Status::Reverse);
    assert_eq!(out.read().unwrap().frame.to_string(), "02:25:58:10");
    mtc.receive(&[0xfc], ts, &out);
    assert_eq!(out.read().unwrap().state, Status::Lost);
}

pub(super) fn ltc_pcm(rate: Rate, hz: u32, reverse: bool) -> Vec<f32> {
    let fps = if rate == Rate::NtscDf {
        30_000. / 1001.
    } else {
        f64::from(rate.nominal())
    };
    ltc_pcm_at(rate, hz, reverse, fps, 8)
}

fn ltc_pcm_at(rate: Rate, hz: u32, reverse: bool, fps: f64, count: u32) -> Vec<f32> {
    let mut stream = Vec::new();
    let first = Frame::new(rate, 1, 2, 3, 8).unwrap();
    for n in 0..count {
        let (h, m, s, f) = first.advance(n).label();
        let mut data = [false; 64];
        for (offset, value) in [(48, h), (32, m), (16, s), (0, f)] {
            for bit in 0..4 {
                data[offset + bit] = (value % 10) & (1 << bit) != 0;
                data[offset + 8 + bit] = (value / 10) & (1 << bit) != 0;
            }
        }
        data[10] = rate == Rate::NtscDf;
        stream.extend(data);
        stream.extend("0011111111111101".bytes().map(|x| x == b'1'));
    }
    if reverse {
        stream.reverse();
    }
    stream.push(false);
    let mut level = -0.14;
    let mut pcm = Vec::new();
    for (i, bit) in stream.iter().enumerate() {
        for half in 0..=1 {
            if half == 0 || *bit {
                level = -level;
            }
            let until = ((i * 2 + half + 1) as f64 * f64::from(hz) / (fps * 160.)).round() as usize;
            while pcm.len() / 2 < until {
                pcm.extend([0., level]);
            }
        }
    }
    pcm
}

#[test]
fn ltc_decodes_biphase_from_selected_pcm_channel_across_uneven_buffers() {
    for r in [Rate::Film, Rate::Pal, Rate::NtscDf, Rate::Thirty] {
        for hz in [16_000, 44_100, 48_000, 96_000] {
            for reverse in [false, true] {
                let mut decoder = PcmReader::default();
                let port = LtcPort::default();
                let start = Instant::now();
                let pcm = ltc_pcm(r, hz, reverse);
                assert!(port.select(Some(1)).is_none());
                let mut pos = 0;
                for chunk in pcm.chunks(2 * 137) {
                    pos += chunk.len() / 2;
                    let ts = start + Duration::from_secs_f64(pos as f64 / f64::from(hz));
                    decoder.process_at(chunk, 2, hz, &port, ts);
                }
                let sample = port.select(Some(1)).expect("valid LTC input");
                assert_eq!(sample.frame.rate, r);
                assert_eq!(
                    sample.state,
                    if reverse {
                        Status::Reverse
                    } else {
                        Status::Locked
                    }
                );
                assert_eq!(
                    sample.frame.label(),
                    (1, 2, 3, if reverse { 9 } else { 15 })
                );
                assert!(port.select(Some(0)).is_none());
                decoder.process(&pcm, 2, hz, &port);
                assert!(port.select(Some(0)).is_none());
            }
        }
    }
}

#[test]
fn invalid_drop_frame_cancels_lock_and_does_not_count_as_the_next_run() {
    let start = Instant::now();
    let a = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut input = ArtInput::default();
    let mut packet = *b"Art-Net\0\0\x97\0\x0e\0\0\0\x3b\0\0\x02";
    for n in 0..3 {
        packet[14] = 27 + n;
        input.receive(&packet, a, start + ms(u64::from(n) * 33));
    }
    assert_eq!(input.snapshot().unwrap().1.state, Status::Locked);
    let before = input.snapshot().unwrap().1.epoch;
    packet[15] = 0;
    packet[16] = 1;
    for n in 0..=4 {
        packet[14] = n;
        input.receive(&packet, a, start + ms(90 + u64::from(n) * 33));
        let sample = input.snapshot().unwrap().1;
        assert_ne!(sample.epoch, before);
        assert_eq!(sample.state == Status::Locked, n == 4);
    }
}

#[test]
fn dropped_publication_cannot_retain_a_lock() {
    let mut clock = Clock::default();
    let start = Instant::now();
    let port = Latest::default();
    for i in 0..3 {
        clock.observe(
            Frame::new(Rate::Film, 0, 0, 0, i).unwrap(),
            start + ms(42 * u64::from(i)),
            1,
        );
    }
    port.send(clock.last);
    assert_eq!(port.read().unwrap().state, Status::Locked);
    let guard = port.value.lock().unwrap();
    clock.interrupt(Status::Lost);
    port.send(clock.last);
    drop(guard);
    assert!(port.read().is_none());
}

#[test]
fn ltc_reset_discards_previous_lock_before_silence_or_reacquisition() {
    let hz = 48_000;
    let port = LtcPort::default();
    let mut input = PcmReader::default();
    assert!(port.select(Some(1)).is_none());
    input.process(&ltc_pcm(Rate::Thirty, hz, false), 2, hz, &port);
    assert_eq!(port.select(Some(1)).unwrap().state, Status::Locked);
    input = PcmReader::default();
    input.process(&[0.; 64], 2, hz, &port);
    assert!(port.select(Some(1)).is_none());
}

#[test]
fn ltc_pulldown_keeps_full_numbering_without_long_set_drift() {
    for (base, label) in [(Rate::Film, "23.976"), (Rate::Thirty, "29.97 NDF")] {
        let fps = f64::from(base.nominal()) * 1000. / 1001.;
        for hz in [16_000, 44_100, 48_000, 96_000] {
            let start = Instant::now();
            let mut decoder = PcmReader::default();
            let port = LtcPort::default();
            port.select(Some(1));
            let pcm = ltc_pcm_at(base, hz, false, fps, 36);
            let mut pos = 0;
            let mut locked_run = None;
            for packet in pcm.chunks(274) {
                pos += packet.len() / 2;
                let at = start + Duration::from_secs_f64(pos as f64 / f64::from(hz));
                decoder.process_at(packet, 2, hz, &port, at);
                if let Some(s) = port.select(Some(1)).filter(|v| v.state == Status::Locked) {
                    assert_eq!(s.frame.rate.label(), label);
                    assert_eq!(*locked_run.get_or_insert(s.epoch), s.epoch);
                }
            }
            let sample = port.select(Some(1)).unwrap();
            assert_eq!(sample.state, Status::Locked);
            let r = sample.frame.rate;
            let minute = Frame::new(r, 0, 0, 59, r.nominal() as u8 - 1).unwrap().advance(1);
            assert_eq!(minute.to_string(), "00:01:00:00");
            assert_eq!(r.millis(u64::from(r.nominal()) * 3600), 3_603_600);
        }
    }
    for id in [4, 8, 9] {
        assert!(Rate::from_id(id).is_none());
    }
}

#[test]
fn art_sender_pin_never_substitutes_a_second_clock_and_requires_fresh_lock() {
    let start = Instant::now();
    let a = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let b = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let mut input = ArtInput::default();
    let mut follow = Follower::default();
    follow.select(Source::ArtNet, start);
    follow.set_delay_ms(75);
    let packet = |ff, hh| {
        let mut bytes = *b"Art-Net\0\0\x97\0\x0e\0\0\x00\x00\x00\x00\x01";
        bytes[14] = ff;
        bytes[17] = hh;
        bytes
    };
    for n in 0..=3u8 {
        let t = start + ms(u64::from(n) * 40);
        input.receive(&packet(n, 1), a, t);
        input.receive(&packet(n, 2), b, t);
    }
    let t = start + ms(121);
    assert_eq!(input.snapshot().unwrap().0, a);
    assert_eq!(input.senders().recent(t), vec![a, b]);
    follow.choose_art_sender(Some(b), t);
    let refresh = |clock: &mut Follower, input: &ArtInput, at| {
        let sample = clock.art_sample(input.snapshot(), &input.senders());
        clock.update(sample, at);
    };
    refresh(&mut follow, &input, t);
    assert_eq!(follow.status(t), Status::Waiting);
    for n in 4..=6u8 {
        let at = start + ms(u64::from(n) * 40);
        input.receive(&packet(n, 2), b, at);
        refresh(&mut follow, &input, at);
        assert_eq!(follow.position(at).is_some(), n == 6);
    }
    let old = follow.position(start + ms(241)).unwrap();
    assert_eq!(old.0, 7_200_240);
    assert_eq!(follow.delay_ms(), 75);
    for n in 4..=13u8 {
        let at = start + ms(260 + u64::from(n - 4) * 40);
        input.receive(&packet(n, 1), a, at);
        refresh(&mut follow, &input, at);
    }
    let later = start + ms(621);
    assert_eq!(input.snapshot().unwrap().1.state, Status::Locked);
    assert_eq!(follow.status(later), Status::Lost);
    assert_eq!(follow.position(later), None);
    assert_eq!(follow.art_sender(), Some(b));
    // Rebinding an interface must not quietly accept a different sender.
    refresh(&mut follow, &ArtInput::default(), later);
    assert_eq!(follow.art_sender(), Some(b));
    follow.choose_art_sender(None, later);
    refresh(&mut follow, &input, later);
    assert_eq!(follow.position(later), None);
    for n in 14..=16u8 {
        let at = start + ms(660 + u64::from(n - 14) * 40);
        input.receive(&packet(n, 1), a, at);
        refresh(&mut follow, &input, at);
    }
    let new = follow.position(start + ms(741)).unwrap();
    assert_ne!(new.1, old.1);
    assert_eq!(new.0, 3_600_640);
    assert!(input.senders().recent(start + ms(2900)).is_empty());
}

#[test]
fn art_sender_table_is_bounded_and_never_evicts_a_fresh_source() {
    let start = Instant::now();
    let mut input = ArtInput::default();
    let ip = |i| IpAddr::V4(Ipv4Addr::new(127, 0, 0, i));
    let mut bytes = *b"Art-Net\0\0\x97\0\x0e\0\0\x00\x00\x00\x00\x01";
    for i in 1..=40 {
        input.receive(&bytes, ip(i), start);
    }
    let table = input.senders();
    assert_eq!(table.recent(start).len(), 8);
    assert!(table.sample(ip(1)).is_some());
    assert!(table.sample(ip(40)).is_none());
    let later = start + ms(300);
    input.receive(&bytes, ip(40), later);
    assert!(input.senders().sample(ip(40)).is_some());
    bytes[14] = 25;
    input.receive(&bytes, ip(40), later + ms(40));
    assert_eq!(input.senders().sample(ip(40)).unwrap().state, Status::Jump);
    assert_ne!(input.senders().sample(ip(2)).unwrap().state, Status::Jump);
}
