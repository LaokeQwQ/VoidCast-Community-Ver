package mod

import (
	"math"
)

// ControllerProfile identifies optional factory hardware surface presets (default ProfileGenericCC).
type ControllerProfile uint8

const (
	ProfileGenericCC ControllerProfile = iota
	ProfileAPC40MkII
	ProfileAPCMiniMk2
	ProfileLaunchpadPro
)

// ClipMatrixMode selects how the 8x5 pad grid maps to VoidCast clip slots.
type ClipMatrixMode uint8

const (
	ClipMatrixPosition ClipMatrixMode = iota
	ClipMatrixSelectedLayer
)

// APC40 MKII official RGB LED velocity table and factory MIDI addresses.
const (
	LEDClipEmpty   uint8 = 0
	LEDClipLoaded  uint8 = 53
	LEDClipPlaying uint8 = 21 // Green
	LEDClipPreview uint8 = 45 // Blue
	LEDClipEffect  uint8 = 49 // Purple
	LEDClipStrobe  uint8 = 5  // Red

	APC40MatrixRows = 5
	APC40MatrixCols = 8
	APC40MatrixPads = APC40MatrixRows * APC40MatrixCols

	APC40CCChannelFader   uint8 = 7
	APC40CCMasterFader    uint8 = 14
	APC40CCCrossfader     uint8 = 15
	APC40CCDeviceEncStart uint8 = 16 // CC 16..23 (M1..M8)
	APC40CCRingModeStart  uint8 = 24 // CC 24..31 (LED Ring Mode: 0=Off,1=Single,2=Volume,3=Pan)
	APC40CCTrackKnobStart uint8 = 48 // CC 48..55 (D1..D8)

	APC40NoteSceneStart uint8 = 82 // Notes 82..86 (Piano / Strobe / Blinder / Blackout / Scene)
	APC40NoteSceneCount uint8 = 5
	APC40NotePlaySync   uint8 = 91
	APC40NoteTapTempo   uint8 = 99

	// RingMode LED styles for APC40 MKII Device Control Encoders.
	LEDRingOff    uint8 = 0
	LEDRingSingle uint8 = 1
	LEDRingVolume uint8 = 2
	LEDRingPan    uint8 = 3
)

// Deterministic ParamSlot assignments used by factory profiles (slots 0..78, leaving 79..255 free).
const (
	SlotLayerOpacityBase  uint16 = 0  // 0..7  (Layer 1..8 Opacity)
	SlotMasterOpacity     uint16 = 8  // Grand Master Opacity
	SlotCrossfader        uint16 = 9  // A/B Crossfader
	SlotTrackKnobBase     uint16 = 16 // 16..23 (Selected Layer Dashboard D1..D8)
	SlotDeviceEncoderBase uint16 = 24 // 24..31 (Composition Master Dashboard M1..M8)
	SlotClipPadBase       uint16 = 32 // 32..71 (8x5 Clip Matrix)
	SlotPianoPadBase      uint16 = 72 // 72..76 (Notes 82..86 Piano / Scene)
	SlotTapTempo          uint16 = 77 // Note 99
	SlotPlaySync          uint16 = 78 // Note 91
)

// ControllerActionKind classifies the resolved action of an incoming MIDI message.
type ControllerActionKind uint8

const (
	ActionNone ControllerActionKind = iota
	ActionClipTrigger
	ActionLayerFader
	ActionMasterFader
	ActionCrossfader
	ActionTrackKnob
	ActionDeviceEncoder
	ActionPianoButton
	ActionTapTempo
	ActionPlaySync
)

// ControllerAction reports the zero-alloc result of processing a MIDI surface event.
type ControllerAction struct {
	Kind        ControllerActionKind
	Applied     bool
	Pressed     bool
	Row         uint8
	Col         uint8
	Index       uint8
	SlotID      uint16
	Value       float64
	Normalized  float64
}

