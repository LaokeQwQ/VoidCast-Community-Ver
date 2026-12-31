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

func TestDecodeShmRingHeaderLayoutBounds(t *testing.T) {
	var buf [ShmRingHeaderSize]byte
	valid := ShmRingHeader{
		Magic: ShmRingMagic, Version: ShmRingVersion, SlotCount: 2, ActiveSlot: 1,
		Width: 3, Height: 5, Stride: 12, PixelFormat: PixelFormatBGRA8Unorm,
	}
	check := func(h ShmRingHeader, wantOK bool) {
		t.Helper()
		if err := h.Encode(buf[:]); err != nil {
			t.Fatal(err)
		}
		got, err := DecodeShmRingHeader(buf[:])
		if (err == nil) != wantOK || (wantOK && got != h) {
			t.Fatalf("decode %+v: %v; want valid=%v", h, err, wantOK)
		}
	}
	for format, stride := range map[uint32]uint32{
		PixelFormatBGRA8Unorm: 12, PixelFormatRGBA8Unorm: 12, PixelFormatNV12: 4, PixelFormatP010: 8,
	} {
		h := valid
		h.PixelFormat, h.Stride = format, stride
		check(h, true)
		h.Stride--
		check(h, false)
	}
	for _, change := range []func(*ShmRingHeader){
		func(h *ShmRingHeader) { h.Version++ },
		func(h *ShmRingHeader) { h.SlotCount = 0 },
		func(h *ShmRingHeader) { h.ActiveSlot = h.SlotCount },
		func(h *ShmRingHeader) { h.Width = 0 },
		func(h *ShmRingHeader) { h.Height = 0 },
		func(h *ShmRingHeader) { h.PixelFormat = 0 },
		func(h *ShmRingHeader) { h.Width, h.Stride = 1<<30, 4 },
		func(h *ShmRingHeader) {
			// Y fits; UV would push a three-slot NV12 ring past MaxInt64.
			h.Height, h.Stride = 1<<30, 1<<31
			h.SlotCount, h.PixelFormat = 3, PixelFormatNV12
		},
	} {
		h := valid
		change(&h)
		check(h, false)
	}
	if allocs := testing.AllocsPerRun(1000, func() {
		_ = valid.Encode(buf[:])
		if h, err := DecodeShmRingHeader(buf[:]); err != nil || h != valid {
			t.Fatal("valid ring header rejected")
		}
	}); allocs != 0 {
		t.Fatalf("header codec allocated: %v", allocs)
	}
}
