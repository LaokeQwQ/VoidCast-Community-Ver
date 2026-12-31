package arena

import (
	"errors"
	"math"
	"sync"
	"sync/atomic"
	"testing"
)

func TestSlabArenaAlignmentRefcountAndFence(t *testing.T) {
	a, err := NewSlabArena(4, 1024)
	if err != nil {
		t.Fatalf("NewSlabArena failed: %v", err)
	}
	defer func() {
		if err := a.Close(); err != nil {
			t.Fatalf("Close failed: %v", err)
		}
	}()

	if a.BaseAddress()%PageAlignment != 0 {
		t.Fatalf("BaseAddress 0x%x is not 64KiB aligned", a.BaseAddress())
	}
	if a.SlotSize() != uint64(PageAlignment) {
		t.Fatalf("SlotSize = %d, want %d", a.SlotSize(), PageAlignment)
	}

	s0, err := a.Acquire()
	if err != nil {
		t.Fatalf("Acquire s0: %v", err)
	}
	addr0, err := a.SlotAddr(s0)
	if err != nil || addr0%PageAlignment != 0 {
		t.Fatalf("SlotAddr s0 = 0x%x (err=%v), want 64KiB aligned", addr0, err)
	}

	buf, err := a.Bytes(s0)
	if err != nil || len(buf) != int(PageAlignment) {
		t.Fatalf("Bytes len=%d err=%v", len(buf), err)
	}
	buf[0] = 0xDE
	buf[len(buf)-1] = 0xAD

	if err := a.Retain(s0); err != nil {
		t.Fatalf("Retain s0: %v", err)
	}
	if rc, _ := a.RefCount(s0); rc != 2 {
		t.Fatalf("RefCount = %d, want 2", rc)
	}

	// ReleaseAfterFence with remaining ref stays active until final Release.
	if err := a.ReleaseAfterFence(s0, 10); err != nil {
		t.Fatalf("ReleaseAfterFence s0: %v", err)
	}
	if rc, _ := a.RefCount(s0); rc != 1 {
		t.Fatalf("RefCount = %d, want 1", rc)
	}
	if err := a.Release(s0); err != nil {
		t.Fatalf("Release s0: %v", err)
	}
	if a.ActiveCount() != 1 {
		t.Fatalf("ActiveCount = %d, want 1 (waiting on fence 10)", a.ActiveCount())
	}

	// Acquire remaining 3 slots and confirm 5th fails with ErrArenaFull while s0 awaits fence.
	for i := 0; i < 3; i++ {
		if _, err := a.Acquire(); err != nil {
			t.Fatalf("Acquire %d: %v", i+1, err)
		}
	}
	if _, err := a.Acquire(); !errors.Is(err, ErrArenaFull) {
		t.Fatalf("expected ErrArenaFull, got %v", err)
	}

	// Complete earlier fence 9 -> s0 remains pending.
	if n := a.CompleteFence(9); n != 0 {
		t.Fatalf("CompleteFence(9) reclaimed %d, want 0", n)
	}
	// Complete fence 10 -> s0 is reclaimed.
	if n := a.CompleteFence(10); n != 1 {
		t.Fatalf("CompleteFence(10) reclaimed %d, want 1", n)
	}
	reclaimed, err := a.Acquire()
	if err != nil {
		t.Fatalf("Acquire after fence completion failed: %v", err)
	}
	if reclaimed != s0 {
		t.Fatalf("reclaimed slot = %d, want %d", reclaimed, s0)
	}
}

