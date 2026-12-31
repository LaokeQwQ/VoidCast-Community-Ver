package deck

import (
	"errors"
	"math"
)

const (
	// MaxLayers bounds the composition layer stack without heap allocations.
	MaxLayers = 8
	// MaxCols bounds columns per deck without heap allocations.
	MaxCols = 64
	// MaxDecks bounds decks per composition without heap allocations.
	MaxDecks = 8

	// InvalidIndex denotes an unset deck, layer, or column index.
	InvalidIndex uint8 = 0xFF
)

var (
	ErrInvalidDeck    = errors.New("deck: invalid deck index")
	ErrInvalidLayer   = errors.New("deck: invalid layer index")
	ErrInvalidColumn  = errors.New("deck: invalid column index")
	ErrEmptyClipSlot  = errors.New("deck: empty clip slot")
	ErrLayerLocked    = errors.New("deck: layer content is locked")
	ErrInvalidTrim    = errors.New("deck: invalid in/out trim range")
	ErrInvalidOpacity = errors.New("deck: opacity out of [0, 1] range")
)

// TriggerStyle controls how clip triggering responds to press and release.
type TriggerStyle uint8

const (
	TriggerNormal TriggerStyle = iota
	TriggerPiano
	TriggerToggle
)

// TargetMode selects which layer receives a triggered clip.
type TargetMode uint8

const (
	TargetOwnLayer TargetMode = iota
	TargetActiveLayer
	TargetFreeLayer
)

// BeatSnap quantizes clip triggers to a musical beat grid.
type BeatSnap uint8

const (
	BeatSnapOff BeatSnap = iota
	BeatSnapQuarterBeat
	BeatSnapHalfBeat
	BeatSnapOneBeat
	BeatSnapTwoBeats
	BeatSnapOneBar
	BeatSnapTwoBars
	BeatSnapFourBars
)

// Beats returns the quantization interval in beats (0 for BeatSnapOff).
func (b BeatSnap) Beats() float64 {
	switch b {
	case BeatSnapQuarterBeat:
		return 0.25
	case BeatSnapHalfBeat:
		return 0.5
	case BeatSnapOneBeat:
		return 1.0
	case BeatSnapTwoBeats:
		return 2.0
	case BeatSnapOneBar:
		return 4.0
	case BeatSnapTwoBars:
		return 8.0
	case BeatSnapFourBars:
		return 16.0
	default:
		return 0.0
	}
}

// AutopilotMode determines automatic clip advancement when a clip finishes.
type AutopilotMode uint8

const (
	AutopilotOff AutopilotMode = iota
	AutopilotNext
	AutopilotPrevious
	AutopilotRandom
	AutopilotOther
	AutopilotBag
	AutopilotSpecific
)

// PlayMode defines playhead wrap/bounce/one-shot behavior within [InPoint, OutPoint].
type PlayMode uint8

const (
	PlayLoop PlayMode = iota
	PlayPingPong
	PlayOneShotEject
	PlayOneShotHold
	PlayRandom
)

// MaskMode controls how a layer masks layers beneath it.
type MaskMode uint8

const (
	MaskDisabled MaskMode = iota
	MaskOneBelow
	MaskAllBelow
)

// BlendMode enumerates the 19 essential Resolume compositing blend modes.
type BlendMode uint8

const (
	BlendAlpha BlendMode = iota
	BlendAlphaCut
	BlendAdd
	BlendScreen
	BlendLighten
	BlendDodge
	BlendMultiply
	BlendDarken
	BlendBurn
	BlendOverlay
	BlendSoftLight
	BlendHardLight
	BlendDifference
	BlendExclusion
	BlendSubtract
	BlendLumaKey
	BlendLumaKeyInv
	BlendAdd50
	BlendMask50
)

// CrossfaderBus assigns a layer to Crossfader bus A, bus B, or Thru.
type CrossfaderBus uint8

const (
	BusThru CrossfaderBus = iota
	BusA
	BusB
)

// BeatLooprMode slices an active clip into a tight beat-locked loop.
type BeatLooprMode uint8

const (
	BeatLooprOff BeatLooprMode = iota
	BeatLooprQuarter
	BeatLooprHalf
	BeatLooprOne
	BeatLooprTwo
	BeatLooprFour
)

// Beats returns the loop duration in beats (0 when BeatLooprOff).
func (m BeatLooprMode) Beats() float64 {
	switch m {
	case BeatLooprQuarter:
		return 0.25
	case BeatLooprHalf:
		return 0.5
	case BeatLooprOne:
		return 1.0
	case BeatLooprTwo:
		return 2.0
	case BeatLooprFour:
		return 4.0
	default:
		return 0.0
	}
}

