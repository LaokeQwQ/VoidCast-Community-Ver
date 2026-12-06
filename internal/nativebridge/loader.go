package nativebridge

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
)

// ExpectedABIVersion is the exact C-ABI handshake version exported by voidcast-native.
const ExpectedABIVersion uint32 = 0x00010000

var (
	ErrNotLoaded          = errors.New("nativebridge: native library is not loaded")
	ErrABIVersionMismatch = errors.New("nativebridge: ABI version mismatch")
	ErrNativeCallFailed   = errors.New("nativebridge: native call returned error")
)

type nativeFuncs struct {
	abiVersion  func() uint32
	nativeInit  func() int32
	probeGPU    func(outBuf *byte, bufLen uintptr) int32
	submitBatch func(cmdPtr *byte, cmdLen uintptr) int32
	shutdown    func() int32
}

// Bridge manages the CGO-free purego dynamic binding to voidcast-native cdylib.
type Bridge struct {
	mu     sync.Mutex
	handle uintptr
	funcs  nativeFuncs
	inited bool
}

// Load dynamically loads the voidcast-native shared library at libPath,
// verifies voidcast_abi_version() == 0x00010000, and returns a ready Bridge.
func Load(libPath string) (*Bridge, error) {
	absPath, err := validateLibraryPath(libPath)
	if err != nil {
		return nil, err
	}
	handle, fns, err := openNativeLibrary(absPath)
	if err != nil {
		return nil, err
	}

	gotVer := fns.abiVersion()
	if gotVer != ExpectedABIVersion {
		_ = closeNativeLibrary(handle)
		return nil, fmt.Errorf("%w: got 0x%08x, want 0x%08x", ErrABIVersionMismatch, gotVer, ExpectedABIVersion)
	}

	return &Bridge{
		handle: handle,
		funcs:  fns,
	}, nil
}

func validateLibraryPath(libPath string) (string, error) {
	if strings.TrimSpace(libPath) == "" || strings.ContainsRune(libPath, 0) {
		return "", errors.New("nativebridge: invalid library path")
	}
	// Require an explicit directory component so bare filenames cannot trigger DLL/SO search-order hijacking.
	if !strings.ContainsAny(libPath, `/\`) {
		return "", fmt.Errorf("nativebridge: library path %q must include a directory separator", libPath)
	}
	absPath, err := filepath.Abs(filepath.Clean(libPath))
	if err != nil {
		return "", fmt.Errorf("nativebridge: resolve path %q: %w", libPath, err)
	}
	st, err := os.Stat(absPath)
	if err != nil {
		return "", fmt.Errorf("nativebridge: stat %q: %w", absPath, err)
	}
	if !st.Mode().IsRegular() {
		return "", fmt.Errorf("nativebridge: %q is not a regular file", absPath)
	}
	return absPath, nil
}

// ABIVersion calls voidcast_abi_version directly.
func (b *Bridge) ABIVersion() (uint32, error) {
	if b == nil {
		return 0, ErrNotLoaded
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.handle == 0 || b.funcs.abiVersion == nil {
		return 0, ErrNotLoaded
	}
	return b.funcs.abiVersion(), nil
}

// Init calls voidcast_native_init() if not already initialized.
func (b *Bridge) Init() error {
	if b == nil {
		return ErrNotLoaded
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.handle == 0 || b.funcs.nativeInit == nil {
		return ErrNotLoaded
	}
	if b.inited {
		return nil
	}
	rc := b.funcs.nativeInit()
	if rc != 0 {
		return fmt.Errorf("%w: voidcast_native_init returned %d", ErrNativeCallFailed, rc)
	}
	b.inited = true
	return nil
}

// ProbeGPU calls voidcast_native_probe_gpu and returns the UTF-8 JSON GPU adapter info.
func (b *Bridge) ProbeGPU() (string, error) {
	if b == nil {
		return "", ErrNotLoaded
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.handle == 0 || b.funcs.probeGPU == nil {
		return "", ErrNotLoaded
	}
	buf := make([]byte, 4096)
	rc := b.funcs.probeGPU(&buf[0], uintptr(len(buf)))
	runtime.KeepAlive(buf)
	if rc < 0 {
		return "", fmt.Errorf("%w: voidcast_native_probe_gpu returned %d", ErrNativeCallFailed, rc)
	}
	if int(rc) > len(buf) {
		return "", fmt.Errorf("%w: written length %d exceeds buffer %d", ErrNativeCallFailed, rc, len(buf))
	}
	return string(buf[:rc]), nil
}

// SubmitBatch dispatches a coarse-grained batch command buffer across the purego FFI boundary.
func (b *Bridge) SubmitBatch(cmd []byte) error {
	if b == nil {
		return ErrNotLoaded
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.handle == 0 || b.funcs.submitBatch == nil {
		return ErrNotLoaded
	}
	var ptr *byte
	if len(cmd) > 0 {
		ptr = &cmd[0]
	}
	rc := b.funcs.submitBatch(ptr, uintptr(len(cmd)))
	runtime.KeepAlive(cmd)
	if rc < 0 {
		return fmt.Errorf("%w: voidcast_native_submit_batch returned %d", ErrNativeCallFailed, rc)
	}
	return nil
}

// Shutdown calls voidcast_native_shutdown().
func (b *Bridge) Shutdown() error {
	if b == nil {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.handle == 0 || b.funcs.shutdown == nil {
		return nil
	}
	rc := b.funcs.shutdown()
	b.inited = false
	if rc != 0 {
		return fmt.Errorf("%w: voidcast_native_shutdown returned %d", ErrNativeCallFailed, rc)
	}
	return nil
}

// Close shuts down the native engine if initialized and unloads the dynamic library.
func (b *Bridge) Close() error {
	if b == nil {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.handle == 0 {
		return nil
	}
	var firstErr error
	if b.inited && b.funcs.shutdown != nil {
		if rc := b.funcs.shutdown(); rc != 0 {
			firstErr = fmt.Errorf("%w: voidcast_native_shutdown returned %d", ErrNativeCallFailed, rc)
		}
		b.inited = false
	}
	if err := closeNativeLibrary(b.handle); err != nil && firstErr == nil {
		firstErr = err
	}
	b.handle = 0
	b.funcs = nativeFuncs{}
	return firstErr
}
