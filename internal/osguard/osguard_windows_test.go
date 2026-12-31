//go:build windows

package osguard

import (
	"errors"
	"testing"

	"golang.org/x/sys/windows"
)

// Injectable callbacks keep the tests independent of the host priority,
// monitor power settings, and whether a desktop session is available.
func TestWindowsGuardRestoresOriginalState(t *testing.T) {
	priority := uint32(windows.BELOW_NORMAL_PRIORITY_CLASS)
	flags := uintptr(esContinuous | esSystemRequired)
	calls := 0
	g := &windowsGuard{
		getPriority: func() (uint32, error) { return priority, nil },
		setPriority: func(p uint32) error { priority = p; return nil },
		executionState: func(next uintptr) (uintptr, error) {
			calls++
			previous := flags
			flags = next
			return previous, nil
		},
	}
	for _, p := range []PriorityClass{PriorityHigh, PriorityNormal} {
		if err := g.ApplyPriority(p); err != nil {
			t.Fatal(err)
		}
		if err := g.InhibitSleep(true); err != nil {
			t.Fatal(err)
		}
	}
	if err := g.Release(); err != nil {
		t.Fatal(err)
	}
	if err := g.Release(); err != nil {
		t.Fatal(err)
	}
	if calls != 2 || flags != esContinuous|esSystemRequired || priority != windows.BELOW_NORMAL_PRIORITY_CLASS {
		t.Fatalf("state after release: calls=%d flags=%x priority=%d", calls, flags, priority)
	}
	if err := g.ApplyPriority(PriorityHigh); err != nil {
		t.Fatal(err)
	}
	priority = windows.IDLE_PRIORITY_CLASS
	if err := g.Release(); err != nil || priority != windows.IDLE_PRIORITY_CLASS {
		t.Fatalf("host state overwritten: %d %v", priority, err)
	}
}

func TestWindowsGuardReleaseReportsBothFailuresAndCanRetry(t *testing.T) {
	sleepErr, priorityErr := errors.New("sleep release"), errors.New("priority release")
	priority := uint32(windows.NORMAL_PRIORITY_CLASS)
	fail := true
	g := &windowsGuard{
		getPriority: func() (uint32, error) { return priority, nil },
		setPriority: func(p uint32) error {
			if p == windows.NORMAL_PRIORITY_CLASS && fail {
				return priorityErr
			}
			priority = p
			return nil
		},
		executionState: func(flags uintptr) (uintptr, error) {
			if flags == esContinuous {
				return 0, sleepErr
			}
			return esContinuous, nil
		},
	}
	if err := g.ApplyPriority(PriorityHigh); err != nil {
		t.Fatal(err)
	}
	if err := g.InhibitSleep(true); err != nil {
		t.Fatal(err)
	}
	err := g.Release()
	if !errors.Is(err, sleepErr) || !errors.Is(err, priorityErr) {
		t.Fatalf("lost release failure: %v", err)
	}
	fail = false
	if err := g.Release(); err != nil || priority != windows.NORMAL_PRIORITY_CLASS {
		t.Fatalf("retry: %d %v", priority, err)
	}
}
