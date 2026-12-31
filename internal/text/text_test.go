package text

import (
	"errors"
	"math"
	"testing"
)

func TestValidateRequest(t *testing.T) {
	if err := ValidateRequest(ShapeRequest{Text: "VoidCast 舞台", FontID: "noto-cjk", FontSize: 48}); err != nil {
		t.Fatalf("valid request rejected: %v", err)
	}
	if err := ValidateRequest(ShapeRequest{FontSize: 24}); !errors.Is(err, ErrEmptyText) {
		t.Fatalf("expected ErrEmptyText, got %v", err)
	}
	if err := ValidateRequest(ShapeRequest{Text: "hi", FontSize: float32(math.NaN())}); err == nil {
		t.Fatal("expected NaN FontSize to be rejected")
	}
	if err := ValidateRequest(ShapeRequest{Text: "hi", FontSize: float32(math.Inf(1))}); err == nil {
		t.Fatal("expected +Inf FontSize to be rejected")
	}
	if err := ValidateRequest(ShapeRequest{Text: "hi", FontSize: 24, MSDFRange: -1}); err == nil {
		t.Fatal("expected negative MSDFRange to be rejected")
	}
}

func TestValidateRequestZeroAllocations(t *testing.T) {
	var sink error
	if n := testing.AllocsPerRun(100, func() {
		sink = ValidateRequest(ShapeRequest{Text: "字幕", FontSize: 0})
		sink = ValidateRequest(ShapeRequest{Text: "字幕", FontSize: 24, MSDFRange: -1})
	}); n != 0 || sink == nil {
		t.Fatalf("invalid-request error path: allocations=%v err=%v", n, sink)
	}
}
