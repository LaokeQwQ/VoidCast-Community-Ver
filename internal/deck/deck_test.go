package deck

import (
	"errors"
	"math"
	"reflect"
	"testing"
)

func assertNoscanType(t *testing.T, rt reflect.Type) {
	t.Helper()
	switch rt.Kind() {
	case reflect.Bool,
		reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64,
		reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr,
		reflect.Float32, reflect.Float64, reflect.Complex64, reflect.Complex128:
		return
	case reflect.Array:
		assertNoscanType(t, rt.Elem())
	case reflect.Struct:
		for i := 0; i < rt.NumField(); i++ {
			assertNoscanType(t, rt.Field(i).Type)
		}
	default:
		t.Fatalf("type %s contains pointer-bearing kind %s (violates noscan)", rt, rt.Kind())
	}
}

func TestDeckEngineIsNoscan(t *testing.T) {
	assertNoscanType(t, reflect.TypeOf(DeckEngine{}))
	assertNoscanType(t, reflect.TypeOf(StepStats{}))
}

func TestTriggerStylesNormalPianoToggle(t *testing.T) {
	var e DeckEngine
	e.Reset()

	// Normal
	cNorm := DefaultClipSlot(1, 4.0)
	cNorm.TriggerStyle = TriggerNormal
	if err := e.SetSlot(0, 0, 0, cNorm); err != nil {
		t.Fatal(err)
	}
	if err := e.TriggerClip(0, 0); err != nil {
		t.Fatal(err)
	}
	e.Step(1.0, 120, 0)
	if !e.Layers[0].HasActiveClip || math.Abs(e.Layers[0].LiveClip.Playhead-0.25) > 1e-6 {
		t.Fatalf("normal clip playhead=%v, want 0.25", e.Layers[0].LiveClip.Playhead)
	}
	// Re-trigger Normal resets playhead to InPoint
	if err := e.TriggerClip(0, 0); err != nil {
		t.Fatal(err)
	}
	if e.Layers[0].LiveClip.Playhead != 0.0 {
		t.Fatalf("normal re-trigger did not reset playhead: %v", e.Layers[0].LiveClip.Playhead)
	}

	// Piano momentary release
	cPiano := DefaultClipSlot(2, 4.0)
	cPiano.TriggerStyle = TriggerPiano
	_ = e.SetSlot(0, 1, 0, cPiano)
	if err := e.TriggerClip(1, 0); err != nil {
		t.Fatal(err)
	}
	if !e.Layers[1].HasActiveClip {
		t.Fatal("piano clip should be active after trigger")
	}
	if err := e.ReleaseClip(1, 0); err != nil {
		t.Fatal(err)
	}
	if e.Layers[1].HasActiveClip {
		t.Fatal("piano clip should eject on ReleaseClip")
	}

	// Toggle
	cToggle := DefaultClipSlot(3, 4.0)
	cToggle.TriggerStyle = TriggerToggle
	_ = e.SetSlot(0, 2, 0, cToggle)
	if err := e.TriggerClip(2, 0); err != nil {
		t.Fatal(err)
	}
	if !e.Layers[2].HasActiveClip {
		t.Fatal("toggle clip should start on first trigger")
	}
	if err := e.TriggerClip(2, 0); err != nil {
		t.Fatal(err)
	}
	if e.Layers[2].HasActiveClip {
		t.Fatal("toggle clip should eject on second trigger")
	}
}

