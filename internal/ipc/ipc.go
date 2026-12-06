package ipc

import (
	"encoding/binary"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"unsafe"
)

const (
	// ShmRingMagic matches voidcast_abi::VOIDCAST_SHM_RING_MAGIC ("VCS1").
	ShmRingMagic uint32 = 0x56435331
	// ShmRingVersion matches voidcast_abi::VOIDCAST_SHM_RING_VERSION.
	ShmRingVersion uint32 = 1
	// ShmRingHeaderSize is the exact 64-byte size of ShmRingHeader.
	ShmRingHeaderSize = 64
)

const (
	PixelFormatBGRA8Unorm uint32 = 1
	PixelFormatRGBA8Unorm uint32 = 2
	PixelFormatNV12       uint32 = 3
	PixelFormatP010       uint32 = 4
)

var (
	ErrShortShmHeader = errors.New("ipc: buffer smaller than 64-byte ShmRingHeader")
	ErrBadShmMagic    = errors.New("ipc: invalid ShmRingHeader magic")
)

// ShmRingHeader matches Rust voidcast_abi::ShmRingHeader byte-for-byte (64 bytes, noscan).
type ShmRingHeader struct {
	Magic       uint32   // offset 0
	Version     uint32   // offset 4
	SlotCount   uint32   // offset 8
	Width       uint32   // offset 12
	Height      uint32   // offset 16
	Stride      uint32   // offset 20
	PixelFormat uint32   // offset 24
	ActiveSlot  uint32   // offset 28
	WriteSeq    uint64   // offset 32
	Flags       uint32   // offset 40
	Reserved    [20]byte // offset 44..64
}

var (
	_ [ShmRingHeaderSize]byte = [unsafe.Sizeof(ShmRingHeader{})]byte{}
	_ [0]byte                 = [unsafe.Offsetof(ShmRingHeader{}.Magic)]byte{}
	_ [4]byte                 = [unsafe.Offsetof(ShmRingHeader{}.Version)]byte{}
	_ [8]byte                 = [unsafe.Offsetof(ShmRingHeader{}.SlotCount)]byte{}
	_ [12]byte                = [unsafe.Offsetof(ShmRingHeader{}.Width)]byte{}
	_ [16]byte                = [unsafe.Offsetof(ShmRingHeader{}.Height)]byte{}
	_ [20]byte                = [unsafe.Offsetof(ShmRingHeader{}.Stride)]byte{}
	_ [24]byte                = [unsafe.Offsetof(ShmRingHeader{}.PixelFormat)]byte{}
	_ [28]byte                = [unsafe.Offsetof(ShmRingHeader{}.ActiveSlot)]byte{}
	_ [32]byte                = [unsafe.Offsetof(ShmRingHeader{}.WriteSeq)]byte{}
	_ [40]byte                = [unsafe.Offsetof(ShmRingHeader{}.Flags)]byte{}
	_ [44]byte                = [unsafe.Offsetof(ShmRingHeader{}.Reserved)]byte{}
)

// Encode writes ShmRingHeader into dst (len >= 64) with zero heap allocations.
func (h ShmRingHeader) Encode(dst []byte) error {
	if len(dst) < ShmRingHeaderSize {
		return ErrShortShmHeader
	}
	binary.LittleEndian.PutUint32(dst[0:4], h.Magic)
	binary.LittleEndian.PutUint32(dst[4:8], h.Version)
	binary.LittleEndian.PutUint32(dst[8:12], h.SlotCount)
	binary.LittleEndian.PutUint32(dst[12:16], h.Width)
	binary.LittleEndian.PutUint32(dst[16:20], h.Height)
	binary.LittleEndian.PutUint32(dst[20:24], h.Stride)
	binary.LittleEndian.PutUint32(dst[24:28], h.PixelFormat)
	binary.LittleEndian.PutUint32(dst[28:32], h.ActiveSlot)
	binary.LittleEndian.PutUint64(dst[32:40], h.WriteSeq)
	binary.LittleEndian.PutUint32(dst[40:44], h.Flags)
	copy(dst[44:64], h.Reserved[:])
	return nil
}

// DecodeShmRingHeader decodes a 64-byte ShmRingHeader without allocations.
func DecodeShmRingHeader(src []byte) (ShmRingHeader, error) {
	if len(src) < ShmRingHeaderSize {
		return ShmRingHeader{}, ErrShortShmHeader
	}
	magic := binary.LittleEndian.Uint32(src[0:4])
	if magic != ShmRingMagic {
		return ShmRingHeader{}, ErrBadShmMagic
	}
	var out ShmRingHeader
	out.Magic = magic
	out.Version = binary.LittleEndian.Uint32(src[4:8])
	out.SlotCount = binary.LittleEndian.Uint32(src[8:12])
	out.Width = binary.LittleEndian.Uint32(src[12:16])
	out.Height = binary.LittleEndian.Uint32(src[16:20])
	out.Stride = binary.LittleEndian.Uint32(src[20:24])
	out.PixelFormat = binary.LittleEndian.Uint32(src[24:28])
	out.ActiveSlot = binary.LittleEndian.Uint32(src[28:32])
	out.WriteSeq = binary.LittleEndian.Uint64(src[32:40])
	out.Flags = binary.LittleEndian.Uint32(src[40:44])
	copy(out.Reserved[:], src[44:64])
	return out, nil
}

// ControlSocketPath returns the platform-appropriate AF_UNIX control-plane socket path.
func ControlSocketPath(instance string) string {
	safe := sanitizeInstanceName(instance)
	if dir := os.Getenv("XDG_RUNTIME_DIR"); dir != "" && runtime.GOOS == "linux" {
		return filepath.Join(dir, "voidcast-"+safe+".sock")
	}
	return filepath.Join(os.TempDir(), "voidcast-"+safe+".sock")
}

func sanitizeInstanceName(instance string) string {
	if instance == "" {
		return "default"
	}
	var b strings.Builder
	b.Grow(len(instance))
	for i := 0; i < len(instance); i++ {
		c := instance[i]
		if (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_' {
			b.WriteByte(c)
		} else {
			b.WriteByte('_')
		}
	}
	out := strings.Trim(b.String(), "_")
	if out == "" {
		return "default"
	}
	return out
}