// APC40ClipNote converts (row 0..4 top-down, col 0..7) to the APC40 MKII clip matrix MIDI Note (0..39).
func APC40ClipNote(row, col uint8) uint8 {
	if row >= APC40MatrixRows {
		row = APC40MatrixRows - 1
	}
	if col >= APC40MatrixCols {
		col = APC40MatrixCols - 1
	}
	return (APC40MatrixRows-1-row)*APC40MatrixCols + col
}

// APC40ClipCoord converts a clip matrix MIDI Note (0..39) to (row 0..4 top-down, col 0..7).
func APC40ClipCoord(note uint8) (row, col uint8, ok bool) {
	if note >= APC40MatrixPads {
		return 0, 0, false
	}
	hwRow := note / APC40MatrixCols
	row = APC40MatrixRows - 1 - hwRow
	col = note % APC40MatrixCols
	return row, col, true
}

// BuildAPC40MkIIRouter builds a pre-wired ShortcutRouter for the Akai APC40 MKII surface profile.
func BuildAPC40MkIIRouter() *ShortcutRouter {
	r := &ShortcutRouter{}
	_ = InitAPC40MkIIRouter(r)
	return r
}

// InitAPC40MkIIRouter initializes an existing ShortcutRouter with APC40 MKII factory MIDI bindings with 0 allocs.
func InitAPC40MkIIRouter(r *ShortcutRouter) error {
	if r == nil {
		return ErrInvalidBinding
	}
	r.Reset()

	// 1. 8x5 Clip Matrix RGB Pads (Note 0..39 CH 0)
	for note := uint8(0); note < APC40MatrixPads; note++ {
		if _, err := r.AddBinding(ShortcutBinding{
			SlotID:         SlotClipPadBase + uint16(note),
			Addr:           MIDINoteAddr(0, note),
			RangeMin:       0.0,
			RangeMax:       1.0,
			SoftTakeover:   SoftTakeoverOff,
			MIDILEDEnabled: true,
		}); err != nil {
			return err
		}
	}

	// 2. 8 Channel Faders (CC 7 CH 0..7) with VDMX6 SoftTakeoverPickup
	for ch := uint8(0); ch < 8; ch++ {
		if _, err := r.AddBinding(ShortcutBinding{
			SlotID:          SlotLayerOpacityBase + uint16(ch),
			Addr:            MIDIAddr(ch, APC40CCChannelFader),
			RangeMin:        0.0,
			RangeMax:        1.0,
			SoftTakeover:    SoftTakeoverPickup,
			MIDILEDEnabled:  false,
			PickupTolerance: 0.03,
		}); err != nil {
			return err
		}
	}

	// 3. Grand Master Fader (CC 14 CH 0) & A/B Crossfader (CC 15 CH 0) with SoftTakeoverPickup
	if _, err := r.AddBinding(ShortcutBinding{
		SlotID:          SlotMasterOpacity,
		Addr:            MIDIAddr(0, APC40CCMasterFader),
		RangeMin:        0.0,
		RangeMax:        1.0,
		SoftTakeover:    SoftTakeoverPickup,
		PickupTolerance: 0.03,
	}); err != nil {
		return err
	}
	if _, err := r.AddBinding(ShortcutBinding{
		SlotID:          SlotCrossfader,
		Addr:            MIDIAddr(0, APC40CCCrossfader),
		RangeMin:        0.0,
		RangeMax:        1.0,
		SoftTakeover:    SoftTakeoverPickup,
		PickupTolerance: 0.03,
	}); err != nil {
		return err
	}

	// 4. 8 Track Control Knobs (CC 48..55 CH 0) -> Selected Layer Dashboard D1..D8
	for i := uint8(0); i < MaxDashboards; i++ {
		if _, err := r.AddBinding(ShortcutBinding{
			SlotID:          SlotTrackKnobBase + uint16(i),
			Addr:            MIDIAddr(0, APC40CCTrackKnobStart+i),
			RangeMin:        0.0,
			RangeMax:        1.0,
			SoftTakeover:    SoftTakeoverPickup,
			MIDILEDEnabled:  true,
			PickupTolerance: 0.03,
		}); err != nil {
			return err
		}
	}

	// 5. 8 Device Control Infinite Encoders (CC 16..23 CH 0) -> Composition Master Dashboard M1..M8
	for i := uint8(0); i < MaxDashboards; i++ {
		if _, err := r.AddBinding(ShortcutBinding{
			SlotID:         SlotDeviceEncoderBase + uint16(i),
			Addr:           MIDIAddr(0, APC40CCDeviceEncStart+i),
			RangeMin:       0.0,
			RangeMax:       1.0,
			SoftTakeover:   SoftTakeoverOff,
			MIDILEDEnabled: true,
		}); err != nil {
			return err
		}
	}

	// 6. Piano Momentary Scene / Strobe / Blinder / Blackout Buttons (Note 82..86 CH 0)
	for i := uint8(0); i < APC40NoteSceneCount; i++ {
		if _, err := r.AddBinding(ShortcutBinding{
			SlotID:         SlotPianoPadBase + uint16(i),
			Addr:           MIDINoteAddr(0, APC40NoteSceneStart+i),
			RangeMin:       0.0,
			RangeMax:       1.0,
			SoftTakeover:   SoftTakeoverOff,
			MIDILEDEnabled: true,
		}); err != nil {
			return err
		}
	}

	// 7. Tap Tempo (Note 99 CH 0) & Play/Sync (Note 91 CH 0)
	if _, err := r.AddBinding(ShortcutBinding{
		SlotID:         SlotTapTempo,
		Addr:           MIDINoteAddr(0, APC40NoteTapTempo),
		RangeMin:       0.0,
		RangeMax:       1.0,
		SoftTakeover:   SoftTakeoverOff,
		MIDILEDEnabled: true,
	}); err != nil {
		return err
	}
	if _, err := r.AddBinding(ShortcutBinding{
		SlotID:         SlotPlaySync,
		Addr:           MIDINoteAddr(0, APC40NotePlaySync),
		RangeMin:       0.0,
		RangeMax:       1.0,
		SoftTakeover:   SoftTakeoverOff,
		MIDILEDEnabled: true,
	}); err != nil {
		return err
	}

	return nil
}

