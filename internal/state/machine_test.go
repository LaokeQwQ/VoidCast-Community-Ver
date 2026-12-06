package state

import (
	"errors"
	"testing"
)

func validPreFlight() PreFlightReport {
	return PreFlightReport{
		AssetsOK:        true,
		ShadersCompiled: true,
		EdidOnline:      true,
		VramWithinLimit: true,
		ClockLocked:     true,
	}
}

func TestPreFlightGateAndOnAirLocks(t *testing.T) {
	sm := NewStateMachine()
	if sm.Mode() != ModeAuthoring {
		t.Fatalf("initial mode = %s, want authoring", sm.Mode())
	}

	// All mutations allowed in Authoring.
	for _, mut := range []MutationKind{
		MutationAddLayer, MutationDeleteLayer, MutationRewireGraph, MutationEditSlice,
		MutationTriggerClip, MutationSetFader, MutationSetBPM, MutationHandleOSC,
	} {
		if err := sm.AuthorizeMutation(mut); err != nil {
			t.Fatalf("authoring blocked mutation %v: %v", mut, err)
		}
	}

	// PreFlight failure blocks On-Air.
	bad := validPreFlight()
	bad.ClockLocked = false
	if err := sm.EnterOnAir(bad); !errors.Is(err, ErrPreFlightFailed) {
		t.Fatalf("expected ErrPreFlightFailed, got %v", err)
	}
	if sm.Mode() != ModeAuthoring {
		t.Fatalf("mode changed despite failed preflight: %s", sm.Mode())
	}

	// Valid PreFlight transitions to On-Air.
	if err := sm.EnterOnAir(validPreFlight()); err != nil {
		t.Fatalf("EnterOnAir failed: %v", err)
	}
	if sm.Mode() != ModeOnAir {
		t.Fatalf("mode = %s, want on-air", sm.Mode())
	}

	// Structural mutations MUST fail with ErrOnAirLocked.
	for _, mut := range []MutationKind{
		MutationAddLayer, MutationDeleteLayer, MutationRewireGraph, MutationEditSlice,
	} {
		if err := sm.AuthorizeMutation(mut); !errors.Is(err, ErrOnAirLocked) {
			t.Fatalf("expected ErrOnAirLocked for %v, got %v", mut, err)
		}
	}

	// Live show triggers MUST succeed in On-Air.
	for _, mut := range []MutationKind{
		MutationTriggerClip, MutationSetFader, MutationSetBPM, MutationHandleOSC,
	} {
		if err := sm.AuthorizeMutation(mut); err != nil {
			t.Fatalf("on-air blocked live mutation %v: %v", mut, err)
		}
	}

	// HotFixOverlay requires secondary confirmation.
	if err := sm.EnterHotFixOverlay(false); !errors.Is(err, ErrHotFixRequired) {
		t.Fatalf("expected ErrHotFixRequired without confirmation, got %v", err)
	}
	if err := sm.EnterHotFixOverlay(true); err != nil {
		t.Fatalf("EnterHotFixOverlay failed: %v", err)
	}
	if err := sm.AuthorizeHotFixMapping(true); err != nil {
		t.Fatalf("AuthorizeHotFixMapping failed: %v", err)
	}
	if err := sm.AuthorizeMutation(MutationRewireGraph); !errors.Is(err, ErrOnAirLocked) {
		t.Fatalf("HotFixOverlay must still block graph rewire, got %v", err)
	}

	if err := sm.ExitHotFixOverlay(); err != nil {
		t.Fatalf("ExitHotFixOverlay failed: %v", err)
	}
	if sm.Mode() != ModeOnAir {
		t.Fatalf("expected ModeOnAir after ExitHotFixOverlay, got %s", sm.Mode())
	}
	if err := sm.ExitOnAir(); err != nil {
		t.Fatalf("ExitOnAir failed: %v", err)
	}
	if sm.Mode() != ModeAuthoring {
		t.Fatalf("expected ModeAuthoring after ExitOnAir, got %s", sm.Mode())
	}

	// Unknown mutation kind must fail closed in both Authoring and On-Air.
	if err := sm.AuthorizeMutation(MutationKind(0)); !errors.Is(err, ErrInvalidMutation) {
		t.Fatalf("expected ErrInvalidMutation for zero kind, got %v", err)
	}
	if err := sm.AuthorizeMutation(MutationKind(255)); !errors.Is(err, ErrInvalidMutation) {
		t.Fatalf("expected ErrInvalidMutation for unknown kind, got %v", err)
	}
}