// ClipSlot is a pointer-free (noscan) value struct describing a single clip cell.
type ClipSlot struct {
	ClipID              uint32
	Occupied            bool
	Active              bool
	Holding             bool
	Persistent          bool
	EffectClip          bool
	IgnoreColumnTrigger bool
	BeatLooprCatchUp    bool
	RelativePickUp      bool

	TriggerStyle       TriggerStyle
	TargetMode         TargetMode
	BeatSnap           BeatSnap
	Autopilot          AutopilotMode
	AutopilotTargetCol uint8
	PlayMode           PlayMode
	BeatLoopr          BeatLooprMode
	Direction          int8 // +1 forward, -1 backward, 0 paused

	DurationSec           float64
	InPoint               float64
	OutPoint              float64
	Playhead              float64
	Speed                 float64
	BeatLooprAnchor       float64
	BeatLooprElapsedBeats float64
	RandomIntervalSec     float64
	RandomAccumSec        float64
	LoopCompleted         uint32
}

// DefaultClipSlot returns a ready-to-load ClipSlot with standard Resolume defaults.
func DefaultClipSlot(clipID uint32, durationSec float64) ClipSlot {
	if durationSec <= 0 || !finite(durationSec) {
		durationSec = 10.0
	}
	return ClipSlot{
		ClipID:            clipID,
		Occupied:          true,
		Direction:         1,
		DurationSec:       durationSec,
		InPoint:           0.0,
		OutPoint:          1.0,
		Playhead:          0.0,
		Speed:             1.0,
		RandomIntervalSec: 0.25,
	}
}

// PendingTrigger stores a Beat Snap quantized trigger waiting for TargetBeat.
type PendingTrigger struct {
	Pending    bool
	Deck       uint8
	Layer      uint8
	Col        uint8
	TargetBeat float64
}

// Layer holds per-layer playback, transition, mixer, and Autopilot bag state (noscan).
type Layer struct {
	Bypass      bool
	Solo        bool
	LockContent bool
	BlendMode   BlendMode
	MaskMode    MaskMode
	Bus         CrossfaderBus
	Opacity     float64
	AudioVolume float64

	HasActiveClip bool
	ActiveDeck    uint8
	ActiveCol     uint8
	LiveClip      ClipSlot

	HasOutgoingClip      bool
	OutgoingDeck         uint8
	OutgoingCol          uint8
	OutgoingClip         ClipSlot
	TransitionDurationMs float64
	TransitionProgress   float64
	TransitionWeight     float64 // smoothstep weight of LiveClip (1 - TransitionWeight for OutgoingClip)

	Pending PendingTrigger

	// Autopilot shuffle bag state (pointer-free fixed array).
	Bag        [MaxCols]uint8
	BagLen     uint8
	BagPos     uint8
	LastBagCol uint8
}

// Deck holds a fixed MaxLayers x MaxCols matrix of clip slots (noscan).
type Deck struct {
	Occupied bool
	Slots    [MaxLayers][MaxCols]ClipSlot
}

// StepStats summarizes deterministic work performed in one Step call (noscan).
type StepStats struct {
	ActiveClips          uint16
	PendingFired         uint16
	AutopilotTransitions uint16
	ActiveTransitions    uint16
	MasterOpacityDanger  bool
}

// DeckEngine is a pointer-free (noscan) Resolume Arena 7 style deck & playback engine.
type DeckEngine struct {
	ActiveDeck    uint8
	ActiveLayer   uint8
	LayerCount    uint8
	DeckCount     uint8
	MasterOpacity float64
	Crossfader    float64
	Blackout      bool
	GlobalBypass  bool

	TotalBeats        float64
	lastInputBeat     float64
	hasBeatSample     bool
	prngState         uint64

	Layers [MaxLayers]Layer
	Decks  [MaxDecks]Deck

	// TargetActiveLayer and TargetFreeLayer can route a cell to a different row.
	sourceLayer [MaxLayers]uint8
}

// Reset initializes the DeckEngine with default composition mixer and layer states without allocating.
func (e *DeckEngine) Reset() {
	if e == nil {
		return
	}
	*e = DeckEngine{
		ActiveDeck:    0,
		ActiveLayer:   0,
		LayerCount:    MaxLayers,
		DeckCount:     MaxDecks,
		MasterOpacity: 1.0,
		Crossfader:    0.5,
		prngState:     0x9e3779b97f4a7c15,
	}
	for l := 0; l < MaxLayers; l++ {
		e.Layers[l] = Layer{
			Opacity:     1.0,
			AudioVolume: 1.0,
			BlendMode:   BlendAlpha,
			MaskMode:    MaskDisabled,
			Bus:         BusThru,
			ActiveDeck:  InvalidIndex,
			ActiveCol:   InvalidIndex,
			OutgoingDeck: InvalidIndex,
			OutgoingCol: InvalidIndex,
			LastBagCol:  InvalidIndex,
		}
	}
	e.Decks[0].Occupied = true
}

