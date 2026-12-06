//go:build windows

package osguard

import (
	"fmt"

	"golang.org/x/sys/windows"
)

const (
	esSystemRequired  uintptr = 0x00000001
	esDisplayRequired uintptr = 0x00000002
	esContinuous      uintptr = 0x80000000
)

var (
	kernel32DLL               = windows.NewLazySystemDLL("kernel32.dll")
	procSetThreadExecutionState = kernel32DLL.NewProc("SetThreadExecutionState")
)

type windowsGuard struct {
	sleepInhibited bool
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
	flags := esContinuous
	if enable {
		flags |= esSystemRequired | esDisplayRequired
	}
	r1, _, err := procSetThreadExecutionState.Call(flags)
	if r1 == 0 {
		return fmt.Errorf("osguard: SetThreadExecutionState: %w", err)
	}
	g.sleepInhibited = enable
	return nil
}

func (g *windowsGuard) Release() error {
	if g.sleepInhibited {
		return g.InhibitSleep(false)
	}
	return nil
}
