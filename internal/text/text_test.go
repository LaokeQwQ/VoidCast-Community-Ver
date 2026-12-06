package text

import (
	"errors"
	"testing"
)

func TestValidateRequest(t *testing.T) {
	if err := ValidateRequest(ShapeRequest{Text: "VoidCast 舞台", FontID: "noto-cjk", FontSize: 48}); err != nil {
		t.Fatalf("valid request rejected: %v", err)
	}
	if err := ValidateRequest(ShapeRequest{FontSize: 24}); !errors.Is(err, ErrEmptyText) {
		t.Fatalf("expected ErrEmptyText, got %v", err)
	}
}