// SetSlot installs or updates a ClipSlot at (deck, layer, col).
func (e *DeckEngine) SetSlot(deck, layer, col uint8, slot ClipSlot) error {
	if e == nil || deck >= MaxDecks {
		return ErrInvalidDeck
	}
	if layer >= MaxLayers {
		return ErrInvalidLayer
	}
	if col >= MaxCols {
		return ErrInvalidColumn
	}
	if !(slot.InPoint >= 0 && slot.InPoint < slot.OutPoint && slot.OutPoint <= 1) {
		return ErrInvalidTrim
	}
	if slot.DurationSec <= 0 || !finite(slot.DurationSec) {
		slot.DurationSec = 10.0
	}
	if slot.Speed == 0 || !finite(slot.Speed) {
		slot.Speed = 1.0
	}
	if slot.Direction == 0 {
		slot.Direction = 1
	}
	if slot.RandomIntervalSec <= 0 || !finite(slot.RandomIntervalSec) {
		slot.RandomIntervalSec = 0.25
	}
	slot.Playhead = clamp(slot.Playhead, slot.InPoint, slot.OutPoint)
	e.Decks[deck].Occupied = true
	e.Decks[deck].Slots[layer][col] = slot
	// Invalidate bag on that layer since slot occupancy may have changed.
	e.Layers[layer].BagLen = 0
	e.Layers[layer].BagPos = 0
	return nil
}

// SetLayerConfig updates common layer mixer properties.
func (e *DeckEngine) SetLayerConfig(layer uint8, opacity, audioVolume float64, blend BlendMode, mask MaskMode, bus CrossfaderBus, autoTransitionMs float64) error {
	if e == nil || layer >= MaxLayers {
		return ErrInvalidLayer
	}
	if !(opacity >= 0 && opacity <= 1 && audioVolume >= 0 && audioVolume <= 1) {
		return ErrInvalidOpacity
	}
	l := &e.Layers[layer]
	l.Opacity = opacity
	l.AudioVolume = audioVolume
	l.BlendMode = blend
	l.MaskMode = mask
	l.Bus = bus
	if autoTransitionMs < 0 || !finite(autoTransitionMs) {
		autoTransitionMs = 0
	}
	l.TransitionDurationMs = autoTransitionMs
	return nil
}

// IsMasterOpacityDanger reports true when MasterOpacity < 1.0 (stage dimming hazard).
func (e *DeckEngine) IsMasterOpacityDanger() bool {
	if e == nil {
		return false
	}
	return e.MasterOpacity < 1.0
}

// EffectiveLayerOpacity computes the final composited opacity of layer in [0, 1].
func (e *DeckEngine) EffectiveLayerOpacity(layer uint8) float64 {
	if e == nil || layer >= MaxLayers || e.Blackout || e.GlobalBypass {
		return 0.0
	}
	l := &e.Layers[layer]
	if l.Bypass || !l.HasActiveClip {
		return 0.0
	}
	anySolo := false
	for i := 0; i < int(e.LayerCount) && i < MaxLayers; i++ {
		if e.Layers[i].Solo {
			anySolo = true
			break
		}
	}
	if anySolo && !l.Solo {
		return 0.0
	}
	busWeight := 1.0
	switch l.Bus {
	case BusA:
		busWeight = clamp(1.0-e.Crossfader, 0.0, 1.0)
	case BusB:
		busWeight = clamp(e.Crossfader, 0.0, 1.0)
	}
	return clamp(l.Opacity, 0.0, 1.0) * clamp(e.MasterOpacity, 0.0, 1.0) * busWeight
}

// SwitchDeck activates another deck. Persistent clips keep playing; non-persistent clips eject.
func (e *DeckEngine) SwitchDeck(deck uint8) error {
	if e == nil || deck >= MaxDecks {
		return ErrInvalidDeck
	}
	if deck == e.ActiveDeck {
		return nil
	}
	e.ActiveDeck = deck
	e.Decks[deck].Occupied = true
	for l := 0; l < MaxLayers; l++ {
		layer := &e.Layers[l]
		layer.Pending.Pending = false
		layer.BagLen = 0
		layer.BagPos = 0
		if layer.HasActiveClip && !layer.LiveClip.Persistent {
			e.ejectLayerLocked(uint8(l))
		}
		if layer.HasOutgoingClip && !layer.OutgoingClip.Persistent {
			layer.HasOutgoingClip = false
			layer.OutgoingDeck = InvalidIndex
			layer.OutgoingCol = InvalidIndex
			layer.TransitionProgress = 1.0
			layer.TransitionWeight = 1.0
		}
	}
	return nil
}

