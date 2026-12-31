package mod

import (
	"math"
	"reflect"
	"testing"
)

func TestUserMappingTypesAreNoscan(t *testing.T) {
	assertNoscanType(t, reflect.TypeOf(LEDVelocityTable{}))
	assertNoscanType(t, reflect.TypeOf(UserMapTarget{}))
	assertNoscanType(t, reflect.TypeOf(UserMappingEntry{}))
	assertNoscanType(t, reflect.TypeOf(UserMapRouteResult{}))
	assertNoscanType(t, reflect.TypeOf(UserMappingEngine{}))
}

func TestUserMappingLearnModesScopesAndJSON(t *testing.T) {
	var eng ModEngine
	eng.Reset()
	var router ShortcutRouter
	router.Reset()

	umap := NewBlankUserMap()
	if umap.Count != 0 {
		t.Fatalf("NewBlankUserMap expected Count=0, got %d", umap.Count)
	}

	// Custom user LED velocity table (non-vendor-locked)
	umap.LEDTable.Playing = 42
	umap.LEDTable.Loaded = 17

	// 1. ArmLearn for Absolute fader with SoftTakeoverPickup + Invert
	_ = eng.ConfigureSlot(10, ParamSlot{Source: ModConstant, BaseValue: 0.70, Value: 0.70, RangeMin: 0, RangeMax: 1})
	if err := umap.ArmLearn(UserMapTarget{
		SlotID:       10,
		Scope:        ScopeLayerByPosition,
		LayerIndex:   2,
		Mode:         ModeAbsolute,
		SoftTakeover: SoftTakeoverPickup,
		MIDILED:      true,
		RangeMin:     0.0,
		RangeMax:     1.0,
	}); err != nil {
		t.Fatal(err)
	}
	// First incoming MIDI CC 7 CH 3 at 0.25 learns & ignores jump due to Pickup
	res := umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC | 3, Data1: 7, Data2: 32}, &eng, &router)
	if !res.Learned || !res.Matched || res.Applied {
		t.Fatalf("expected Learned=true Matched=true Applied=false (Pickup), got %+v", res)
	}
	// Cross software value 0.70 with CC=100 (~0.787) => picked up!
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC | 3, Data1: 7, Data2: 100}, &eng, &router)
	if !res.Applied || math.Abs(eng.Slots[10].Value-100.0/127.0) > 1e-4 {
		t.Fatalf("expected Pickup apply ~0.787, got %+v val=%v", res, eng.Slots[10].Value)
	}

	// 2. ArmLearn for Relative 2's complement encoder
	_ = eng.ConfigureSlot(20, ParamSlot{Source: ModConstant, BaseValue: 0.50, Value: 0.50, RangeMin: 0, RangeMax: 1})
	if err := umap.ArmLearn(UserMapTarget{
		SlotID:       20,
		Scope:        ScopeSelectedLayer,
		Mode:         ModeRelative2sComp,
		MIDILED:      true,
		RangeMin:     0.0,
		RangeMax:     1.0,
		RelativeStep: 0.1,
	}); err != nil {
		t.Fatal(err)
	}
	// +2 ticks (Data2=2) -> 0.50 + 0.20 = 0.70
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC | 1, Data1: 21, Data2: 2}, &eng, &router)
	if !res.Learned || !res.Applied || math.Abs(eng.Slots[20].Value-0.70) > 1e-4 {
		t.Fatalf("Relative2sComp +2 expected 0.70, got %+v val=%v", res, eng.Slots[20].Value)
	}
	// -3 ticks (Data2=125 = 128-3) -> 0.70 - 0.30 = 0.40
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC | 1, Data1: 21, Data2: 125}, &eng, &router)
	if !res.Applied || math.Abs(eng.Slots[20].Value-0.40) > 1e-4 {
		t.Fatalf("Relative2sComp -3 expected 0.40, got %+v val=%v", res, eng.Slots[20].Value)
	}

	// 3. Piano momentary + Toggle + ValueSnap + PitchBend
	_, _ = umap.BindControl(MIDIKindNote, 0, 60, UserMapTarget{
		SlotID: 30, Scope: ScopeThisClip, Mode: ModePiano, MIDILED: true, RangeMax: 1.0,
	}, &router)
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: 60, Data2: 127}, &eng, &router)
	if !res.Applied || eng.Slots[30].Value != 1.0 {
		t.Fatalf("ModePiano press failed: %+v", res)
	}
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusNoteOff, Data1: 60, Data2: 0}, &eng, &router)
	if !res.Applied || eng.Slots[30].Value != 0.0 {
		t.Fatalf("ModePiano release failed: %+v", res)
	}

	_, _ = umap.BindControl(MIDIKindNote, 0, 61, UserMapTarget{
		SlotID: 31, Scope: ScopeSelectedLayer, Mode: ModeToggle, MIDILED: true, RangeMax: 1.0,
	}, &router)
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: 61, Data2: 100}, &eng, &router)
	if !res.Applied || eng.Slots[31].Value != 1.0 {
		t.Fatalf("ModeToggle 1st press failed: %+v", res)
	}
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: 61, Data2: 100}, &eng, &router)
	if !res.Applied || eng.Slots[31].Value != 0.0 {
		t.Fatalf("ModeToggle 2nd press failed: %+v", res)
	}

	_, _ = umap.BindControl(MIDIKindNote, 0, 62, UserMapTarget{
		SlotID: 32, Mode: ModeValueSnap, RangeMin: 60, RangeMax: 180, SnapValue: 128,
	}, &router)
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: 62, Data2: 127}, &eng, &router)
	if !res.Applied || math.Abs(eng.Slots[32].Value-128.0) > 0.05 {
		t.Fatalf("ModeValueSnap failed: %+v val=%v", res, eng.Slots[32].Value)
	}

	// PitchBend learn & route
	_ = umap.ArmLearn(UserMapTarget{SlotID: 33, Mode: ModeAbsolute, RangeMin: -1.0, RangeMax: 1.0})
	res = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusPitchBend | 2, Data1: 0x7F, Data2: 0x7F}, &eng, &router)
	if !res.Learned || !res.Applied || math.Abs(eng.Slots[33].Value-1.0) > 1e-4 {
		t.Fatalf("PitchBend learn/route failed: %+v val=%v", res, eng.Slots[33].Value)
	}

	// LED Feedback batch check
	umap.SetPadVisualState(0, 60, ClipStatePlaying)
	var ledOut [64]MIDIMessage
	nLED := umap.EmitLEDFeedbackBatch(&ledOut)
	if nLED == 0 {
		t.Fatal("expected LED feedback messages > 0")
	}
	foundPad60 := false
	for i := 0; i < nLED; i++ {
		if ledOut[i].Status == MIDIStatusNoteOn && ledOut[i].Data1 == 60 && ledOut[i].Data2 == 42 {
			foundPad60 = true
		}
	}
	if !foundPad60 {
		t.Fatalf("expected custom LEDTable.Playing=42 on Note 60, got %+v", ledOut[:nLED])
	}

	// JSON preset export/import round-trip
	blob, err := umap.ExportJSON()
	if err != nil {
		t.Fatal(err)
	}
	umap2 := NewBlankUserMap()
	var router2 ShortcutRouter
	router2.Reset()
	if err := umap2.ImportJSON(blob, &router2); err != nil {
		t.Fatal(err)
	}
	if umap2.Count != umap.Count || umap2.LEDTable.Playing != 42 || umap2.LEDTable.Loaded != 17 {
		t.Fatalf("JSON round-trip mismatch: count=%d/%d led=%+v", umap2.Count, umap.Count, umap2.LEDTable)
	}
}

