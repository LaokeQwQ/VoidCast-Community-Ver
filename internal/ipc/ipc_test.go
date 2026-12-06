package ipc

import (
	"errors"
	"strings"
	"testing"
	"unsafe"
)

func TestShmRingHeaderLayoutAndRoundTrip(t *testing.T) {
	if got := unsafe.Sizeof(ShmRingHeader{}); got != 64 {
		t.Fatalf("unsafe.Sizeof(ShmRingHeader{}) = %d, want 64", got)
	}

	in := ShmRingHeader{
		Magic:       ShmRingMagic,
		Version:     ShmRingVersion,
		SlotCount:   3,
		Width:       1280,
		Height:      720,
		Stride:      5120,
		PixelFormat: PixelFormatBGRA8Unorm,
		ActiveSlot:  2,
		WriteSeq:    555,
		Flags:       1,
	}
	var buf [ShmRingHeaderSize]byte
	if err := in.Encode(buf[:]); err != nil {
		t.Fatalf("Encode failed: %v", err)
	}
	out, err := DecodeShmRingHeader(buf[:])
	if err != nil {
		t.Fatalf("DecodeShmRingHeader failed: %v", err)
	}
	if out != in {
		t.Fatalf("round-trip mismatch:\ngot  %+v\nwant %+v", out, in)
	}

	buf[0] = 0
	if _, err := DecodeShmRingHeader(buf[:]); !errors.Is(err, ErrBadShmMagic) {
		t.Fatalf("expected ErrBadShmMagic, got %v", err)
	}
}

func TestControlSocketPath(t *testing.T) {
	p := ControlSocketPath("stage1")
	if !strings.HasSuffix(p, "voidcast-stage1.sock") {
		t.Fatalf("unexpected socket path %q", p)
	}
	trav := ControlSocketPath("../../etc/passwd")
	if strings.Contains(trav, "..") {
		t.Fatalf("ControlSocketPath allowed traversal: %q", trav)
	}
	if !strings.HasSuffix(trav, ".sock") {
		t.Fatalf("unexpected sanitized socket path %q", trav)
	}
	empty := ControlSocketPath("///")
	if !strings.HasSuffix(empty, "voidcast-default.sock") {
		t.Fatalf("expected fallback default socket path, got %q", empty)
	}
}
