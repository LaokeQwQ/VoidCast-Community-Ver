package protocol

import (
	"encoding/binary"
	"errors"
	"unsafe"
)

const (
	// TelemetryMagic identifies a 64-byte VoidCast telemetry packet ("VCT1" in LE).
	TelemetryMagic   uint32 = 0x56435431
	TelemetryVersion uint16 = 1
	TelemetrySize           = 64
)

const (
	ModeAuthoring uint16 = 0
	ModeOnAir     uint16 = 1
	ModeHotFix    uint16 = 2
)

const (
	HealthClockLocked     uint32 = 1 << 0
	HealthEdidAllOnline   uint32 = 1 << 1
	HealthVramWithinLimit uint32 = 1 << 2
	HealthPresenterLinked uint32 = 1 << 3
)

var (
	ErrShortTelemetryBuffer = errors.New("protocol: buffer smaller than 64 bytes")
	ErrBadTelemetryMagic    = errors.New("protocol: invalid telemetry magic")
	ErrBadTelemetryHeader   = errors.New("protocol: unsupported telemetry version or mode")
)

// TelemetryFrame64 is a pointer-free (noscan), cache-line-aligned (64 bytes)
// binary packet matching Rust voidcast_abi::TelemetryFrame64 byte-for-byte.
type TelemetryFrame64 struct {
	Magic         uint32   // offset 0
	Version       uint16   // offset 4
	Mode          uint16   // offset 6
	FrameSeq      uint64   // offset 8
	FrameTimeUs   uint32   // offset 16
	GpuTimeUs     uint32   // offset 20
	VramUsedMB    uint32   // offset 24
	VramLimitMB   uint32   // offset 28
	AudioClockNs  uint64   // offset 32
	MasterBpmX100 uint32   // offset 40
	ActiveLayers  uint16   // offset 44
	DroppedFrames uint16   // offset 46
	HealthFlags   uint32   // offset 48
	Reserved      [12]byte // offset 52..64
}

// Compile-time layout assertions ensuring exact 64-byte C-ABI parity.
var (
	_ [TelemetrySize]byte = [unsafe.Sizeof(TelemetryFrame64{})]byte{}
	_ [0]byte             = [unsafe.Offsetof(TelemetryFrame64{}.Magic)]byte{}
	_ [4]byte             = [unsafe.Offsetof(TelemetryFrame64{}.Version)]byte{}
	_ [6]byte             = [unsafe.Offsetof(TelemetryFrame64{}.Mode)]byte{}
	_ [8]byte             = [unsafe.Offsetof(TelemetryFrame64{}.FrameSeq)]byte{}
	_ [16]byte            = [unsafe.Offsetof(TelemetryFrame64{}.FrameTimeUs)]byte{}
	_ [20]byte            = [unsafe.Offsetof(TelemetryFrame64{}.GpuTimeUs)]byte{}
	_ [24]byte            = [unsafe.Offsetof(TelemetryFrame64{}.VramUsedMB)]byte{}
	_ [28]byte            = [unsafe.Offsetof(TelemetryFrame64{}.VramLimitMB)]byte{}
	_ [32]byte            = [unsafe.Offsetof(TelemetryFrame64{}.AudioClockNs)]byte{}
	_ [40]byte            = [unsafe.Offsetof(TelemetryFrame64{}.MasterBpmX100)]byte{}
	_ [44]byte            = [unsafe.Offsetof(TelemetryFrame64{}.ActiveLayers)]byte{}
	_ [46]byte            = [unsafe.Offsetof(TelemetryFrame64{}.DroppedFrames)]byte{}
	_ [48]byte            = [unsafe.Offsetof(TelemetryFrame64{}.HealthFlags)]byte{}
	_ [52]byte            = [unsafe.Offsetof(TelemetryFrame64{}.Reserved)]byte{}
)

// Encode writes TelemetryFrame64 in little-endian wire order into dst (len >= 64) with zero allocations.
func (f TelemetryFrame64) Encode(dst []byte) error {
	if len(dst) < TelemetrySize {
		return ErrShortTelemetryBuffer
	}
	f.EncodeArray((*[TelemetrySize]byte)(dst))
	return nil
}

// EncodeArray writes TelemetryFrame64 into a fixed 64-byte array with zero allocations.
func (f TelemetryFrame64) EncodeArray(dst *[TelemetrySize]byte) {
	binary.LittleEndian.PutUint32(dst[0:4], f.Magic)
	binary.LittleEndian.PutUint16(dst[4:6], f.Version)
	binary.LittleEndian.PutUint16(dst[6:8], f.Mode)
	binary.LittleEndian.PutUint64(dst[8:16], f.FrameSeq)
	binary.LittleEndian.PutUint32(dst[16:20], f.FrameTimeUs)
	binary.LittleEndian.PutUint32(dst[20:24], f.GpuTimeUs)
	binary.LittleEndian.PutUint32(dst[24:28], f.VramUsedMB)
	binary.LittleEndian.PutUint32(dst[28:32], f.VramLimitMB)
	binary.LittleEndian.PutUint64(dst[32:40], f.AudioClockNs)
	binary.LittleEndian.PutUint32(dst[40:44], f.MasterBpmX100)
	binary.LittleEndian.PutUint16(dst[44:46], f.ActiveLayers)
	binary.LittleEndian.PutUint16(dst[46:48], f.DroppedFrames)
	binary.LittleEndian.PutUint32(dst[48:52], f.HealthFlags)
	copy(dst[52:64], f.Reserved[:])
}

// DecodeTelemetryFrame64 decodes a 64-byte little-endian packet with zero heap allocations.
func DecodeTelemetryFrame64(src []byte) (TelemetryFrame64, error) {
	if len(src) < TelemetrySize {
		return TelemetryFrame64{}, ErrShortTelemetryBuffer
	}
	magic := binary.LittleEndian.Uint32(src[0:4])
	if magic != TelemetryMagic {
		return TelemetryFrame64{}, ErrBadTelemetryMagic
	}
	var out TelemetryFrame64
	out.Magic = magic
	out.Version = binary.LittleEndian.Uint16(src[4:6])
	out.Mode = binary.LittleEndian.Uint16(src[6:8])
	if out.Version != TelemetryVersion || out.Mode > ModeHotFix {
		return TelemetryFrame64{}, ErrBadTelemetryHeader
	}
	out.FrameSeq = binary.LittleEndian.Uint64(src[8:16])
	out.FrameTimeUs = binary.LittleEndian.Uint32(src[16:20])
	out.GpuTimeUs = binary.LittleEndian.Uint32(src[20:24])
	out.VramUsedMB = binary.LittleEndian.Uint32(src[24:28])
	out.VramLimitMB = binary.LittleEndian.Uint32(src[28:32])
	out.AudioClockNs = binary.LittleEndian.Uint64(src[32:40])
	out.MasterBpmX100 = binary.LittleEndian.Uint32(src[40:44])
	out.ActiveLayers = binary.LittleEndian.Uint16(src[44:46])
	out.DroppedFrames = binary.LittleEndian.Uint16(src[46:48])
	out.HealthFlags = binary.LittleEndian.Uint32(src[48:52])
	copy(out.Reserved[:], src[52:64])
	return out, nil
}
