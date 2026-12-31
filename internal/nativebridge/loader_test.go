package nativebridge

import (
	"errors"
	"testing"
	"unsafe"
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

func TestBridgeRuntimeOwnership(t *testing.T) {
	// All callbacks are local; neither bridge loads or unloads a real library.
	inits, stops := 0, 0
	fns := nativeFuncs{
		nativeInit:  func() int32 { inits++; return 0 },
		shutdown:    func() int32 { stops++; return 0 },
		submitBatch: func(*byte, uintptr) int32 { return 0 },
	}
	a, b := &Bridge{handle: 1, funcs: fns}, &Bridge{handle: 1, funcs: fns}
	if err := a.Init(); err != nil {
		t.Fatal(err)
	}
	if err := b.Shutdown(); err != nil || stops != 0 {
		t.Errorf("uninitialized shutdown: stops=%d err=%v", stops, err)
	}
	if err := b.SubmitBatch(nil); !errors.Is(err, ErrNativeCallFailed) {
		t.Errorf("submit before Init: %v", err)
	}
	if err := b.Init(); err != nil || inits != 1 {
		t.Errorf("same native runtime initialized %d times: %v", inits, err)
	}
	if err := a.Shutdown(); err != nil || stops != 0 {
		t.Errorf("premature shutdown: stops=%d err=%v", stops, err)
	}
	if err := b.SubmitBatch(nil); err != nil {
		t.Fatal(err)
	}
	if err := b.Shutdown(); err != nil {
		t.Fatal(err)
	}
	if err := b.Shutdown(); err != nil || stops != 1 {
		t.Errorf("repeated shutdown: stops=%d err=%v", stops, err)
	}
}

func TestBridgeRejectsNonzeroBatchAndInvalidAdapterResponse(t *testing.T) {
	b := &Bridge{handle: 2, funcs: nativeFuncs{
		nativeInit:  func() int32 { return 0 },
		shutdown:    func() int32 { return 0 },
		submitBatch: func(*byte, uintptr) int32 { return 1 },
	}}
	if err := b.Init(); err != nil {
		t.Fatal(err)
	}
	defer b.Shutdown()
	if err := b.SubmitBatch([]byte{1}); !errors.Is(err, ErrNativeCallFailed) {
		t.Errorf("positive status: %v", err)
	}
	for _, value := range []string{"", "invalid", "null", "{\"name\":\"\xff\"}", "{\"name\":\"GPU\"}"} {
		b.funcs.probeGPU = func(buf *byte, n uintptr) int32 {
			return int32(copy(unsafe.Slice(buf, n), value))
		}
		got, err := b.ProbeGPU()
		if value == "{\"name\":\"GPU\"}" {
			if err != nil || got != value {
				t.Fatalf("probe: %q %v", got, err)
			}
		} else if !errors.Is(err, ErrNativeCallFailed) {
			t.Errorf("malformed adapter %q: %v", value, err)
		}
	}
}

func TestBridgeShutdownFailureCanBeRetried(t *testing.T) {
	attempts := 0
	b := &Bridge{handle: 3, funcs: nativeFuncs{
		nativeInit: func() int32 { return 0 },
		shutdown: func() int32 {
			attempts++
			if attempts == 1 {
				return -99
			}
			return 0
		},
	}}
	if err := b.Init(); err != nil {
		t.Fatal(err)
	}
	if err := b.Shutdown(); !errors.Is(err, ErrNativeCallFailed) || !b.inited {
		t.Errorf("failed shutdown lost runtime state: inited=%v err=%v", b.inited, err)
	}
	if err := b.Shutdown(); err != nil || b.inited || attempts != 2 {
		t.Errorf("shutdown retry: inited=%v attempts=%d err=%v", b.inited, attempts, err)
	}
}

func TestBridgeCloseRetriesUnloadWithoutSecondShutdown(t *testing.T) {
	stops, unloads := 0, 0
	b := &Bridge{handle: 4, funcs: nativeFuncs{
		nativeInit: func() int32 { return 0 },
		shutdown: func() int32 {
			stops++
			if stops == 1 {
				return -99
			}
			return 0
		},
	}, unload: func(handle uintptr) error {
		unloads++
		if unloads == 1 {
			return errors.New("retry unload")
		}
		return nil
	}}
	if err := b.Init(); err != nil {
		t.Fatal(err)
	}
	if err := b.Close(); err == nil || unloads != 0 || !b.inited {
		t.Fatalf("failed shutdown: %v", err)
	}
	if err := b.Close(); err == nil || b.handle == 0 || b.inited {
		t.Fatalf("failed unload: %v", err)
	}
	if err := b.Close(); err != nil {
		t.Fatal(err)
	}
	if err := b.Close(); err != nil || stops != 2 || unloads != 2 || b.handle != 0 {
		t.Fatalf("close not idempotent: %d %d %v", stops, unloads, err)
	}
}
