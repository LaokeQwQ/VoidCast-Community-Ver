//go:build unix

package nativebridge

import (
	"fmt"

	"github.com/ebitengine/purego"
)

func openNativeLibrary(path string) (uintptr, nativeFuncs, error) {
	handle, err := purego.Dlopen(path, purego.RTLD_NOW|purego.RTLD_GLOBAL)
	if err != nil {
		return 0, nativeFuncs{}, fmt.Errorf("nativebridge: Dlopen(%q): %w", path, err)
	}

	var fns nativeFuncs
	if err := registerUnixProc(handle, "voidcast_abi_version", &fns.abiVersion); err != nil {
		_ = purego.Dlclose(handle)
		return 0, nativeFuncs{}, err
	}
	if err := registerUnixProc(handle, "voidcast_native_init", &fns.nativeInit); err != nil {
		_ = purego.Dlclose(handle)
		return 0, nativeFuncs{}, err
	}
	if err := registerUnixProc(handle, "voidcast_native_probe_gpu", &fns.probeGPU); err != nil {
		_ = purego.Dlclose(handle)
		return 0, nativeFuncs{}, err
	}
	if err := registerUnixProc(handle, "voidcast_native_submit_batch", &fns.submitBatch); err != nil {
		_ = purego.Dlclose(handle)
		return 0, nativeFuncs{}, err
	}
	if err := registerUnixProc(handle, "voidcast_native_shutdown", &fns.shutdown); err != nil {
		_ = purego.Dlclose(handle)
		return 0, nativeFuncs{}, err
	}
	return handle, fns, nil
}

func registerUnixProc(handle uintptr, symbol string, fnPtr any) error {
	sym, err := purego.Dlsym(handle, symbol)
	if err != nil {
		return fmt.Errorf("nativebridge: Dlsym(%q): %w", symbol, err)
	}
	purego.RegisterFunc(fnPtr, sym)
	return nil
}

func closeNativeLibrary(handle uintptr) error {
	if handle == 0 {
		return nil
	}
	return purego.Dlclose(handle)
}
