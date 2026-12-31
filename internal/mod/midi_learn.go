package mod

import (
	"encoding/json"
	"errors"
	"math"

	voidsync "github.com/LaokeQwQ/VoidCast-Community-Ver/internal/sync"
)

// MIDIMessage aliases sync.MIDIMessage (4-byte noscan MIDI channel message).
type MIDIMessage = voidsync.MIDIMessage

const (
	// MIDIStatusNoteOff is MIDI Note Off status nibble (0x80).
	MIDIStatusNoteOff uint8 = 0x80
	// MIDIStatusNoteOn is MIDI Note On status nibble (0x90).
	MIDIStatusNoteOn uint8 = 0x90
	// MIDIStatusCC is MIDI Control Change status nibble (0xB0).
	MIDIStatusCC uint8 = 0xB0
	// MIDIStatusPitchBend is MIDI Pitch Bend status nibble (0xE0).
	MIDIStatusPitchBend uint8 = 0xE0

	// MIDINoteControlFlag distinguishes MIDI Notes from MIDI CCs in ShortcutAddr.Control.
	MIDINoteControlFlag uint32 = 0x100
	// MIDIPitchBendControlFlag identifies PitchBend messages in ShortcutAddr.Control.
	MIDIPitchBendControlFlag uint32 = 0x200

	// MaxUserMappings bounds the fixed noscan user shortcut mapping table.
	MaxUserMappings = MaxBindings
)

var (
	ErrUserMapFull      = errors.New("mod: user mapping table full")
	ErrLearnTargetEmpty = errors.New("mod: invalid learn target")
	ErrUnknownMIDIKind  = errors.New("mod: unsupported MIDI status byte")
)

// MIDIMsgKind identifies the decoded MIDI channel message kind.
type MIDIMsgKind uint8

const (
	MIDIKindCC MIDIMsgKind = iota
	MIDIKindNote
	MIDIKindPitchBend
)

// MIDIValueMode selects how incoming MIDI values drive a target parameter.
type MIDIValueMode uint8

const (
	ModeAbsolute MIDIValueMode = iota
	ModeRelative2sComp
	ModePiano
	ModeToggle
	ModeValueSnap
)

// TargetScope defines what element a mapped control acts upon.
type TargetScope uint8

const (
	ScopeThisClip TargetScope = iota
	ScopeSelectedLayer
	ScopeLayerByPosition
)

// ClipVisualState represents the clip/pad state used to select LED feedback velocity.
type ClipVisualState uint8

const (
	ClipStateEmpty ClipVisualState = iota
	ClipStateLoaded
	ClipStatePlaying
	ClipStatePreview
	ClipStateEffect
	ClipStateStrobe
)

// LEDVelocityTable stores user-configurable MIDI velocity values for LED feedback (noscan).
type LEDVelocityTable struct {
	Empty    uint8
	Loaded   uint8
	Playing  uint8
	Preview  uint8
	Effect   uint8
	Strobe   uint8
	Inactive uint8
	Active   uint8
}

// DefaultLEDVelocityTable returns a neutral user-customizable LED velocity table.
func DefaultLEDVelocityTable() LEDVelocityTable {
	return LEDVelocityTable{
		Empty:    0,
		Loaded:   53,
		Playing:  21,
		Preview:  45,
		Effect:   49,
		Strobe:   5,
		Inactive: 0,
		Active:   127,
	}
}

// VelocityForClipState resolves the configured MIDI LED velocity for a ClipVisualState.
func (t LEDVelocityTable) VelocityForClipState(st ClipVisualState) uint8 {
	switch st {
	case ClipStateEmpty:
		return t.Empty
	case ClipStateLoaded:
		return t.Loaded
	case ClipStatePlaying:
		return t.Playing
	case ClipStatePreview:
		return t.Preview
	case ClipStateEffect:
		return t.Effect
	case ClipStateStrobe:
		return t.Strobe
	default:
		return t.Empty
	}
}

// UserMapTarget describes what VoidCast parameter/action a MIDI Learn session targets (noscan).
type UserMapTarget struct {
	SlotID       uint16
	Scope        TargetScope
	LayerIndex   uint8
	ColumnIndex  uint8
	Mode         MIDIValueMode
	SoftTakeover SoftTakeoverMode
	Invert       bool
	MIDILED      bool
	RangeMin     float64
	RangeMax     float64
	SnapValue    float64
	RelativeStep float64
}