// TriggerClip triggers the clip at (ActiveDeck, layer, col), honoring TargetMode, TriggerStyle,
// BeatSnap, LockContent, RelativePickUp, and AutoTransition.
func (e *DeckEngine) TriggerClip(layer, col uint8) error {
	if e == nil || layer >= MaxLayers {
		return ErrInvalidLayer
	}
	if col >= MaxCols {
		return ErrInvalidColumn
	}
	src := &e.Decks[e.ActiveDeck].Slots[layer][col]
	if !src.Occupied {
		return ErrEmptyClipSlot
	}
	targetLayer, err := e.resolveTargetLayer(layer, src.TargetMode)
	if err != nil {
		return err
	}
	if e.Layers[targetLayer].LockContent {
		return ErrLayerLocked
	}
	if q := src.BeatSnap.Beats(); q > 0 {
		nextGrid := math.Floor(e.TotalBeats/q+1.0+1e-9) * q
		e.Layers[targetLayer].Pending = PendingTrigger{
			Pending:    true,
			Deck:       e.ActiveDeck,
			Layer:      layer,
			Col:        col,
			TargetBeat: nextGrid,
		}
		return nil
	}
	return e.fireClipImmediate(e.ActiveDeck, layer, col, targetLayer)
}

// ReleaseClip handles momentary release (used by TriggerPiano clips).
func (e *DeckEngine) ReleaseClip(layer, col uint8) error {
	if e == nil || layer >= MaxLayers {
		return ErrInvalidLayer
	}
	if col >= MaxCols {
		return ErrInvalidColumn
	}
	src := &e.Decks[e.ActiveDeck].Slots[layer][col]
	if !src.Occupied || src.TriggerStyle != TriggerPiano {
		return nil
	}
	// Cancel pending Piano trigger on any matching layer.
	for l := uint8(0); l < MaxLayers; l++ {
		if e.Layers[l].Pending.Pending && e.Layers[l].Pending.Col == col && e.Layers[l].Pending.Layer == layer {
			e.Layers[l].Pending.Pending = false
		}
		if e.Layers[l].HasActiveClip && e.Layers[l].ActiveDeck == e.ActiveDeck &&
			e.sourceLayer[l] == layer && e.Layers[l].ActiveCol == col && e.Layers[l].LiveClip.TriggerStyle == TriggerPiano {
			e.ejectLayerLocked(l)
		}
	}
	return nil
}

// TriggerColumn triggers all non-locked, non-ignored occupied clips in column col across active layers.
func (e *DeckEngine) TriggerColumn(col uint8) error {
	if e == nil || col >= MaxCols {
		return ErrInvalidColumn
	}
	for l := uint8(0); l < e.LayerCount && l < MaxLayers; l++ {
		if e.Layers[l].LockContent {
			continue
		}
		slot := &e.Decks[e.ActiveDeck].Slots[l][col]
		if !slot.Occupied || slot.IgnoreColumnTrigger {
			continue
		}
		_ = e.TriggerClip(l, col)
	}
	return nil
}

// ClearLayer immediately ejects the active and outgoing clips on a layer.
func (e *DeckEngine) ClearLayer(layer uint8) error {
	if e == nil || layer >= MaxLayers {
		return ErrInvalidLayer
	}
	e.Layers[layer].Pending.Pending = false
	e.ejectLayerLocked(layer)
	return nil
}

// SetBeatLoopr enables or disables BeatLoopr on the layer's currently active clip.
// When disabling with CatchUp enabled, playhead jumps forward to match elapsed beat time.
func (e *DeckEngine) SetBeatLoopr(layer uint8, mode BeatLooprMode, catchUp bool) error {
	if e == nil || layer >= MaxLayers {
		return ErrInvalidLayer
	}
	l := &e.Layers[layer]
	if !l.HasActiveClip {
		return ErrEmptyClipSlot
	}
	clip := &l.LiveClip
	if mode == BeatLooprOff {
		if clip.BeatLoopr != BeatLooprOff && clip.BeatLooprCatchUp {
			// Advance from BeatLooprAnchor by the accumulated normalized playhead delta.
			clip.Playhead = wrapInRange(clip.BeatLooprAnchor+clip.BeatLooprElapsedBeats, clip.InPoint, clip.OutPoint)
		}
		clip.BeatLoopr = BeatLooprOff
		clip.BeatLooprElapsedBeats = 0
		return nil
	}
	if clip.BeatLoopr == BeatLooprOff {
		clip.BeatLooprAnchor = clip.Playhead
		clip.BeatLooprElapsedBeats = 0
	}
	clip.BeatLoopr = mode
	clip.BeatLooprCatchUp = catchUp
	return nil
}

