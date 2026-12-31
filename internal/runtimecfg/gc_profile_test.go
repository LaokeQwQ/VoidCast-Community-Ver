package runtimecfg

import (
	"errors"
	"math"
	"runtime/debug"
	"strconv"
	"testing"
)

func TestGCProfileSwitching(t *testing.T) {
	// Capture baseline GC settings and restore after test completes.
	origGC := debug.SetGCPercent(100)
	origLim := debug.SetMemoryLimit(-1)
	debug.SetGCPercent(origGC)
	debug.SetMemoryLimit(origLim)
	t.Cleanup(func() {
		debug.SetGCPercent(origGC)
		debug.SetMemoryLimit(origLim)
	})

	mgr := NewManager()

	snapAuth, err := mgr.SwitchToAuthoring()
	if err != nil {
		t.Fatalf("SwitchToAuthoring failed: %v", err)
	}
	if snapAuth.Profile.GOGC != 100 || snapAuth.Profile.MemoryLimit != DefaultAuthoringMemLimit {
		t.Fatalf("unexpected authoring profile: %+v", snapAuth.Profile)
	}

	snapAir, err := mgr.SwitchToOnAir(0)
	if err != nil {
		t.Fatalf("SwitchToOnAir failed: %v", err)
	}
	if snapAir.Profile.GOGC != -1 || snapAir.Profile.MemoryLimit != DefaultOnAirMemLimit {
		t.Fatalf("unexpected on-air profile: %+v", snapAir.Profile)
	}
	if snapAir.PrevGOGC != 100 || snapAir.PrevMemLimit != DefaultAuthoringMemLimit {
		t.Fatalf("unexpected previous values: gc=%d lim=%d", snapAir.PrevGOGC, snapAir.PrevMemLimit)
	}

	// Verify runtime/debug actually holds On-Air values right now.
	curLim := debug.SetMemoryLimit(-1)
	curGC := debug.SetGCPercent(100)
	if curGC != -1 || curLim != DefaultOnAirMemLimit {
		t.Fatalf("runtime/debug values mismatch: gc=%d lim=%d", curGC, curLim)
	}

	if strconv.IntSize == 64 {
		// SetGCPercent actually accepts int32. A larger int must not wrap
		// into a negative value and silently disable garbage collection.
		p := AuthoringProfile()
		p.GOGC = math.MaxInt32
		p.GOGC++
		if _, err := mgr.Apply(p); !errors.Is(err, ErrInvalidProfile) {
			t.Errorf("oversized GOGC: %v, want ErrInvalidProfile", err)
		}
		if mgr.Current() != snapAir.Profile {
			t.Error("invalid Apply changed the active profile")
		}
	}

	// Custom limit.
	snapCustom, err := mgr.SwitchToOnAir(256 << 20)
	if err != nil {
		t.Fatalf("SwitchToOnAir custom failed: %v", err)
	}
	if snapCustom.Profile.MemoryLimit != 256<<20 {
		t.Fatalf("custom limit = %d, want %d", snapCustom.Profile.MemoryLimit, 256<<20)
	}

	if _, err := mgr.Apply(Profile{Mode: ModeOnAir, GOGC: -1, MemoryLimit: 0}); !errors.Is(err, ErrInvalidProfile) {
		t.Fatalf("expected ErrInvalidProfile for zero MemoryLimit, got %v", err)
	}
	if _, err := mgr.Apply(Profile{Mode: ModeOnAir, GOGC: -2, MemoryLimit: 64 << 20}); !errors.Is(err, ErrInvalidProfile) {
		t.Fatalf("expected ErrInvalidProfile for GOGC < -1, got %v", err)
	}
	if _, err := mgr.Apply(Profile{Mode: Mode(99), GOGC: 100, MemoryLimit: 64 << 20}); !errors.Is(err, ErrInvalidProfile) {
		t.Fatalf("expected ErrInvalidProfile for invalid Mode, got %v", err)
	}
}
