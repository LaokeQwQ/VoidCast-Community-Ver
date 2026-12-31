package mod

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

func TestModAndRouterAreNoscan(t *testing.T) {
	assertNoscanType(t, reflect.TypeOf(ModEngine{}))
	assertNoscanType(t, reflect.TypeOf(ShortcutRouter{}))
	assertNoscanType(t, reflect.TypeOf(ModFrameInput{}))
	assertNoscanType(t, reflect.TypeOf(LEDFeedbackEvent{}))
}

func TestAudioFFTPeakAndFallSmoothing(t *testing.T) {
	var eng ModEngine
	eng.Reset()

	_ = eng.ConfigureSlot(0, ParamSlot{
		Source:   ModAudioFFT,
		RangeMin: 10.0,
		RangeMax: 20.0,
		FFT: AudioFFTConfig{
			Bank: FFTLow,
			Gain: 2.0,
			Fall: 5.0,
		},
	})
	_ = eng.ConfigureSlot(1, ParamSlot{
		Source:   ModAudioFFT,
		RangeMin: 0.0,
		RangeMax: 1.0,
		FFT: AudioFFTConfig{
			Bank: FFTHigh,
			Gain: 1.0,
			Fall: 2.0,
		},
	})

	// Frame 1: spike low=0.4 * gain 2.0 = 0.8 (instant peak attack -> 10 + 0.8*10 = 18.0)
	eng.EvaluateAll(ModFrameInput{
		DtSec:   0.016,
		FFTLow:  0.4,
		FFTHigh: 0.5,
	})
	if math.Abs(eng.Slots[0].Value-18.0) > 1e-6 {
		t.Fatalf("FFT peak attack value=%v, want 18.0", eng.Slots[0].Value)
	}
	if math.Abs(eng.Slots[1].Value-0.5) > 1e-6 {
		t.Fatalf("FFTHigh peak attack value=%v, want 0.5", eng.Slots[1].Value)
	}

	// Frame 2: audio drops to 0; smooth decay should keep value strictly between 0 and previous peak
	eng.EvaluateAll(ModFrameInput{
		DtSec:   0.1,
		FFTLow:  0.0,
		FFTHigh: 0.0,
	})
	expectedNorm := 0.8 * math.Exp(-5.0*0.1)
	expectedVal := 10.0 + expectedNorm*10.0
	if math.Abs(eng.Slots[0].Value-expectedVal) > 1e-6 {
		t.Fatalf("FFT fall smoothing value=%v, want %v", eng.Slots[0].Value, expectedVal)
	}
	if eng.Slots[0].Value <= 10.0 || eng.Slots[0].Value >= 18.0 {
		t.Fatalf("FFT fall should smoothly decay inside (10, 18), got %v", eng.Slots[0].Value)
	}
}

func TestEnvelopeSixPointCurveShaping(t *testing.T) {
	var eng ModEngine
	eng.Reset()

	easings := []EasingKind{EaseLinear, EaseQuad, EaseSine, EaseExp, EaseBounce}
	for i, ek := range easings {
		cfg := DefaultEnvelopeConfig(ek)
		// Single ramp [0..1] on first segment to verify easing shapes cleanly at midpoint 0.1
		cfg.Points[0] = EnvelopePoint{X: 0.0, Y: 0.0}
		cfg.Points[1] = EnvelopePoint{X: 0.2, Y: 1.0}
		cfg.Points[2] = EnvelopePoint{X: 0.4, Y: 1.0}
		cfg.Points[3] = EnvelopePoint{X: 0.6, Y: 0.5}
		cfg.Points[4] = EnvelopePoint{X: 0.8, Y: 0.2}
		cfg.Points[5] = EnvelopePoint{X: 1.0, Y: 0.0}
		_ = eng.ConfigureSlot(uint16(i), ParamSlot{
			Source:   ModEnvelope,
			RangeMin: 0,
			RangeMax: 1,
			Envelope: cfg,
		})
	}

	// Evaluate at X = 0.1 (u = 0.5 of segment 0..0.2)
	eng.EvaluateAll(ModFrameInput{TimelineNorm: 0.1})

	vLin := eng.Slots[0].Value
	vQuad := eng.Slots[1].Value
	vSine := eng.Slots[2].Value
	vExp := eng.Slots[3].Value
	vBounce := eng.Slots[4].Value

	if math.Abs(vLin-0.5) > 1e-6 {
		t.Fatalf("EaseLinear midpoint=%v, want 0.5", vLin)
	}
	if math.Abs(vQuad-0.25) > 1e-6 {
		t.Fatalf("EaseQuad midpoint=%v, want 0.25", vQuad)
	}
	if math.Abs(vSine-0.5) > 1e-6 {
		t.Fatalf("EaseSine midpoint=%v, want 0.5", vSine)
	}
	if vExp >= 0.1 || vExp <= 0.0 {
		t.Fatalf("EaseExp midpoint=%v out of expected (0, 0.1)", vExp)
	}
	if vBounce <= 0.7 || vBounce >= 0.8 {
		t.Fatalf("EaseBounce midpoint=%v out of expected (0.7, 0.8)", vBounce)
	}
}