func TestUserMappingZeroAllocs(t *testing.T) {
	var eng ModEngine
	eng.Reset()
	var router ShortcutRouter
	router.Reset()
	umap := NewBlankUserMap()
	if err := AddExampleStarterBindings(umap, &router); err != nil {
		t.Fatal(err)
	}

	msg := MIDIMessage{Status: MIDIStatusCC | 0, Data1: 7, Data2: 64}
	// Prime pickup on fader 0
	_ = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC | 0, Data1: 7, Data2: 0}, &eng, &router)

	var ledOut [64]MIDIMessage
	allocs := testing.AllocsPerRun(1000, func() {
		_ = umap.RouteMIDI(msg, &eng, &router)
		umap.SetPadVisualState(0, 99, ClipStatePlaying)
		_ = umap.EmitLEDFeedbackBatch(&ledOut)
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkMIDILearnRouteAndLED(b *testing.B) {
	var eng ModEngine
	eng.Reset()
	var router ShortcutRouter
	router.Reset()
	umap := NewBlankUserMap()
	_ = AddExampleStarterBindings(umap, &router)
	// Prime pickup on CC 7 CH 0
	_ = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: 7, Data2: 0}, &eng, &router)

	var ledOut [64]MIDIMessage
	b.ReportAllocs()
	var v uint8
	for b.Loop() {
		v = (v + 1) & 0x7F
		_ = umap.RouteMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: 7, Data2: v}, &eng, &router)
		umap.SetPadVisualState(0, 99, ClipStatePlaying)
		_ = umap.EmitLEDFeedbackBatch(&ledOut)
	}
}