// Step advances all active clips, pending Beat Snap triggers, AutoTransitions, BeatLooprs,
// and Autopilot transitions deterministically with zero heap allocations.
func (e *DeckEngine) Step(dtSec float64, bpm float64, beatPhase float64) StepStats {
	var stats StepStats
	if e == nil {
		return stats
	}
	stats.MasterOpacityDanger = e.IsMasterOpacityDanger()

	if dtSec < 0 || !finite(dtSec) {
		dtSec = 0
	}
	if bpm <= 0 || !finite(bpm) {
		bpm = 120.0
	}

	dtBeats := dtSec * (bpm / 60.0)
	if !finite(dtBeats) {
		dtBeats = 0
	}
	if !finite(beatPhase) {
		beatPhase = e.lastInputBeat
	}
	e.advanceBeatClock(dtBeats, beatPhase)

	for li := uint8(0); li < e.LayerCount && li < MaxLayers; li++ {
		layer := &e.Layers[li]

		// 1. Fire Beat Snap pending trigger when beat grid arrives.
		if layer.Pending.Pending && e.TotalBeats >= layer.Pending.TargetBeat-1e-9 {
			p := layer.Pending
			layer.Pending.Pending = false
			if p.Deck < MaxDecks && p.Layer < MaxLayers && p.Col < MaxCols &&
				e.Decks[p.Deck].Slots[p.Layer][p.Col].Occupied && !layer.LockContent {
				if err := e.fireClipImmediate(p.Deck, p.Layer, p.Col, li); err == nil {
					stats.PendingFired++
				}
			}
		}

		// 2. Advance AutoTransition crossfade if active.
		if layer.HasOutgoingClip {
			if layer.TransitionDurationMs <= 0 {
				layer.TransitionProgress = 1.0
				layer.TransitionWeight = 1.0
				layer.HasOutgoingClip = false
				layer.OutgoingDeck = InvalidIndex
				layer.OutgoingCol = InvalidIndex
			} else {
				e.advanceClip(&layer.OutgoingClip, dtSec, bpm)
				layer.TransitionProgress += (dtSec * 1000.0) / layer.TransitionDurationMs
				if layer.TransitionProgress >= 1.0 {
					layer.TransitionProgress = 1.0
					layer.TransitionWeight = 1.0
					layer.HasOutgoingClip = false
					layer.OutgoingDeck = InvalidIndex
					layer.OutgoingCol = InvalidIndex
				} else {
					t := layer.TransitionProgress
					layer.TransitionWeight = t * t * (3.0 - 2.0*t)
					stats.ActiveTransitions++
				}
			}
		}

		// 3. Advance active LiveClip playhead and evaluate Autopilot.
		if layer.HasActiveClip {
			stats.ActiveClips++
			finished := e.advanceClip(&layer.LiveClip, dtSec, bpm)
			e.syncLiveClipToDeckSlot(li)
			if finished {
				if layer.LiveClip.PlayMode == PlayOneShotEject && layer.LiveClip.Autopilot == AutopilotOff {
					e.ejectLayerLocked(li)
				} else if layer.LiveClip.Autopilot != AutopilotOff {
					if e.triggerAutopilot(li) {
						stats.AutopilotTransitions++
					} else if layer.LiveClip.PlayMode == PlayOneShotEject {
						e.ejectLayerLocked(li)
					}
				}
			}
		}
	}

	return stats
}

func (e *DeckEngine) advanceBeatClock(dtBeats float64, beatPhase float64) {
	if !e.hasBeatSample {
		e.hasBeatSample = true
		e.lastInputBeat = beatPhase
		if beatPhase > 0 {
			e.TotalBeats = beatPhase
		}
		if e.TotalBeats == 0 && dtBeats > 0 {
			e.TotalBeats += dtBeats
		}
		return
	}
	if beatPhase == e.lastInputBeat {
		e.TotalBeats += dtBeats
		return
	}
	if beatPhase > e.lastInputBeat {
		if beatPhase >= e.TotalBeats || e.lastInputBeat >= 1.0 {
			e.TotalBeats = beatPhase
		} else {
			e.TotalBeats += beatPhase - e.lastInputBeat
		}
		e.lastInputBeat = beatPhase
		return
	}
	// Wrapped fractional beatPhase in [0, 1).
	if e.lastInputBeat <= 1.0 && beatPhase >= 0.0 {
		e.TotalBeats += (1.0 - e.lastInputBeat) + beatPhase
	} else {
		e.TotalBeats += dtBeats
	}
	e.lastInputBeat = beatPhase
}

