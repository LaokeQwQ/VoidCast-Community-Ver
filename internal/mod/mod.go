package mod

import (
	"errors"
	"math"
)

const (
	// MaxParamSlots bounds the fixed noscan parameter modulation table.
	MaxParamSlots = 256
	// MaxBindings bounds the fixed noscan shortcut binding table.
	MaxBindings = 256
	// MaxDashboards bounds the Dashboard macro dials (0..7).
	MaxDashboards = 8
	// MaxSeqSteps bounds the Step Sequencer pattern length.
	MaxSeqSteps = 16
	// EnvelopePointCount is the fixed 6-point envelope curve resolution.
	EnvelopePointCount = 6
	// LEDFeedbackRingSize is the power-of-two capacity of the MIDI LED feedback ring.
	LEDFeedbackRingSize = 256
	// MaxOSCPathBytes bounds inline OSC address storage without heap strings.
	MaxOSCPathBytes = 64

	// InvalidSlotID indicates an unbound or invalid parameter slot.
	InvalidSlotID uint16 = 0xFFFF
)

// Compile-time power-of-two check for LEDFeedbackRingSize.
var _ [0]byte = [LEDFeedbackRingSize & (LEDFeedbackRingSize - 1)]byte{}

var (
	ErrInvalidSlot       = errors.New("mod: invalid param slot id")
	ErrBindingsFull      = errors.New("mod: shortcut binding table full")
	ErrNotLearning       = errors.New("mod: learn mode is not active")
	ErrInvalidBinding    = errors.New("mod: invalid shortcut binding")
	ErrProtocolMismatch  = errors.New("mod: input protocol does not match learn filter")
	ErrInvalidDashboard  = errors.New("mod: dashboard index out of [0, 7] range")
)

// ModSource selects how a ParamSlot computes its modulated value.
type ModSource uint8

const (
	ModConstant ModSource = iota
	ModTimeline
	ModBpmSync
	ModAudioFFT
	ModEnvelope
	ModLFO
	ModStepSeq
	ModDashboard
	ModCrossfaderPhase
)

// FFTBank selects low, mid, or high audio spectrum bands.
type FFTBank uint8

const (
	FFTLow FFTBank = iota
	FFTMid
	FFTHigh
)

// EasingKind defines the interpolation curve between Envelope control points.
type EasingKind uint8

const (
	EaseLinear EasingKind = iota
	EaseQuad
	EaseSine
	EaseExp
	EaseBounce
)

// LFOWaveform selects the periodic oscillator shape.
type LFOWaveform uint8

const (
	LFOSine LFOWaveform = iota
	LFOTri
	LFOSquare
	LFOSaw
	LFORandom
)

// EnvelopePoint defines one normalized (X, Y) vertex in [0, 1]^2.
type EnvelopePoint struct {
	X float64
	Y float64
}

// EnvelopeConfig configures a 6-point eased envelope modulator (noscan).
type EnvelopeConfig struct {
	Points       [EnvelopePointCount]EnvelopePoint
	Easing       EasingKind
	UseBeatPhase bool
}

// DefaultEnvelopeConfig returns a 6-point ramp-up/sustain/ramp-down curve.
func DefaultEnvelopeConfig(easing EasingKind) EnvelopeConfig {
	return EnvelopeConfig{
		Easing: easing,
		Points: [EnvelopePointCount]EnvelopePoint{
			{X: 0.0, Y: 0.0},
			{X: 0.2, Y: 0.4},
			{X: 0.4, Y: 0.8},
			{X: 0.6, Y: 1.0},
			{X: 0.8, Y: 0.5},
			{X: 1.0, Y: 0.0},
		},
	}
}

// AudioFFTConfig configures peak + fall audio spectrum modulation.
type AudioFFTConfig struct {
	Bank FFTBank
	Gain float64
	Fall float64 // exponential decay rate (1/sec); higher = faster fall
}