func TestSharedMIDIControlAppliesEachMappingOnce(t *testing.T) {
	m := NewBlankUserMap()
	var r ShortcutRouter
	var eng ModEngine
	eng.Reset()
	for _, target := range []UserMapTarget{
		{SlotID: 1, Mode: ModeAbsolute},
		{SlotID: 2, Mode: ModeValueSnap, SnapValue: 0.25},
	} {
		if _, err := m.BindControl(MIDIKindCC, 0, 7, target, &r); err != nil {
			t.Fatal(err)
		}
	}
	m.RouteMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: 7, Data2: 127}, &eng, &r)
	if eng.Slots[1].Value != 1 || eng.Slots[2].Value != 0.25 || r.LEDFeedbackPending() != 2 {
		t.Fatalf("cross-wired mappings: absolute=%v snap=%v feedback=%d", eng.Slots[1].Value, eng.Slots[2].Value, r.LEDFeedbackPending())
	}
}

func TestRelativeInversionAccumulatesInHardwareSpace(t *testing.T) {
	for _, r := range []*ShortcutRouter{nil, {}} {
		m := NewBlankUserMap()
		var eng ModEngine
		eng.Reset()
		_ = eng.ConfigureSlot(1, ParamSlot{Source: ModConstant, Value: 0.75})
		_, err := m.BindControl(MIDIKindCC, 0, 7, UserMapTarget{
			SlotID: 1, Mode: ModeRelative2sComp, Invert: true, RelativeStep: 0.125,
		}, r)
		if err != nil {
			t.Fatal(err)
		}
		for _, want := range []float64{0.625, 0.5} {
			m.RouteMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: 7, Data2: 1}, &eng, r)
			if got := eng.Slots[1].Value; got != want {
				t.Fatalf("inverted encoder: got %v want %v", got, want)
			}
		}
	}
}

func TestImportFailurePreservesMapAndRouter(t *testing.T) {
	m := NewBlankUserMap()
	var r ShortcutRouter
	_, _ = m.BindControl(MIDIKindNote, 0, 12, UserMapTarget{SlotID: 1, Mode: ModeToggle}, &r)
	before, beforeRouter := *m, r
	for _, bad := range []string{
		`{"version":1,"bindings":[{"slot_id":5},{"slot_id":256}]}`,
		`{"version":2,"bindings":[]}`,
		`{"version":1,"bindings":[{"kind":9}]}`,
	} {
		if err := m.ImportJSON([]byte(bad), &r); err == nil || *m != before || r != beforeRouter {
			t.Fatalf("bad import accepted or replaced live controls: %s", bad)
		}
	}
}