func (e *DeckEngine) resolveTargetLayer(ownLayer uint8, mode TargetMode) (uint8, error) {
	switch mode {
	case TargetOwnLayer:
		return ownLayer, nil
	case TargetActiveLayer:
		if e.ActiveLayer >= MaxLayers {
			return ownLayer, nil
		}
		return e.ActiveLayer, nil
	case TargetFreeLayer:
		for l := uint8(0); l < e.LayerCount && l < MaxLayers; l++ {
			if !e.Layers[l].HasActiveClip && !e.Layers[l].LockContent {
				return l, nil
			}
		}
		return ownLayer, nil
	default:
		return ownLayer, nil
	}
}

func (e *DeckEngine) fireClipImmediate(deck, srcLayer, col, targetLayer uint8) error {
	src := e.Decks[deck].Slots[srcLayer][col]
	layer := &e.Layers[targetLayer]

	// Toggle style: re-triggering the currently active clip ejects it.
	if src.TriggerStyle == TriggerToggle && layer.HasActiveClip &&
		layer.ActiveDeck == deck && e.sourceLayer[targetLayer] == srcLayer && layer.ActiveCol == col {
		e.ejectLayerLocked(targetLayer)
		return nil
	}

	// Capture outgoing clip for smoothstep AutoTransition if configured.
	if layer.HasActiveClip && layer.TransitionDurationMs > 0 {
		layer.OutgoingClip = layer.LiveClip
		layer.OutgoingDeck = layer.ActiveDeck
		layer.OutgoingCol = layer.ActiveCol
		layer.HasOutgoingClip = true
		layer.TransitionProgress = 0.0
		layer.TransitionWeight = 0.0
	} else {
		layer.HasOutgoingClip = false
		layer.TransitionProgress = 1.0
		layer.TransitionWeight = 1.0
	}

	prevPlayhead := layer.LiveClip.Playhead
	hadPrev := layer.HasActiveClip

	nextClip := src
	nextClip.Active = true
	nextClip.Holding = false
	nextClip.LoopCompleted = 0
	nextClip.BeatLooprElapsedBeats = 0
	if nextClip.Direction == 0 {
		nextClip.Direction = 1
	}
	if nextClip.RelativePickUp {
		if hadPrev {
			nextClip.Playhead = clamp(prevPlayhead, nextClip.InPoint, nextClip.OutPoint)
		} else {
			beatFrac := e.TotalBeats - math.Floor(e.TotalBeats)
			nextClip.Playhead = nextClip.InPoint + beatFrac*(nextClip.OutPoint-nextClip.InPoint)
		}
	} else if nextClip.Direction < 0 {
		nextClip.Playhead = nextClip.OutPoint
	} else {
		nextClip.Playhead = nextClip.InPoint
	}

	e.detachSource(targetLayer)
	e.sourceLayer[targetLayer] = srcLayer
	layer.HasActiveClip = true
	layer.ActiveDeck = deck
	layer.ActiveCol = col
	layer.LiveClip = nextClip
	e.syncLiveClipToDeckSlot(targetLayer)
	return nil
}

func (e *DeckEngine) detachSource(layer uint8) {
	l := &e.Layers[layer]
	if !l.HasActiveClip || l.ActiveDeck >= MaxDecks || l.ActiveCol >= MaxCols {
		return
	}
	src := e.sourceLayer[layer]
	// The same source can still be running on a second free target.
	for i := uint8(0); i < MaxLayers; i++ {
		other := &e.Layers[i]
		if i != layer && other.HasActiveClip && other.ActiveDeck == l.ActiveDeck &&
			e.sourceLayer[i] == src && other.ActiveCol == l.ActiveCol {
			e.syncLiveClipToDeckSlot(i)
			return
		}
	}
	dst := &e.Decks[l.ActiveDeck].Slots[src][l.ActiveCol]
	if dst.ClipID == l.LiveClip.ClipID {
		dst.Active = false
		dst.Holding = false
	}
}

func (e *DeckEngine) ejectLayerLocked(layer uint8) {
	l := &e.Layers[layer]
	e.detachSource(layer)
	l.HasOutgoingClip = false
	l.OutgoingClip = ClipSlot{}
	l.OutgoingDeck = InvalidIndex
	l.OutgoingCol = InvalidIndex
	l.TransitionProgress = 1
	l.TransitionWeight = 1
	l.HasActiveClip = false
	l.LiveClip.Active = false
	l.LiveClip.Holding = false
	l.ActiveDeck = InvalidIndex
	l.ActiveCol = InvalidIndex
}

