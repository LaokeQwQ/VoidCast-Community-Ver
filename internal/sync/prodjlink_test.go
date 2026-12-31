package sync

import (
	"context"
	"encoding/binary"
	"errors"
	"math"
	"net"
	"reflect"
	"testing"
	"time"
)

func assertSyncNoscanType(t *testing.T, rt reflect.Type) {
	t.Helper()
	switch rt.Kind() {
	case reflect.Bool,
		reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64,
		reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr,
		reflect.Float32, reflect.Float64, reflect.Complex64, reflect.Complex128:
		return
	case reflect.Array:
		assertSyncNoscanType(t, rt.Elem())
	case reflect.Struct:
		for i := 0; i < rt.NumField(); i++ {
			assertSyncNoscanType(t, rt.Field(i).Type)
		}
	default:
		t.Fatalf("type %s contains pointer-bearing kind %s (violates noscan)", rt, rt.Kind())
	}
}

func TestProDJLinkTypesAreNoscan(t *testing.T) {
	assertSyncNoscanType(t, reflect.TypeOf(CDJDeckState{}))
	assertSyncNoscanType(t, reflect.TypeOf(DJMMixerState{}))
	assertSyncNoscanType(t, reflect.TypeOf(ProDJLinkEvent{}))
	assertSyncNoscanType(t, reflect.TypeOf(ProDJLinkSnapshot{}))
	assertSyncNoscanType(t, reflect.TypeOf(ProDJLinkEngine{}))
}