// MIDIControllerSurface manages hardware surface state & LED feedback batching with 0 allocs (noscan).
type MIDIControllerSurface struct {
	Profile          ControllerProfile
	ClipMode         ClipMatrixMode
	SelectedLayer    uint8
	ClipStates       [APC40MatrixPads]ClipVisualState
	ClipDirty        [APC40MatrixPads]bool
	EncoderValues    [MaxDashboards]uint8
	EncoderRingModes [MaxDashboards]uint8
	EncoderDirty     [MaxDashboards]bool
	RingModeDirty    [MaxDashboards]bool
	TrackKnobValues  [MaxDashboards]uint8
	TrackKnobDirty   [MaxDashboards]bool
	PianoPressed     [APC40NoteSceneCount]bool
	PianoDirty       [APC40NoteSceneCount]bool
	TapTempoPressed  bool
	TapTempoDirty    bool
	PlaySyncActive   bool
	PlaySyncDirty    bool
	ledCursor        uint8
}

// Reset initializes the controller surface for profile with default LED states and 0 allocs.
func (s *MIDIControllerSurface) Reset(profile ControllerProfile) {
	if s == nil {
		return
	}
	*s = MIDIControllerSurface{
		Profile:  profile,
		ClipMode: ClipMatrixPosition,
	}
	for i := 0; i < MaxDashboards; i++ {
		s.EncoderRingModes[i] = LEDRingVolume
		s.RingModeDirty[i] = true
		s.EncoderDirty[i] = true
	}
}