// LFOConfig configures periodic or beat-synced LFO modulation.
type LFOConfig struct {
	Waveform    LFOWaveform
	RateHz      float64 // Hz when BeatSynced==false, cycles/beat when BeatSynced==true
	BeatSynced  bool
	PhaseOffset float64
}

// StepSeqConfig configures a 16-step beat-locked pattern sequencer.
type StepSeqConfig struct {
	Steps        [MaxSeqSteps]float64
	StepCount    uint8
	BeatsPerStep float64
}

// ParamSlot is a pointer-free (noscan) parameter modulation slot.
type ParamSlot struct {
	Active         bool
	Invert         bool
	Source         ModSource
	DashboardIndex uint8

	BaseValue  float64
	RangeMin   float64
	RangeMax   float64
	Normalized float64
	Value      float64

	FFTState           float64
	LFORandomCurrent   float64
	LFORandomLastCycle uint64

	FFT      AudioFFTConfig
	Envelope EnvelopeConfig
	LFO      LFOConfig
	StepSeq  StepSeqConfig
}

// ModFrameInput supplies per-frame clock, audio FFT, dashboard, and crossfader state (noscan).
type ModFrameInput struct {
	DtSec        float64
	TimeSec      float64
	BPM          float64
	BeatPhase    float64
	TimelineNorm float64
	FFTLow       float64
	FFTMid       float64
	FFTHigh      float64
	Dashboards   [MaxDashboards]float64
	Crossfader   float64
}

// ModEngine evaluates up to MaxParamSlots modulation channels with zero heap allocations (noscan).
type ModEngine struct {
	Slots [MaxParamSlots]ParamSlot
	prng  uint64
}

// Reset clears all modulation slots without allocating.
func (m *ModEngine) Reset() {
	if m == nil {
		return
	}
	*m = ModEngine{
		prng: 0x2545F4914F6CDD1D,
	}
	for i := 0; i < MaxParamSlots; i++ {
		m.Slots[i].RangeMax = 1.0
		m.Slots[i].FFT.Gain = 1.0
		m.Slots[i].FFT.Fall = 4.0
		m.Slots[i].LFO.RateHz = 1.0
		m.Slots[i].StepSeq.StepCount = MaxSeqSteps
		m.Slots[i].StepSeq.BeatsPerStep = 0.25
		m.Slots[i].Envelope = DefaultEnvelopeConfig(EaseLinear)
	}
}

// ConfigureSlot installs a ParamSlot at slotID.
func (m *ModEngine) ConfigureSlot(slotID uint16, slot ParamSlot) error {
	if m == nil || int(slotID) >= MaxParamSlots {
		return ErrInvalidSlot
	}
	if slot.DashboardIndex >= MaxDashboards {
		return ErrInvalidDashboard
	}
	if slot.RangeMin == 0 && slot.RangeMax == 0 {
		slot.RangeMax = 1.0
	}
	if slot.StepSeq.StepCount == 0 || slot.StepSeq.StepCount > MaxSeqSteps {
		slot.StepSeq.StepCount = MaxSeqSteps
	}
	if slot.StepSeq.BeatsPerStep <= 0 {
		slot.StepSeq.BeatsPerStep = 0.25
	}
	slot.Active = true
	m.Slots[slotID] = slot
	return nil
}