func TestProDJLinkKeepAliveBeatStatusAndMasterArbitration(t *testing.T) {
	var eng ProDJLinkEngine
	eng.Reset()

	// 1. Keep-Alive for CDJ-3000 (Player 1) and DJM-A9 (Player 33) on UDP 50000
	var kaCDJ [proDJLinkKeepAliveMinLen]byte
	ip1 := [4]byte{169, 254, 10, 11}
	mac1 := [6]byte{0x00, 0x11, 0x22, 0x33, 0x44, 0x01}
	if _, err := EncodeKeepAlivePacket(kaCDJ[:], 1, "CDJ-3000", ip1, mac1); err != nil {
		t.Fatal(err)
	}
	ev, err := eng.IngestPacket(ProDJLinkPortKeepAlive, kaCDJ[:], 1_000_000)
	if err != nil {
		t.Fatalf("IngestPacket KeepAlive CDJ failed: %v", err)
	}
	if ev.PlayerID != 1 || !ev.MasterChanged {
		t.Fatalf("unexpected KeepAlive event: %+v", ev)
	}

	var kaDJM [proDJLinkKeepAliveMinLen]byte
	ipM := [4]byte{169, 254, 10, 33}
	macM := [6]byte{0x00, 0x11, 0x22, 0x33, 0x44, 0x33}
	if _, err := EncodeKeepAlivePacket(kaDJM[:], ProDJLinkMixerPlayerID, "DJM-A9", ipM, macM); err != nil {
		t.Fatal(err)
	}
	if _, err := eng.IngestPacket(ProDJLinkPortKeepAlive, kaDJM[:], 2_000_000); err != nil {
		t.Fatalf("IngestPacket KeepAlive DJM failed: %v", err)
	}

	// 2. Beat Packet for CDJ-2 (Player 2) on UDP 50001: 128.00 BPM, +4.0% pitch (1.04x -> 133.12 BPM)
	var beat2 [proDJLinkBeatMinLen]byte
	pitchPlus4Pct := uint32(math.Round(float64(ProDJLinkPitchCenter) * 1.04))
	if _, err := EncodeBeatPacket(beat2[:], 2, "CDJ-3000", 12800, pitchPlus4Pct, 3, 450, 900); err != nil {
		t.Fatal(err)
	}
	evBeat, err := eng.IngestPacket(ProDJLinkPortBeat, beat2[:], 3_000_000)
	if err != nil {
		t.Fatalf("IngestPacket Beat failed: %v", err)
	}
	if evBeat.PlayerID != 2 || evBeat.BeatWithinBar != 3 {
		t.Fatalf("unexpected Beat event: %+v", evBeat)
	}
	if math.Abs(evBeat.EffectiveBPM-133.12) > 0.01 {
		t.Fatalf("EffectiveBPM = %v, want ~133.12", evBeat.EffectiveBPM)
	}

	// 3. Status Packet for CDJ-1 (Player 1) on UDP 50002: Playing + Master + OnAir
	var st1 [proDJLinkStatusMinLen]byte
	flags1 := StatusFlagPlaying | StatusFlagMaster | StatusFlagOnAir
	if _, err := EncodeStatusPacket(st1[:], 1, "CDJ-3000", PlayStatePlaying, flags1, 0x12345678, 64, 12800, ProDJLinkPitchCenter, 4, 8, 30000, 180000); err != nil {
		t.Fatal(err)
	}
	evSt1, err := eng.IngestPacket(ProDJLinkPortStatus, st1[:], 4_000_000)
	if err != nil {
		t.Fatalf("IngestPacket Status CDJ-1 failed: %v", err)
	}
	if evSt1.PlayState != PlayStatePlaying || evSt1.BeatNumber != 64 || evSt1.CueCountdownBeats != 8 {
		t.Fatalf("unexpected Status event: %+v", evSt1)
	}

	// Verify ActiveMasterDeck selects CDJ-1
	master, ok := eng.ActiveMasterDeck()
	if !ok || master.PlayerID != 1 {
		t.Fatalf("ActiveMasterDeck = (%+v, %v), want Player 1", master, ok)
	}
	if string(master.DeviceName[:master.DeviceNameLen]) != "CDJ-3000" {
		t.Fatalf("DeviceName = %q, want CDJ-3000", string(master.DeviceName[:master.DeviceNameLen]))
	}
	if master.IPv4 != ip1 || master.MAC != mac1 {
		t.Fatalf("IP/MAC mismatch: %v / %v", master.IPv4, master.MAC)
	}
	if master.LoadedTrackID != 0x12345678 || master.ElapsedMs != 30000 || master.RemainingMs != 180000 {
		t.Fatalf("track/time mismatch: track=0x%x elapsed=%d rem=%d", master.LoadedTrackID, master.ElapsedMs, master.RemainingMs)
	}

	// 4. Master handoff: CDJ-2 asserts Master + OnAir + Looping with phrase countdown fallback
	var st2 [proDJLinkStatusMinLen]byte
	flags2 := StatusFlagPlaying | StatusFlagMaster | StatusFlagSync | StatusFlagOnAir | StatusFlagBPMMaster
	if _, err := EncodeStatusPacket(st2[:], 2, "CDJ-3000", PlayStateLooping, flags2, 0xCAFEBABE, 62, 12800, pitchPlus4Pct, 2, 0xFFFF, 0, 120000); err != nil {
		t.Fatal(err)
	}
	evSt2, err := eng.IngestPacket(ProDJLinkPortStatus, st2[:], 5_000_000)
	if err != nil {
		t.Fatalf("IngestPacket Status CDJ-2 failed: %v", err)
	}
	if !evSt2.MasterChanged || evSt2.CueCountdownBeats != 2 { // 16 - (62 % 16) = 2 beats to drop
		t.Fatalf("expected master handoff & phrase countdown=2, got %+v", evSt2)
	}

	snap := eng.ExportTelemetrySnapshot()
	if snap.MasterPlayerID != 2 || snap.OnlineDeckCount != 2 || !snap.MasterOnAir || snap.MasterPlayState != PlayStateLooping {
		t.Fatalf("unexpected snapshot: %+v", snap)
	}
	if !snap.Mixer.Online || string(snap.Mixer.DeviceName[:snap.Mixer.DeviceNameLen]) != "DJM-A9" {
		t.Fatalf("unexpected mixer state: %+v", snap.Mixer)
	}
	if snap.Decks[1].ElapsedMs == 0 {
		t.Fatalf("expected computed ElapsedMs > 0 from beat number, got 0")
	}

	// 5. DJM Mixer On-Air Tally packet (port 50002, type 0x03)
	var djmOnAir [48]byte
	copy(djmOnAir[0:10], ProDJLinkMagic[:])
	djmOnAir[0x0a] = ProDJLinkPacketMixerOnAir
	copyDeviceString(djmOnAir[0x0b:0x1f], "DJM-A9")
	djmOnAir[0x21] = ProDJLinkMixerPlayerID
	djmOnAir[0x24] = 1 // CH1 on-air
	djmOnAir[0x25] = 0 // CH2 off-air
	if _, err := eng.IngestPacket(ProDJLinkPortStatus, djmOnAir[:], 6_000_000); err != nil {
		t.Fatalf("IngestPacket DJM OnAir failed: %v", err)
	}
	snap2 := eng.ExportTelemetrySnapshot()
	if !snap2.Mixer.ChannelOnAir[0] || snap2.Mixer.ChannelOnAir[1] {
		t.Fatalf("DJM ChannelOnAir mismatch: %+v", snap2.Mixer.ChannelOnAir)
	}
	if snap2.Decks[0].StatusFlags&StatusFlagOnAir == 0 || snap2.Decks[1].StatusFlags&StatusFlagOnAir != 0 {
		t.Fatalf("deck OnAir flags did not sync with DJM tally: d1=0x%x d2=0x%x", snap2.Decks[0].StatusFlags, snap2.Decks[1].StatusFlags)
	}
}