// SetClipMatrixState updates the RGB visual state of a clip pad (row 0..4, col 0..7) and queues LED feedback.
func (s *MIDIControllerSurface) SetClipMatrixState(row, col uint8, state ClipVisualState) {
	if s == nil || row >= APC40MatrixRows || col >= APC40MatrixCols {
		return
	}
	idx := int(row)*APC40MatrixCols + int(col)
	if s.ClipStates[idx] != state {
		s.ClipStates[idx] = state
		s.ClipDirty[idx] = true
	}
}

// SetEncoderRingMode updates an infinite encoder's LED ring display mode (Off/Single/Volume/Pan).
func (s *MIDIControllerSurface) SetEncoderRingMode(index, mode uint8) {
	if s == nil || int(index) >= MaxDashboards {
		return
	}
	s.EncoderRingModes[index] = mode & 0x03
	s.RingModeDirty[index] = true
}

// ProcessMIDI routes an incoming 3-byte MIDI message according to Profile using ShortcutRouter & ModEngine (0 allocs).
func (s *MIDIControllerSurface) ProcessMIDI(msg MIDIMessage, eng *ModEngine, router *ShortcutRouter) ControllerAction {
	var act ControllerAction
	if s == nil {
		return act
	}
	kind, ch, ctrl, norm, isOff, ok := decodeMIDIMessage(msg)
	if !ok {
		return act
	}

	switch s.Profile {
	case ProfileAPC40MkII, ProfileAPCMiniMk2, ProfileLaunchpadPro:
		return s.processStructuredProfile(kind, ch, ctrl, norm, isOff, msg.Data2, eng, router)
	default:
		// ProfileGenericCC routes directly via ShortcutRouter without vendor-fixed pad/encoder assumptions.
		if router != nil && eng != nil {
			addr := shortcutAddrForEntry(kind, ch, ctrl)
			rr := router.HandleInput(eng, addr, norm)
			if rr.Matched {
				act.Kind = ActionLayerFader
				act.Applied = rr.Applied
				act.SlotID = rr.SlotID
				act.Value = rr.Value
				act.Normalized = eng.Slots[rr.SlotID].Normalized
			}
		}
		return act
	}
}

