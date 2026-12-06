package osguard

// PriorityClass selects the process scheduling priority level (Redline R8).
type PriorityClass uint8

const (
	PriorityNormal PriorityClass = iota
	PriorityHigh
)

// Guard manages broadcast-grade OS scheduling priority and sleep inhibition without kernel hooks.
type Guard interface {
	ApplyPriority(class PriorityClass) error
	InhibitSleep(enable bool) error
	Release() error
}

// New returns the platform-native OS guard implementation.
func New() Guard {
	return newPlatformGuard()
}
