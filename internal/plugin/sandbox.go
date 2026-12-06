package plugin

import (
	"errors"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/pkg/sdk"
)

var (
	ErrFuelExhausted    = errors.New("plugin: wasm fuel budget exhausted")
	ErrMemoryLimitHit   = errors.New("plugin: wasm memory limit exceeded")
	ErrWGSLValidation   = errors.New("plugin: wgsl shader validation failed")
	ErrSandboxViolation = errors.New("plugin: sandbox policy violation")
)

// SandboxLimits bounds runtime execution for untrusted .voidpkg plugins (Redline R11).
type SandboxLimits struct {
	FuelBudget  uint64
	MemoryBytes uint64
}

// Runtime defines the isolated execution contract for WGSL (Naga) and WASM (Wasmtime) plugins.
type Runtime interface {
	LoadPackage(manifest sdk.Manifest, payload []byte) (uint64, error)
	ExecuteFrame(handle uint64, frameSeq uint64, limits SandboxLimits) error
	Unload(handle uint64) error
}

// VerifyAndPrepare enforces manifest validation, zero-network/zero-fs policy, and SHA-256 verification
// before any plugin payload enters the sandbox runtime.
func VerifyAndPrepare(manifest sdk.Manifest, payload []byte) (SandboxLimits, error) {
	if err := manifest.Validate(); err != nil {
		return SandboxLimits{}, err
	}
	if err := manifest.VerifyPayloadSHA256(payload); err != nil {
		return SandboxLimits{}, err
	}
	return SandboxLimits{
		FuelBudget:  manifest.Permissions.MaxWasmFuel,
		MemoryBytes: manifest.Permissions.MaxMemoryBytes,
	}, nil
}
