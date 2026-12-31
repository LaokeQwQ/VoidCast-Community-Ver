package sync

import (
	"errors"
	"math"
	"reflect"
	"testing"
)

func TestStageLinQTypesAreNoscan(t *testing.T) {
	assertSyncNoscanType(t, reflect.TypeOf(StageLinQDevice{}))
	assertSyncNoscanType(t, reflect.TypeOf(StageLinQDeckState{}))
	assertSyncNoscanType(t, reflect.TypeOf(StageLinQStateEvent{}))
	assertSyncNoscanType(t, reflect.TypeOf(StageLinQBeatEvent{}))
	assertSyncNoscanType(t, reflect.TypeOf(StageLinQSnapshot{}))
	assertSyncNoscanType(t, reflect.TypeOf(StageLinQEngine{}))
}

func TestStageLinQDiscoveryStateMapAndBeatInfo(t *testing.T) {
	var eng StageLinQEngine
	eng.Reset()

	// 1. UDP 51337 Discovery frame (`airD`)
	var discBuf [256]byte
	token := [16]byte{0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 1, 2, 3, 4, 5, 6, 7, 8}
	n, err := EncodeStageLinQDiscovery(discBuf[:], token, "SC6000", "DISCOVERER_HOWDY_", "Engine OS", "4.1.0", 52100)
	if err != nil {
		t.Fatal(err)
	}
	dev, err := eng.IngestDiscovery(discBuf[:n], 1_000_000)
	if err != nil {
		t.Fatalf("IngestDiscovery failed: %v", err)
	}
	if !dev.Active || dev.ServicePort != 52100 || string(dev.Source[:dev.SourceLen]) != "SC6000" {
		t.Fatalf("unexpected StageLinQDevice: %+v", dev)
	}
	if string(dev.Software[:dev.SoftwareLen]) != "Engine OS" {
		t.Fatalf("unexpected software name: %q", string(dev.Software[:dev.SoftwareLen]))
	}

	// 2. StateMap (`smaa`) updates for Deck1 & Mixer
	var smBuf [512]byte
	cases := []struct {
		key string
		val string
	}{
		{"/Engine/Deck1/Play", `{"type":0,"value":true}`},
		{"/Engine/Deck1/CurrentBPM", `{"type":1,"value":128.50}`},
		{"/Engine/Deck1/ExternalMixerVolume", `{"type":1,"value":0.92}`},
		{"/Engine/Deck1/Track/SongName", `{"type":8,"string":"NEON MONOLITH"}`},
		{"/Engine/Deck1/Track/ArtistName", `{"type":8,"string":"Kinetix"}`},
		{"/Mixer/CH1faderPosition", `{"type":1,"value":0.88}`},
	}
	for i, tc := range cases {
		m, err := EncodeStageLinQStateMap(smBuf[:], uint32(i), tc.key, tc.val)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := eng.IngestStateMap(smBuf[:m], int64(2_000_000+i)); err != nil {
			t.Fatalf("IngestStateMap %s failed: %v", tc.key, err)
		}
	}

	// 3. BeatInfo (`beat`) frame
	var beatBuf [256]byte
	recs := []StageLinQBeatRecord{
		{PlayerID: 1, BeatWithinBar: 3, BeatIndex: 66.25, TotalBeats: 512.0, BPM: 128.50},
		{PlayerID: 2, BeatWithinBar: 1, BeatIndex: 0.0, TotalBeats: 480.0, BPM: 126.00},
	}
	bn, err := EncodeStageLinQBeatInfo(beatBuf[:], 987654321, recs)
	if err != nil {
		t.Fatal(err)
	}
	bev, err := eng.IngestBeatInfo(beatBuf[:bn], 3_000_000)
	if err != nil {
		t.Fatalf("IngestBeatInfo failed: %v", err)
	}
	if bev.MasterDeckID != 1 || bev.BeatWithinBar != 3 || math.Abs(bev.MasterBPM-128.50) > 1e-6 || math.Abs(bev.MasterPhase-0.25) > 1e-6 {
		t.Fatalf("unexpected StageLinQBeatEvent: %+v", bev)
	}

	snap := eng.ExportSnapshot()
	if snap.DeviceCount != 1 || snap.MasterDeckID != 1 {
		t.Fatalf("unexpected StageLinQSnapshot header: count=%d master=%d", snap.DeviceCount, snap.MasterDeckID)
	}
	d1 := snap.Decks[0]
	if !d1.Playing || math.Abs(d1.BPM-128.50) > 1e-6 || math.Abs(d1.ChannelFader-0.88) > 1e-6 || math.Abs(d1.ExternalMixerVolume-0.92) > 1e-6 {
		t.Fatalf("unexpected Deck1 state: %+v", d1)
	}
	if string(d1.SongName[:d1.SongNameLen]) != "NEON MONOLITH" || string(d1.ArtistName[:d1.ArtistNameLen]) != "Kinetix" {
		t.Fatalf("unexpected track metadata: song=%q artist=%q", string(d1.SongName[:d1.SongNameLen]), string(d1.ArtistName[:d1.ArtistNameLen]))
	}

	// 4. Discovery EXIT removes device
	nExit, _ := EncodeStageLinQDiscovery(discBuf[:], token, "SC6000", "DISCOVERER_EXIT_", "Engine OS", "4.1.0", 52100)
	devExit, err := eng.IngestDiscovery(discBuf[:nExit], 4_000_000)
	if err != nil || devExit.Active {
		t.Fatalf("expected inactive device on exit, got dev=%+v err=%v", devExit, err)
	}
	if snap2 := eng.ExportSnapshot(); snap2.DeviceCount != 0 {
		t.Fatalf("expected DeviceCount=0 after exit, got %d", snap2.DeviceCount)
	}
}

