//go:build windows

package osguard

import (
	"errors"
	"fmt"
	"runtime"
	"sync"

	"golang.org/x/sys/windows"
)

const (
	esSystemRequired  uintptr = 0x00000001
	esDisplayRequired uintptr = 0x00000002
	esContinuous      uintptr = 0x80000000
)

var (
	kernel32DLL                 = windows.NewLazySystemDLL("kernel32.dll")
	procSetThreadExecutionState = kernel32DLL.NewProc("SetThreadExecutionState")
)

type windowsGuard struct {
	mu               sync.Mutex
	sleepInhibited   bool
	stopCh           chan struct{}
	doneCh           chan error
	previousPriority uint32
	appliedPriority  uint32
	getPriority      func() (uint32, error)
	setPriority      func(uint32) error
	executionState   func(uintptr) (uintptr, error)
}

func newPlatformGuard() Guard {
	return &windowsGuard{
		getPriority: func() (uint32, error) { return windows.GetPriorityClass(windows.CurrentProcess()) },
		setPriority: func(class uint32) error { return windows.SetPriorityClass(windows.CurrentProcess(), class) },
		executionState: func(flags uintptr) (uintptr, error) {
			previous, _, err := procSetThreadExecutionState.Call(flags)
			if previous == 0 {
				return 0, fmt.Errorf("osguard: SetThreadExecutionState: %w", err)
			}
			return previous, nil
		},
	}
}

func (g *windowsGuard) ApplyPriority(class PriorityClass) error {
	g.mu.Lock()
	defer g.mu.Unlock()
	pri := uint32(windows.NORMAL_PRIORITY_CLASS)
	switch class {
	case PriorityNormal:
	case PriorityHigh:
		pri = windows.HIGH_PRIORITY_CLASS
	default:
		return fmt.Errorf("osguard: invalid priority %d", class)
	}
	previous, err := g.getPriority()
	if err != nil {
		return fmt.Errorf("osguard: GetPriorityClass: %w", err)
	}
	if previous == pri {
		return nil
	}
	if err := g.setPriority(pri); err != nil {
		return fmt.Errorf("osguard: SetPriorityClass: %w", err)
	}
	if previous != g.appliedPriority {
		g.previousPriority = previous
	}
	g.appliedPriority = pri
	return nil
}

func (g *windowsGuard) InhibitSleep(enable bool) error {
	g.mu.Lock()
	defer g.mu.Unlock()

	if enable {
		if g.sleepInhibited {
			return nil
		}
		stopCh := make(chan struct{})
		doneCh := make(chan error, 1)
		readyErr := make(chan error, 1)

		go func() {
			// SetThreadExecutionState is per-OS-thread; keep a dedicated locked OS thread
			// alive for the duration of sleep inhibition so Release() clears the exact same thread.
			runtime.LockOSThread()
			defer close(doneCh)
			previous, err := g.executionState(esContinuous | esSystemRequired | esDisplayRequired)
			readyErr <- err
			if err != nil {
				runtime.UnlockOSThread()
				return
			}
			<-stopCh
			if _, err = g.executionState(esContinuous | previous); err != nil {
				// Exit while locked: the runtime retires this OS thread rather
				// than handing its still-inhibited state to another goroutine.
				doneCh <- err
				return
			}
			runtime.UnlockOSThread()
		}()

		if err := <-readyErr; err != nil {
			close(stopCh)
			<-doneCh
			return err
		}
		g.stopCh = stopCh
		g.doneCh = doneCh
		g.sleepInhibited = true
		return nil
	}

	return g.stopLocked()
}

func (g *windowsGuard) stopLocked() error {
	if !g.sleepInhibited {
		return nil
	}
	close(g.stopCh)
	err := <-g.doneCh
	g.stopCh = nil
	g.doneCh = nil
	g.sleepInhibited = false
	return err
}

func (g *windowsGuard) Release() error {
	g.mu.Lock()
	defer g.mu.Unlock()
	sleepErr := g.stopLocked()
	if g.previousPriority == 0 {
		return sleepErr
	}
	// Do not overwrite a priority changed by the host after our last Apply.
	current, err := g.getPriority()
	if err != nil {
		return errors.Join(sleepErr, fmt.Errorf("osguard: GetPriorityClass: %w", err))
	}
	if current == g.appliedPriority && current != g.previousPriority {
		if err = g.setPriority(g.previousPriority); err != nil {
			return errors.Join(sleepErr, fmt.Errorf("osguard: restore priority: %w", err))
		}
	}
	g.previousPriority, g.appliedPriority = 0, 0
	return sleepErr
}
