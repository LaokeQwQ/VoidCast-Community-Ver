package sync

import (
	"encoding/binary"
	"math"
	"reflect"
	"testing"
)

type stubLTCDecoder struct {
	tc Timecode
	ok bool
}

func (s stubLTCDecoder) FeedPCM(_ []float32, _ uint32) (Timecode, bool) {
	return s.tc, s.ok
}

func TestShowSyncHubTypesAreNoscan(t *testing.T) {
	assertSyncNoscanType(t, reflect.TypeOf(AbletonLinkState{}))
	assertSyncNoscanType(t, reflect.TypeOf(SMPTEState{}))
	assertSyncNoscanType(t, reflect.TypeOf(DJDeckState{}))
	assertSyncNoscanType(t, reflect.TypeOf(ShowSyncSnapshot{}))
	assertSyncNoscanType(t, reflect.TypeOf(ShowSyncHub{}))
}

func TestShowSyncHubAllFourProtocols(t *testing.T) {
	var hub ShowSyncHub
	hub.Reset()

	// 1. Pioneer Pro DJ Link
	var st [proDJLinkStatusMinLen]byte
	_, _ = EncodeStatusPacket(st[:], 1, "CDJ-3000", PlayStatePlaying, StatusFlagPlaying|StatusFlagMaster|StatusFlagOnAir, 42, 100, 12800, ProDJLinkPitchCenter, 2, 4, 46875, 180000)
	if _, err := hub.ProDJLink.IngestPacket(ProDJLinkPortStatus, st[:], 1_000_000); err != nil {
		t.Fatal(err)
	}

	// 2. Denon DJ StageLinQ
	var sm [256]byte
	n, _ := EncodeStageLinQStateMap(sm[:], 1, "/Engine/Deck1/Play", `{"type":0,"value":true}`)
	_, _ = hub.StageLinQ.IngestStateMap(sm[:n], 2_000_000)
	n, _ = EncodeStageLinQStateMap(sm[:], 2, "/Engine/Deck1/CurrentBPM", `{"type":1,"value":132.0}`)
	_, _ = hub.StageLinQ.IngestStateMap(sm[:n], 2_000_001)
	n, _ = EncodeStageLinQStateMap(sm[:], 3, "/Engine/Deck1/Track/SongName", `{"type":8,"string":"SOLARIS"}`)
	_, _ = hub.StageLinQ.IngestStateMap(sm[:n], 2_000_002)

	var beat [128]byte
	bn, _ := EncodeStageLinQBeatInfo(beat[:], 555, []StageLinQBeatRecord{
		{PlayerID: 1, BeatWithinBar: 4, BeatIndex: 31.75, TotalBeats: 400, BPM: 132.0},
	})
	_, _ = hub.StageLinQ.IngestBeatInfo(beat[:bn], 2_000_003)

	// 3. Ableton Link isolated sidecar IPC frame (Redline R12)
	var linkFrame [AbletonLinkSidecarFrameSize]byte
	err := (AbletonLinkState{
		Connected:     true,
		Enabled:       true,
		StartStopSync: true,
		IsPlaying:     true,
		Peers:         3,
		Quantum:       4.0,
		BPM:           126.0,
		Beat:          17.5,
		BeatPhase:     0.5,
	}).EncodeSidecarFrame(linkFrame[:])
	if err != nil {
		t.Fatal(err)
	}
	linkSt, err := hub.UpdateAbletonLinkSidecar(linkFrame[:], 3_000_000)
	if err != nil || !linkSt.Connected || linkSt.Peers != 3 || math.Abs(linkSt.BPM-126.0) > 1e-6 {
		t.Fatalf("UpdateAbletonLinkSidecar mismatch: %+v err=%v", linkSt, err)
	}

	// 4. SMPTE Art-Net / MTC / LTC
	var artNet [19]byte
	copy(artNet[0:8], "Art-Net\x00")
	binary.LittleEndian.PutUint16(artNet[8:10], ArtNetOpTimeCode)
	artNet[11] = 14
	artNet[14] = 18 // frames
	artNet[15] = 22 // seconds
	artNet[16] = 14 // minutes
	artNet[17] = 1  // hours
	artNet[18] = 2  // 29.97 DF
	tcArt, err := hub.IngestArtNetTimecode(artNet[:], 4_000_000)
	if err != nil || tcArt.Hours != 1 || tcArt.Minutes != 14 || tcArt.Seconds != 22 || tcArt.Frames != 18 || !tcArt.Drop {
		t.Fatalf("IngestArtNetTimecode mismatch: %+v err=%v", tcArt, err)
	}

	// Verify switching active source across all 4 protocols
	hub.SetPreferredSource(SyncSourceProDJLink)
	snap := hub.ExportUnifiedSnapshot(5_000_000)
	if snap.ActiveSource != SyncSourceProDJLink || !snap.Locked || math.Abs(snap.MasterBPM-128.0) > 0.01 {
		t.Fatalf("ProDJLink unified snapshot mismatch: %+v", snap)
	}

	hub.SetPreferredSource(SyncSourceStageLinQ)
	snap = hub.ExportUnifiedSnapshot(5_000_001)
	if snap.ActiveSource != SyncSourceStageLinQ || !snap.Locked || math.Abs(snap.MasterBPM-132.0) > 0.01 || snap.MasterBeatWithinBar != 4 {
		t.Fatalf("StageLinQ unified snapshot mismatch: %+v", snap)
	}
	if string(snap.Decks[0].Title[:snap.Decks[0].TitleLen]) != "SOLARIS" {
		t.Fatalf("StageLinQ title mismatch: %q", string(snap.Decks[0].Title[:snap.Decks[0].TitleLen]))
	}

	hub.SetPreferredSource(SyncSourceAbletonLink)
	snap = hub.ExportUnifiedSnapshot(5_000_002)
	if snap.ActiveSource != SyncSourceAbletonLink || !snap.Locked || math.Abs(snap.MasterBPM-126.0) > 0.01 || snap.AbletonLink.Peers != 3 {
		t.Fatalf("AbletonLink unified snapshot mismatch: %+v", snap)
	}

	// LTC decoder feed & MTC full-frame
	tcLTC, ok := hub.FeedSMPTEFromLTCDecoder(stubLTCDecoder{
		tc: Timecode{Hours: 2, Minutes: 0, Seconds: 10, Frames: 24, FPS: 25, Drop: false},
		ok: true,
	}, []float32{0.1, -0.1}, 48000, 6_000_000)
	if !ok || tcLTC.FPS != 25 || tcLTC.Hours != 2 {
		t.Fatalf("FeedSMPTEFromLTCDecoder failed: %+v ok=%v", tcLTC, ok)
	}
	hub.SetPreferredSource(SyncSourceSMPTE)
	snap = hub.ExportUnifiedSnapshot(6_000_001)
	if snap.ActiveSource != SyncSourceSMPTE || !snap.Locked || snap.SMPTE.Timecode.Hours != 2 || math.Abs(snap.SMPTE.FrameRate-25.0) > 0.01 {
		t.Fatalf("SMPTE unified snapshot mismatch: %+v", snap)
	}

	if _, err := hub.IngestMTCFullFrame(3, 4, 5, 6, 3, 7_000_000); err != nil {
		t.Fatal(err)
	}
	snap = hub.ExportUnifiedSnapshot(7_000_001)
	if snap.SMPTE.Mode != SMPTEModeMTC || snap.SMPTE.Timecode.Hours != 3 || snap.SMPTE.Timecode.FPS != 30 {
		t.Fatalf("MTC snapshot mismatch: %+v", snap.SMPTE)
	}
}

