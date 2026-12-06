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
}
