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
	purego.RegisterLibFunc(&fns.abiVersion, handle, "voidcast_abi_version")
	purego.RegisterLibFunc(&fns.nativeInit, handle, "voidcast_native_init")
	purego.RegisterLibFunc(&fns.probeGPU, handle, "voidcast_native_probe_gpu")
	purego.RegisterLibFunc(&fns.submitBatch, handle, "voidcast_native_submit_batch")
	purego.RegisterLibFunc(&fns.shutdown, handle, "voidcast_native_shutdown")
	return handle, fns, nil
}

func closeNativeLibrary(handle uintptr) error {
	if handle == 0 {
		return nil
	}
	return purego.Dlclose(handle)
}
