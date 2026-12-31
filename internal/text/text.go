package text

import (
	"errors"
	"math"
)

var (
	ErrEmptyText = errors.New("text: empty shaping input")
	errFontSize  = errors.New("text: font size must be finite and positive")
	errMSDFRange = errors.New("text: msdf range must be finite and non-negative")
)

// GlyphInstance is a pointer-free (noscan) shaped glyph placement record for MSDF rendering.
type GlyphInstance struct {
	GlyphID  uint32
	AtlasX   uint16
	AtlasY   uint16
	AtlasW   uint16
	AtlasH   uint16
	AdvanceX float32
	OffsetX  float32
	OffsetY  float32
}

// ShapeRequest specifies text shaping parameters (e.g. CJK / Latin subtitle overlay).
type ShapeRequest struct {
	Text      string
	FontID    string
	FontSize  float32
	MSDFRange float32
}

// Shaper defines the pure-Go HarfBuzz shaping + async msdfgen atlas contract.
type Shaper interface {
	Shape(req ShapeRequest) ([]GlyphInstance, error)
}

// AtlasCache tracks MSDF glyph availability without blocking the render thread.
type AtlasCache interface {
	HasGlyph(fontID string, glyphID uint32) bool
	RequestRasterize(fontID string, glyphID uint32)
}

// ValidateRequest validates basic shaping parameters.
func ValidateRequest(req ShapeRequest) error {
	if req.Text == "" {
		return ErrEmptyText
	}
	fs := float64(req.FontSize)
	if math.IsNaN(fs) || math.IsInf(fs, 0) || req.FontSize <= 0 {
		return errFontSize
	}
	mr := float64(req.MSDFRange)
	if math.IsNaN(mr) || math.IsInf(mr, 0) || req.MSDFRange < 0 {
		return errMSDFRange
	}
	return nil
}