// EvaluateAll evaluates every active ParamSlot for the current frame with zero allocations.
func (m *ModEngine) EvaluateAll(in ModFrameInput) {
	if m == nil {
		return
	}
	if !(in.DtSec >= 0) || math.IsInf(in.DtSec, 0) {
		in.DtSec = 0
	}
	if in.BPM <= 0 {
		in.BPM = 120.0
	}

	for i := 0; i < MaxParamSlots; i++ {
		s := &m.Slots[i]
		if !s.Active {
			continue
		}

		var norm float64
		switch s.Source {
		case ModConstant:
			span := s.RangeMax - s.RangeMin
			if span != 0 {
				norm = clamp01((s.BaseValue - s.RangeMin) / span)
			} else {
				norm = clamp01(s.BaseValue)
			}
			s.Normalized = norm
			s.Value = s.BaseValue
			continue

		case ModTimeline:
			norm = clamp01(in.TimelineNorm)

		case ModBpmSync:
			norm = frac(in.BeatPhase)

		case ModAudioFFT:
			var band float64
			switch s.FFT.Bank {
			case FFTLow:
				band = in.FFTLow
			case FFTMid:
				band = in.FFTMid
			case FFTHigh:
				band = in.FFTHigh
			}
			gain := s.FFT.Gain
			if gain <= 0 {
				gain = 1.0
			}
			target := clamp01(band * gain)
			if target >= s.FFTState || s.FFT.Fall <= 0 {
				s.FFTState = target
			} else {
				s.FFTState = target + (s.FFTState-target)*math.Exp(-s.FFT.Fall*in.DtSec)
			}
			norm = clamp01(s.FFTState)

		case ModEnvelope:
			x := in.TimelineNorm
			if s.Envelope.UseBeatPhase {
				x = frac(in.BeatPhase)
			}
			norm = evalEnvelope(s.Envelope, clamp01(x))

		case ModLFO:
			rate := s.LFO.RateHz
			if rate == 0 {
				rate = 1.0
			}
			var totalCycles float64
			if s.LFO.BeatSynced {
				totalCycles = in.BeatPhase*rate + s.LFO.PhaseOffset
			} else {
				totalCycles = in.TimeSec*rate + s.LFO.PhaseOffset
			}
			phase := frac(totalCycles)
			switch s.LFO.Waveform {
			case LFOSine:
				norm = 0.5 + 0.5*math.Sin(2.0*math.Pi*phase)
			case LFOTri:
				norm = 1.0 - math.Abs(2.0*phase-1.0)
			case LFOSquare:
				if phase < 0.5 {
					norm = 1.0
				} else {
					norm = 0.0
				}
			case LFOSaw:
				norm = phase
			case LFORandom:
				cycle := uint64(math.Floor(math.Abs(totalCycles))) + 1
				if cycle != s.LFORandomLastCycle {
					s.LFORandomLastCycle = cycle
					s.LFORandomCurrent = m.nextUnitFloat()
				}
				norm = s.LFORandomCurrent
			}

		case ModStepSeq:
			steps := int(s.StepSeq.StepCount)
			if steps <= 0 || steps > MaxSeqSteps {
				steps = MaxSeqSteps
			}
			bps := s.StepSeq.BeatsPerStep
			if bps <= 0 {
				bps = 0.25
			}
			idx := int(math.Floor(in.BeatPhase/bps)) % steps
			if idx < 0 {
				idx += steps
			}
			norm = clamp01(s.StepSeq.Steps[idx])

		case ModDashboard:
			di := int(s.DashboardIndex)
			if di >= 0 && di < MaxDashboards {
				norm = clamp01(in.Dashboards[di])
			}

		case ModCrossfaderPhase:
			norm = clamp01(in.Crossfader)
		}

		if s.Invert {
			norm = 1.0 - norm
		}
		s.Normalized = norm
		s.Value = s.RangeMin + norm*(s.RangeMax-s.RangeMin)
	}
}

func evalEnvelope(cfg EnvelopeConfig, x float64) float64 {
	if x <= cfg.Points[0].X {
		return clamp01(cfg.Points[0].Y)
	}
	last := EnvelopePointCount - 1
	if x >= cfg.Points[last].X {
		return clamp01(cfg.Points[last].Y)
	}
	for i := 0; i < last; i++ {
		p0 := cfg.Points[i]
		p1 := cfg.Points[i+1]
		if x >= p0.X && x <= p1.X {
			dx := p1.X - p0.X
			if dx <= 0 {
				return clamp01(p1.Y)
			}
			u := (x - p0.X) / dx
			e := applyEasing(cfg.Easing, u)
			return clamp01(p0.Y + e*(p1.Y-p0.Y))
		}
	}
	return clamp01(cfg.Points[last].Y)
}

