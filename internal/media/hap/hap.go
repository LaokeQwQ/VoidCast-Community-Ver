package hap

import (
	"encoding/binary"
	"errors"
	"fmt"
)

// FourCC identifies a HAP codec variant stored in MOV/QuickTime or AVI containers.
type FourCC [4]byte

var (
	FourCCHap1 = FourCC{'H', 'a', 'p', '1'} // RGB DXT1 (BC1)
	FourCCHap5 = FourCC{'H', 'a', 'p', '5'} // RGBA DXT5 (BC3)
	FourCCHapY = FourCC{'H', 'a', 'p', 'Y'} // Scaled YCoCg DXT5 (HAP Q)
	FourCCHapM = FourCC{'H', 'a', 'p', 'M'} // Scaled YCoCg DXT5 + Alpha BC4 (HAP Q Alpha)
	FourCCHapA = FourCC{'H', 'a', 'p', 'A'} // Alpha-only RGTC1 (BC4)
	FourCCHap7 = FourCC{'H', 'a', 'p', '7'} // RGBA BPTC (BC7) (HAP R)
	FourCCHapH = FourCC{'H', 'a', 'p', 'H'} // RGB BPTC HDR (BC6U/BC6S)
)

// String returns the 4-character FourCC string.
func (f FourCC) String() string { return string(f[:]) }

// IsSupportedFourCC reports whether f is one of the 7 standard HAP FourCC tags.
func IsSupportedFourCC(f FourCC) bool {
	switch f {
	case FourCCHap1, FourCCHap5, FourCCHapY, FourCCHapM, FourCCHapA, FourCCHap7, FourCCHapH:
		return true
	default:
		return false
	}
}

// SecondStageCompressor identifies how a HAP section payload is compressed.
type SecondStageCompressor uint8

const (
	CompressorNone    SecondStageCompressor = 0xA0
	CompressorSnappy  SecondStageCompressor = 0xB0
	CompressorComplex SecondStageCompressor = 0xC0 // Chunked / Decode Instructions Container
)

// TextureFormat identifies the GPU block-compressed format stored in a HAP section.
type TextureFormat uint8

const (
	FormatAlphaBC4  TextureFormat = 0x01 // HapA / HapM alpha plane
	FormatHDRBC6U   TextureFormat = 0x02 // HapH unsigned float16
	FormatHDRBC6S   TextureFormat = 0x03 // HapH signed float16
	FormatRGBDXT1   TextureFormat = 0x0B // Hap1
	FormatRGBABC7   TextureFormat = 0x0C // Hap7 (HAP R)
	FormatMultiImg  TextureFormat = 0x0D // HapM container (Multiple Images)
	FormatRGBADXT5  TextureFormat = 0x0E // Hap5
	FormatYCoCgDXT5 TextureFormat = 0x0F // HapY / HapM color plane
)

// Top-level HAP section type constants per Vidvox HapVideoDRAFT specification.
const (
	SectionMultiImage         uint8 = 0x0D
	SectionDecodeInstructions uint8 = 0x01
	SectionChunkSizeTable     uint8 = 0x02
	SectionChunkOffsetTable   uint8 = 0x03
	SectionCompressorTable    uint8 = 0x04

	ChunkCompressorUncompressed uint8 = 0x0A
	ChunkCompressorSnappy       uint8 = 0x0B
)

var (
	ErrTruncatedSection = errors.New("hap: truncated section header or payload")
	ErrUnsupportedType  = errors.New("hap: unsupported section type or fourcc")
)

// SectionHeader describes a parsed HAP frame/sub-section header (4-byte short or 8-byte long).
type SectionHeader struct {
	HeaderBytes uint32
	PayloadSize uint32
	SectionType uint8
	Compressor  SecondStageCompressor
	Format      TextureFormat
	IsMulti     bool
}

// ParseSectionHeader parses a 4-byte short or 8-byte long HAP section header from frame.
func ParseSectionHeader(frame []byte) (SectionHeader, []byte, error) {
	if len(frame) < 4 {
		return SectionHeader{}, nil, ErrTruncatedSection
	}
	shortSize := uint32(frame[0]) | (uint32(frame[1]) << 8) | (uint32(frame[2]) << 16)
	secType := frame[3]

	var hdrLen uint32 = 4
	payloadSize := shortSize
	if shortSize == 0 {
		if len(frame) < 8 {
			return SectionHeader{}, nil, ErrTruncatedSection
		}
		hdrLen = 8
		payloadSize = binary.LittleEndian.Uint32(frame[4:8])
	}

	if uint64(len(frame)) < uint64(hdrLen)+uint64(payloadSize) {
		return SectionHeader{}, nil, fmt.Errorf("%w: need %d bytes, have %d",
			ErrTruncatedSection, uint64(hdrLen)+uint64(payloadSize), len(frame))
	}

	var comp SecondStageCompressor
	var fmtCode TextureFormat
	isMulti := secType == SectionMultiImage

	if isMulti {
		fmtCode = FormatMultiImg
	} else {
		comp = SecondStageCompressor(secType & 0xF0)
		fmtCode = TextureFormat(secType & 0x0F)
		switch comp {
		case CompressorNone, CompressorSnappy, CompressorComplex:
		default:
			return SectionHeader{}, nil, fmt.Errorf("%w: 0x%02x", ErrUnsupportedType, secType)
		}
		switch fmtCode {
		case FormatAlphaBC4, FormatHDRBC6U, FormatHDRBC6S, FormatRGBDXT1, FormatRGBABC7, FormatRGBADXT5, FormatYCoCgDXT5:
		default:
			return SectionHeader{}, nil, fmt.Errorf("%w: 0x%02x", ErrUnsupportedType, secType)
		}
	}

	end := uint64(hdrLen) + uint64(payloadSize)
	hdr := SectionHeader{
		HeaderBytes: hdrLen,
		PayloadSize: payloadSize,
		SectionType: secType,
		Compressor:  comp,
		Format:      fmtCode,
		IsMulti:     isMulti,
	}
	payload := frame[hdrLen:end]
	return hdr, payload, nil
}