func TestTargetModesAndLockAndIgnoreColumn(t *testing.T) {
	var e DeckEngine
	e.Reset()
	e.ActiveLayer = 3

	cActive := DefaultClipSlot(10, 4.0)
	cActive.TargetMode = TargetActiveLayer
	_ = e.SetSlot(0, 0, 0, cActive)
	if err := e.TriggerClip(0, 0); err != nil {
		t.Fatal(err)
	}
	if !e.Layers[3].HasActiveClip || e.Layers[3].LiveClip.ClipID != 10 {
		t.Fatalf("TargetActiveLayer failed: layer 3 active=%v id=%d", e.Layers[3].HasActiveClip, e.Layers[3].LiveClip.ClipID)
	}

	// FreeLayer picks lowest free layer (layer 0 is free)
	cFree := DefaultClipSlot(11, 4.0)
	cFree.TargetMode = TargetFreeLayer
	_ = e.SetSlot(0, 2, 1, cFree)
	if err := e.TriggerClip(2, 1); err != nil {
		t.Fatal(err)
	}
	if !e.Layers[0].HasActiveClip || e.Layers[0].LiveClip.ClipID != 11 {
		t.Fatalf("TargetFreeLayer expected layer 0, got active=%v", e.Layers[0].HasActiveClip)
	}

	// LockContent + IgnoreColumnTrigger
	e.Layers[1].LockContent = true
	c1 := DefaultClipSlot(12, 4.0)
	_ = e.SetSlot(0, 1, 2, c1)
	if err := e.TriggerClip(1, 2); !errors.Is(err, ErrLayerLocked) {
		t.Fatalf("expected ErrLayerLocked, got %v", err)
	}

	c2 := DefaultClipSlot(13, 4.0)
	c2.IgnoreColumnTrigger = true
	_ = e.SetSlot(0, 2, 2, c2)
	_ = e.TriggerColumn(2)
	if e.Layers[1].HasActiveClip || e.Layers[2].HasActiveClip {
		t.Fatal("LockContent or IgnoreColumnTrigger violated in TriggerColumn")
	}
}

func TestBeatSnapQuantizedFire(t *testing.T) {
	var e DeckEngine
	e.Reset()

	// Verify all BeatSnap values
	if BeatSnapOff.Beats() != 0 || BeatSnapQuarterBeat.Beats() != 0.25 ||
		BeatSnapHalfBeat.Beats() != 0.5 || BeatSnapOneBeat.Beats() != 1.0 ||
		BeatSnapTwoBeats.Beats() != 2.0 || BeatSnapOneBar.Beats() != 4.0 ||
		BeatSnapTwoBars.Beats() != 8.0 || BeatSnapFourBars.Beats() != 16.0 {
		t.Fatal("BeatSnap.Beats() mismatch")
	}

	// Advance clock to beat 0.2 (120 BPM = 2 beats/sec => 0.1s)
	e.Step(0.1, 120.0, 0.2)
	c := DefaultClipSlot(20, 4.0)
	c.BeatSnap = BeatSnapOneBeat
	_ = e.SetSlot(0, 0, 0, c)

	if err := e.TriggerClip(0, 0); err != nil {
		t.Fatal(err)
	}
	if e.Layers[0].HasActiveClip {
		t.Fatal("BeatSnapOneBeat clip must NOT fire immediately at beat 0.2")
	}
	if !e.Layers[0].Pending.Pending || math.Abs(e.Layers[0].Pending.TargetBeat-1.0) > 1e-9 {
		t.Fatalf("pending trigger unexpected: %+v", e.Layers[0].Pending)
	}

	// Step to beat 0.8: still pending
	s1 := e.Step(0.3, 120.0, 0.8)
	if s1.PendingFired != 0 || e.Layers[0].HasActiveClip {
		t.Fatal("BeatSnapOneBeat fired early at beat 0.8")
	}

	// Step to beat 1.0: quantized trigger fires!
	s2 := e.Step(0.1, 120.0, 1.0)
	if s2.PendingFired != 1 || !e.Layers[0].HasActiveClip || e.Layers[0].LiveClip.ClipID != 20 {
		t.Fatalf("BeatSnapOneBeat did not fire at beat 1.0: stats=%+v active=%v", s2, e.Layers[0].HasActiveClip)
	}
}

