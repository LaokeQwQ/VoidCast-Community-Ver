//go:build windows

package nativebridge

import (
	"fmt"

	"github.com/ebitengine/purego"
	"golang.org/x/sys/windows"
)

func openNativeLibrary(path string) (uintptr, nativeFuncs, error) {
	dll, err := windows.LoadLibraryEx(path, 0, windows.LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|windows.LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)
	if err != nil {
		return 0, nativeFuncs{}, fmt.Errorf("nativebridge: LoadLibraryEx(%q): %w", path, err)
	}

	var fns nativeFuncs
	if err := registerWinProc(dll, "voidcast_abi_version", &fns.abiVersion); err != nil {
		_ = windows.FreeLibrary(dll)
		return 0, nativeFuncs{}, err
	}
	if err := registerWinProc(dll, "voidcast_native_init", &fns.nativeInit); err != nil {
		_ = windows.FreeLibrary(dll)
		return 0, nativeFuncs{}, err
	}
	if err := registerWinProc(dll, "voidcast_native_probe_gpu", &fns.probeGPU); err != nil {
		_ = windows.FreeLibrary(dll)
		return 0, nativeFuncs{}, err
	}
	if err := registerWinProc(dll, "voidcast_native_submit_batch", &fns.submitBatch); err != nil {
		_ = windows.FreeLibrary(dll)
		return 0, nativeFuncs{}, err
	}
	if err := registerWinProc(dll, "voidcast_native_shutdown", &fns.shutdown); err != nil {
		_ = windows.FreeLibrary(dll)
		return 0, nativeFuncs{}, err
	}
	return uintptr(dll), fns, nil
}

func registerWinProc(dll windows.Handle, symbol string, fnPtr any) error {
	proc, err := windows.GetProcAddress(dll, symbol)
	if err != nil {
		return fmt.Errorf("nativebridge: GetProcAddress(%q): %w", symbol, err)
	}
	purego.RegisterFunc(fnPtr, proc)
	return nil
}

func closeNativeLibrary(handle uintptr) error {
	if handle == 0 {
		return nil
	}
	return windows.FreeLibrary(windows.Handle(handle))
}