func TestLFOStepSeqDashboardCrossfaderSources(t *testing.T) {
	var eng ModEngine
	eng.Reset()

	// LFO Sine, Tri, Square, Saw, Random
	_ = eng.ConfigureSlot(0, ParamSlot{Source: ModLFO, RangeMax: 1, LFO: LFOConfig{Waveform: LFOSine, RateHz: 1}})
	_ = eng.ConfigureSlot(1, ParamSlot{Source: ModLFO, RangeMax: 1, LFO: LFOConfig{Waveform: LFOTri, RateHz: 1}})
	_ = eng.ConfigureSlot(2, ParamSlot{Source: ModLFO, RangeMax: 1, LFO: LFOConfig{Waveform: LFOSquare, RateHz: 1}})
	_ = eng.ConfigureSlot(3, ParamSlot{Source: ModLFO, RangeMax: 1, LFO: LFOConfig{Waveform: LFOSaw, RateHz: 1}})
	_ = eng.ConfigureSlot(4, ParamSlot{Source: ModLFO, RangeMax: 1, LFO: LFOConfig{Waveform: LFORandom, RateHz: 1}})

	// 16-step sequencer (1 beat per step)
	var seq StepSeqConfig
	seq.StepCount = 16
	seq.BeatsPerStep = 1.0
	for i := 0; i < 16; i++ {
		seq.Steps[i] = float64(i) / 15.0
	}
	_ = eng.ConfigureSlot(5, ParamSlot{Source: ModStepSeq, RangeMax: 1, StepSeq: seq})

	// Dashboard 3 + CrossfaderPhase + BpmSync + Timeline + Constant
	_ = eng.ConfigureSlot(6, ParamSlot{Source: ModDashboard, DashboardIndex: 3, RangeMin: -1, RangeMax: 1})
	_ = eng.ConfigureSlot(7, ParamSlot{Source: ModCrossfaderPhase, RangeMax: 1})
	_ = eng.ConfigureSlot(8, ParamSlot{Source: ModBpmSync, RangeMax: 1})
	_ = eng.ConfigureSlot(9, ParamSlot{Source: ModTimeline, RangeMax: 1})
	_ = eng.ConfigureSlot(10, ParamSlot{Source: ModConstant, BaseValue: 0.42, RangeMax: 1})

	var dashes [MaxDashboards]float64
	dashes[3] = 0.75

	eng.EvaluateAll(ModFrameInput{
		TimeSec:      0.25, // phase 0.25
		BeatPhase:    3.75, // step index 3, bpmSync frac 0.75
		TimelineNorm: 0.6,
		Dashboards:   dashes,
		Crossfader:   0.33,
	})

	if math.Abs(eng.Slots[0].Value-1.0) > 1e-6 { // sin(pi/2)=1 -> 0.5+0.5=1
		t.Fatalf("LFOSine at 0.25 = %v, want 1.0", eng.Slots[0].Value)
	}
	if math.Abs(eng.Slots[1].Value-0.5) > 1e-6 { // tri(0.25)=0.5
		t.Fatalf("LFOTri at 0.25 = %v, want 0.5", eng.Slots[1].Value)
	}
	if eng.Slots[2].Value != 1.0 { // square(0.25)=1.0
		t.Fatalf("LFOSquare at 0.25 = %v, want 1.0", eng.Slots[2].Value)
	}
	if math.Abs(eng.Slots[3].Value-0.25) > 1e-6 { // saw(0.25)=0.25
		t.Fatalf("LFOSaw at 0.25 = %v, want 0.25", eng.Slots[3].Value)
	}
	rand1 := eng.Slots[4].Value
	if rand1 < 0 || rand1 > 1 {
		t.Fatalf("LFORandom out of [0,1]: %v", rand1)
	}
	if math.Abs(eng.Slots[5].Value-3.0/15.0) > 1e-6 {
		t.Fatalf("StepSeq step 3 = %v, want %v", eng.Slots[5].Value, 3.0/15.0)
	}
	if math.Abs(eng.Slots[6].Value-0.5) > 1e-6 { // -1 + 0.75*2 = 0.5
		t.Fatalf("Dashboard 3 mapped = %v, want 0.5", eng.Slots[6].Value)
	}
	if math.Abs(eng.Slots[7].Value-0.33) > 1e-6 {
		t.Fatalf("CrossfaderPhase = %v, want 0.33", eng.Slots[7].Value)
	}
	if math.Abs(eng.Slots[8].Value-0.75) > 1e-6 {
		t.Fatalf("BpmSync = %v, want 0.75", eng.Slots[8].Value)
	}
	if math.Abs(eng.Slots[9].Value-0.6) > 1e-6 {
		t.Fatalf("Timeline = %v, want 0.6", eng.Slots[9].Value)
	}
	if math.Abs(eng.Slots[10].Value-0.42) > 1e-6 {
		t.Fatalf("Constant = %v, want 0.42", eng.Slots[10].Value)
	}

	// Verify LFORandom holds value within same cycle and changes on next cycle
	eng.EvaluateAll(ModFrameInput{TimeSec: 0.5})
	if eng.Slots[4].Value != rand1 {
		t.Fatalf("LFORandom should hold within cycle 0: got %v want %v", eng.Slots[4].Value, rand1)
	}
	eng.EvaluateAll(ModFrameInput{TimeSec: 1.2})
	if eng.Slots[4].Value == rand1 {
		t.Fatalf("LFORandom should advance on new cycle")
	}
}