func TestPlayModesPingPongOneShotLoopRandom(t *testing.T) {
	var e DeckEngine
	e.Reset()

	// PingPong with trim [0.2, 0.8], duration 1.0s => span=0.6
	pp := DefaultClipSlot(30, 1.0)
	pp.PlayMode = PlayPingPong
	pp.InPoint = 0.2
	pp.OutPoint = 0.8
	_ = e.SetSlot(0, 0, 0, pp)
	_ = e.TriggerClip(0, 0)

	// Step 0.5s: 0.2 + 0.5 = 0.7 (forward)
	e.Step(0.5, 120, 0)
	if math.Abs(e.Layers[0].LiveClip.Playhead-0.7) > 1e-6 || e.Layers[0].LiveClip.Direction != 1 {
		t.Fatalf("pingpong forward failed: head=%v dir=%d", e.Layers[0].LiveClip.Playhead, e.Layers[0].LiveClip.Direction)
	}
	// Step 0.2s: 0.7 + 0.2 = 0.9 -> reflects off 0.8 to 0.7, Direction = -1!
	e.Step(0.2, 120, 0)
	if math.Abs(e.Layers[0].LiveClip.Playhead-0.7) > 1e-6 || e.Layers[0].LiveClip.Direction != -1 {
		t.Fatalf("pingpong bounce failed: head=%v dir=%d", e.Layers[0].LiveClip.Playhead, e.Layers[0].LiveClip.Direction)
	}
	// Step 0.6s: 0.7 - 0.6 = 0.1 -> reflects off 0.2 to 0.3, Direction = +1!
	e.Step(0.6, 120, 0)
	if math.Abs(e.Layers[0].LiveClip.Playhead-0.3) > 1e-6 || e.Layers[0].LiveClip.Direction != 1 {
		t.Fatalf("pingpong lower bounce failed: head=%v dir=%d", e.Layers[0].LiveClip.Playhead, e.Layers[0].LiveClip.Direction)
	}

	// OneShotEject
	ose := DefaultClipSlot(31, 1.0)
	ose.PlayMode = PlayOneShotEject
	_ = e.SetSlot(0, 1, 0, ose)
	_ = e.TriggerClip(1, 0)
	e.Step(1.1, 120, 0)
	if e.Layers[1].HasActiveClip {
		t.Fatal("OneShotEject should eject after reaching OutPoint")
	}

	// OneShotHold
	osh := DefaultClipSlot(32, 1.0)
	osh.PlayMode = PlayOneShotHold
	osh.OutPoint = 0.9
	_ = e.SetSlot(0, 2, 0, osh)
	_ = e.TriggerClip(2, 0)
	e.Step(1.0, 120, 0)
	if !e.Layers[2].HasActiveClip || !e.Layers[2].LiveClip.Holding || math.Abs(e.Layers[2].LiveClip.Playhead-0.9) > 1e-6 {
		t.Fatalf("OneShotHold failed: active=%v holding=%v head=%v",
			e.Layers[2].HasActiveClip, e.Layers[2].LiveClip.Holding, e.Layers[2].LiveClip.Playhead)
	}

	// PlayRandom stays within [InPoint, OutPoint]
	pr := DefaultClipSlot(33, 2.0)
	pr.PlayMode = PlayRandom
	pr.InPoint = 0.25
	pr.OutPoint = 0.75
	pr.RandomIntervalSec = 0.1
	_ = e.SetSlot(0, 3, 0, pr)
	_ = e.TriggerClip(3, 0)
	e.Step(0.15, 120, 0)
	h := e.Layers[3].LiveClip.Playhead
	if h < 0.25 || h > 0.75 {
		t.Fatalf("PlayRandom playhead %v out of trim bounds [0.25, 0.75]", h)
	}
}

func TestAutopilotBagShuffleNoImmediateRepeats(t *testing.T) {
	var e DeckEngine
	e.Reset()

	const numClips = 4
	for c := uint8(0); c < numClips; c++ {
		slot := DefaultClipSlot(uint32(100+c), 0.5)
		slot.PlayMode = PlayOneShotEject
		slot.Autopilot = AutopilotBag
		if err := e.SetSlot(0, 0, c, slot); err != nil {
			t.Fatal(err)
		}
	}

	_ = e.TriggerClip(0, 0)
	prevCol := e.Layers[0].ActiveCol

	// Run across 20 transitions (5 full bags of 4 clips) and assert NO immediate repeat ever happens!
	transitions := 0
	for step := 0; step < 200 && transitions < 20; step++ {
		s := e.Step(0.6, 120, 0)
		if s.AutopilotTransitions > 0 {
			curCol := e.Layers[0].ActiveCol
			if curCol == prevCol {
				t.Fatalf("AutopilotBag repeated column %d immediately at transition %d", curCol, transitions)
			}
			prevCol = curCol
			transitions++
		}
	}
	if transitions < 20 {
		t.Fatalf("expected 20 autopilot transitions, got %d", transitions)
	}
}

