package state

import (
	"errors"
	"fmt"
	"strings"
	"sync"
)

// Mode represents the engine operational state machine.
type Mode uint8

const (
	ModeAuthoring Mode = iota
	ModeOnAir
	ModeHotFixOverlay
)

func (m Mode) String() string {
	switch m {
	case ModeAuthoring:
		return "authoring"
	case ModeOnAir:
		return "on-air"
	case ModeHotFixOverlay:
		return "hotfix-overlay"
	default:
		return "unknown"
	}
}

var (
	ErrPreFlightFailed   = errors.New("state: pre-flight check failed")
	ErrOnAirLocked       = errors.New("state: structural mutation blocked while on-air")
	ErrInvalidTransition = errors.New("state: invalid mode transition")
	ErrHotFixRequired    = errors.New("state: hot-fix overlay with explicit confirmation required")
)

// PreFlightReport holds the mandatory checks required before transitioning into On-Air mode.
type PreFlightReport struct {
	AssetsOK        bool
	ShadersCompiled bool
	EdidOnline      bool
	VramWithinLimit bool
	ClockLocked     bool
}

// Passed reports whether every mandatory Pre-Flight gate succeeded.
func (r PreFlightReport) Passed() bool {
	return r.AssetsOK && r.ShadersCompiled && r.EdidOnline && r.VramWithinLimit && r.ClockLocked
}

// FailureSummary returns a human-readable summary of failed Pre-Flight items.
func (r PreFlightReport) FailureSummary() string {
	var missing []string
	if !r.AssetsOK {
		missing = append(missing, "assets")
	}
	if !r.ShadersCompiled {
		missing = append(missing, "shaders")
	}
	if !r.EdidOnline {
		missing = append(missing, "edid")
	}
	if !r.VramWithinLimit {
		missing = append(missing, "vram")
	}
	if !r.ClockLocked {
		missing = append(missing, "clock")
	}
	if len(missing) == 0 {
		return "ok"
	}
	return strings.Join(missing, ",")
}

// MutationKind classifies engine mutations into structural vs live performance commands.
type MutationKind uint8

const (
	MutationAddLayer MutationKind = iota + 1
	MutationDeleteLayer
	MutationRewireGraph
	MutationEditSlice
	MutationTriggerClip
	MutationSetFader
	MutationSetBPM
	MutationHandleOSC
)

// IsStructural reports whether the mutation modifies topology, layers, or output slices.
func (k MutationKind) IsStructural() bool {
	switch k {
	case MutationAddLayer, MutationDeleteLayer, MutationRewireGraph, MutationEditSlice:
		return true
	default:
		return false
	}
}

// StateMachine enforces Authoring / On-Air / HotFixOverlay transitions and edit guards.
type StateMachine struct {
	mu          sync.RWMutex
	mode        Mode
	lastReport  PreFlightReport
	hotFixReady bool
}

// NewStateMachine creates a StateMachine starting in Authoring mode.
func NewStateMachine() *StateMachine {
	return &StateMachine{mode: ModeAuthoring}
}

// Mode returns the current operational mode.
func (s *StateMachine) Mode() Mode {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.mode
}

// LastPreFlight returns the most recent PreFlightReport passed to EnterOnAir.
func (s *StateMachine) LastPreFlight() PreFlightReport {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.lastReport
}

// EnterOnAir validates report and transitions Authoring -> OnAir.
func (s *StateMachine) EnterOnAir(report PreFlightReport) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.mode != ModeAuthoring {
		return fmt.Errorf("%w: cannot enter on-air from %s", ErrInvalidTransition, s.mode)
	}
	s.lastReport = report
	if !report.Passed() {
		return fmt.Errorf("%w: failed gates [%s]", ErrPreFlightFailed, report.FailureSummary())
	}
	s.mode = ModeOnAir
	s.hotFixReady = false
	return nil
}

// ExitOnAir returns from OnAir or HotFixOverlay back to Authoring.
func (s *StateMachine) ExitOnAir() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.mode != ModeOnAir && s.mode != ModeHotFixOverlay {
		return fmt.Errorf("%w: not in on-air mode", ErrInvalidTransition)
	}
	s.mode = ModeAuthoring
	s.hotFixReady = false
	return nil
}

// EnterHotFixOverlay requires OnAir mode and explicit secondary confirmation.
func (s *StateMachine) EnterHotFixOverlay(secondaryConfirmed bool) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.mode != ModeOnAir {
		return fmt.Errorf("%w: hot-fix overlay only allowed from on-air", ErrInvalidTransition)
	}
	if !secondaryConfirmed {
		return ErrHotFixRequired
	}
	s.mode = ModeHotFixOverlay
	s.hotFixReady = true
	return nil
}

// ExitHotFixOverlay drops back from HotFixOverlay to locked OnAir mode.
func (s *StateMachine) ExitHotFixOverlay() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.mode != ModeHotFixOverlay {
		return fmt.Errorf("%w: not in hotfix-overlay mode", ErrInvalidTransition)
	}
	s.mode = ModeOnAir
	s.hotFixReady = false
	return nil
}

// AuthorizeMutation enforces Redline R7: structural mutations return ErrOnAirLocked in OnAir/HotFixOverlay,
// while live clip triggers, faders, BPM, and OSC remain allowed in every mode.
func (s *StateMachine) AuthorizeMutation(kind MutationKind) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if !kind.IsStructural() {
		return nil
	}
	if s.mode == ModeOnAir || s.mode == ModeHotFixOverlay {
		return ErrOnAirLocked
	}
	return nil
}

// AuthorizeHotFixMapping permits temporary projection mapping adjustment ONLY in HotFixOverlay
// with secondary confirmation active.
func (s *StateMachine) AuthorizeHotFixMapping(secondaryConfirmed bool) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.mode != ModeHotFixOverlay || !s.hotFixReady || !secondaryConfirmed {
		return ErrHotFixRequired
	}
	return nil
}
