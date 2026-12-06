package plugin

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"testing"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/pkg/sdk"
)

func TestVerifyAndPrepareEnforcesChecksumAndSandbox(t *testing.T) {
	code := []byte("wasm-module-bytes")
	sum := sha256.Sum256(code)
	digest := hex.EncodeToString(sum[:])

	m := sdk.Manifest{
		SchemaVersion: "1",
		ID:            "org.community.pulse",
		Name:          "Pulse",
		Version:       "1.0.0",
		Kind:          sdk.KindWASMNode,
		EntryPoint:    "pulse.wasm",
		SHA256:        digest,
	}

	limits, err := VerifyAndPrepare(m, code)
	if err != nil {
		t.Fatalf("VerifyAndPrepare failed: %v", err)
	}
	if limits.FuelBudget != sdk.DefaultMaxWasmFuel || limits.MemoryBytes != sdk.DefaultMaxMemoryBytes {
		t.Fatalf("unexpected default sandbox limits: %+v", limits)
	}

	m.Permissions.AllowNetwork = true
	if _, err := VerifyAndPrepare(m, code); !errors.Is(err, sdk.ErrNetworkDenied) {
		t.Fatalf("expected ErrNetworkDenied, got %v", err)
	}
}