// UserMappingEntry binds one incoming MIDI control to a UserMapTarget (noscan).
type UserMappingEntry struct {
	Active          bool
	Kind            MIDIMsgKind
	Channel         uint8
	Control         uint8
	Target          UserMapTarget
	ToggleLatched   bool
	LastNorm        float64
	PendingLED      bool
	PendingVelocity uint8
}

// UserMapRouteResult summarizes one routed MIDI message (noscan).
type UserMapRouteResult struct {
	Matched      bool
	Learned      bool
	Applied      bool
	SlotID       uint16
	Scope        TargetScope
	LayerIndex   uint8
	ColumnIndex  uint8
	Value        float64
	Normalized   float64
}

// UserMappingEngine is a controller-agnostic, pointer-free (noscan) MIDI/OSC/DMX user mapping & Learn engine.
type UserMappingEngine struct {
	Entries       [MaxUserMappings]UserMappingEntry
	LEDTable      LEDVelocityTable
	Learning      bool
	LearnTarget   UserMapTarget
	Count         uint16
	ledCursor     uint16
}

// NewBlankUserMap creates an empty, vendor-neutral user mapping engine ready for custom MIDI Learn.
func NewBlankUserMap() *UserMappingEngine {
	m := &UserMappingEngine{}
	m.Reset()
	return m
}

// Reset clears all user mappings and resets the LED velocity table to defaults with 0 allocs.
func (m *UserMappingEngine) Reset() {
	if m == nil {
		return
	}
	*m = UserMappingEngine{
		LEDTable: DefaultLEDVelocityTable(),
	}
}

// MIDINoteAddr builds a ShortcutAddr for a MIDI Note (0..127) on channel (0..15) without colliding with CCs.
func MIDINoteAddr(channel, note uint8) ShortcutAddr {
	return ShortcutAddr{
		Proto:   ProtoMIDI,
		Channel: uint16(channel & 0x0F),
		Control: MIDINoteControlFlag | uint32(note&0x7F),
	}
}

// MIDIPitchBendAddr builds a ShortcutAddr for MIDI Pitch Bend on channel (0..15).
func MIDIPitchBendAddr(channel uint8) ShortcutAddr {
	return ShortcutAddr{
		Proto:   ProtoMIDI,
		Channel: uint16(channel & 0x0F),
		Control: MIDIPitchBendControlFlag,
	}
}

// ArmLearn arms interactive MIDI Learn so the next incoming Note, CC, or PitchBend binds to target.
func (m *UserMappingEngine) ArmLearn(target UserMapTarget) error {
	if m == nil || int(target.SlotID) >= MaxParamSlots {
		return ErrLearnTargetEmpty
	}
	if target.RangeMin == 0 && target.RangeMax == 0 {
		target.RangeMax = 1.0
	}
	if target.RelativeStep <= 0 {
		target.RelativeStep = 1.0 / 64.0
	}
	m.Learning = true
	m.LearnTarget = target
	return nil
}

// CancelLearn disarms MIDI Learn without creating a binding.
func (m *UserMappingEngine) CancelLearn() {
	if m == nil {
		return
	}
	m.Learning = false
}

// BindControl installs or replaces a user mapping for (kind, channel, control) -> target with 0 allocs.
func (m *UserMappingEngine) BindControl(kind MIDIMsgKind, channel, control uint8, target UserMapTarget, router *ShortcutRouter) (uint16, error) {
	if m == nil || int(target.SlotID) >= MaxParamSlots {
		return 0, ErrLearnTargetEmpty
	}
	if target.RangeMin == 0 && target.RangeMax == 0 {
		target.RangeMax = 1.0
	}
	if target.RelativeStep <= 0 {
		target.RelativeStep = 1.0 / 64.0
	}
	channel &= 0x0F
	control &= 0x7F

	freeIdx := -1
	for i := 0; i < MaxUserMappings; i++ {
		e := &m.Entries[i]
		if e.Active {
			if e.Kind == kind && e.Channel == channel && e.Control == control && e.Target.SlotID == target.SlotID {
				e.Target = target
				e.PendingLED = target.MIDILED
				e.PendingVelocity = m.LEDTable.Inactive
				m.syncRouterBinding(e, router)
				return uint16(i), nil
			}
		} else if freeIdx < 0 {
			freeIdx = i
		}
	}
	if freeIdx < 0 {
		return 0, ErrUserMapFull
	}

	e := &m.Entries[freeIdx]
	*e = UserMappingEntry{
		Active:          true,
		Kind:            kind,
		Channel:         channel,
		Control:         control,
		Target:          target,
		PendingLED:      target.MIDILED,
		PendingVelocity: m.LEDTable.Inactive,
	}
	m.Count++
	m.syncRouterBinding(e, router)
	return uint16(freeIdx), nil
}