func (e *DeckEngine) syncLiveClipToDeckSlot(layer uint8) {
	l := &e.Layers[layer]
	if !l.HasActiveClip || l.ActiveDeck >= MaxDecks || l.ActiveCol >= MaxCols {
		return
	}
	dst := &e.Decks[l.ActiveDeck].Slots[e.sourceLayer[layer]][l.ActiveCol]
	if dst.Occupied && dst.ClipID == l.LiveClip.ClipID {
		dst.Active = l.LiveClip.Active
		dst.Holding = l.LiveClip.Holding
		dst.Playhead = l.LiveClip.Playhead
		dst.Direction = l.LiveClip.Direction
		dst.LoopCompleted = l.LiveClip.LoopCompleted
	}
}

// advanceClip updates clip playhead for dtSec and returns true when a clip cycle completes.
func (e *DeckEngine) advanceClip(c *ClipSlot, dtSec, bpm float64) bool {
	if !c.Active || c.Holding || dtSec <= 0 {
		return false
	}
	span := c.OutPoint - c.InPoint
	if span <= 0 || c.DurationSec <= 0 {
		return false
	}
	speed := math.Abs(c.Speed)
	if speed == 0 {
		return false
	}
	dir := c.Direction
	if dir == 0 {
		return false
	}

	stepNorm := (speed * dtSec) / c.DurationSec
	if !finite(stepNorm) {
		return false
	}

	// BeatLoopr constrains playhead inside [BeatLooprAnchor, BeatLooprAnchor + loopNorm].
	if c.BeatLoopr != BeatLooprOff {
		loopBeats := c.BeatLoopr.Beats()
		loopSec := loopBeats * (60.0 / bpm)
		loopNorm := (loopSec * speed) / c.DurationSec
		if loopNorm > span {
			loopNorm = span
		}
		if loopNorm > 0 {
			c.BeatLooprElapsedBeats += float64(dir) * stepNorm
			rel := c.Playhead - c.BeatLooprAnchor
			if rel < 0 {
				// A loop near the trim end may already have wrapped to InPoint.
				rel += span
			}
			rel += float64(dir) * stepNorm
			rel = modPositive(rel, loopNorm)
			c.Playhead = wrapInRange(c.BeatLooprAnchor+rel, c.InPoint, c.OutPoint)
			return false
		}
	}

	if c.PlayMode == PlayRandom {
		c.RandomAccumSec += dtSec * speed
		if c.RandomAccumSec >= c.RandomIntervalSec {
			c.RandomAccumSec -= c.RandomIntervalSec
			u := e.nextUnitFloat()
			c.Playhead = c.InPoint + u*span
			c.LoopCompleted++
			return true
		}
		return false
	}

	next := c.Playhead + float64(dir)*stepNorm
	completed := false

	switch c.PlayMode {
	case PlayLoop:
		if dir > 0 && next >= c.OutPoint {
			c.Playhead = c.InPoint + modPositive(next-c.InPoint, span)
			c.LoopCompleted++
			completed = true
		} else if dir < 0 && next <= c.InPoint {
			c.Playhead = c.OutPoint - modPositive(c.OutPoint-next, span)
			c.LoopCompleted++
			completed = true
		} else {
			c.Playhead = next
		}

	case PlayPingPong:
		// Fold a large time step into one round trip instead of iterating over
		// every crossing (tiny trims can require billions of reflections).
		if next > c.OutPoint || next < c.InPoint {
			boundary, direction := c.OutPoint, int8(-1)
			if next < c.InPoint {
				boundary, direction = c.InPoint, 1
			}
			distance := math.Abs(next - boundary)
			crossings := math.Ceil(distance / span)
			if finite(crossings) {
				c.LoopCompleted += uint32(math.Mod(crossings, 1<<32))
			}
			phase := math.Mod(distance, 2*span)
			if phase > span || phase == 0 {
				direction = -direction
				if phase > span {
					phase = 2*span - phase
				}
			}
			if boundary == c.OutPoint {
				next = boundary - phase
			} else {
				next = boundary + phase
			}
			c.Direction = direction
			completed = true
		}
		c.Playhead = clamp(next, c.InPoint, c.OutPoint)

	case PlayOneShotEject:
		if (dir > 0 && next >= c.OutPoint) || (dir < 0 && next <= c.InPoint) {
			if dir > 0 {
				c.Playhead = c.OutPoint
			} else {
				c.Playhead = c.InPoint
			}
			c.LoopCompleted++
			completed = true
		} else {
			c.Playhead = next
		}

	case PlayOneShotHold:
		if dir > 0 && next >= c.OutPoint {
			c.Playhead = c.OutPoint
			c.Holding = true
			c.LoopCompleted++
			completed = true
		} else if dir < 0 && next <= c.InPoint {
			c.Playhead = c.InPoint
			c.Holding = true
			c.LoopCompleted++
			completed = true
		} else {
			c.Playhead = next
		}
	}

	return completed
}