func applyEasing(kind EasingKind, u float64) float64 {
	u = clamp01(u)
	switch kind {
	case EaseLinear:
		return u
	case EaseQuad:
		return u * u
	case EaseSine:
		return 0.5 * (1.0 - math.Cos(math.Pi*u))
	case EaseExp:
		if u <= 0 {
			return 0
		}
		return (math.Pow(2.0, 10.0*u) - 1.0) / 1023.0
	case EaseBounce:
		return easeOutBounce(u)
	default:
		return u
	}
}

func easeOutBounce(x float64) float64 {
	const n1 = 7.5625
	const d1 = 2.75
	switch {
	case x < 1.0/d1:
		return n1 * x * x
	case x < 2.0/d1:
		x -= 1.5 / d1
		return n1*x*x + 0.75
	case x < 2.5/d1:
		x -= 2.25 / d1
		return n1*x*x + 0.9375
	default:
		x -= 2.625 / d1
		return n1*x*x + 0.984375
	}
}

// Protocol identifies the external control protocol for a ShortcutBinding.
type Protocol uint8

const (
	ProtoAny Protocol = iota
	ProtoKeyboard
	ProtoMIDI
	ProtoOSC
	ProtoDMX
)

// SoftTakeoverMode selects VDMX6-grade hardware/software takeover behavior.
type SoftTakeoverMode uint8

const (
	SoftTakeoverOff SoftTakeoverMode = iota
	SoftTakeoverPickup
	SoftTakeoverFade
)

// ShortcutAddr uniquely identifies a Keyboard, MIDI, OSC, or DMX control without heap strings (noscan).
type ShortcutAddr struct {
	Proto      Protocol
	Channel    uint16
	Control    uint32
	OSCPathLen uint8
	OSCPath    [MaxOSCPathBytes]byte
}

// KeyboardAddr builds a ShortcutAddr for a key code and modifier mask.
func KeyboardAddr(modifiers uint16, keyCode uint32) ShortcutAddr {
	return ShortcutAddr{Proto: ProtoKeyboard, Channel: modifiers, Control: keyCode}
}

// MIDIAddr builds a ShortcutAddr for a MIDI channel (0..15) and CC/Note number (0..127).
func MIDIAddr(channel uint8, cc uint8) ShortcutAddr {
	return ShortcutAddr{Proto: ProtoMIDI, Channel: uint16(channel), Control: uint32(cc)}
}

// DMXAddr builds a ShortcutAddr for an Art-Net/sACN DMX universe and 1-based channel.
func DMXAddr(universe uint16, dmxChannel uint16) ShortcutAddr {
	return ShortcutAddr{Proto: ProtoDMX, Channel: universe, Control: uint32(dmxChannel)}
}

// OSCAddr builds a pointer-free ShortcutAddr from an OSC path string.
func OSCAddr(path string) ShortcutAddr {
	addr := ShortcutAddr{Proto: ProtoOSC}
	n := len(path)
	if n > MaxOSCPathBytes {
		n = MaxOSCPathBytes
	}
	addr.OSCPathLen = uint8(n)
	var h uint32 = 2166136261
	for i := 0; i < n; i++ {
		b := path[i]
		addr.OSCPath[i] = b
		h ^= uint32(b)
		h *= 16777619
	}
	addr.Control = h
	return addr
}

func (a ShortcutAddr) equals(b ShortcutAddr) bool {
	if a.OSCPathLen > MaxOSCPathBytes || a.Proto != b.Proto || a.Channel != b.Channel || a.Control != b.Control || a.OSCPathLen != b.OSCPathLen {
		return false
	}
	for i := uint8(0); i < a.OSCPathLen; i++ {
		if a.OSCPath[i] != b.OSCPath[i] {
			return false
		}
	}
	return true
}

