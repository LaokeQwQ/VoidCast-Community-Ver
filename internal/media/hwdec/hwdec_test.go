package hwdec

import (
	"errors"
	"testing"
)

type mockFactory struct {
	nextHandle uint64
	closed     []string
}

func (f *mockFactory) OpenSession(clipKey string, width, height uint32) (SessionDesc, error) {
	f.nextHandle++
	return SessionDesc{
		ClipKey: clipKey,
		Backend: BackendNVDEC,
		Width:   width,
		Height:  height,
		Handle:  f.nextHandle,
	}, nil
}

func (f *mockFactory) CloseSession(desc SessionDesc) error {
	f.closed = append(f.closed, desc.ClipKey)
	return nil
}

func TestLRUSessionPoolEvictionAndPromotion(t *testing.T) {
	fac := &mockFactory{}
	pool, err := NewLRUSessionPool(2, fac)
	if err != nil {
		t.Fatalf("NewLRUSessionPool: %v", err)
	}
	defer pool.Close()

	sA, err := pool.Acquire("clip-a.mp4", 3840, 2160)
	if err != nil || sA.Handle != 1 {
		t.Fatalf("Acquire A failed: %+v err=%v", sA, err)
	}
	if _, err := pool.Acquire("clip-b.mp4", 3840, 2160); err != nil {
		t.Fatal(err)
	}
	// Promote clip-a to MRU so clip-b becomes LRU.
	sA2, err := pool.Acquire("clip-a.mp4", 3840, 2160)
	if err != nil || sA2.Handle != sA.Handle {
		t.Fatalf("expected cached session handle %d, got %d", sA.Handle, sA2.Handle)
	}

	// Inserting clip-c must evict clip-b, keeping pool.Len() == 2.
	if _, err := pool.Acquire("clip-c.mp4", 1920, 1080); err != nil {
		t.Fatal(err)
	}
	if pool.Len() != 2 || pool.EvictionCount() != 1 {
		t.Fatalf("Len=%d Evictions=%d, want 2 and 1", pool.Len(), pool.EvictionCount())
	}
	if len(fac.closed) != 1 || fac.closed[0] != "clip-b.mp4" {
		t.Fatalf("expected clip-b.mp4 evicted, got %v", fac.closed)
	}
}

type failingCloseFactory struct {
	closeErr error
}

func (f *failingCloseFactory) OpenSession(clipKey string, width, height uint32) (SessionDesc, error) {
	return SessionDesc{ClipKey: clipKey, Width: width, Height: height, Handle: 1}, nil
}

func (f *failingCloseFactory) CloseSession(SessionDesc) error {
	return f.closeErr
}

func TestLRUSessionPoolValidationAndCloseErrors(t *testing.T) {
	if _, err := NewLRUSessionPool(0, nil); !errors.Is(err, ErrInvalidPoolCapacity) {
		t.Fatalf("expected ErrInvalidPoolCapacity, got %v", err)
	}

	sentinel := errors.New("close failed")
	pool, err := NewLRUSessionPool(1, &failingCloseFactory{closeErr: sentinel})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := pool.Acquire("", 1920, 1080); !errors.Is(err, ErrInvalidSessionArgs) {
		t.Fatalf("expected ErrInvalidSessionArgs for empty clipKey, got %v", err)
	}
	if _, err := pool.Acquire("clip.mp4", 0, 1080); !errors.Is(err, ErrInvalidSessionArgs) {
		t.Fatalf("expected ErrInvalidSessionArgs for zero width, got %v", err)
	}
	if _, err := pool.Acquire("clip1.mp4", 1920, 1080); err != nil {
		t.Fatal(err)
	}
	if _, err := pool.Acquire("clip2.mp4", 1920, 1080); !errors.Is(err, sentinel) {
		t.Fatalf("expected CloseSession error propagation on eviction, got %v", err)
	}

	pool2, err := NewLRUSessionPool(1, &failingCloseFactory{closeErr: sentinel})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := pool2.Acquire("clip1.mp4", 1920, 1080); err != nil {
		t.Fatal(err)
	}
	if err := pool2.Close(); !errors.Is(err, sentinel) {
		t.Fatalf("expected Close() to propagate CloseSession error, got %v", err)
	}
	if _, err := pool2.Acquire("clip2.mp4", 1920, 1080); !errors.Is(err, ErrSessionClosed) {
		t.Fatalf("expected ErrSessionClosed after Close, got %v", err)
	}
}

func TestResizeRetiresOnlyTheChangedDecoder(t *testing.T) {
	fac := &mockFactory{}
	pool, err := NewLRUSessionPool(2, fac)
	if err != nil {
		t.Fatal(err)
	}
	other, err := pool.Acquire("other", 320, 240)
	if err != nil {
		t.Fatal(err)
	}
	first, err := pool.Acquire("camera", 1920, 1080)
	if err != nil {
		t.Fatal(err)
	}
	next, err := pool.Acquire("camera", 1280, 720)
	if err != nil || next.Width != 1280 || next.Height != 720 || first.Handle == next.Handle {
		t.Fatalf("decoder not resized: %+v (%v)", next, err)
	}
	if pool.Len() != 2 || pool.EvictionCount() != 0 || len(fac.closed) != 1 || fac.closed[0] != "camera" {
		t.Fatalf("wrong retirement: %v", fac.closed)
	}
	if got, err := pool.Acquire("other", 320, 240); err != nil || got != other {
		t.Fatalf("lost other decoder: %v", err)
	}
	if err := pool.Close(); err != nil {
		t.Fatal(err)
	}
	if err := pool.Close(); err != nil || len(fac.closed) != 3 {
		t.Fatalf("expected 3 closes, got %v", fac.closed)
	}
}
