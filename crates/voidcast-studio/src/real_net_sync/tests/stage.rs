//! Pure in-memory StageLinQ fixtures. Delays are simulated without sleeping.
use super::*;

fn source() -> IpAddr {
    IpAddr::from([192, 0, 2, 10])
}

fn ingest(state: &mut HubState, raw: &[u8], ip: IpAddr) {
    let packet = parse_stagelinq_packet(raw).unwrap();
    state.apply_stage_frame(packet, ip, discovery_token(raw));
}

fn property(state: &mut HubState, key: &str, value: &str) {
    let packet = build_stagelinq_statemap_packet(&format!("/Engine/Deck1/{key}"), value);
    ingest(state, &packet, source());
}

fn beat(state: &mut HubState, bpm: f32) {
    state.apply_stagelinq_event(
        StageLinQPacket::BeatInfo {
            deck: 1,
            bpm,
            beat: 42.25,
        },
        source(),
    );
}

fn discover(state: &mut HubState, id: u8, action: &str) {
    let mut raw = b"airD".to_vec();
    raw.extend([id; 16]);
    for s in ["Player", action, "Engine OS", "4.0.1"] {
        write_utf16be_len_prefixed(&mut raw, s);
    }
    raw.extend(51337u16.to_be_bytes());
    ingest(state, &raw, source());
}