// UnbindControl removes a mapping matching (kind, channel, control).
func (m *UserMappingEngine) UnbindControl(kind MIDIMsgKind, channel, control uint8) bool {
	if m == nil {
		return false
	}
	channel &= 0x0F
	control &= 0x7F
	removed := false
	for i := 0; i < MaxUserMappings; i++ {
		e := &m.Entries[i]
		if e.Active && e.Kind == kind && e.Channel == channel && e.Control == control {
			*e = UserMappingEntry{}
			if m.Count > 0 {
				m.Count--
			}
			removed = true
		}
	}
	return removed
}

// RouteMIDI decodes a 3-byte MIDI message, completes Learn if armed, updates ModEngine/ShortcutRouter,
// and queues LED feedback with 0 B/op, 0 allocs/op.
func (m *UserMappingEngine) RouteMIDI(msg MIDIMessage, eng *ModEngine, router *ShortcutRouter) UserMapRouteResult {
	var res UserMapRouteResult
	if m == nil {
		return res
	}
	kind, ch, ctrl, rawNorm, isOff, ok := decodeMIDIMessage(msg)
	if !ok {
		return res
	}

	if m.Learning && !isOff {
		if _, err := m.BindControl(kind, ch, ctrl, m.LearnTarget, router); err == nil {
			m.Learning = false
			res.Learned = true
		}
	}

	for i := 0; i < MaxUserMappings; i++ {
		e := &m.Entries[i]
		if !e.Active || e.Kind != kind || e.Channel != ch || e.Control != ctrl {
			continue
		}
		res.Matched = true
		res.SlotID = e.Target.SlotID
		res.Scope = e.Target.Scope
		res.LayerIndex = e.Target.LayerIndex
		res.ColumnIndex = e.Target.ColumnIndex

		var norm float64
		var shouldApply bool

		switch e.Target.Mode {
		case ModeAbsolute:
			norm = rawNorm
			shouldApply = true

		case ModeRelative2sComp:
			delta := decodeRelative2sComp(msg.Data2)
			if delta != 0 {
				cur := e.LastNorm
				if eng != nil && int(e.Target.SlotID) < MaxParamSlots && eng.Slots[e.Target.SlotID].Active {
					cur = normalizeInRange(eng.Slots[e.Target.SlotID].Value, e.Target.RangeMin, e.Target.RangeMax)
				}
				step := e.Target.RelativeStep
				if step <= 0 {
					step = 1.0 / 64.0
				}
				// cur is the applied value. Move back into hardware space before
				// adding the delta; the normal output path inverts exactly once.
				if e.Target.Invert {
					cur = 1 - cur
				}
				norm = clamp01(cur + float64(delta)*step)
				shouldApply = true
			}

		case ModePiano:
			if isOff {
				norm = 0.0
			} else {
				norm = 1.0
			}
			shouldApply = true

		case ModeToggle:
			if !isOff {
				e.ToggleLatched = !e.ToggleLatched
				if e.ToggleLatched {
					norm = 1.0
				} else {
					norm = 0.0
				}
				shouldApply = true
			}

		case ModeValueSnap:
			if !isOff {
				norm = normalizeInRange(e.Target.SnapValue, e.Target.RangeMin, e.Target.RangeMax)
				shouldApply = true
			}
		}

		if !shouldApply {
			continue
		}

		addr := shortcutAddrForEntry(e.Kind, e.Channel, e.Control)
		if router != nil && eng != nil {
			rr := router.handleInput(eng, addr, norm, e.Target.SlotID)
			if rr.Matched {
				res.Applied = rr.Applied
				res.Value = rr.Value
				res.Normalized = eng.Slots[e.Target.SlotID].Normalized
				e.LastNorm = res.Normalized
				if e.Target.MIDILED && rr.Applied {
					e.PendingLED = true
					if e.Kind == MIDIKindNote {
						if res.Normalized > 0 {
							e.PendingVelocity = m.LEDTable.Playing
						} else {
							e.PendingVelocity = m.LEDTable.Loaded
						}
					} else {
						e.PendingVelocity = uint8(math.Round(clamp01(res.Normalized) * 127.0))
					}
				}
				continue
			}
		}

		// Direct ModEngine evaluation if caller has no ShortcutRouter attached.
		appliedNorm := norm
		if e.Target.Invert {
			appliedNorm = 1.0 - norm
		}
		outVal := e.Target.RangeMin + appliedNorm*(e.Target.RangeMax-e.Target.RangeMin)
		if eng != nil && int(e.Target.SlotID) < MaxParamSlots {
			s := &eng.Slots[e.Target.SlotID]
			s.Active = true
			s.Source = ModConstant
			s.RangeMin = e.Target.RangeMin
			s.RangeMax = e.Target.RangeMax
			s.BaseValue = outVal
			s.Normalized = appliedNorm
			s.Value = outVal
		}
		e.LastNorm = appliedNorm
		res.Applied = true
		res.Value = outVal
		res.Normalized = appliedNorm

		if e.Target.MIDILED {
			e.PendingLED = true
			if e.Kind == MIDIKindNote {
				if appliedNorm > 0 {
					e.PendingVelocity = m.LEDTable.Playing
				} else {
					e.PendingVelocity = m.LEDTable.Loaded
				}
			} else {
				e.PendingVelocity = uint8(math.Round(clamp01(appliedNorm) * 127.0))
			}
		}
	}

	return res
}

