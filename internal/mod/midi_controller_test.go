package mod

import (
	"math"
	"reflect"
	"testing"
)

func TestMIDIControllerTypesAreNoscan(t *testing.T) {
	assertNoscanType(t, reflect.TypeOf(ControllerAction{}))
	assertNoscanType(t, reflect.TypeOf(MIDIControllerSurface{}))
}

func TestAPC40MkIIRouterAndLEDFeedbackBatch(t *testing.T) {
	var eng ModEngine
	eng.Reset()

	// Software pre-sets Layer 1 opacity (slot 0) to 0.75 so SoftTakeoverPickup must engage first.
	_ = eng.ConfigureSlot(SlotLayerOpacityBase+0, ParamSlot{
		Source: ModConstant, BaseValue: 0.75, Value: 0.75, RangeMin: 0, RangeMax: 1,
	})

	router := BuildAPC40MkIIRouter()
	var surf MIDIControllerSurface
	surf.Reset(ProfileAPC40MkII)

	// Drain initial encoder ring mode messages
	var out [64]MIDIMessage
	if n := surf.ComputeLEDFeedbackBatch(&out); n != 16 {
		t.Fatalf("initial ComputeLEDFeedbackBatch count = %d, want 16 (8 ring modes + 8 ring vals)", n)
	}

	// 1. 8x5 Clip Matrix Pad (row 0, col 3 -> Note 35 on CH 0)
	note := APC40ClipNote(0, 3)
	if note != 35 {
		t.Fatalf("APC40ClipNote(0,3) = %d, want 35", note)
	}
	act := surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: note, Data2: 127}, &eng, router)
	if act.Kind != ActionClipTrigger || !act.Applied || act.Row != 0 || act.Col != 3 {
		t.Fatalf("Clip trigger mismatch: %+v", act)
	}

	// Verify RGB LED states for all 6 ClipVisualStates
	surf.SetClipMatrixState(1, 0, ClipStateEmpty)
	surf.SetClipMatrixState(1, 1, ClipStateLoaded)
	surf.SetClipMatrixState(1, 2, ClipStatePlaying)
	surf.SetClipMatrixState(1, 3, ClipStatePreview)
	surf.SetClipMatrixState(1, 4, ClipStateEffect)
	surf.SetClipMatrixState(1, 5, ClipStateStrobe)
	nLED := surf.ComputeLEDFeedbackBatch(&out)
	if nLED != 6 {
		t.Fatalf("expected 6 clip LED updates (row 0 col 3 + 5 changed states), got %d", nLED)
	}

	// Check exact APC40 RGB velocities
	gotVel := map[uint8]uint8{}
	for i := 0; i < nLED; i++ {
		gotVel[out[i].Data1] = out[i].Data2
	}
	if gotVel[APC40ClipNote(1, 1)] != LEDClipLoaded ||
		gotVel[APC40ClipNote(1, 2)] != LEDClipPlaying ||
		gotVel[APC40ClipNote(1, 3)] != LEDClipPreview ||
		gotVel[APC40ClipNote(1, 4)] != LEDClipEffect ||
		gotVel[APC40ClipNote(1, 5)] != LEDClipStrobe {
		t.Fatalf("unexpected APC40 RGB LED velocities: %+v", gotVel)
	}

	// 2. Channel Fader 1 (CC 7 CH 0) SoftTakeoverPickup prevents jump
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC | 0, Data1: 7, Data2: 20}, &eng, router)
	if act.Kind != ActionLayerFader || act.Applied {
		t.Fatalf("expected SoftTakeoverPickup to block jump from 0.75 to 20/127: %+v", act)
	}
	// Cross 0.75 with 108 (~0.85) -> picked up!
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC | 0, Data1: 7, Data2: 108}, &eng, router)
	if !act.Applied || math.Abs(eng.Slots[SlotLayerOpacityBase+0].Value-108.0/127.0) > 1e-4 {
		t.Fatalf("fader pickup failed: %+v val=%v", act, eng.Slots[SlotLayerOpacityBase+0].Value)
	}

	// 3. Master Fader (CC 14 CH 0) & Crossfader (CC 15 CH 0)
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCMasterFader, Data2: 0}, &eng, router)
	if act.Kind != ActionMasterFader || !act.Applied {
		t.Fatalf("master fader failed: %+v", act)
	}
	// Crossfader (CC 15 CH 0) starts at sw=0.0 with SoftTakeoverPickup: 64 is blocked until touching 0
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCCrossfader, Data2: 64}, &eng, router)
	if act.Kind != ActionCrossfader || act.Applied {
		t.Fatalf("crossfader pickup should block jump from 0.0 to 0.5: %+v", act)
	}
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCCrossfader, Data2: 0}, &eng, router)
	if act.Kind != ActionCrossfader || !act.Applied {
		t.Fatalf("crossfader pickup at 0 failed: %+v", act)
	}
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCCrossfader, Data2: 64}, &eng, router)
	if act.Kind != ActionCrossfader || !act.Applied || math.Abs(act.Value-64.0/127.0) > 1e-4 {
		t.Fatalf("crossfader move after pickup failed: %+v", act)
	}

	// 4. Track Control Knob D1 (CC 48 CH 0) & Device Control Encoder M1 (CC 16 CH 0)
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCTrackKnobStart, Data2: 0}, &eng, router)
	if act.Kind != ActionTrackKnob || !act.Applied {
		t.Fatalf("track knob D1 pickup failed: %+v", act)
	}
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCDeviceEncStart, Data2: 96}, &eng, router)
	if act.Kind != ActionDeviceEncoder || !act.Applied || math.Abs(act.Value-96.0/127.0) > 1e-4 {
		t.Fatalf("device encoder M1 failed: %+v", act)
	}

	// 5. Piano Momentary Scene Button (Note 82), Tap Tempo (Note 99), Play/Sync (Note 91)
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: 82, Data2: 127}, &eng, router)
	if act.Kind != ActionPianoButton || !act.Pressed || !act.Applied || eng.Slots[SlotPianoPadBase].Value != 1.0 {
		t.Fatalf("piano press failed: %+v", act)
	}
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOff, Data1: 82, Data2: 0}, &eng, router)
	if act.Kind != ActionPianoButton || act.Pressed || !act.Applied || eng.Slots[SlotPianoPadBase].Value != 0.0 {
		t.Fatalf("piano release failed: %+v", act)
	}
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: APC40NoteTapTempo, Data2: 127}, &eng, router)
	if act.Kind != ActionTapTempo || !act.Applied {
		t.Fatalf("tap tempo failed: %+v", act)
	}
	act = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: APC40NotePlaySync, Data2: 127}, &eng, router)
	if act.Kind != ActionPlaySync || !act.Applied {
		t.Fatalf("play/sync failed: %+v", act)
	}
}