fn playing() -> HubState {
    let mut state = fixture_state();
    property(
        &mut state,
        "Track/SongName",
        r#"{"type":8,"string":"Test A"}"#,
    );
    property(&mut state, "CurrentBPM", r#"{"type":1,"value":129.5}"#);
    property(
        &mut state,
        "Track/ArtistName",
        r#"{"type":8,"value":"Artist A"}"#,
    );
    property(&mut state, "Play", r#"{"type":0,"value":true}"#);
    property(
        &mut state,
        "ExternalMixerVolume",
        r#"{"type":1,"state":0.75}"#,
    );
    let d = &state.decks[0];
    assert_eq!(d.track_title, "Test A");
    assert_eq!(d.track_artist, "Artist A");
    assert_eq!(d.effective_bpm, 129.5);
    assert_eq!(d.fader_volume, 0.75);
    assert!(d.on_air && d.playing);
    state
}

#[test]
fn malformed_or_unrelated_envelopes_never_claim_a_number() {
    let mut state = playing();
    let original = state.decks[0].clone();
    let seen = state.deck_seen;
    for (key, raw) in [
        ("CurrentBPM", r#"{"type":8,"value":133}"#),
        ("CurrentBPM", r#"{"value":"126"}"#),
        ("CurrentBPM", r#"{"value":123,"state":142}"#),
        ("Play", r#"{"type":0,"value":"true"}"#),
        ("Play", r#"{"unrelated":true}"#),
        ("ExternalMixerVolume", "NaN"),
        ("ExternalMixerVolume", "4.5"),
        ("Track/SongName", r#"{"type":8,"artist":"Other"}"#),
        ("Track/SongName", r#"{"string":false}"#),
        ("Track/SongName", r#"{"string":"x\u0000y"}"#),
        ("Track/ArtistName", r#"{"string":"xx""#),
    ] {
        let packet = build_stagelinq_statemap_packet(&format!("/Engine/Deck1/{key}"), raw);
        ingest(&mut state, &packet, IpAddr::from([192, 0, 2, 15]));
        assert_eq!(state.decks[0], original, "{key}: {raw}");
        assert_eq!(state.deck_seen, seen);
    }
}

#[test]
fn steady_beats_preserve_delta_updates_and_respect_explicit_stops() {
    let mut state = playing();
    let epoch = state.decks[0].source_epoch;
    for _ in 0..5 {
        state.deck_seen[0] = Some(Instant::now() - DECK_TTL / 2);
        beat(&mut state, 127.0);
        let d = &state.decks[0];
        assert_eq!(d.source_epoch, epoch);
        assert_eq!(d.track_title, "Test A");
        assert!(d.playing && d.on_air);
    }
    property(&mut state, "Play", "false");
    property(&mut state, "ExternalMixerVolume", "0");
    beat(&mut state, 127.);
    assert!(!state.decks[0].on_air && !state.decks[0].playing);
    property(&mut state, "Track/SongName", "  test a  ");
    assert_eq!(state.decks[0].track_artist, "Artist A");
    assert_eq!(state.decks[0].track_bpm, 127.);
    property(&mut state, "Track/SongName", "ÉTÉ");
    property(&mut state, "CurrentBPM", "128");
    property(&mut state, "Track/SongName", "été");
    assert_eq!(state.decks[0].track_bpm, 128.);
}

#[test]
fn a_title_change_clears_stale_bpm_artist_and_position() {
    let mut state = playing();
    beat(&mut state, 121.5);
    property(&mut state, "Track/ArtistName", "Artist A");
    property(&mut state, "CurrentBPM", "121.5");
    property(&mut state, "Track/SongName", "Test B");
    let d = &state.decks[0];
    assert_eq!(d.track_title, "Test B");
    assert!(d.track_artist.is_empty());
    assert_eq!((d.track_bpm, d.effective_bpm), (0., 0.));
    assert_eq!((d.beat_number, d.beat_in_bar), (0, 1));
    assert!(d.playing && d.on_air);
}

#[test]
fn independent_metadata_accepts_every_order_on_initial_or_replacement_load() {
    let fields = [
        ("Track/SongName", "Test B"),
        ("Track/ArtistName", "Artist B"),
        ("CurrentBPM", "131"),
    ];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [2, 0, 1],
        [1, 2, 0],
        [2, 1, 0],
    ] {
        for mut state in [fixture_state(), playing()] {
            for i in order {
                let (key, value) = fields[i];
                property(&mut state, key, value);
            }
            let d = &state.decks[0];
            assert_eq!(d.track_title, "Test B");
            assert_eq!(d.track_artist, "Artist B", "{order:?}");
            assert_eq!(d.effective_bpm, 131., "{order:?}");
            property(&mut state, "Track/SongName", "Test C");
            assert!(state.decks[0].track_artist.is_empty());
            assert_eq!(state.decks[0].effective_bpm, 0.);
        }
    }
}

#[test]
fn an_old_state_change_or_current_beat_cannot_label_the_next_song() {
    let mut state = playing();
    property(&mut state, "Track/ArtistName", "Correction");
    property(&mut state, "CurrentBPM", "120");
    let old = Instant::now() - STAGE_METADATA_BURST * 2;
    state.stage_metadata[0].bpm_changed = Some(old);
    state.stage_metadata[0].artist_changed = Some(old);
    beat(&mut state, 120.);
    property(&mut state, "Track/SongName", "Test B");
    assert_eq!(state.decks[0].track_bpm, 0.);
    assert!(state.decks[0].track_artist.is_empty());

    property(&mut state, "Track/SongName", r#"{"type":8,"string":""}"#);
    beat(&mut state, 130.);
    assert_eq!(state.decks[0].track_bpm, 0.);
    assert!(!state.decks[0].playing);
    property(&mut state, "CurrentBPM", "140");
    property(&mut state, "Track/SongName", "Test B");
    assert_eq!(state.decks[0].track_bpm, 140.);
}

#[test]
fn exit_quarantines_late_packets_and_reconnect_gets_a_new_epoch() {
    let mut state = playing();
    let first = state.decks[0].source_epoch;
    let hello = "DISCOVERER_HOWDY_";
    let exit = "DISCOVERER_EXIT_";
    discover(&mut state, 1, hello);
    discover(&mut state, 1, hello);
    assert_eq!(state.decks[0].source_epoch, first);
    assert!(state.decks[0].playing);
    discover(&mut state, 1, exit);
    let clock = state.master_bpm;
    beat(&mut state, 102.);
    property(&mut state, "Play", "true");
    assert_eq!(state.decks[0], LiveDjDeck::empty(1));
    assert_eq!(state.master_bpm, clock);
    discover(&mut state, 2, hello);
    property(&mut state, "Track/SongName", "Test B");
    let second = state.decks[0].source_epoch;
    assert!(second > first);
    assert!(!state.decks[0].on_air && !state.decks[0].playing);
    discover(&mut state, 1, exit);
    assert_eq!(state.decks[0].source_epoch, second);
    discover(&mut state, 3, hello);
    assert_eq!(state.decks[0], LiveDjDeck::empty(1));
    beat(&mut state, 111.);
    assert!(state.decks[0].source_epoch > second);
    assert!(state.decks[0].track_title.is_empty());
}

#[test]
fn expired_same_ip_reclaims_only_a_clean_session_even_between_snapshots() {
    let mut state = playing();
    let first = state.decks[0].source_epoch;
    state.deck_seen[0] = Some(Instant::now() - DECK_TTL * 2);
    beat(&mut state, 118.);
    let second = state.decks[0].source_epoch;
    assert!(second > first);
    assert!(state.decks[0].track_title.is_empty());
    assert!(!state.decks[0].on_air && !state.decks[0].playing);

    let packet = parse_prolink_packet(&fixture_master_packet(1)).unwrap();
    state.apply_prolink_event(packet.clone(), source());
    let third = state.decks[0].source_epoch;
    assert!(third > second);
    state.apply_prolink_event(packet.clone(), source());
    assert_eq!(state.decks[0].source_epoch, third);
    state.deck_seen[0] = Some(Instant::now() - DECK_TTL * 2);
    state.apply_prolink_event(packet, source());
    assert!(state.decks[0].source_epoch > third);
}

#[test]
fn active_stream_renews_its_identity_but_never_an_exit_tombstone() {
    let mut state = playing();
    let first = state.decks[0].source_epoch;
    let hello = "DISCOVERER_HOWDY_";
    discover(&mut state, 1, hello);
    for _ in 0..4 {
        let old = Instant::now() - DECK_TTL / 2;
        state.stage_devices[0].as_mut().unwrap().seen = old;
        state.deck_seen[0] = Some(old);
        beat(&mut state, 117.);
        assert!(state.stage_devices[0].as_ref().unwrap().seen > old);
        assert!(state.decks[0].playing && state.decks[0].on_air);
        assert_eq!(state.decks[0].source_epoch, first);
    }
    discover(&mut state, 2, hello);
    beat(&mut state, 118.);
    assert!(state.decks[0].source_epoch > first);
    assert!(!state.decks[0].playing && !state.decks[0].on_air);
    let exit = "DISCOVERER_EXIT_";
    discover(&mut state, 2, exit);
    let closed = Instant::now() - DECK_TTL / 2;
    state.stage_devices[0].as_mut().unwrap().seen = closed;
    beat(&mut state, 115.);
    discover(&mut state, 2, exit);
    assert_eq!(state.stage_devices[0].as_ref().unwrap().seen, closed);
    assert_eq!(state.decks[0], LiveDjDeck::empty(1));
    state.stage_devices[0].as_mut().unwrap().seen = Instant::now() - DECK_TTL * 2;
    beat(&mut state, 112.);
    assert_eq!(state.decks[0].track_bpm, 112.);
    assert_eq!(state.decks[0].model, "Engine OS");
}

#[test]
fn unknown_title_does_not_invent_a_stop_or_prevent_a_real_restart() {
    let mut state = fixture_state();
    property(&mut state, "Play", "true");
    property(&mut state, "Track/SongName", "");
    beat(&mut state, 135.);
    assert!(state.decks[0].playing && !state.decks[0].on_air);
    assert_eq!(state.decks[0].fader_volume, 1.);
    assert_eq!(state.decks[0].track_bpm, 135.);
    property(&mut state, "Track/SongName", "Known");
    property(&mut state, "Track/SongName", "");
    beat(&mut state, 136.);
    assert!(!state.decks[0].playing);
    assert_eq!(state.decks[0].track_bpm, 0.);
    property(&mut state, "Play", "true");
    beat(&mut state, 121.);
    assert_eq!(state.decks[0].track_bpm, 121.);
    assert!(state.decks[0].track_title.is_empty());
}