func TestProDJLinkValidationErrors(t *testing.T) {
	var eng ProDJLinkEngine
	eng.Reset()

	if _, err := eng.IngestPacket(ProDJLinkPortBeat, []byte{1, 2, 3}, 1); !errors.Is(err, ErrPacketTooShort) {
		t.Fatalf("expected ErrPacketTooShort, got %v", err)
	}

	var badMagic [proDJLinkBeatMinLen]byte
	if _, err := eng.IngestPacket(ProDJLinkPortBeat, badMagic[:], 1); !errors.Is(err, ErrInvalidMagic) {
		t.Fatalf("expected ErrInvalidMagic, got %v", err)
	}

	var beat [proDJLinkBeatMinLen]byte
	_, _ = EncodeBeatPacket(beat[:], 1, "CDJ-3000", 12800, ProDJLinkPitchCenter, 1, 400, 800)
	if _, err := eng.IngestPacket(9999, beat[:], 1); !errors.Is(err, ErrUnsupportedPort) {
		t.Fatalf("expected ErrUnsupportedPort, got %v", err)
	}
	if _, err := eng.IngestPacket(ProDJLinkPortStatus, beat[:], 1); !errors.Is(err, ErrUnsupportedPacketType) {
		t.Fatalf("expected ErrUnsupportedPacketType, got %v", err)
	}

	beat[0x21] = 9 // invalid CDJ ID (>6)
	if _, err := eng.IngestPacket(ProDJLinkPortBeat, beat[:], 1); !errors.Is(err, ErrInvalidPlayerID) {
		t.Fatalf("expected ErrInvalidPlayerID, got %v", err)
	}
}

func TestProDJLinkLoopbackUDPListeners(t *testing.T) {
	// Reserve 3 free UDP ports on 127.0.0.1, close them, then launch StartUDPListenersOnPorts.
	var freePorts [3]uint16
	for i := 0; i < 3; i++ {
		c, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: 0})
		if err != nil {
			t.Fatalf("ListenUDP ephemeral failed: %v", err)
		}
		freePorts[i] = uint16(c.LocalAddr().(*net.UDPAddr).Port)
		_ = c.Close()
	}

	var eng ProDJLinkEngine
	eng.Reset()

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	errCh := make(chan error, 1)
	go func() {
		errCh <- eng.StartUDPListenersOnPorts(ctx, "127.0.0.1", freePorts[0], freePorts[1], freePorts[2])
	}()

	// Allow listener goroutines to bind.
	time.Sleep(25 * time.Millisecond)

	var ka [proDJLinkKeepAliveMinLen]byte
	_, _ = EncodeKeepAlivePacket(ka[:], 1, "CDJ-3000", [4]byte{127, 0, 0, 1}, [6]byte{1, 2, 3, 4, 5, 6})

	var beat [proDJLinkBeatMinLen]byte
	_, _ = EncodeBeatPacket(beat[:], 1, "CDJ-3000", 13000, ProDJLinkPitchCenter, 2, 461, 923)

	var status [proDJLinkStatusMinLen]byte
	_, _ = EncodeStatusPacket(status[:], 1, "CDJ-3000", PlayStatePlaying, StatusFlagPlaying|StatusFlagMaster|StatusFlagOnAir, 0xAABBCCDD, 32, 13000, ProDJLinkPitchCenter, 2, 4, 14769, 120000)

	sendUDP := func(port uint16, payload []byte) {
		conn, err := net.DialUDP("udp4", nil, &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: int(port)})
		if err != nil {
			t.Fatalf("DialUDP %d failed: %v", port, err)
		}
		defer func() { _ = conn.Close() }()
		if _, err := conn.Write(payload); err != nil {
			t.Fatalf("UDP write %d failed: %v", port, err)
		}
	}

	sendUDP(freePorts[0], ka[:])
	sendUDP(freePorts[1], beat[:])
	sendUDP(freePorts[2], status[:])

	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		snap := eng.ExportTelemetrySnapshot()
		if snap.PacketsIngested >= 3 && snap.MasterPlayerID == 1 && math.Abs(snap.MasterBPM-130.0) < 0.01 {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}

	master, ok := eng.ActiveMasterDeck()
	if !ok || master.PlayerID != 1 || math.Abs(master.EffectiveBPM-130.0) > 0.01 || master.LoadedTrackID != 0xAABBCCDD {
		t.Fatalf("loopback UDP state mismatch: ok=%v master=%+v", ok, master)
	}

	cancel()
	if err := <-errCh; err != nil {
		t.Fatalf("StartUDPListenersOnPorts returned error: %v", err)
	}
}

