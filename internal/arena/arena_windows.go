//go:build windows

package arena

import (
	"fmt"
	"golang.org/x/sys/windows"
)

func allocOSMemory(size uintptr) (rawAddr uintptr, alignedAddr uintptr, rawSize uintptr, err error) {
	if size == 0 || size > ^uintptr(0)-PageAlignment {
		return 0, 0, 0, ErrInvalidConfig
	}
	// VirtualAlloc with MEM_RESERVE|MEM_COMMIT guarantees 64KiB allocation granularity on Windows.
	addr, err := windows.VirtualAlloc(0, size, windows.MEM_COMMIT|windows.MEM_RESERVE, windows.PAGE_READWRITE)
	if err != nil {
		return 0, 0, 0, fmt.Errorf("arena: VirtualAlloc(%d): %w", size, err)
	}
	if addr&(PageAlignment-1) == 0 {
		return addr, addr, size, nil
	}
	// Fallback: over-allocate if an OS environment ever returns <64KiB alignment.
	_ = windows.VirtualFree(addr, 0, windows.MEM_RELEASE)
	overSize := size + PageAlignment
	addr, err = windows.VirtualAlloc(0, overSize, windows.MEM_COMMIT|windows.MEM_RESERVE, windows.PAGE_READWRITE)
	if err != nil {
		return 0, 0, 0, fmt.Errorf("arena: VirtualAlloc aligned(%d): %w", overSize, err)
	}
	aligned := (addr + PageAlignment - 1) &^ (PageAlignment - 1)
	return addr, aligned, overSize, nil
}

func freeOSMemory(rawAddr, _ uintptr) error {
	if rawAddr == 0 {
		return nil
	}
	if err := windows.VirtualFree(rawAddr, 0, windows.MEM_RELEASE); err != nil {
		return fmt.Errorf("arena: VirtualFree: %w", err)
	}
	return nil
}
