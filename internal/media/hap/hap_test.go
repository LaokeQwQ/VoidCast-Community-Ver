package hap

import (
	"encoding/binary"
	"errors"
	"testing"
)

func TestFourCCSupport(t *testing.T) {
	for _, fcc := range []FourCC{FourCCHap1, FourCCHap5, FourCCHapY, FourCCHapM, FourCCHapA, FourCCHap7, FourCCHapH} {
		if !IsSupportedFourCC(fcc) {
			t.Fatalf("expected %s to be supported", fcc)
		}
	}
	if IsSupportedFourCC(FourCC{'H', '2', '6', '4'}) {
		t.Fatal("H264 must not be treated as HAP FourCC")
	}
}

func TestParseSectionHeaderShortAndLong(t *testing.T) {
	// Short 4-byte header: 16 bytes payload, 0xBB = Snappy + RGB DXT1 (Hap1)
	shortPkt := make([]byte, 4+16)
	shortPkt[0] = 16
	shortPkt[3] = 0xBB
	shortPkt[4] = 0xCA
	shortPkt[19] = 0xFE

	hdr, payload, err := ParseSectionHeader(shortPkt)
	if err != nil {
		t.Fatalf("short ParseSectionHeader failed: %v", err)
	}
	if hdr.HeaderBytes != 4 || hdr.PayloadSize != 16 || hdr.Compressor != CompressorSnappy || hdr.Format != FormatRGBDXT1 {
		t.Fatalf("unexpected short header: %+v", hdr)
	}
	if len(payload) != 16 || payload[0] != 0xCA || payload[15] != 0xFE {
		t.Fatalf("unexpected short payload")
	}

	// Long 8-byte header: first 3 bytes zero, 0xAC = Uncompressed + RGBA BC7 (Hap7)
	longPkt := make([]byte, 8+32)
	longPkt[3] = 0xAC
	binary.LittleEndian.PutUint32(longPkt[4:8], 32)
	longPkt[8] = 0x77

	hdrLong, payloadLong, err := ParseSectionHeader(longPkt)
	if err != nil {
		t.Fatalf("long ParseSectionHeader failed: %v", err)
	}
	if hdrLong.HeaderBytes != 8 || hdrLong.PayloadSize != 32 || hdrLong.Compressor != CompressorNone || hdrLong.Format != FormatRGBABC7 {
		t.Fatalf("unexpected long header: %+v", hdrLong)
	}
	if len(payloadLong) != 32 || payloadLong[0] != 0x77 {
		t.Fatalf("unexpected long payload")
	}

	// Chunked HapY (0xCF) and Multi-Image HapM (0x0D)
	chunked := []byte{4, 0, 0, 0xCF, 1, 2, 3, 4}
	hdrC, _, err := ParseSectionHeader(chunked)
	if err != nil || hdrC.Compressor != CompressorComplex || hdrC.Format != FormatYCoCgDXT5 {
		t.Fatalf("chunked ParseSectionHeader failed: hdr=%+v err=%v", hdrC, err)
	}

	multi := []byte{2, 0, 0, SectionMultiImage, 0xAA, 0xBB}
	hdrM, _, err := ParseSectionHeader(multi)
	if err != nil || !hdrM.IsMulti || hdrM.Format != FormatMultiImg {
		t.Fatalf("multi ParseSectionHeader failed: hdr=%+v err=%v", hdrM, err)
	}

	// Alpha BC4 (0xA1) & HDR BC6U (0xB2)
	alpha := []byte{1, 0, 0, 0xA1, 0x11}
	if h, _, err := ParseSectionHeader(alpha); err != nil || h.Format != FormatAlphaBC4 || h.Compressor != CompressorNone {
		t.Fatalf("alpha ParseSectionHeader failed: %+v err=%v", h, err)
	}
	hdrBC6 := []byte{1, 0, 0, 0xB2, 0x22}
	if h, _, err := ParseSectionHeader(hdrBC6); err != nil || h.Format != FormatHDRBC6U || h.Compressor != CompressorSnappy {
		t.Fatalf("bc6 ParseSectionHeader failed: %+v err=%v", h, err)
	}

	// Error paths
	if _, _, err := ParseSectionHeader([]byte{1, 0, 0}); !errors.Is(err, ErrTruncatedSection) {
		t.Fatalf("expected ErrTruncatedSection, got %v", err)
	}
	if _, _, err := ParseSectionHeader([]byte{0, 0, 0, 0xAC, 1, 0, 0}); !errors.Is(err, ErrTruncatedSection) {
		t.Fatalf("expected ErrTruncatedSection for 7-byte long header, got %v", err)
	}
	// Truncated 24-bit and 32-bit huge length headers must return ErrTruncatedSection, never panic.
	if _, _, err := ParseSectionHeader([]byte{0xFF, 0xFF, 0xFF, 0xBB, 1, 2}); !errors.Is(err, ErrTruncatedSection) {
		t.Fatalf("expected ErrTruncatedSection for truncated 24-bit payload, got %v", err)
	}
	hugeLong := []byte{0, 0, 0, 0xAC, 0xFF, 0xFF, 0xFF, 0xFF, 1, 2, 3}
	if _, _, err := ParseSectionHeader(hugeLong); !errors.Is(err, ErrTruncatedSection) {
		t.Fatalf("expected ErrTruncatedSection for huge 32-bit payload, got %v", err)
	}
	if _, _, err := ParseSectionHeader([]byte{1, 0, 0, 0xFF, 0}); !errors.Is(err, ErrUnsupportedType) {
		t.Fatalf("expected ErrUnsupportedType, got %v", err)
	}
}