// SetPadVisualState queues a velocity-mapped LED feedback update for a mapped Note control with 0 allocs.
func (m *UserMappingEngine) SetPadVisualState(channel, note uint8, state ClipVisualState) bool {
	if m == nil {
		return false
	}
	ch := channel & 0x0F
	n := note & 0x7F
	vel := m.LEDTable.VelocityForClipState(state)
	updated := false
	for i := 0; i < MaxUserMappings; i++ {
		e := &m.Entries[i]
		if e.Active && e.Kind == MIDIKindNote && e.Channel == ch && e.Control == n {
			e.PendingLED = true
			e.PendingVelocity = vel
			updated = true
		}
	}
	return updated
}

// EmitLEDFeedbackBatch drains up to 64 queued MIDI LED feedback messages into out with 0 B/op, 0 allocs/op.
func (m *UserMappingEngine) EmitLEDFeedbackBatch(out *[64]MIDIMessage) int {
	if m == nil || out == nil {
		return 0
	}
	written := 0
	for checked := 0; checked < MaxUserMappings && written < len(out); checked++ {
		idx := int(m.ledCursor) % MaxUserMappings
		m.ledCursor = uint16((idx + 1) % MaxUserMappings)
		e := &m.Entries[idx]
		if !e.Active || !e.PendingLED {
			continue
		}
		e.PendingLED = false
		switch e.Kind {
		case MIDIKindNote:
			out[written] = MIDIMessage{
				Status: MIDIStatusNoteOn | (e.Channel & 0x0F),
				Data1:  e.Control & 0x7F,
				Data2:  e.PendingVelocity & 0x7F,
			}
			written++
		case MIDIKindCC:
			out[written] = MIDIMessage{
				Status: MIDIStatusCC | (e.Channel & 0x0F),
				Data1:  e.Control & 0x7F,
				Data2:  e.PendingVelocity & 0x7F,
			}
			written++
		}
	}
	return written
}