func TestMIDIControllerSelectedLayerModeAndProfiles(t *testing.T) {
	var eng ModEngine
	eng.Reset()
	router := BuildAPC40MkIIRouter()

	for _, prof := range []ControllerProfile{ProfileGenericCC, ProfileAPC40MkII, ProfileAPCMiniMk2, ProfileLaunchpadPro} {
		var surf MIDIControllerSurface
		surf.Reset(prof)
		surf.ClipMode = ClipMatrixSelectedLayer
		surf.SelectedLayer = 2
		act := surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: 5, Data2: 127}, &eng, router)
		if prof != ProfileGenericCC && (act.Kind != ActionClipTrigger || act.Row != 2 || act.Col != 5) {
			t.Fatalf("profile %d SelectedLayer mode mismatch: %+v", prof, act)
		}
	}
}

func TestAPC40ControllerZeroAllocs(t *testing.T) {
	var eng ModEngine
	eng.Reset()
	router := BuildAPC40MkIIRouter()
	var surf MIDIControllerSurface
	surf.Reset(ProfileAPC40MkII)

	var out [64]MIDIMessage
	_ = surf.ComputeLEDFeedbackBatch(&out)

	msgEnc := MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCDeviceEncStart, Data2: 64}
	msgPad := MIDIMessage{Status: MIDIStatusNoteOn, Data1: 12, Data2: 127}

	allocs := testing.AllocsPerRun(1000, func() {
		_ = surf.ProcessMIDI(msgEnc, &eng, router)
		_ = surf.ProcessMIDI(msgPad, &eng, router)
		_ = surf.ComputeLEDFeedbackBatch(&out)
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkAPC40ProcessAndLEDFeedback(b *testing.B) {
	var eng ModEngine
	eng.Reset()
	router := BuildAPC40MkIIRouter()
	var surf MIDIControllerSurface
	surf.Reset(ProfileAPC40MkII)

	var out [64]MIDIMessage
	_ = surf.ComputeLEDFeedbackBatch(&out)

	b.ReportAllocs()
	var v uint8
	for b.Loop() {
		v = (v + 1) & 0x7F
		_ = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusCC, Data1: APC40CCDeviceEncStart, Data2: v}, &eng, router)
		_ = surf.ProcessMIDI(MIDIMessage{Status: MIDIStatusNoteOn, Data1: v % APC40MatrixPads, Data2: 127}, &eng, router)
		_ = surf.ComputeLEDFeedbackBatch(&out)
	}
}