func TestProDJLinkZeroAllocs(t *testing.T) {
	var eng ProDJLinkEngine
	eng.Reset()

	var ka [proDJLinkKeepAliveMinLen]byte
	_, _ = EncodeKeepAlivePacket(ka[:], 1, "CDJ-3000", [4]byte{10, 0, 0, 1}, [6]byte{1, 2, 3, 4, 5, 6})
	var beat [proDJLinkBeatMinLen]byte
	_, _ = EncodeBeatPacket(beat[:], 1, "CDJ-3000", 12800, ProDJLinkPitchCenter, 1, 468, 1875)
	var status [proDJLinkStatusMinLen]byte
	_, _ = EncodeStatusPacket(status[:], 1, "CDJ-3000", PlayStatePlaying, StatusFlagPlaying|StatusFlagMaster|StatusFlagOnAir, 1001, 16, 12800, ProDJLinkPitchCenter, 1, 16, 7500, 120000)

	allocs := testing.AllocsPerRun(1000, func() {
		if _, err := eng.IngestPacket(ProDJLinkPortKeepAlive, ka[:], 100); err != nil {
			t.Fatal(err)
		}
		if _, err := eng.IngestPacket(ProDJLinkPortBeat, beat[:], 200); err != nil {
			t.Fatal(err)
		}
		if _, err := eng.IngestPacket(ProDJLinkPortStatus, status[:], 300); err != nil {
			t.Fatal(err)
		}
		_, _ = eng.ActiveMasterDeck()
		_ = eng.ExportTelemetrySnapshot()
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkProDJLinkIngestBeat(b *testing.B) {
	var eng ProDJLinkEngine
	eng.Reset()

	var beat [proDJLinkBeatMinLen]byte
	_, _ = EncodeBeatPacket(beat[:], 1, "CDJ-3000", 12800, ProDJLinkPitchCenter, 1, 468, 1875)

	b.ReportAllocs()
	var now int64 = 1_000_000
	for b.Loop() {
		binary.BigEndian.PutUint32(beat[0x24:0x28], uint32(now&0xFF)+200)
		beat[0x5c] = uint8((now & 3) + 1)
		if _, err := eng.IngestPacket(ProDJLinkPortBeat, beat[:], now); err != nil {
			b.Fatal(err)
		}
		now++
	}
}

func BenchmarkProDJLinkIngestStatus(b *testing.B) {
	var eng ProDJLinkEngine
	eng.Reset()

	var status [proDJLinkStatusMinLen]byte
	_, _ = EncodeStatusPacket(status[:], 1, "CDJ-3000", PlayStatePlaying, StatusFlagPlaying|StatusFlagMaster|StatusFlagOnAir, 0x1001, 1, 12800, ProDJLinkPitchCenter, 1, 8, 1000, 200000)

	b.ReportAllocs()
	var now int64 = 1_000_000
	for b.Loop() {
		binary.BigEndian.PutUint32(status[0xa0:0xa4], uint32(now))
		if _, err := eng.IngestPacket(ProDJLinkPortStatus, status[:], now); err != nil {
			b.Fatal(err)
		}
		now++
	}
}

func TestProDJLinkPartialTempoUpdatesStayConsistent(t *testing.T) {
	var e ProDJLinkEngine
	var status [proDJLinkStatusMinLen]byte
	var beat [proDJLinkBeatMinLen]byte
	_, _ = EncodeStatusPacket(status[:], 1, "deck", PlayStatePlaying, StatusFlagMaster, 1, 4, 12000, ProDJLinkPitchCenter, 1, 4, 0, 0)
	_, _ = e.IngestPacket(ProDJLinkPortStatus, status[:], 1)
	// Unknown BPM means retain the track BPM, but the new pitch still applies.
	_, _ = EncodeBeatPacket(beat[:], 1, "deck", 0xffff, ProDJLinkPitchCenter*5/4, 1, 400, 1600)
	ev, _ := e.IngestPacket(ProDJLinkPortBeat, beat[:], 2)
	if ev.EffectiveBPM != 150 {
		t.Errorf("stale effective BPM after pitch update: %v", ev.EffectiveBPM)
	}
	// A missing pitch is not a request to reset the hardware tempo to 1x.
	binary.BigEndian.PutUint32(status[0x8c:], 0)
	ev, _ = e.IngestPacket(ProDJLinkPortStatus, status[:], 3)
	d, _ := e.ActiveMasterDeck()
	if ev.EffectiveBPM != d.TrackBPM*d.PitchMultiplier || d.ElapsedMs != 1600 {
		t.Fatalf("inconsistent master tempo: %+v", d)
	}
}