// AddExampleStarterBindings populates optional generic starter bindings without locking to any controller vendor.
func AddExampleStarterBindings(m *UserMappingEngine, router *ShortcutRouter) error {
	if m == nil {
		return ErrLearnTargetEmpty
	}
	// 4 generic layer faders (CC 7 on CH 0..3) with Pickup soft takeover
	for layer := uint8(0); layer < 4; layer++ {
		if _, err := m.BindControl(MIDIKindCC, layer, 7, UserMapTarget{
			SlotID:       uint16(layer),
			Scope:        ScopeLayerByPosition,
			LayerIndex:   layer,
			Mode:         ModeAbsolute,
			SoftTakeover: SoftTakeoverPickup,
			MIDILED:      true,
			RangeMax:     1.0,
		}, router); err != nil {
			return err
		}
	}
	// Master opacity (CC 14 CH 0) + Tap Tempo Note (Note 99 CH 0)
	if _, err := m.BindControl(MIDIKindCC, 0, 14, UserMapTarget{
		SlotID:       8,
		Scope:        ScopeSelectedLayer,
		Mode:         ModeAbsolute,
		SoftTakeover: SoftTakeoverPickup,
		MIDILED:      true,
		RangeMax:     1.0,
	}, router); err != nil {
		return err
	}
	if _, err := m.BindControl(MIDIKindNote, 0, 99, UserMapTarget{
		SlotID:    77,
		Scope:     ScopeThisClip,
		Mode:      ModeValueSnap,
		MIDILED:   true,
		RangeMax:  1.0,
		SnapValue: 1.0,
	}, router); err != nil {
		return err
	}
	return nil
}

type userMapPresetJSON struct {
	Version  int                  `json:"version"`
	LEDTable LEDVelocityTable     `json:"led_table"`
	Bindings []userMapBindingJSON `json:"bindings"`
}

type userMapBindingJSON struct {
	Kind         MIDIMsgKind      `json:"kind"`
	Channel      uint8            `json:"channel"`
	Control      uint8            `json:"control"`
	SlotID       uint16           `json:"slot_id"`
	Scope        TargetScope      `json:"scope"`
	LayerIndex   uint8            `json:"layer_index"`
	ColumnIndex  uint8            `json:"column_index"`
	Mode         MIDIValueMode    `json:"mode"`
	SoftTakeover SoftTakeoverMode `json:"soft_takeover"`
	Invert       bool             `json:"invert"`
	MIDILED      bool             `json:"midi_led"`
	RangeMin     float64          `json:"range_min"`
	RangeMax     float64          `json:"range_max"`
	SnapValue    float64          `json:"snap_value"`
	RelativeStep float64          `json:"relative_step"`
}

// ExportJSON serializes the user's custom MIDI bindings and LED palette for saving across club rigs.
func (m *UserMappingEngine) ExportJSON() ([]byte, error) {
	if m == nil {
		return nil, ErrLearnTargetEmpty
	}
	preset := userMapPresetJSON{
		Version:  1,
		LEDTable: m.LEDTable,
		Bindings: make([]userMapBindingJSON, 0, m.Count),
	}
	for i := 0; i < MaxUserMappings; i++ {
		e := &m.Entries[i]
		if !e.Active {
			continue
		}
		preset.Bindings = append(preset.Bindings, userMapBindingJSON{
			Kind:         e.Kind,
			Channel:      e.Channel,
			Control:      e.Control,
			SlotID:       e.Target.SlotID,
			Scope:        e.Target.Scope,
			LayerIndex:   e.Target.LayerIndex,
			ColumnIndex:  e.Target.ColumnIndex,
			Mode:         e.Target.Mode,
			SoftTakeover: e.Target.SoftTakeover,
			Invert:       e.Target.Invert,
			MIDILED:      e.Target.MIDILED,
			RangeMin:     e.Target.RangeMin,
			RangeMax:     e.Target.RangeMax,
			SnapValue:    e.Target.SnapValue,
			RelativeStep: e.Target.RelativeStep,
		})
	}
	return json.MarshalIndent(preset, "", "  ")
}

