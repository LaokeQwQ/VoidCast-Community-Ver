//go:build unix

package arena

import (
	"fmt"
	"unsafe"

	"golang.org/x/sys/unix"
)

func allocOSMemory(size uintptr) (rawAddr uintptr, alignedAddr uintptr, rawSize uintptr, err error) {
	const maxUnixInt = uintptr(^uint(0) >> 1)
	if size == 0 || size > maxUnixInt-PageAlignment {
		return 0, 0, 0, ErrInvalidConfig
	}
	// Over-allocate by PageAlignment so we can guarantee 64KiB alignment on all Unix targets.
	overSize := size + PageAlignment
	b, err := unix.Mmap(-1, 0, int(overSize), unix.PROT_READ|unix.PROT_WRITE, unix.MAP_PRIVATE|unix.MAP_ANON)
	if err != nil {
		return 0, 0, 0, fmt.Errorf("arena: Mmap(%d): %w", overSize, err)
	}
	raw := uintptr(unsafe.Pointer(unsafe.SliceData(b)))
	aligned := (raw + PageAlignment - 1) &^ (PageAlignment - 1)
	return raw, aligned, overSize, nil
}

func freeOSMemory(rawAddr, rawSize uintptr) error {
	if rawAddr == 0 || rawSize == 0 {
		return nil
	}
	// Reconstruct the exact mmap slice header for Munmap without retaining Go heap pointers.
	rawPtr := *(*unsafe.Pointer)(unsafe.Pointer(&rawAddr))
	b := unsafe.Slice((*byte)(rawPtr), int(rawSize))
	if err := unix.Munmap(b); err != nil {
		return fmt.Errorf("arena: Munmap: %w", err)
	}
	return nil
}