func TestShortcutLearnSoftTakeoverPickupFadeAndMIDILED(t *testing.T) {
	var eng ModEngine
	eng.Reset()
	var router ShortcutRouter
	router.Reset()

	// Slot 10 starts at software value 0.70 (range [0, 1])
	_ = eng.ConfigureSlot(10, ParamSlot{
		Source:    ModConstant,
		BaseValue: 0.70,
		Value:     0.70,
		RangeMin:  0.0,
		RangeMax:  1.0,
	})

	// Learn MIDI CC 7 on channel 1 with SoftTakeoverPickup
	if err := router.BeginLearn(10, ProtoMIDI, 0.0, 1.0, false, SoftTakeoverPickup); err != nil {
		t.Fatal(err)
	}
	if !router.IsLearning() {
		t.Fatal("expected IsLearning=true")
	}
	// Protocol mismatch rejected
	if _, err := router.CommitLearn(OSCAddr("/comp/master")); !errors.Is(err, ErrProtocolMismatch) {
		t.Fatalf("expected ErrProtocolMismatch, got %v", err)
	}
	midiCC7 := MIDIAddr(1, 7)
	if _, err := router.CommitLearn(midiCC7); err != nil {
		t.Fatal(err)
	}
	if router.IsLearning() {
		t.Fatal("expected IsLearning=false after CommitLearn")
	}

	// Hardware fader moves 0.10 -> 0.40 -> 0.60 (still below software 0.70 - 0.03 = 0.67) => IGNORED!
	for _, hw := range []float64{0.10, 0.40, 0.60} {
		r := router.HandleInput(&eng, midiCC7, hw)
		if !r.Matched || r.Applied {
			t.Fatalf("SoftTakeoverPickup should ignore hw=%v before crossing sw=0.70: %+v", hw, r)
		}
		if math.Abs(eng.Slots[10].Value-0.70) > 1e-6 {
			t.Fatalf("software value mutated prematurely to %v", eng.Slots[10].Value)
		}
	}

	// Hardware crosses 0.70 by jumping to 0.75 => PICKED UP!
	r := router.HandleInput(&eng, midiCC7, 0.75)
	if !r.Matched || !r.Applied || math.Abs(eng.Slots[10].Value-0.75) > 1e-6 {
		t.Fatalf("SoftTakeoverPickup failed on crossing 0.70 -> 0.75: %+v val=%v", r, eng.Slots[10].Value)
	}

	// Now tracks smoothly down to 0.50
	r = router.HandleInput(&eng, midiCC7, 0.50)
	if !r.Applied || math.Abs(eng.Slots[10].Value-0.50) > 1e-6 {
		t.Fatalf("SoftTakeoverPickup failed while locked: %+v", r)
	}

	// External software change jumps slot to 0.90 => hardware move to 0.48 must NOT jump software!
	eng.Slots[10].Value = 0.90
	eng.Slots[10].BaseValue = 0.90
	router.NotifySoftwareChange(10, 0.90)

	r = router.HandleInput(&eng, midiCC7, 0.48)
	if r.Applied || math.Abs(eng.Slots[10].Value-0.90) > 1e-6 {
		t.Fatalf("SoftTakeoverPickup should disengage after external software jump: %+v val=%v", r, eng.Slots[10].Value)
	}

	// Drain MIDI LED feedback ring and verify echoes (0.75 -> 95, 0.50 -> 64, 0.90 -> 114)
	var ledBuf [16]LEDFeedbackEvent
	n := router.DrainLEDFeedback(ledBuf[:])
	if n != 3 {
		t.Fatalf("expected 3 MIDI LED feedback events, got %d", n)
	}
	if ledBuf[0].Channel != 1 || ledBuf[0].Control != 7 || ledBuf[0].Value7Bit != 95 {
		t.Fatalf("unexpected LED event 0: %+v", ledBuf[0])
	}
	if ledBuf[2].Value7Bit != 114 {
		t.Fatalf("unexpected LED event 2 (NotifySoftwareChange 0.90): %+v", ledBuf[2])
	}

	// Test OSC + Invert + SoftTakeoverFade + DMX + Keyboard
	_ = eng.ConfigureSlot(11, ParamSlot{Source: ModConstant, BaseValue: 0.0, Value: 0.0, RangeMin: 10, RangeMax: 20})
	oscPath := OSCAddr("/layer1/opacity")
	_, err := router.AddBinding(ShortcutBinding{
		SlotID:       11,
		Addr:         oscPath,
		RangeMin:     10,
		RangeMax:     20,
		Invert:       true,
		SoftTakeover: SoftTakeoverFade,
		FadeRate:     0.5,
	})
	if err != nil {
		t.Fatal(err)
	}
	// hw=0.0 -> inverted target=1.0 -> fade 0.5 from sw=0.0 => 0.5 => value=15.0
	rFade := router.HandleInput(&eng, oscPath, 0.0)
	if !rFade.Applied || math.Abs(rFade.Value-15.0) > 1e-6 {
		t.Fatalf("SoftTakeoverFade + Invert expected 15.0, got %+v", rFade)
	}

	// Keyboard & DMX bindings
	_, _ = router.AddBinding(ShortcutBinding{SlotID: 12, Addr: KeyboardAddr(1, 0x20), RangeMin: 0, RangeMax: 1})
	_, _ = router.AddBinding(ShortcutBinding{SlotID: 13, Addr: DMXAddr(2, 12), RangeMin: 0, RangeMax: 255})
	if res := router.HandleInput(&eng, KeyboardAddr(1, 0x20), 1.0); !res.Applied || res.Value != 1.0 {
		t.Fatalf("Keyboard binding failed: %+v", res)
	}
	if res := router.HandleInput(&eng, DMXAddr(2, 12), 1.0); !res.Applied || res.Value != 255.0 {
		t.Fatalf("DMX binding failed: %+v", res)
	}
}