func TestStageLinQErrorsAndZeroAllocs(t *testing.T) {
	var eng StageLinQEngine
	eng.Reset()

	if _, err := eng.IngestDiscovery([]byte("air"), 1); !errors.Is(err, ErrStageLinQShortPacket) {
		t.Fatalf("expected ErrStageLinQShortPacket, got %v", err)
	}
	var bad [64]byte
	if _, err := eng.IngestDiscovery(bad[:], 1); !errors.Is(err, ErrStageLinQBadMagic) {
		t.Fatalf("expected ErrStageLinQBadMagic, got %v", err)
	}
	if _, err := eng.IngestStateMap(bad[:], 1); !errors.Is(err, ErrStageLinQBadMagic) {
		t.Fatalf("expected ErrStageLinQBadMagic, got %v", err)
	}
	if _, err := eng.IngestBeatInfo(bad[:], 1); !errors.Is(err, ErrStageLinQBadMagic) {
		t.Fatalf("expected ErrStageLinQBadMagic, got %v", err)
	}

	var discBuf [256]byte
	token := [16]byte{1, 2, 3, 4}
	dn, _ := EncodeStageLinQDiscovery(discBuf[:], token, "SC6000", "DISCOVERER_HOWDY_", "Engine OS", "4.1.0", 52100)

	var smBuf [256]byte
	sn, _ := EncodeStageLinQStateMap(smBuf[:], 1, "/Engine/Deck1/CurrentBPM", `{"type":1,"value":128.0}`)

	var beatBuf [128]byte
	bn, _ := EncodeStageLinQBeatInfo(beatBuf[:], 100, []StageLinQBeatRecord{
		{PlayerID: 1, BeatWithinBar: 2, BeatIndex: 12.5, TotalBeats: 400, BPM: 128.0},
	})

	allocs := testing.AllocsPerRun(1000, func() {
		if _, err := eng.IngestDiscovery(discBuf[:dn], 10); err != nil {
			t.Fatal(err)
		}
		if _, err := eng.IngestStateMap(smBuf[:sn], 20); err != nil {
			t.Fatal(err)
		}
		if _, err := eng.IngestBeatInfo(beatBuf[:bn], 30); err != nil {
			t.Fatal(err)
		}
		_ = eng.ExportSnapshot()
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkStageLinQIngestStateMap(b *testing.B) {
	var eng StageLinQEngine
	eng.Reset()

	var smBuf [256]byte
	sn, err := EncodeStageLinQStateMap(smBuf[:], 1, "/Engine/Deck1/CurrentBPM", `{"type":1,"value":128.50}`)
	if err != nil {
		b.Fatal(err)
	}

	b.ReportAllocs()
	var now int64 = 1_000_000
	for b.Loop() {
		if _, err := eng.IngestStateMap(smBuf[:sn], now); err != nil {
			b.Fatal(err)
		}
		now++
	}
}

func BenchmarkStageLinQIngestBeatInfo(b *testing.B) {
	var eng StageLinQEngine
	eng.Reset()

	var beatBuf [128]byte
	bn, err := EncodeStageLinQBeatInfo(beatBuf[:], 42, []StageLinQBeatRecord{
		{PlayerID: 1, BeatWithinBar: 1, BeatIndex: 64.25, TotalBeats: 512.0, BPM: 128.0},
		{PlayerID: 2, BeatWithinBar: 3, BeatIndex: 14.75, TotalBeats: 480.0, BPM: 128.0},
	})
	if err != nil {
		b.Fatal(err)
	}

	b.ReportAllocs()
	var now int64 = 1_000_000
	for b.Loop() {
		if _, err := eng.IngestBeatInfo(beatBuf[:bn], now); err != nil {
			b.Fatal(err)
		}
		now++
	}
}

func TestStageLinQUnicodeWireAndBoundedMetadata(t *testing.T) {
	var e StageLinQEngine
	// Independent wire oracle: U+821E and U+1F3A7 occupy three UTF-16 units.
	wire := [10]byte{0, 0, 0, 6, 0x82, 0x1e, 0xd8, 0x3c, 0xdf, 0xa7}
	var dst [32]byte
	if n, pos, err := decodeUTF16BEString(wire[:], 0, dst[:]); err != nil || pos != len(wire) || string(dst[:n]) != "舞🎧" {
		t.Errorf("UTF-16 decode: %q pos=%d err=%v", dst[:n], pos, err)
	}
	var encoded [24]byte
	if n := encodeUTF16BEString(encoded[:], 0, "舞🎧"); n != len(wire) || [10]byte(encoded[:10]) != wire {
		t.Errorf("UTF-16 encode: %x", encoded[:n])
	}
	var buf [512]byte
	const key = "/Engine/Deck1/Track/SongName"
	const value = `{"string":"舞台🎧"}`
	const exact = 16 + 2*len(key) + 2*(len(`{"string":""}`)+4)
	if allocs := testing.AllocsPerRun(100, func() {
		n, err := EncodeStageLinQStateMap(buf[:exact], 1, key, value)
		if err != nil || n != exact {
			t.Fatalf("exact buffer: %d %v", n, err)
		}
		if _, err := e.IngestStateMap(buf[:n], 1); err != nil {
			t.Fatal(err)
		}
	}); allocs != 0 {
		t.Fatalf("unicode metadata allocated %v", allocs)
	}
	d := e.ExportSnapshot().Decks[0]
	if string(d.SongName[:d.SongNameLen]) != "舞台🎧" {
		t.Fatalf("wrong metadata: %q", d.SongName[:d.SongNameLen])
	}
	for _, tc := range []struct{ value, want string }{
		{`{"string":"\u821e\u53f0\ud83c\udfa7"}`, "舞台🎧"},
		{`{"string":"12345678901234567890123456789012345678901234567890123456789012舞"}`, "12345678901234567890123456789012345678901234567890123456789012"},
	} {
		n, _ := EncodeStageLinQStateMap(buf[:], 1, key, tc.value)
		_, _ = e.IngestStateMap(buf[:n], 2)
		d := e.ExportSnapshot().Decks[0]
		if got := string(d.SongName[:d.SongNameLen]); got != tc.want {
			t.Fatalf("decoded %q, want %q", got, tc.want)
		}
	}
}

func TestStageLinQRejectsInvalidBeatWithoutPartialState(t *testing.T) {
	var e StageLinQEngine
	var buf [128]byte
	n, _ := EncodeStageLinQBeatInfo(buf[:], 1, []StageLinQBeatRecord{
		{PlayerID: 1, BeatIndex: 4.5, BPM: 120},
		{PlayerID: 2, BeatIndex: math.NaN(), BPM: 125},
	})
	before := e.ExportSnapshot()
	if _, err := e.IngestBeatInfo(buf[:n], 1); err == nil || before != e.ExportSnapshot() {
		t.Fatal("non-finite sample accepted or partial update published")
	}
	var large [13 + 256*28]byte
	var records [256]StageLinQBeatRecord
	if _, err := EncodeStageLinQBeatInfo(large[:], 1, records[:]); err == nil {
		t.Fatal("record count wrapped into the one-byte count field")
	}
}