func TestAutopilotNextPrevOtherSpecific(t *testing.T) {
	var e DeckEngine
	e.Reset()

	c0 := DefaultClipSlot(1, 0.5)
	c0.PlayMode = PlayOneShotEject
	c0.Autopilot = AutopilotNext
	c2 := DefaultClipSlot(2, 0.5)
	c2.PlayMode = PlayOneShotEject
	c2.Autopilot = AutopilotSpecific
	c2.AutopilotTargetCol = 5
	c5 := DefaultClipSlot(3, 0.5)
	c5.PlayMode = PlayOneShotEject
	c5.Autopilot = AutopilotPrevious

	_ = e.SetSlot(0, 0, 0, c0)
	_ = e.SetSlot(0, 0, 2, c2)
	_ = e.SetSlot(0, 0, 5, c5)

	_ = e.TriggerClip(0, 0)
	e.Step(0.6, 120, 0) // Next -> col 2
	if e.Layers[0].ActiveCol != 2 {
		t.Fatalf("AutopilotNext expected col 2, got %d", e.Layers[0].ActiveCol)
	}
	e.Step(0.6, 120, 0) // Specific -> col 5
	if e.Layers[0].ActiveCol != 5 {
		t.Fatalf("AutopilotSpecific expected col 5, got %d", e.Layers[0].ActiveCol)
	}
	e.Step(0.6, 120, 0) // Previous -> col 2
	if e.Layers[0].ActiveCol != 2 {
		t.Fatalf("AutopilotPrevious expected col 2, got %d", e.Layers[0].ActiveCol)
	}
}

func TestPersistentClipSurvivesSwitchDeck(t *testing.T) {
	var e DeckEngine
	e.Reset()

	pClip := DefaultClipSlot(201, 4.0)
	pClip.Persistent = true
	npClip := DefaultClipSlot(202, 4.0)
	npClip.Persistent = false

	_ = e.SetSlot(0, 0, 0, pClip)
	_ = e.SetSlot(0, 1, 0, npClip)
	_ = e.TriggerClip(0, 0)
	_ = e.TriggerClip(1, 0)

	e.Step(1.0, 120, 0) // both at 0.25
	if err := e.SwitchDeck(1); err != nil {
		t.Fatal(err)
	}
	if !e.Layers[0].HasActiveClip || e.Layers[0].LiveClip.ClipID != 201 {
		t.Fatal("persistent clip on layer 0 should survive SwitchDeck(1)")
	}
	if e.Layers[1].HasActiveClip {
		t.Fatal("non-persistent clip on layer 1 should eject on SwitchDeck(1)")
	}
	e.Step(1.0, 120, 0)
	if math.Abs(e.Layers[0].LiveClip.Playhead-0.5) > 1e-6 {
		t.Fatalf("persistent clip playhead=%v, want 0.5", e.Layers[0].LiveClip.Playhead)
	}
}

func TestAutoTransitionSmoothstepBlend(t *testing.T) {
	var e DeckEngine
	e.Reset()

	if err := e.SetLayerConfig(0, 1.0, 1.0, BlendAlpha, MaskDisabled, BusThru, 1000.0); err != nil {
		t.Fatal(err)
	}
	c1 := DefaultClipSlot(301, 10.0)
	c2 := DefaultClipSlot(302, 10.0)
	_ = e.SetSlot(0, 0, 0, c1)
	_ = e.SetSlot(0, 0, 1, c2)

	_ = e.TriggerClip(0, 0)
	_ = e.TriggerClip(0, 1)

	if !e.Layers[0].HasOutgoingClip || e.Layers[0].OutgoingClip.ClipID != 301 || e.Layers[0].LiveClip.ClipID != 302 {
		t.Fatal("AutoTransition should hold outgoing clip 301 while incoming 302 starts")
	}

	// At t = 0.25 (250ms): smoothstep(0.25) = 3*(0.0625) - 2*(0.015625) = 0.15625
	s1 := e.Step(0.25, 120, 0)
	if s1.ActiveTransitions != 1 || math.Abs(e.Layers[0].TransitionWeight-0.15625) > 1e-6 {
		t.Fatalf("smoothstep at 250ms = %v, want 0.15625", e.Layers[0].TransitionWeight)
	}
	// At t = 0.50 (500ms): smoothstep(0.5) = 0.5
	e.Step(0.25, 120, 0)
	if math.Abs(e.Layers[0].TransitionWeight-0.5) > 1e-6 {
		t.Fatalf("smoothstep at 500ms = %v, want 0.5", e.Layers[0].TransitionWeight)
	}
	// At t = 1.0 (1000ms): completes and drops OutgoingClip
	e.Step(0.5, 120, 0)
	if e.Layers[0].HasOutgoingClip || e.Layers[0].TransitionWeight != 1.0 {
		t.Fatalf("AutoTransition should finish at 1000ms: outgoing=%v weight=%v",
			e.Layers[0].HasOutgoingClip, e.Layers[0].TransitionWeight)
	}
}

