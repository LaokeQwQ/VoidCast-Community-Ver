//go:build unix

package osguard

import "sync"

// unixGuard applies nice/sleep-inhibit policy via OS service supervision (systemd / launchd).
type unixGuard struct {
	mu             sync.Mutex
	sleepInhibited bool
}

func newPlatformGuard() Guard {
	return &unixGuard{}
}

func (g *unixGuard) ApplyPriority(_ PriorityClass) error {
	// Broadcast scheduling on Linux/macOS is provisioned by systemd (CPUSchedulingPolicy=rr)
	// and launchd / pthread time-constraint policies without requiring root escalation in-process.
	return nil
}

func (g *unixGuard) InhibitSleep(enable bool) error {
	g.mu.Lock()
	g.sleepInhibited = enable
	g.mu.Unlock()
	return nil
}

func (g *unixGuard) Release() error {
	return g.InhibitSleep(false)
}
