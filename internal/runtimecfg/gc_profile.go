package runtimecfg

import (
	"errors"
	"math"
	"runtime/debug"
	"sync"
)

const (
	// DefaultAuthoringGOGC enables regular Green Tea GC cycles during editing.
	DefaultAuthoringGOGC = 100
	// DefaultAuthoringMemLimit is 1 GiB for shader/project authoring work.
	DefaultAuthoringMemLimit int64 = 1 << 30

	// DefaultOnAirGOGC disables periodic GC pressure (-1 == GOGC=off) on stage.
	DefaultOnAirGOGC = -1
	// DefaultOnAirMemLimit is 512 MiB soft heap safety ceiling in On-Air mode.
	DefaultOnAirMemLimit int64 = 512 << 20
)

// Mode selects the Go 1.26 Green Tea GC tuning profile.
type Mode uint8

const (
	ModeAuthoring Mode = iota
	ModeOnAir
)

// Profile defines GOGC percentage and GOMEMLIMIT bytes for a runtime mode.
type Profile struct {
	Mode        Mode
	GOGC        int
	MemoryLimit int64
}

// AuthoringProfile returns the default Authoring GC profile (GOGC=100, GOMEMLIMIT=1GiB).
func AuthoringProfile() Profile {
	return Profile{
		Mode:        ModeAuthoring,
		GOGC:        DefaultAuthoringGOGC,
		MemoryLimit: DefaultAuthoringMemLimit,
	}
}

// OnAirProfile returns the broadcast On-Air GC profile (GOGC=-1/off, configurable GOMEMLIMIT defaulting to 512MiB).
func OnAirProfile(memLimitBytes int64) Profile {
	if memLimitBytes <= 0 {
		memLimitBytes = DefaultOnAirMemLimit
	}
	return Profile{
		Mode:        ModeOnAir,
		GOGC:        DefaultOnAirGOGC,
		MemoryLimit: memLimitBytes,
	}
}

var ErrInvalidProfile = errors.New("runtimecfg: invalid GC profile")

// GC settings are process-wide, even when callers use different managers.
// Serialize the pair of runtime/debug calls to keep the snapshot coherent.
var profileMu sync.Mutex

// AppliedSnapshot captures the active profile and the previous runtime/debug values.
type AppliedSnapshot struct {
	Profile      Profile
	PrevGOGC     int
	PrevMemLimit int64
}

// Manager coordinates atomic switching between Authoring and On-Air Green Tea GC profiles.
type Manager struct {
	current Profile
}

// NewManager creates a GC profile manager initialized to AuthoringProfile defaults.
func NewManager() *Manager {
	return &Manager{current: AuthoringProfile()}
}

// Apply sets GOGC and GOMEMLIMIT via runtime/debug and returns the previous values.
func (m *Manager) Apply(p Profile) (AppliedSnapshot, error) {
	if m == nil {
		return AppliedSnapshot{}, ErrInvalidProfile
	}
	if (p.Mode != ModeAuthoring && p.Mode != ModeOnAir) || p.GOGC < -1 || p.GOGC > math.MaxInt32 || p.MemoryLimit <= 0 {
		return AppliedSnapshot{}, ErrInvalidProfile
	}
	profileMu.Lock()
	defer profileMu.Unlock()

	prevGC := debug.SetGCPercent(p.GOGC)
	prevLim := debug.SetMemoryLimit(p.MemoryLimit)
	m.current = p
	return AppliedSnapshot{
		Profile:      p,
		PrevGOGC:     prevGC,
		PrevMemLimit: prevLim,
	}, nil
}

// SwitchToAuthoring applies DefaultAuthoringGOGC and DefaultAuthoringMemLimit.
func (m *Manager) SwitchToAuthoring() (AppliedSnapshot, error) {
	return m.Apply(AuthoringProfile())
}

// SwitchToOnAir applies GOGC=-1 (off) and the specified (or default 512MiB) GOMEMLIMIT.
func (m *Manager) SwitchToOnAir(memLimitBytes int64) (AppliedSnapshot, error) {
	return m.Apply(OnAirProfile(memLimitBytes))
}

// Current returns the last applied Profile.
func (m *Manager) Current() Profile {
	if m == nil {
		return Profile{}
	}
	profileMu.Lock()
	defer profileMu.Unlock()
	return m.current
}