func (s *MIDIControllerSurface) processStructuredProfile(kind MIDIMsgKind, ch, ctrl uint8, norm float64, isOff bool, rawData2 uint8, eng *ModEngine, router *ShortcutRouter) ControllerAction {
	var act ControllerAction

	if kind == MIDIKindNote && ch == 0 {
		switch {
		case ctrl < APC40MatrixPads:
			row, col, _ := APC40ClipCoord(ctrl)
			if s.ClipMode == ClipMatrixSelectedLayer {
				row = s.SelectedLayer % APC40MatrixRows
			}
			act.Kind = ActionClipTrigger
			act.Row = row
			act.Col = col
			act.Pressed = !isOff
			act.SlotID = SlotClipPadBase + uint16(ctrl)
			if router != nil && eng != nil {
				v := 0.0
				if !isOff {
					v = 1.0
				}
				rr := router.HandleInput(eng, MIDINoteAddr(0, ctrl), v)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = v
			}
			if !isOff {
				idx := int(row)*APC40MatrixCols + int(col)
				s.ClipStates[idx] = ClipStatePlaying
				s.ClipDirty[idx] = true
			}
			return act

		case ctrl >= APC40NoteSceneStart && ctrl < APC40NoteSceneStart+APC40NoteSceneCount:
			idx := ctrl - APC40NoteSceneStart
			act.Kind = ActionPianoButton
			act.Index = idx
			act.Pressed = !isOff
			act.SlotID = SlotPianoPadBase + uint16(idx)
			v := 0.0
			if !isOff {
				v = 1.0
			}
			if router != nil && eng != nil {
				rr := router.HandleInput(eng, MIDINoteAddr(0, ctrl), v)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = v
			}
			s.PianoPressed[idx] = !isOff
			s.PianoDirty[idx] = true
			return act

		case ctrl == APC40NoteTapTempo:
			act.Kind = ActionTapTempo
			act.Pressed = !isOff
			act.SlotID = SlotTapTempo
			if router != nil && eng != nil && !isOff {
				rr := router.HandleInput(eng, MIDINoteAddr(0, ctrl), 1.0)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = 1.0
			}
			s.TapTempoPressed = !isOff
			s.TapTempoDirty = true
			return act

		case ctrl == APC40NotePlaySync:
			act.Kind = ActionPlaySync
			act.Pressed = !isOff
			act.SlotID = SlotPlaySync
			if !isOff {
				s.PlaySyncActive = !s.PlaySyncActive
				s.PlaySyncDirty = true
				v := 0.0
				if s.PlaySyncActive {
					v = 1.0
				}
				if router != nil && eng != nil {
					rr := router.HandleInput(eng, MIDINoteAddr(0, ctrl), v)
					act.Applied = rr.Applied
					act.Value = rr.Value
					act.Normalized = v
				}
			}
			return act
		}
	}

	if kind == MIDIKindCC {
		switch {
		case ctrl == APC40CCChannelFader && ch < 8:
			act.Kind = ActionLayerFader
			act.Index = ch
			act.SlotID = SlotLayerOpacityBase + uint16(ch)
			if router != nil && eng != nil {
				rr := router.HandleInput(eng, MIDIAddr(ch, ctrl), norm)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = eng.Slots[act.SlotID].Normalized
			}
			return act

		case ctrl == APC40CCMasterFader && ch == 0:
			act.Kind = ActionMasterFader
			act.SlotID = SlotMasterOpacity
			if router != nil && eng != nil {
				rr := router.HandleInput(eng, MIDIAddr(0, ctrl), norm)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = eng.Slots[act.SlotID].Normalized
			}
			return act

		case ctrl == APC40CCCrossfader && ch == 0:
			act.Kind = ActionCrossfader
			act.SlotID = SlotCrossfader
			if router != nil && eng != nil {
				rr := router.HandleInput(eng, MIDIAddr(0, ctrl), norm)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = eng.Slots[act.SlotID].Normalized
			}
			return act

		case ctrl >= APC40CCTrackKnobStart && ctrl < APC40CCTrackKnobStart+MaxDashboards && ch == 0:
			idx := ctrl - APC40CCTrackKnobStart
			act.Kind = ActionTrackKnob
			act.Index = idx
			act.SlotID = SlotTrackKnobBase + uint16(idx)
			if router != nil && eng != nil {
				rr := router.HandleInput(eng, MIDIAddr(0, ctrl), norm)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = eng.Slots[act.SlotID].Normalized
				if rr.Applied {
					s.TrackKnobValues[idx] = uint8(math.Round(clamp01(act.Normalized) * 127.0))
					s.TrackKnobDirty[idx] = true
				}
			}
			return act

		case ctrl >= APC40CCDeviceEncStart && ctrl < APC40CCDeviceEncStart+MaxDashboards && ch == 0:
			idx := ctrl - APC40CCDeviceEncStart
			act.Kind = ActionDeviceEncoder
			act.Index = idx
			act.SlotID = SlotDeviceEncoderBase + uint16(idx)
			if router != nil && eng != nil {
				rr := router.HandleInput(eng, MIDIAddr(0, ctrl), norm)
				act.Applied = rr.Applied
				act.Value = rr.Value
				act.Normalized = eng.Slots[act.SlotID].Normalized
			}
			s.EncoderValues[idx] = rawData2 & 0x7F
			s.EncoderDirty[idx] = true
			return act
		}
	}

	return act
}