func TestShowSyncHubZeroAllocs(t *testing.T) {
	var hub ShowSyncHub
	hub.Reset()

	var linkFrame [AbletonLinkSidecarFrameSize]byte
	_ = (AbletonLinkState{Connected: true, Enabled: true, Peers: 2, Quantum: 4, BPM: 128, Beat: 1.5, BeatPhase: 0.5}).EncodeSidecarFrame(linkFrame[:])

	var artNet [19]byte
	copy(artNet[0:8], "Art-Net\x00")
	binary.LittleEndian.PutUint16(artNet[8:10], ArtNetOpTimeCode)
	artNet[14] = 10
	artNet[15] = 20
	artNet[16] = 30
	artNet[17] = 1
	artNet[18] = 3 // 30fps

	allocs := testing.AllocsPerRun(1000, func() {
		if _, err := hub.UpdateAbletonLinkSidecar(linkFrame[:], 100); err != nil {
			t.Fatal(err)
		}
		if _, err := hub.IngestArtNetTimecode(artNet[:], 200); err != nil {
			t.Fatal(err)
		}
		_ = hub.ExportUnifiedSnapshot(300)
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func TestBadClockSamplesPreserveLastGoodSnapshot(t *testing.T) {
	var h ShowSyncHub
	h.Reset()
	_, _ = h.IngestMTCFullFrame(1, 2, 3, 4, 1, 1)
	previous := h.SMPTE
	for _, tc := range []Timecode{
		{FPS: 0}, {FPS: 25, Hours: 24}, {FPS: 25, Frames: 25},
		{FPS: 30, Minutes: 60}, {FPS: 24, Seconds: 60},
		{FPS: 30, Drop: true, Minutes: 1, Frames: 1},
	} {
		if _, ok := h.FeedSMPTEFromLTCDecoder(stubLTCDecoder{tc: tc, ok: true}, nil, 48000, 2); ok || h.SMPTE != previous {
			t.Errorf("accepted invalid timecode %+v", tc)
		}
	}
	var buf [AbletonLinkSidecarFrameSize]byte
	_ = (AbletonLinkState{Connected: true, Enabled: true, BPM: 123}).EncodeSidecarFrame(buf[:])
	link, _ := h.UpdateAbletonLinkSidecar(buf[:], 1)
	for _, offset := range []int{16, 24, 32, 40} {
		bad := buf
		binary.BigEndian.PutUint64(bad[offset:], math.Float64bits(math.Inf(1)))
		if _, err := h.UpdateAbletonLinkSidecar(bad[:], 2); err == nil || h.AbletonLink != link {
			t.Errorf("accepted non-finite sidecar field at offset %d", offset)
		}
	}
}

func TestEmptyPioneerSnapshotHasNoMaster(t *testing.T) {
	var hub ShowSyncHub
	hub.Reset()
	hub.SetPreferredSource(SyncSourceProDJLink)
	snapshot := hub.ExportUnifiedSnapshot(1)
	for i, d := range snapshot.Decks {
		if d.Master {
			t.Fatalf("empty deck %d marked master", i)
		}
	}
}