func TestSlabArenaZeroAllocs(t *testing.T) {
	a, err := NewSlabArena(8, 64*1024)
	if err != nil {
		t.Fatalf("NewSlabArena failed: %v", err)
	}
	defer a.Close()

	allocs := testing.AllocsPerRun(1000, func() {
		id, err := a.Acquire()
		if err != nil {
			t.Fatal(err)
		}
		if err := a.Retain(id); err != nil {
			t.Fatal(err)
		}
		if err := a.Release(id); err != nil {
			t.Fatal(err)
		}
		if err := a.ReleaseAfterFence(id, 42); err != nil {
			t.Fatal(err)
		}
		a.CompleteFence(42)
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkSlabArenaAcquireReleaseFence(b *testing.B) {
	a, err := NewSlabArena(16, 64*1024)
	if err != nil {
		b.Fatalf("NewSlabArena failed: %v", err)
	}
	defer a.Close()

	var fence uint64 = 1
	b.ReportAllocs()
	for b.Loop() {
		id, err := a.Acquire()
		if err != nil {
			b.Fatal(err)
		}
		if err := a.ReleaseAfterFence(id, fence); err != nil {
			b.Fatal(err)
		}
		a.CompleteFence(fence)
		fence++
	}
}

func TestSlabArenaConfigBoundsAndDoubleReleaseGuards(t *testing.T) {
	for _, tc := range []struct {
		count uint32
		bytes uint64
	}{
		{0, 64 * 1024},
		{MaxSlots + 1, 64 * 1024},
		{1, 0},
		{1, math.MaxUint64},
		{1, math.MaxUint64 - 1024},
		{MaxSlots, uint64(maxInt) / 2},
	} {
		if _, err := NewSlabArena(tc.count, tc.bytes); !errors.Is(err, ErrInvalidConfig) {
			t.Fatalf("NewSlabArena(%d, %d) = %v, want ErrInvalidConfig", tc.count, tc.bytes, err)
		}
	}

	a, err := NewSlabArena(2, 64*1024)
	if err != nil {
		t.Fatalf("NewSlabArena failed: %v", err)
	}
	defer a.Close()

	id, err := a.Acquire()
	if err != nil {
		t.Fatalf("Acquire failed: %v", err)
	}
	if err := a.Release(id); err != nil {
		t.Fatalf("first Release failed: %v", err)
	}
	// Double release must fail cleanly and never underflow refCount.
	if err := a.Release(id); !errors.Is(err, ErrSlotNotActive) {
		t.Fatalf("second Release = %v, want ErrSlotNotActive", err)
	}
	if rc, err := a.RefCount(id); err != nil || rc != 0 {
		t.Fatalf("RefCount after double release = (%d, %v), want (0, nil)", rc, err)
	}
	if err := a.Retain(id); !errors.Is(err, ErrSlotNotActive) {
		t.Fatalf("Retain free slot = %v, want ErrSlotNotActive", err)
	}
	if _, err := a.SlotAddr(MaxSlots); !errors.Is(err, ErrInvalidSlot) {
		t.Fatalf("out-of-bounds SlotAddr = %v, want ErrInvalidSlot", err)
	}
	if _, err := a.Bytes(InvalidSlot); !errors.Is(err, ErrInvalidSlot) {
		t.Fatalf("InvalidSlot Bytes = %v, want ErrInvalidSlot", err)
	}
}

func TestSlabArenaConcurrentDoubleReleaseAndClose(t *testing.T) {
	a, err := NewSlabArena(4, 64*1024)
	if err != nil {
		t.Fatalf("NewSlabArena failed: %v", err)
	}

	id, err := a.Acquire()
	if err != nil {
		t.Fatal(err)
	}

	var wg sync.WaitGroup
	var okCount atomic.Int32
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if err := a.Release(id); err == nil {
				okCount.Add(1)
			}
		}()
	}
	wg.Wait()
	if okCount.Load() != 1 {
		t.Fatalf("concurrent double-release succeeded %d times, want exactly 1", okCount.Load())
	}
	if rc, err := a.RefCount(id); err != nil || rc != 0 {
		t.Fatalf("RefCount = (%d, %v), want (0, nil)", rc, err)
	}

	// Concurrent Close + Acquire/Bytes must not panic or race.
	wg.Add(2)
	go func() {
		defer wg.Done()
		_ = a.Close()
	}()
	go func() {
		defer wg.Done()
		if s, err := a.Acquire(); err == nil {
			_, _ = a.Bytes(s)
			_ = a.Release(s)
		}
	}()
	wg.Wait()

	if _, err := a.Acquire(); !errors.Is(err, ErrArenaClosed) {
		t.Fatalf("Acquire after Close = %v, want ErrArenaClosed", err)
	}
}

func TestAcquireScansEverySlotAcrossCursorWrap(t *testing.T) {
	a, err := NewSlabArena(3, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer a.Close()
	for i := SlotID(0); i < 3; i++ {
		if id, err := a.Acquire(); err != nil || id != i {
			t.Fatalf("acquire #%d: id=%d err=%v", i, id, err)
		}
	}
	if err := a.Release(2); err != nil {
		t.Fatal(err)
	}
	a.nextCursor.Store(math.MaxUint32)
	if id, err := a.Acquire(); err != nil || id != 2 {
		t.Fatalf("free slot skipped at cursor wrap: id=%d err=%v", id, err)
	}
}

func TestFenceReclaimDoesNotClearNextOwner(t *testing.T) {
	a, err := NewSlabArena(1, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer a.Close()
	for fence := uint64(1); fence <= 1000; fence += 2 {
		id, err := a.Acquire()
		if err != nil {
			t.Fatal(err)
		}
		if err := a.ReleaseAfterFence(id, fence); err != nil {
			t.Fatal(err)
		}
		var wg sync.WaitGroup
		wg.Add(2)
		for range 2 {
			go func() {
				defer wg.Done()
				if a.CompleteFence(fence) != 0 {
					next, err := a.Acquire()
					if err != nil || a.ReleaseAfterFence(next, fence+1) != nil {
						t.Error("could not recycle completed slot")
					}
				}
			}()
		}
		wg.Wait()
		if a.CompleteFence(fence) != 0 || a.CompleteFence(fence+1) != 1 {
			t.Fatalf("incorrect reclamation after concurrent completion of %d", fence)
		}
	}
}
