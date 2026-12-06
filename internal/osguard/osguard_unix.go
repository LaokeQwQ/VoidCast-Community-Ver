//go:build unix

package osguard

// unixGuard applies nice/sleep-inhibit policy via OS service supervision (systemd / launchd).
type unixGuard struct {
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
	g.sleepInhibited = enable
	return nil
}

func (g *unixGuard) Release() error {
	g.sleepInhibited = false
	return nil
}