func TestBeatLooprCatchUpAndRelativePickUp(t *testing.T) {
	var e DeckEngine
	e.Reset()

	// 120 BPM = 2 beats/sec; 8s clip => 16 beats total, 1 beat = 0.0625 playhead.
	c := DefaultClipSlot(401, 8.0)
	c.EffectClip = true
	_ = e.SetSlot(0, 0, 0, c)
	_ = e.TriggerClip(0, 0)

	// Engage 1-beat BeatLoopr with CatchUp=true at playhead 0.0
	if err := e.SetBeatLoopr(0, BeatLooprOne, true); err != nil {
		t.Fatal(err)
	}
	// Run for 1.5s (= 3 beats -> inside 1-beat loop of size 0.0625, playhead wraps to 0.0)
	e.Step(1.5, 120, 0)
	if e.Layers[0].LiveClip.Playhead >= 0.0625 {
		t.Fatalf("BeatLoopr should confine playhead inside 1-beat loop [0, 0.0625), got %v", e.Layers[0].LiveClip.Playhead)
	}
	// Disengage BeatLoopr with CatchUp=true: playhead jumps to 1.5 / 8.0 = 0.1875!
	if err := e.SetBeatLoopr(0, BeatLooprOff, true); err != nil {
		t.Fatal(err)
	}
	if math.Abs(e.Layers[0].LiveClip.Playhead-0.1875) > 1e-6 {
		t.Fatalf("BeatLoopr CatchUp playhead=%v, want 0.1875", e.Layers[0].LiveClip.Playhead)
	}

	// RelativePickUp inherits previous clip playhead
	cRel := DefaultClipSlot(402, 8.0)
	cRel.RelativePickUp = true
	_ = e.SetSlot(0, 0, 1, cRel)
	_ = e.TriggerClip(0, 1)
	if math.Abs(e.Layers[0].LiveClip.Playhead-0.1875) > 1e-6 {
		t.Fatalf("RelativePickUp playhead=%v, want 0.1875", e.Layers[0].LiveClip.Playhead)
	}
}