// ShortcutBinding maps one hardware/network input to a ParamSlot (noscan).
type ShortcutBinding struct {
	Active          bool
	Invert          bool
	PickedUp        bool
	HasLastHW       bool
	MIDILEDEnabled  bool
	SoftTakeover    SoftTakeoverMode
	SlotID          uint16
	Addr            ShortcutAddr
	RangeMin        float64
	RangeMax        float64
	PickupTolerance float64
	FadeRate        float64
	LastHWNorm      float64
	LastAppliedNorm float64
}

// LEDFeedbackEvent carries a bi-directional MIDI LED echo update (noscan).
type LEDFeedbackEvent struct {
	BindingID uint16
	SlotID    uint16
	Channel   uint8
	Control   uint8
	Value7Bit uint8
	Active    bool
}

// InputResult reports the outcome of routing a hardware input through ShortcutRouter.
type InputResult struct {
	Matched bool
	Applied bool
	SlotID  uint16
	Value   float64
}

// ShortcutRouter routes Keyboard/MIDI/OSC/DMX events with Learn, SoftTakeover, and MIDI LED feedback (noscan).
type ShortcutRouter struct {
	Bindings [MaxBindings]ShortcutBinding

	learning      bool
	learnSlotID   uint16
	learnProto    Protocol
	learnBinding  ShortcutBinding

	ledRing [LEDFeedbackRingSize]LEDFeedbackEvent
	ledHead uint32
	ledTail uint32
}

// Reset clears all bindings, learn state, and LED feedback events without allocating.
func (r *ShortcutRouter) Reset() {
	if r == nil {
		return
	}
	*r = ShortcutRouter{
		learnSlotID: InvalidSlotID,
	}
}

// BeginLearn arms Learn mode for slotID with default binding parameters.
func (r *ShortcutRouter) BeginLearn(slotID uint16, proto Protocol, rangeMin, rangeMax float64, invert bool, takeover SoftTakeoverMode) error {
	if r == nil || int(slotID) >= MaxParamSlots {
		return ErrInvalidSlot
	}
	if rangeMin == 0 && rangeMax == 0 {
		rangeMax = 1.0
	}
	r.learning = true
	r.learnSlotID = slotID
	r.learnProto = proto
	r.learnBinding = ShortcutBinding{
		Active:          true,
		SlotID:          slotID,
		RangeMin:        rangeMin,
		RangeMax:        rangeMax,
		Invert:          invert,
		SoftTakeover:    takeover,
		PickupTolerance: 0.03,
		FadeRate:        0.25,
		MIDILEDEnabled:  proto == ProtoMIDI || proto == ProtoAny,
	}
	return nil
}

// CancelLearn aborts Learn mode without creating a binding.
func (r *ShortcutRouter) CancelLearn() {
	if r == nil {
		return
	}
	r.learning = false
	r.learnSlotID = InvalidSlotID
}

// IsLearning reports whether Learn mode is currently active.
func (r *ShortcutRouter) IsLearning() bool {
	if r == nil {
		return false
	}
	return r.learning
}

// CommitLearn binds addr to the armed Learn slot and returns the binding index.
func (r *ShortcutRouter) CommitLearn(addr ShortcutAddr) (uint16, error) {
	if r == nil || !r.learning {
		return 0, ErrNotLearning
	}
	if r.learnProto != ProtoAny && addr.Proto != r.learnProto {
		return 0, ErrProtocolMismatch
	}
	b := r.learnBinding
	b.Addr = addr
	if addr.Proto == ProtoMIDI {
		b.MIDILEDEnabled = true
	}
	idx, err := r.AddBinding(b)
	if err != nil {
		return 0, err
	}
	r.learning = false
	r.learnSlotID = InvalidSlotID
	return idx, nil
}

