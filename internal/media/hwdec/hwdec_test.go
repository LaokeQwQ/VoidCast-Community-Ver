package hwdec

import "testing"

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