// ImportJSON loads a saved custom MIDI preset JSON into UserMappingEngine and optional ShortcutRouter.
func (m *UserMappingEngine) ImportJSON(data []byte, router *ShortcutRouter) error {
	if m == nil {
		return ErrLearnTargetEmpty
	}
	var preset userMapPresetJSON
	if err := json.Unmarshal(data, &preset); err != nil {
		return err
	}
	if preset.Version != 1 || preset.Bindings == nil {
		return ErrInvalidBinding
	}
	// Build the map away from live controls. A bad entry must not partially
	// reset the current mappings, their takeover state or queued LEDs.
	var next UserMappingEngine
	next.Reset()
	next.LEDTable = preset.LEDTable
	for _, b := range preset.Bindings {
		if b.Kind > MIDIKindPitchBend || b.Channel > 15 || b.Control > 127 ||
			b.Mode > ModeValueSnap || b.Scope > ScopeLayerByPosition || b.SoftTakeover > SoftTakeoverFade {
			return ErrInvalidBinding
		}
		if _, err := next.BindControl(b.Kind, b.Channel, b.Control, UserMapTarget{
			SlotID:       b.SlotID,
			Scope:        b.Scope,
			LayerIndex:   b.LayerIndex,
			ColumnIndex:  b.ColumnIndex,
			Mode:         b.Mode,
			SoftTakeover: b.SoftTakeover,
			Invert:       b.Invert,
			MIDILED:      b.MIDILED,
			RangeMin:     b.RangeMin,
			RangeMax:     b.RangeMax,
			SnapValue:    b.SnapValue,
			RelativeStep: b.RelativeStep,
		}, nil); err != nil {
			return err
		}
	}
	*m = next
	if router != nil {
		// MaxUserMappings == MaxBindings, so the rebuilt router always fits.
		router.Reset()
		for i := range m.Entries {
			if m.Entries[i].Active {
				m.syncRouterBinding(&m.Entries[i], router)
			}
		}
	}
	return nil
}

func (m *UserMappingEngine) syncRouterBinding(e *UserMappingEntry, router *ShortcutRouter) {
	if router == nil {
		return
	}
	takeover := e.Target.SoftTakeover
	// Relative, Piano, Toggle, and ValueSnap modes manage state directly; force ShortcutRouter to SoftTakeoverOff.
	if e.Target.Mode != ModeAbsolute {
		takeover = SoftTakeoverOff
	}
	_, _ = router.AddBinding(ShortcutBinding{
		SlotID:          e.Target.SlotID,
		Addr:            shortcutAddrForEntry(e.Kind, e.Channel, e.Control),
		RangeMin:        e.Target.RangeMin,
		RangeMax:        e.Target.RangeMax,
		Invert:          e.Target.Invert,
		SoftTakeover:    takeover,
		MIDILEDEnabled:  e.Target.MIDILED,
		PickupTolerance: 0.03,
		FadeRate:        0.25,
	})
}

func shortcutAddrForEntry(kind MIDIMsgKind, ch, ctrl uint8) ShortcutAddr {
	switch kind {
	case MIDIKindNote:
		return MIDINoteAddr(ch, ctrl)
	case MIDIKindPitchBend:
		return MIDIPitchBendAddr(ch)
	default:
		return MIDIAddr(ch, ctrl)
	}
}

func decodeMIDIMessage(msg MIDIMessage) (kind MIDIMsgKind, ch, ctrl uint8, norm float64, isOff, ok bool) {
	statusHi := msg.Status & 0xF0
	ch = msg.Status & 0x0F
	switch statusHi {
	case MIDIStatusNoteOn:
		ctrl = msg.Data1 & 0x7F
		vel := msg.Data2 & 0x7F
		if vel == 0 {
			return MIDIKindNote, ch, ctrl, 0.0, true, true
		}
		return MIDIKindNote, ch, ctrl, float64(vel) / 127.0, false, true
	case MIDIStatusNoteOff:
		ctrl = msg.Data1 & 0x7F
		return MIDIKindNote, ch, ctrl, 0.0, true, true
	case MIDIStatusCC:
		ctrl = msg.Data1 & 0x7F
		val := msg.Data2 & 0x7F
		return MIDIKindCC, ch, ctrl, float64(val) / 127.0, val == 0, true
	case MIDIStatusPitchBend:
		val14 := (uint16(msg.Data2&0x7F) << 7) | uint16(msg.Data1&0x7F)
		return MIDIKindPitchBend, ch, 0, float64(val14) / 16383.0, false, true
	default:
		return 0, 0, 0, 0, false, false
	}
}

func decodeRelative2sComp(data2 uint8) int {
	v := data2 & 0x7F
	if v == 0 {
		return 0
	}
	if v <= 63 {
		return int(v)
	}
	return int(v) - 128
}