func TestLayerMixerSoloBypassCrossfaderMasterDanger(t *testing.T) {
	var e DeckEngine
	e.Reset()

	if e.IsMasterOpacityDanger() {
		t.Fatal("MasterOpacity=1.0 should not flag danger")
	}
	e.MasterOpacity = 0.8
	if !e.IsMasterOpacityDanger() {
		t.Fatal("MasterOpacity<1.0 must flag danger")
	}

	_ = e.SetLayerConfig(0, 0.5, 1.0, BlendAdd50, MaskOneBelow, BusA, 0)
	_ = e.SetLayerConfig(1, 1.0, 0.8, BlendMask50, MaskAllBelow, BusB, 0)
	_ = e.SetSlot(0, 0, 0, DefaultClipSlot(501, 5.0))
	_ = e.SetSlot(0, 1, 0, DefaultClipSlot(502, 5.0))
	_ = e.TriggerClip(0, 0)
	_ = e.TriggerClip(1, 0)

	e.Crossfader = 0.25 // BusA = 0.75, BusB = 0.25
	op0 := e.EffectiveLayerOpacity(0)
	op1 := e.EffectiveLayerOpacity(1)
	if math.Abs(op0-(0.5*0.8*0.75)) > 1e-6 {
		t.Fatalf("layer 0 effective opacity=%v, want 0.3", op0)
	}
	if math.Abs(op1-(1.0*0.8*0.25)) > 1e-6 {
		t.Fatalf("layer 1 effective opacity=%v, want 0.2", op1)
	}

	// Solo layer 1 silences layer 0
	e.Layers[1].Solo = true
	if e.EffectiveLayerOpacity(0) != 0.0 || e.EffectiveLayerOpacity(1) == 0.0 {
		t.Fatal("Solo on layer 1 failed to mute layer 0")
	}
	e.Layers[1].Solo = false
	e.Layers[0].Bypass = true
	if e.EffectiveLayerOpacity(0) != 0.0 {
		t.Fatal("Bypass on layer 0 should return 0 effective opacity")
	}

	// Ensure all 19 blend modes are distinct constants
	modes := []BlendMode{
		BlendAlpha, BlendAlphaCut, BlendAdd, BlendScreen, BlendLighten,
		BlendDodge, BlendMultiply, BlendDarken, BlendBurn, BlendOverlay,
		BlendSoftLight, BlendHardLight, BlendDifference, BlendExclusion, BlendSubtract,
		BlendLumaKey, BlendLumaKeyInv, BlendAdd50, BlendMask50,
	}
	seen := make(map[BlendMode]bool, len(modes))
	for _, m := range modes {
		if seen[m] {
			t.Fatalf("duplicate BlendMode value %d", m)
		}
		seen[m] = true
	}
	if len(seen) != 19 {
		t.Fatalf("expected 19 BlendMode constants, got %d", len(seen))
	}
}

