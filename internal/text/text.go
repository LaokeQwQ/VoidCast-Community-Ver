package text

import "errors"

var ErrEmptyText = errors.New("text: empty shaping input")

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
	if req.FontSize <= 0 {
		return errors.New("text: font size must be positive")
	}
	return nil
}