// AddBinding installs a ShortcutBinding directly in the first free slot (or updates an identical addr+slot).
func (r *ShortcutRouter) AddBinding(b ShortcutBinding) (uint16, error) {
	if r == nil || int(b.SlotID) >= MaxParamSlots || b.Addr.OSCPathLen > MaxOSCPathBytes {
		return 0, ErrInvalidBinding
	}
	if b.RangeMin == 0 && b.RangeMax == 0 {
		b.RangeMax = 1.0
	}
	if b.PickupTolerance <= 0 {
		b.PickupTolerance = 0.03
	}
	if b.FadeRate <= 0 {
		b.FadeRate = 0.25
	}
	b.Active = true

	freeIdx := -1
	for i := 0; i < MaxBindings; i++ {
		if r.Bindings[i].Active {
			if r.Bindings[i].SlotID == b.SlotID && r.Bindings[i].Addr.equals(b.Addr) {
				r.Bindings[i] = b
				return uint16(i), nil
			}
		} else if freeIdx < 0 {
			freeIdx = i
		}
	}
	if freeIdx < 0 {
		return 0, ErrBindingsFull
	}
	r.Bindings[freeIdx] = b
	return uint16(freeIdx), nil
}

// HandleInput routes an incoming hardware/network value in [0, 1] to matching bindings,
// applying Invert, RangeMin/RangeMax, VDMX6 SoftTakeover, and MIDI LED feedback with zero allocations.
func (r *ShortcutRouter) HandleInput(engine *ModEngine, addr ShortcutAddr, rawNorm float64) InputResult {
	return r.handleInput(engine, addr, rawNorm, InvalidSlotID)
}

// User mappings have already converted each target's mode independently.
// Public HandleInput still broadcasts a single raw hardware value to all bindings.
func (r *ShortcutRouter) handleInput(engine *ModEngine, addr ShortcutAddr, rawNorm float64, onlySlot uint16) InputResult {
	var res InputResult
	if r == nil || engine == nil {
		return res
	}
	hw := clamp01(rawNorm)

	for i := 0; i < MaxBindings; i++ {
		b := &r.Bindings[i]
		if !b.Active || (onlySlot != InvalidSlotID && onlySlot != b.SlotID) ||
			!b.Addr.equals(addr) || int(b.SlotID) >= MaxParamSlots {
			continue
		}
		res.Matched = true
		res.SlotID = b.SlotID

		slot := &engine.Slots[b.SlotID]
		targetNorm := hw
		if b.Invert {
			targetNorm = 1.0 - hw
		}

		swNorm := normalizeInRange(slot.Value, b.RangeMin, b.RangeMax)
		tol := b.PickupTolerance
		if tol <= 0 {
			tol = 0.03
		}

		apply := false
		appliedNorm := targetNorm

		switch b.SoftTakeover {
		case SoftTakeoverOff:
			b.PickedUp = true
			apply = true

		case SoftTakeoverPickup:
			// If software value moved externally since our last write, require re-pickup.
			if b.PickedUp && b.HasLastHW && math.Abs(swNorm-b.LastAppliedNorm) > tol {
				b.PickedUp = false
			}
			if !b.PickedUp {
				withinTol := math.Abs(targetNorm-swNorm) <= tol
				crossed := b.HasLastHW &&
					((b.LastHWNorm < swNorm && targetNorm >= swNorm) ||
						(b.LastHWNorm > swNorm && targetNorm <= swNorm))
				if withinTol || crossed {
					b.PickedUp = true
				}
			}
			apply = b.PickedUp

		case SoftTakeoverFade:
			if math.Abs(targetNorm-swNorm) <= tol {
				b.PickedUp = true
				appliedNorm = targetNorm
			} else {
				b.PickedUp = false
				rate := clamp01(b.FadeRate)
				if rate < 0.05 {
					rate = 0.05
				}
				appliedNorm = clamp01(swNorm + (targetNorm-swNorm)*rate)
			}
			apply = true
		}

		b.LastHWNorm = targetNorm
		b.HasLastHW = true

		if !apply {
			res.Value = slot.Value
			continue
		}

		outVal := b.RangeMin + appliedNorm*(b.RangeMax-b.RangeMin)
		slot.Active = true
		slot.Source = ModConstant
		slot.BaseValue = outVal
		slot.Normalized = appliedNorm
		slot.Value = outVal
		b.LastAppliedNorm = appliedNorm

		if b.MIDILEDEnabled || b.Addr.Proto == ProtoMIDI {
			ledNorm := appliedNorm
			if b.Invert {
				ledNorm = 1.0 - appliedNorm
			}
			r.pushLEDFeedback(LEDFeedbackEvent{
				BindingID: uint16(i),
				SlotID:    b.SlotID,
				Channel:   uint8(b.Addr.Channel & 0x0F),
				Control:   uint8(b.Addr.Control & 0x7F),
				Value7Bit: uint8(math.Round(clamp01(ledNorm) * 127.0)),
				Active:    ledNorm > 0,
			})
		}

		res.Applied = true
		res.Value = outVal
	}
	return res
}

