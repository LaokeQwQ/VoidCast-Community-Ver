package osguard

import "testing"

func TestOSGuardLifecycle(t *testing.T) {
	g := New()
	if err := g.ApplyPriority(PriorityNormal); err != nil {
		t.Fatalf("ApplyPriority(Normal) failed: %v", err)
	}
	if err := g.InhibitSleep(true); err != nil {
		t.Fatalf("InhibitSleep(true) failed: %v", err)
	}
	if err := g.Release(); err != nil {
		t.Fatalf("Release() failed: %v", err)
	}
}