func TestModEngineZeroAllocs(t *testing.T) {
	var eng ModEngine
	eng.Reset()
	var router ShortcutRouter
	router.Reset()

	_ = eng.ConfigureSlot(0, ParamSlot{Source: ModAudioFFT, RangeMax: 1, FFT: AudioFFTConfig{Bank: FFTLow, Gain: 1.2, Fall: 4}})
	_ = eng.ConfigureSlot(1, ParamSlot{Source: ModEnvelope, RangeMax: 1, Envelope: DefaultEnvelopeConfig(EaseBounce)})
	_ = eng.ConfigureSlot(2, ParamSlot{Source: ModLFO, RangeMax: 1, LFO: LFOConfig{Waveform: LFOSine, RateHz: 2}})
	_ = eng.ConfigureSlot(3, ParamSlot{Source: ModStepSeq, RangeMax: 1})
	midi := MIDIAddr(0, 10)
	_, _ = router.AddBinding(ShortcutBinding{SlotID: 4, Addr: midi, RangeMax: 1, SoftTakeover: SoftTakeoverOff})

	in := ModFrameInput{DtSec: 0.016, TimeSec: 1.2, BPM: 128, BeatPhase: 2.5, TimelineNorm: 0.4, FFTLow: 0.7}
	var ledBuf [8]LEDFeedbackEvent

	allocs := testing.AllocsPerRun(1000, func() {
		eng.EvaluateAll(in)
		router.HandleInput(&eng, midi, 0.5)
		_ = router.DrainLEDFeedback(ledBuf[:])
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkModEngineEval(b *testing.B) {
	var eng ModEngine
	eng.Reset()
	for i := uint16(0); i < MaxParamSlots; i++ {
		src := ModSource(i % 9)
		_ = eng.ConfigureSlot(i, ParamSlot{
			Source:         src,
			DashboardIndex: uint8(i % MaxDashboards),
			RangeMin:       0,
			RangeMax:       1,
			FFT:            AudioFFTConfig{Bank: FFTBank(i % 3), Gain: 1.2, Fall: 4.0},
			Envelope:       DefaultEnvelopeConfig(EasingKind(i % 5)),
			LFO:            LFOConfig{Waveform: LFOWaveform(i % 5), RateHz: 1.5},
		})
	}
	in := ModFrameInput{
		DtSec:        0.016667,
		TimeSec:      1.25,
		BPM:          128.0,
		BeatPhase:    2.66,
		TimelineNorm: 0.42,
		FFTLow:       0.65,
		FFTMid:       0.45,
		FFTHigh:      0.30,
		Crossfader:   0.5,
	}

	b.ReportAllocs()
	for b.Loop() {
		eng.EvaluateAll(in)
	}
}

func TestLEDRingWrapAndInvalidOSCAddress(t *testing.T) {
	var r ShortcutRouter
	r.ledHead, r.ledTail = ^uint32(0)-3, ^uint32(0)-3
	for i := 0; i < LEDFeedbackRingSize+2; i++ {
		r.pushLEDFeedback(LEDFeedbackEvent{BindingID: uint16(i)})
	}
	var out [LEDFeedbackRingSize]LEDFeedbackEvent
	if r.LEDFeedbackPending() != len(out) || r.DrainLEDFeedback(out[:]) != len(out) {
		t.Error("LED queue stalled across counter wrap")
	} else {
		for i, event := range out {
			if event.BindingID != uint16(i+2) {
				t.Fatalf("wrong FIFO order at %d: %+v", i, event)
			}
		}
	}
	bad := ShortcutAddr{Proto: ProtoOSC, OSCPathLen: MaxOSCPathBytes + 1}
	if _, err := r.AddBinding(ShortcutBinding{Addr: bad}); err != ErrInvalidBinding {
		t.Fatal("accepted impossible OSC path length")
	}
}

func TestNonFiniteModulationDoesNotPoisonFollowingFrames(t *testing.T) {
	var m ModEngine
	m.Reset()
	_ = m.ConfigureSlot(1, ParamSlot{Source: ModAudioFFT, FFT: AudioFFTConfig{Gain: 1, Fall: 4}})
	m.EvaluateAll(ModFrameInput{FFTLow: 0.8})
	m.EvaluateAll(ModFrameInput{FFTLow: math.NaN(), DtSec: math.NaN()})
	m.EvaluateAll(ModFrameInput{FFTLow: 1})
	if m.Slots[1].Value != 1 {
		t.Fatalf("valid frame after invalid FFT left value %v", m.Slots[1].Value)
	}
}
