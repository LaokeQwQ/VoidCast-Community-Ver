package nativebridge

import (
	"errors"
	"testing"
)

func TestBridgeGuardsAndMissingLibrary(t *testing.T) {
	if _, err := Load(""); err == nil {
		t.Fatal("expected error for empty library path")
	}
	if _, err := Load("nonexistent_voidcast_native.dll"); err == nil {
		t.Fatal("expected error for missing library")
	}

	var b Bridge
	if err := b.Init(); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("Init on unloaded bridge = %v, want ErrNotLoaded", err)
	}
	if _, err := b.ProbeGPU(); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("ProbeGPU on unloaded bridge = %v, want ErrNotLoaded", err)
	}
	if err := b.SubmitBatch([]byte{1}); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("SubmitBatch on unloaded bridge = %v, want ErrNotLoaded", err)
	}
	if err := b.Close(); err != nil {
		t.Fatalf("Close on zero Bridge failed: %v", err)
	}

	var nilBridge *Bridge
	if _, err := nilBridge.ABIVersion(); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("ABIVersion on nil bridge = %v, want ErrNotLoaded", err)
	}
	if err := nilBridge.Init(); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("Init on nil bridge = %v, want ErrNotLoaded", err)
	}
	if _, err := nilBridge.ProbeGPU(); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("ProbeGPU on nil bridge = %v, want ErrNotLoaded", err)
	}
	if err := nilBridge.SubmitBatch(nil); !errors.Is(err, ErrNotLoaded) {
		t.Fatalf("SubmitBatch on nil bridge = %v, want ErrNotLoaded", err)
	}
	if err := nilBridge.Shutdown(); err != nil {
		t.Fatalf("Shutdown on nil bridge failed: %v", err)
	}
	if err := nilBridge.Close(); err != nil {
		t.Fatalf("Close on nil bridge failed: %v", err)
	}

	// Reject bare filenames (DLL search-order hijacking), NUL bytes, and directories.
	if _, err := Load("kernel32.dll"); err == nil {
		t.Fatal("expected error for bare library filename without path separator")
	}
	if _, err := Load("./bad\x00.dll"); err == nil {
		t.Fatal("expected error for NUL byte in library path")
	}
	if _, err := Load(t.TempDir()); err == nil {
		t.Fatal("expected error when library path is a directory")
	}
}