func (e *DeckEngine) triggerAutopilot(layerIdx uint8) bool {
	layer := &e.Layers[layerIdx]
	curCol := layer.ActiveCol
	mode := layer.LiveClip.Autopilot
	deck := e.ActiveDeck

	nextCol := InvalidIndex
	switch mode {
	case AutopilotNext:
		for offset := uint8(1); offset <= MaxCols; offset++ {
			c := (curCol + offset) % MaxCols
			if e.Decks[deck].Slots[layerIdx][c].Occupied {
				nextCol = c
				break
			}
		}
	case AutopilotPrevious:
		for offset := uint8(1); offset <= MaxCols; offset++ {
			c := (curCol + MaxCols - offset) % MaxCols
			if e.Decks[deck].Slots[layerIdx][c].Occupied {
				nextCol = c
				break
			}
		}
	case AutopilotSpecific:
		t := layer.LiveClip.AutopilotTargetCol
		if t < MaxCols && e.Decks[deck].Slots[layerIdx][t].Occupied {
			nextCol = t
		}
	case AutopilotRandom, AutopilotOther:
		var candidates [MaxCols]uint8
		var count uint8
		for c := uint8(0); c < MaxCols; c++ {
			if !e.Decks[deck].Slots[layerIdx][c].Occupied {
				continue
			}
			if mode == AutopilotOther && c == curCol {
				continue
			}
			candidates[count] = c
			count++
		}
		if count > 0 {
			nextCol = candidates[e.nextRandN(uint32(count))]
		} else if mode == AutopilotOther && curCol < MaxCols && e.Decks[deck].Slots[layerIdx][curCol].Occupied {
			nextCol = curCol
		}
	case AutopilotBag:
		nextCol = e.nextFromBag(deck, layerIdx, curCol)
	}

	if nextCol == InvalidIndex {
		return false
	}
	return e.fireClipImmediate(deck, layerIdx, nextCol, layerIdx) == nil
}

func (e *DeckEngine) nextFromBag(deck, layerIdx, curCol uint8) uint8 {
	layer := &e.Layers[layerIdx]
	if layer.BagPos >= layer.BagLen || layer.BagLen == 0 {
		// Refill bag with all occupied slots on this layer.
		var count uint8
		for c := uint8(0); c < MaxCols; c++ {
			if e.Decks[deck].Slots[layerIdx][c].Occupied {
				layer.Bag[count] = c
				count++
			}
		}
		if count == 0 {
			return InvalidIndex
		}
		// Fisher-Yates shuffle.
		for i := int(count) - 1; i > 0; i-- {
			j := int(e.nextRandN(uint32(i + 1)))
			layer.Bag[i], layer.Bag[j] = layer.Bag[j], layer.Bag[i]
		}
		// Avoid immediate repeat across bag boundaries when >1 clip exists.
		avoid := layer.LastBagCol
		if avoid == InvalidIndex {
			avoid = curCol
		}
		if count > 1 && layer.Bag[0] == avoid {
			layer.Bag[0], layer.Bag[1] = layer.Bag[1], layer.Bag[0]
		}
		layer.BagLen = count
		layer.BagPos = 0
	}
	col := layer.Bag[layer.BagPos]
	layer.BagPos++
	layer.LastBagCol = col
	return col
}

func (e *DeckEngine) nextRand() uint64 {
	x := e.prngState
	if x == 0 {
		x = 0x9e3779b97f4a7c15
	}
	x ^= x << 13
	x ^= x >> 7
	x ^= x << 17
	e.prngState = x
	return x
}

func (e *DeckEngine) nextRandN(n uint32) uint32 {
	if n <= 1 {
		return 0
	}
	return uint32(e.nextRand() % uint64(n))
}

func (e *DeckEngine) nextUnitFloat() float64 {
	return float64(e.nextRand()>>11) / float64(uint64(1)<<53)
}

func finite(v float64) bool {
	return !math.IsNaN(v) && !math.IsInf(v, 0)
}

func clamp(v, lo, hi float64) float64 {
	if math.IsNaN(v) || v < lo {
		return lo
	}
	if v > hi {
		return hi
	}
	return v
}

func modPositive(x, m float64) float64 {
	if m <= 0 {
		return 0
	}
	r := math.Mod(x, m)
	if r < 0 {
		r += m
	}
	return r
}

func wrapInRange(v, lo, hi float64) float64 {
	span := hi - lo
	if span <= 0 {
		return lo
	}
	return lo + modPositive(v-lo, span)
}