func TestDeckEngineStepZeroAllocs(t *testing.T) {
	var e DeckEngine
	e.Reset()
	for l := uint8(0); l < 4; l++ {
		_ = e.SetLayerConfig(l, 1.0, 1.0, BlendAlpha, MaskDisabled, BusThru, 500)
		for c := uint8(0); c < 4; c++ {
			slot := DefaultClipSlot(uint32(l*10+c+1), 4.0)
			slot.PlayMode = PlayPingPong
			slot.Autopilot = AutopilotBag
			_ = e.SetSlot(0, l, c, slot)
		}
		_ = e.TriggerClip(l, 0)
	}

	allocs := testing.AllocsPerRun(1000, func() {
		stats := e.Step(0.016, 128.0, 0)
		if stats.ActiveClips != 4 {
			t.Fatalf("ActiveClips=%d, want 4", stats.ActiveClips)
		}
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkDeckEngineStep(b *testing.B) {
	var e DeckEngine
	e.Reset()
	for l := uint8(0); l < MaxLayers; l++ {
		_ = e.SetLayerConfig(l, 0.9, 1.0, BlendAdd, MaskDisabled, BusThru, 250)
		for c := uint8(0); c < 4; c++ {
			slot := DefaultClipSlot(uint32(l*10+c+1), 4.0)
			slot.PlayMode = PlayLoop
			slot.Autopilot = AutopilotBag
			_ = e.SetSlot(0, l, c, slot)
		}
		_ = e.TriggerClip(l, 0)
		_ = e.TriggerClip(l, 1) // start AutoTransition on all 8 layers
	}

	b.ReportAllocs()
	for b.Loop() {
		stats := e.Step(0.016667, 128.0, 0)
		if stats.ActiveClips != MaxLayers {
			b.Fatalf("expected %d active clips, got %d", MaxLayers, stats.ActiveClips)
		}
	}
}

func TestRoutedClipOwnershipAndIndependentPianoRelease(t *testing.T) {
	var e DeckEngine
	e.Reset()
	e.ActiveLayer = 3
	a := DefaultClipSlot(42, 4)
	a.TriggerStyle = TriggerPiano
	b := a // Identical clip IDs in two source cells must still be independent.
	b.TargetMode = TargetActiveLayer
	_ = e.SetSlot(0, 0, 1, a)
	_ = e.SetSlot(0, 1, 1, b)
	_ = e.SetSlot(0, 3, 1, DefaultClipSlot(43, 8))
	_ = e.TriggerClip(0, 1)
	_ = e.TriggerClip(1, 1)
	e.Step(1, 120, 0)
	if src, other := e.Decks[0].Slots[1][1], e.Decks[0].Slots[3][1]; !src.Active || src.Playhead != 0.25 || other.Active || other.Playhead != 0 {
		t.Errorf("routed playhead leaked into target cell: source=%+v target=%+v", src, other)
	}
	_ = e.ReleaseClip(0, 1)
	if e.Layers[0].HasActiveClip || !e.Layers[3].HasActiveClip {
		t.Fatal("releasing one piano cell affected another row in the same column")
	}
	_ = e.ReleaseClip(1, 1)
	if e.Layers[3].HasActiveClip || e.Decks[0].Slots[1][1].Active {
		t.Fatal("routed piano cell remained active after release")
	}
}

func TestReplacingAndClearingRoutedToggle(t *testing.T) {
	var e DeckEngine
	e.Reset()
	e.ActiveLayer = 2
	e.Layers[2].TransitionDurationMs = 1000
	c := DefaultClipSlot(1, 8)
	c.TargetMode, c.TriggerStyle = TargetActiveLayer, TriggerToggle
	_ = e.SetSlot(0, 0, 3, c)
	_ = e.SetSlot(0, 1, 3, c)
	_ = e.TriggerClip(0, 3)
	_ = e.TriggerClip(1, 3)
	if !e.Layers[2].HasOutgoingClip || !e.Layers[2].HasActiveClip || e.Decks[0].Slots[0][3].Active || !e.Decks[0].Slots[1][3].Active {
		t.Fatal("distinct toggle cell mistaken for the current source")
	}
	_ = e.ClearLayer(2)
	if stats := e.Step(0.1, 120, 0); stats.ActiveTransitions != 0 || stats.ActiveClips != 0 || e.Decks[0].Slots[1][3].Active {
		t.Fatalf("clear left a transition or an active slot: %+v", stats)
	}
	_ = e.TriggerClip(0, 3)
	_ = e.SwitchDeck(1)
	if e.Decks[0].Slots[0][3].Active {
		t.Fatal("switching decks retained an ejected source")
	}
}

func TestBeatLooprAcrossTrimBoundary(t *testing.T) {
	var e DeckEngine
	e.Reset()
	c := DefaultClipSlot(1, 2)
	c.InPoint, c.OutPoint = 0.25, 0.75
	_ = e.SetSlot(0, 0, 0, c)
	_ = e.TriggerClip(0, 0)
	e.Step(0.875, 120, 0) // anchor 0.6875, loop length 0.25
	_ = e.SetBeatLoopr(0, BeatLooprOne, false)
	for i, want := range []float64{0.25, 0.3125, 0.375, 0.6875} {
		e.Step(0.125, 120, 0)
		if got := e.Layers[0].LiveClip.Playhead; got != want {
			t.Fatalf("loop step %d: got %v, want %v", i, got, want)
		}
	}
}

func TestDeckFiniteInputsAndPingPongOvershoot(t *testing.T) {
	var e DeckEngine
	e.Reset()
	c := DefaultClipSlot(1, 1)
	c.PlayMode = PlayPingPong
	c.InPoint = math.NaN()
	if err := e.SetSlot(0, 0, 0, c); err != ErrInvalidTrim {
		t.Fatal("accepted non-finite trim")
	}
	if err := e.SetLayerConfig(0, math.NaN(), 1, BlendAlpha, MaskDisabled, BusThru, 0); err != ErrInvalidOpacity {
		t.Fatal("accepted non-finite opacity")
	}
	c.InPoint, c.OutPoint = 0.25, 0.75
	for _, dir := range []int8{1, -1} {
		c.Direction = dir
		_ = e.SetSlot(0, 0, 0, c)
		_ = e.TriggerClip(0, 0)
		e.Step(math.Inf(1), 120, math.NaN())
		e.Step(500000000.625, 120, 0)
		got := e.Layers[0].LiveClip
		want := 0.5 + float64(dir)*0.125
		if got.Playhead != want || got.Direction != -dir || got.LoopCompleted != 1000000001 || math.IsNaN(e.TotalBeats) {
			t.Fatalf("invalid reflection: %+v; clock %v", got, e.TotalBeats)
		}
	}
}
