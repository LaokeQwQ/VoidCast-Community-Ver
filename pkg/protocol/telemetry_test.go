package protocol

import (
	"errors"
	"testing"
	"unsafe"
)

func TestTelemetryFrame64LayoutAndRoundTrip(t *testing.T) {
	if got := unsafe.Sizeof(TelemetryFrame64{}); got != 64 {
		t.Fatalf("unsafe.Sizeof(TelemetryFrame64{}) = %d, want 64", got)
	}

	in := TelemetryFrame64{
		Magic:         TelemetryMagic,
		Version:       TelemetryVersion,
		Mode:          ModeOnAir,
		FrameSeq:      9876543210,
		FrameTimeUs:   8333,
		GpuTimeUs:     4120,
		VramUsedMB:    1850,
		VramLimitMB:   3584,
		AudioClockNs:  1234567890123,
		MasterBpmX100: 12850,
		ActiveLayers:  4,
		DroppedFrames: 0,
		HealthFlags:   HealthClockLocked | HealthEdidAllOnline | HealthVramWithinLimit | HealthPresenterLinked,
	}
	in.Reserved[0] = 0xAA
	in.Reserved[11] = 0x55

	var buf [TelemetrySize]byte
	if err := in.Encode(buf[:]); err != nil {
		t.Fatalf("Encode failed: %v", err)
	}

	out, err := DecodeTelemetryFrame64(buf[:])
	if err != nil {
		t.Fatalf("DecodeTelemetryFrame64 failed: %v", err)
	}
	if out != in {
		t.Fatalf("round-trip mismatch:\ngot  %+v\nwant %+v", out, in)
	}

	if err := in.Encode(buf[:63]); !errors.Is(err, ErrShortTelemetryBuffer) {
		t.Fatalf("expected ErrShortTelemetryBuffer on encode, got %v", err)
	}
	if _, err := DecodeTelemetryFrame64(buf[:63]); !errors.Is(err, ErrShortTelemetryBuffer) {
		t.Fatalf("expected ErrShortTelemetryBuffer on decode, got %v", err)
	}

	buf[0] = 0
	if _, err := DecodeTelemetryFrame64(buf[:]); !errors.Is(err, ErrBadTelemetryMagic) {
		t.Fatalf("expected ErrBadTelemetryMagic, got %v", err)
	}
}

func TestTelemetryFrame64ZeroAllocs(t *testing.T) {
	frame := TelemetryFrame64{
		Magic:    TelemetryMagic,
		Version:  TelemetryVersion,
		FrameSeq: 100,
	}
	var buf [TelemetrySize]byte
	allocs := testing.AllocsPerRun(1000, func() {
		frame.EncodeArray(&buf)
		decoded, err := DecodeTelemetryFrame64(buf[:])
		if err != nil || decoded.FrameSeq != 100 {
			t.Fatal("decode failed")
		}
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkTelemetryFrame64EncodeDecode(b *testing.B) {
	frame := TelemetryFrame64{
		Magic:         TelemetryMagic,
		Version:       TelemetryVersion,
		Mode:          ModeOnAir,
		FrameSeq:      1,
		FrameTimeUs:   16666,
		GpuTimeUs:     6000,
		VramUsedMB:    2048,
		VramLimitMB:   3584,
		AudioClockNs:  42000000,
		MasterBpmX100: 12000,
		ActiveLayers:  4,
		HealthFlags:   HealthClockLocked,
	}
	var buf [TelemetrySize]byte
	b.ReportAllocs()
	for b.Loop() {
		frame.EncodeArray(&buf)
		decoded, err := DecodeTelemetryFrame64(buf[:])
		if err != nil || decoded.Magic != TelemetryMagic {
			b.Fatal("unexpected decode failure")
		}
		frame.FrameSeq++
	}
}

func TestDecodeTelemetryRejectsUnknownVersionOrMode(t *testing.T) {
	var buf [TelemetrySize]byte
	for _, version := range []uint16{0, TelemetryVersion, TelemetryVersion + 1} {
		for _, mode := range []uint16{ModeAuthoring, ModeOnAir, ModeHotFix, ModeHotFix + 1, 0xffff} {
			f := TelemetryFrame64{Magic: TelemetryMagic, Version: version, Mode: mode}
			f.EncodeArray(&buf)
			got, err := DecodeTelemetryFrame64(buf[:])
			wantOK := version == TelemetryVersion && mode <= ModeHotFix
			if (err == nil) != wantOK || (wantOK && got != f) {
				t.Fatalf("version=%d mode=%d err=%v want valid=%v", version, mode, err, wantOK)
			}
		}
	}
}
