package osguard

import (
	"sync"
	"testing"
)

func TestOSGuardLifecycle(t *testing.T) {
	g := New()
	if err := g.ApplyPriority(PriorityNormal); err != nil {
		t.Fatalf("ApplyPriority(Normal) failed: %v", err)
	}
	if err := g.InhibitSleep(true); err != nil {
		t.Fatalf("InhibitSleep(true) failed: %v", err)
	}
	// Idempotent second enable and repeated release must succeed cleanly.
	if err := g.InhibitSleep(true); err != nil {
		t.Fatalf("second InhibitSleep(true) failed: %v", err)
	}
	if err := g.Release(); err != nil {
		t.Fatalf("Release() failed: %v", err)
	}
	if err := g.Release(); err != nil {
		t.Fatalf("second Release() failed: %v", err)
	}

	var wg sync.WaitGroup
	for i := 0; i < 4; i++ {
		wg.Add(1)
		go func(idx int) {
			defer wg.Done()
			if err := g.InhibitSleep(idx%2 == 0); err != nil {
				t.Errorf("concurrent InhibitSleep failed: %v", err)
			}
		}(i)
	}
	wg.Wait()
	if err := g.Release(); err != nil {
		t.Fatalf("final Release() failed: %v", err)
	}
}
