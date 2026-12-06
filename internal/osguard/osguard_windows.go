//go:build windows

package osguard

import (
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
	mu             sync.Mutex
	sleepInhibited bool
	stopCh         chan struct{}
	doneCh         chan struct{}
}

func newPlatformGuard() Guard {
	return &windowsGuard{}
}

func (g *windowsGuard) ApplyPriority(class PriorityClass) error {
	h := windows.CurrentProcess()
	pri := uint32(windows.NORMAL_PRIORITY_CLASS)
	if class == PriorityHigh {
		pri = windows.HIGH_PRIORITY_CLASS
	}
	if err := windows.SetPriorityClass(h, pri); err != nil {
		return fmt.Errorf("osguard: SetPriorityClass: %w", err)
	}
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
		doneCh := make(chan struct{})
		readyErr := make(chan error, 1)

		go func() {
			// SetThreadExecutionState is per-OS-thread; keep a dedicated locked OS thread
			// alive for the duration of sleep inhibition so Release() clears the exact same thread.
			runtime.LockOSThread()
			defer runtime.UnlockOSThread()
			defer close(doneCh)

			r1, _, err := procSetThreadExecutionState.Call(esContinuous | esSystemRequired | esDisplayRequired)
			if r1 == 0 {
				readyErr <- fmt.Errorf("osguard: SetThreadExecutionState: %w", err)
				return
			}
			readyErr <- nil
			<-stopCh
			_, _, _ = procSetThreadExecutionState.Call(esContinuous)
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

	if !g.sleepInhibited {
		return nil
	}
	close(g.stopCh)
	<-g.doneCh
	g.stopCh = nil
	g.doneCh = nil
	g.sleepInhibited = false
	return nil
}

func (g *windowsGuard) Release() error {
	return g.InhibitSleep(false)
}