// NotifySoftwareChange pushes MIDI LED feedback whenever software updates slotID externally.
func (r *ShortcutRouter) NotifySoftwareChange(slotID uint16, value float64) {
	if r == nil {
		return
	}
	for i := 0; i < MaxBindings; i++ {
		b := &r.Bindings[i]
		if !b.Active || b.SlotID != slotID {
			continue
		}
		if b.MIDILEDEnabled || b.Addr.Proto == ProtoMIDI {
			norm := normalizeInRange(value, b.RangeMin, b.RangeMax)
			if b.Invert {
				norm = 1.0 - norm
			}
			r.pushLEDFeedback(LEDFeedbackEvent{
				BindingID: uint16(i),
				SlotID:    slotID,
				Channel:   uint8(b.Addr.Channel & 0x0F),
				Control:   uint8(b.Addr.Control & 0x7F),
				Value7Bit: uint8(math.Round(clamp01(norm) * 127.0)),
				Active:    norm > 0,
			})
		}
	}
}

// DrainLEDFeedback copies up to len(dst) pending MIDI LED feedback events into dst with zero allocations.
func (r *ShortcutRouter) DrainLEDFeedback(dst []LEDFeedbackEvent) int {
	if r == nil || len(dst) == 0 {
		return 0
	}
	count := 0
	for count < len(dst) && r.ledHead != r.ledTail {
		dst[count] = r.ledRing[r.ledHead&(LEDFeedbackRingSize-1)]
		r.ledHead++
		count++
	}
	return count
}

// LEDFeedbackPending returns the number of queued MIDI LED feedback events.
func (r *ShortcutRouter) LEDFeedbackPending() int {
	if r == nil {
		return 0
	}
	return int(r.ledTail - r.ledHead)
}

func (r *ShortcutRouter) pushLEDFeedback(ev LEDFeedbackEvent) {
	if r.ledTail-r.ledHead >= LEDFeedbackRingSize {
		r.ledHead++
	}
	r.ledRing[r.ledTail&(LEDFeedbackRingSize-1)] = ev
	r.ledTail++
}

func (m *ModEngine) nextUnitFloat() float64 {
	x := m.prng
	if x == 0 {
		x = 0x2545F4914F6CDD1D
	}
	x ^= x >> 12
	x ^= x << 25
	x ^= x >> 27
	m.prng = x
	return float64((x*0x2545F4914F6CDD1D)>>11) / float64(uint64(1)<<53)
}

func clamp01(v float64) float64 {
	if math.IsNaN(v) || v < 0 {
		return 0
	}
	if v > 1 {
		return 1
	}
	return v
}

func frac(v float64) float64 {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return 0
	}
	r := v - math.Floor(v)
	if r < 0 {
		r += 1.0
	}
	return r
}

func normalizeInRange(val, minV, maxV float64) float64 {
	span := maxV - minV
	if span == 0 {
		return clamp01(val)
	}
	return clamp01((val - minV) / span)
}
