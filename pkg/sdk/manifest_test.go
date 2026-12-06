package sdk

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"testing"
)

func TestManifestValidationAndSHA256(t *testing.T) {
	payload := []byte("@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }")
	sum := sha256.Sum256(payload)
	digest := hex.EncodeToString(sum[:])

	kinds := []PluginKind{KindWGSLEffect, KindWASMNode, KindControllerMap, KindShowTemplate}
	for _, kind := range kinds {
		m := Manifest{
			SchemaVersion: "1",
			ID:            "org.voidcast.test",
			Name:          "Test Plugin",
			Version:       "0.1.0",
			Kind:          kind,
			EntryPoint:    "effect.wgsl",
			SHA256:        digest,
		}
		if err := m.Validate(); err != nil {
			t.Fatalf("Validate() failed for kind %q: %v", kind, err)
		}
		if m.Permissions.MaxWasmFuel != DefaultMaxWasmFuel || m.Permissions.MaxMemoryBytes != DefaultMaxMemoryBytes {
			t.Fatalf("default resource bounds not populated: %+v", m.Permissions)
		}
		if err := m.VerifyPayloadSHA256(payload); err != nil {
			t.Fatalf("VerifyPayloadSHA256 failed: %v", err)
		}
		if err := m.VerifyReaderSHA256(bytes.NewReader(payload)); err != nil {
			t.Fatalf("VerifyReaderSHA256 failed: %v", err)
		}
	}
}

func TestManifestRejectsPermissionsAndBadDigest(t *testing.T) {
	payload := []byte("wasm-bytes")
	sum := sha256.Sum256(payload)
	digest := hex.EncodeToString(sum[:])

	base := Manifest{
		SchemaVersion: "1",
		ID:            "org.voidcast.evil",
		Name:          "Evil",
		Version:       "1.0.0",
		Kind:          KindWASMNode,
		EntryPoint:    "node.wasm",
		SHA256:        digest,
	}

	netPerm := base
	netPerm.Permissions.AllowNetwork = true
	if err := netPerm.Validate(); !errors.Is(err, ErrNetworkDenied) {
		t.Fatalf("expected ErrNetworkDenied, got %v", err)
	}

	fsPerm := base
	fsPerm.Permissions.AllowFilesystem = true
	if err := fsPerm.Validate(); !errors.Is(err, ErrFilesystemDenied) {
		t.Fatalf("expected ErrFilesystemDenied, got %v", err)
	}

	pathPerm := base
	pathPerm.Permissions.AllowedPaths = []string{"/etc/passwd"}
	if err := pathPerm.Validate(); !errors.Is(err, ErrFilesystemDenied) {
		t.Fatalf("expected ErrFilesystemDenied for AllowedPaths, got %v", err)
	}

	badKind := base
	badKind.Kind = "native-dll"
	if err := badKind.Validate(); !errors.Is(err, ErrUnsupportedKind) {
		t.Fatalf("expected ErrUnsupportedKind, got %v", err)
	}

	badTraversal := base
	badTraversal.EntryPoint = "../escape.wasm"
	if err := badTraversal.Validate(); !errors.Is(err, ErrInvalidManifest) {
		t.Fatalf("expected ErrInvalidManifest for path traversal, got %v", err)
	}

	driveTraversal := base
	driveTraversal.EntryPoint = "C:escape.wasm"
	if err := driveTraversal.Validate(); !errors.Is(err, ErrInvalidManifest) {
		t.Fatalf("expected ErrInvalidManifest for drive-relative path, got %v", err)
	}

	excessFuel := base
	excessFuel.Permissions.MaxWasmFuel = DefaultMaxWasmFuel + 1
	if err := excessFuel.Validate(); !errors.Is(err, ErrInvalidManifest) {
		t.Fatalf("expected ErrInvalidManifest for excessive fuel, got %v", err)
	}

	excessMem := base
	excessMem.Permissions.MaxMemoryBytes = DefaultMaxMemoryBytes + 1
	if err := excessMem.Validate(); !errors.Is(err, ErrInvalidManifest) {
		t.Fatalf("expected ErrInvalidManifest for excessive memory, got %v", err)
	}

	if err := base.VerifyPayloadSHA256([]byte("tampered")); !errors.Is(err, ErrChecksumMismatch) {
		t.Fatalf("expected ErrChecksumMismatch, got %v", err)
	}

	raw := `{"schema_version":"1","id":"a.b","name":"A","version":"1.0.0","kind":"wgsl-effect","entry_point":"main.wgsl","sha256":"` + digest + `"}`
	parsed, err := ParseManifest([]byte(raw))
	if err != nil {
		t.Fatalf("ParseManifest failed: %v", err)
	}
	if parsed.ID != "a.b" {
		t.Fatalf("unexpected parsed ID %q", parsed.ID)
	}
}