// ComputeLEDFeedbackBatch writes up to 64 queued APC40/MIDI RGB pad & encoder LED feedback messages into out with 0 B/op, 0 allocs/op.
func (s *MIDIControllerSurface) ComputeLEDFeedbackBatch(out *[64]MIDIMessage) int {
	if s == nil || out == nil {
		return 0
	}
	written := 0

	// 1. 8x5 Clip Matrix RGB Pad LEDs
	for i := 0; i < APC40MatrixPads && written < len(out); i++ {
		if !s.ClipDirty[i] {
			continue
		}
		s.ClipDirty[i] = false
		row := uint8(i / APC40MatrixCols)
		col := uint8(i % APC40MatrixCols)
		note := APC40ClipNote(row, col)
		out[written] = MIDIMessage{
			Status: MIDIStatusNoteOn,
			Data1:  note,
			Data2:  apc40VelocityForClipState(s.ClipStates[i]),
		}
		written++
	}

	// 2. Device Control Encoder LED Ring Modes (CC 24..31) & Ring Values (CC 16..23)
	for i := 0; i < MaxDashboards && written < len(out); i++ {
		if s.RingModeDirty[i] {
			s.RingModeDirty[i] = false
			out[written] = MIDIMessage{
				Status: MIDIStatusCC,
				Data1:  APC40CCRingModeStart + uint8(i),
				Data2:  s.EncoderRingModes[i] & 0x03,
			}
			written++
			if written >= len(out) {
				break
			}
		}
		if s.EncoderDirty[i] {
			s.EncoderDirty[i] = false
			out[written] = MIDIMessage{
				Status: MIDIStatusCC,
				Data1:  APC40CCDeviceEncStart + uint8(i),
				Data2:  s.EncoderValues[i] & 0x7F,
			}
			written++
		}
	}

	// 3. Track Control Knobs (CC 48..55)
	for i := 0; i < MaxDashboards && written < len(out); i++ {
		if !s.TrackKnobDirty[i] {
			continue
		}
		s.TrackKnobDirty[i] = false
		out[written] = MIDIMessage{
			Status: MIDIStatusCC,
			Data1:  APC40CCTrackKnobStart + uint8(i),
			Data2:  s.TrackKnobValues[i] & 0x7F,
		}
		written++
	}

	// 4. Piano / Scene Launch Buttons (Notes 82..86), Tap Tempo (99), Play/Sync (91)
	for i := 0; i < int(APC40NoteSceneCount) && written < len(out); i++ {
		if !s.PianoDirty[i] {
			continue
		}
		s.PianoDirty[i] = false
		vel := LEDClipEmpty
		if s.PianoPressed[i] {
			vel = LEDClipStrobe
		}
		out[written] = MIDIMessage{
			Status: MIDIStatusNoteOn,
			Data1:  APC40NoteSceneStart + uint8(i),
			Data2:  vel,
		}
		written++
	}
	if s.TapTempoDirty && written < len(out) {
		s.TapTempoDirty = false
		vel := uint8(0)
		if s.TapTempoPressed {
			vel = 127
		}
		out[written] = MIDIMessage{Status: MIDIStatusNoteOn, Data1: APC40NoteTapTempo, Data2: vel}
		written++
	}
	if s.PlaySyncDirty && written < len(out) {
		s.PlaySyncDirty = false
		vel := uint8(0)
		if s.PlaySyncActive {
			vel = 127
		}
		out[written] = MIDIMessage{Status: MIDIStatusNoteOn, Data1: APC40NotePlaySync, Data2: vel}
		written++
	}

	return written
}

func apc40VelocityForClipState(st ClipVisualState) uint8 {
	switch st {
	case ClipStateEmpty:
		return LEDClipEmpty
	case ClipStateLoaded:
		return LEDClipLoaded
	case ClipStatePlaying:
		return LEDClipPlaying
	case ClipStatePreview:
		return LEDClipPreview
	case ClipStateEffect:
		return LEDClipEffect
	case ClipStateStrobe:
		return LEDClipStrobe
	default:
		return LEDClipEmpty
	}
}
